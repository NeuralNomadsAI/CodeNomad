//! Loopback HTTP long-poll bridge for `developer.*` automation when `codenomad-rs` runs as a
//! detached desktop daemon (`GET/DELETE /api/native-developer/channel`, `POST .../reply`).

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use reqwest::header::{COOKIE, ORIGIN};
use serde_json::{Value, json};
use tokio::sync::watch;

use super::{HostIdentity, handle_native_request};

const CHANNEL_PATH: &str = "/api/native-developer/channel";
const MAX_CONCURRENT_REQUESTS: usize = 8;
const POLL_HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const REPLY_HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const DETACH_HTTP_TIMEOUT: Duration = Duration::from_millis(500);

struct ActiveChannel {
    url: String,
    cookie: String,
    cancelled: Arc<AtomicBool>,
    stop_tx: watch::Sender<bool>,
}

fn slot() -> &'static Mutex<Option<ActiveChannel>> {
    static ACTIVE: OnceLock<Mutex<Option<ActiveChannel>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(None))
}

struct ConcurrencyPermit(Arc<AtomicUsize>);

impl ConcurrencyPermit {
    fn try_acquire(active: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut current = active.load(Ordering::SeqCst);
        loop {
            if current >= limit {
                return None;
            }
            match active.compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Some(Self(active.clone())),
                Err(next) => current = next,
            }
        }
    }
}

impl Drop for ConcurrencyPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn deadline_instant(deadline_ms: u64) -> Instant {
    if deadline_ms == 0 {
        return Instant::now() + Duration::from_secs(90);
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0);
    let remaining_ms = deadline_ms.saturating_sub(now_ms).clamp(1_000, 120_000);
    Instant::now() + Duration::from_millis(remaining_ms)
}

/// Attaches the main desktop window's automation bridge to a loopback detached `codenomad-rs`
/// daemon over `/api/native-developer/channel`. Replaces any previous active channel without
/// issuing `DELETE` so proactive session renewal stays seamlessly attached.
pub(crate) fn attach(url: String, cookie_name: &str, session_id: &str, identity: HostIdentity) {
    if !crate::host::loopback_url(&url)
        || cookie_name.is_empty()
        || session_id.is_empty()
        || cookie_name.chars().any(char::is_control)
        || session_id.chars().any(char::is_control)
    {
        return;
    }
    let cookie = format!("{cookie_name}={session_id}");
    let cancelled = Arc::new(AtomicBool::new(false));
    let (stop_tx, stop_rx) = watch::channel(false);
    let handle = ActiveChannel {
        url: url.clone(),
        cookie: cookie.clone(),
        cancelled: cancelled.clone(),
        stop_tx,
    };
    let previous = slot()
        .lock()
        .ok()
        .and_then(|mut guard| guard.replace(handle));
    if let Some(previous) = previous {
        previous.cancelled.store(true, Ordering::SeqCst);
        let _ = previous.stop_tx.send(true);
    }
    crate::platform::spawn(run_loop(
        url,
        cookie,
        Arc::new(identity),
        cancelled,
        stop_rx,
    ));
}

/// Detaches the active HTTP developer channel (if any) and notifies `codenomad-rs` via a short
/// best-effort synchronous loopback `DELETE /api/native-developer/channel` so shutdown/relaunch
/// flushes the detach before process exit.
pub(crate) fn detach() {
    let previous = slot().lock().ok().and_then(|mut guard| guard.take());
    let Some(active) = previous else {
        return;
    };
    active.cancelled.store(true, Ordering::SeqCst);
    let _ = active.stop_tx.send(true);
    if active.cookie.is_empty() || active.cookie.chars().any(char::is_control) {
        return;
    }
    let origin = active.url.trim_end_matches('/');
    let Some(port) = origin
        .strip_prefix("http://127.0.0.1:")
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|&p| p != 0)
    else {
        return;
    };
    let req = format!(
        "DELETE {CHANNEL_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Origin: http://127.0.0.1:{port}\r\n\
         Cookie: {}\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n",
        active.cookie
    );
    let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
    if let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, DETACH_HTTP_TIMEOUT) {
        let _ = stream.set_write_timeout(Some(DETACH_HTTP_TIMEOUT));
        let _ = stream.set_read_timeout(Some(DETACH_HTTP_TIMEOUT));
        let _ = std::io::Write::write_all(&mut stream, req.as_bytes());
        let mut drain = [0u8; 64];
        let _ = std::io::Read::read(&mut stream, &mut drain);
    }
}

async fn race_stop<F: std::future::Future>(
    stop_rx: &mut watch::Receiver<bool>,
    fut: F,
) -> Option<F::Output> {
    if *stop_rx.borrow() {
        return None;
    }
    let mut stop_fut = std::pin::pin!(stop_rx.changed());
    let mut work_fut = std::pin::pin!(fut);
    std::future::poll_fn(|cx| {
        if stop_fut.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(None);
        }
        match work_fut.as_mut().poll(cx) {
            std::task::Poll::Ready(output) => std::task::Poll::Ready(Some(output)),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    })
    .await
}

async fn run_loop(
    base_url: String,
    cookie: String,
    identity: Arc<HostIdentity>,
    cancelled: Arc<AtomicBool>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let Ok(poll_client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(POLL_HTTP_TIMEOUT)
        .build()
    else {
        return;
    };
    let Ok(reply_client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(REPLY_HTTP_TIMEOUT)
        .build()
    else {
        return;
    };
    let origin = base_url.trim_end_matches('/').to_owned();
    let channel_url = format!("{origin}{CHANNEL_PATH}");
    let runtime_handle = tokio::runtime::Handle::current();
    let active = Arc::new(AtomicUsize::new(0));
    let mut backoff = Duration::from_millis(250);

    while !cancelled.load(Ordering::SeqCst) {
        let Some(response) = race_stop(
            &mut stop_rx,
            poll_client.get(&channel_url).header(COOKIE, &cookie).send(),
        )
        .await
        else {
            break;
        };
        match response {
            Ok(res) if res.status() == reqwest::StatusCode::NO_CONTENT => {
                backoff = Duration::from_millis(250);
            }
            Ok(res)
                if matches!(
                    res.status(),
                    reqwest::StatusCode::UNAUTHORIZED
                        | reqwest::StatusCode::FORBIDDEN
                        | reqwest::StatusCode::GONE
                        | reqwest::StatusCode::NOT_FOUND
                ) =>
            {
                break;
            }
            Ok(res) if res.status() == reqwest::StatusCode::OK => {
                backoff = Duration::from_millis(250);
                let Ok(payload) = res.json::<Value>().await else {
                    continue;
                };
                let Some(id) = payload["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let Some(method) = payload["method"].as_str().map(str::to_owned) else {
                    continue;
                };
                let params = payload["params"].clone();
                let expires = deadline_instant(payload["deadline"].as_u64().unwrap_or(0));
                let reply_url = format!("{channel_url}/{id}/reply");
                let Some(permit) = ConcurrencyPermit::try_acquire(&active, MAX_CONCURRENT_REQUESTS)
                else {
                    crate::platform::spawn(send_reply(
                        reply_client.clone(),
                        reply_url,
                        origin.clone(),
                        cookie.clone(),
                        json!({"type": "error", "message": "Too many concurrent native automation requests"}),
                    ));
                    continue;
                };
                let worker_identity = identity.clone();
                let worker_cancelled = cancelled.clone();
                let worker_client = reply_client.clone();
                let worker_origin = origin.clone();
                let worker_cookie = cookie.clone();
                let worker_handle = runtime_handle.clone();
                let fallback_reply_url = reply_url.clone();
                let spawned = thread::Builder::new()
                    .name("codenomad-http-developer".into())
                    .spawn(move || {
                        let _permit = permit;
                        let is_cancelled = || worker_cancelled.load(Ordering::SeqCst);
                        let body = match handle_native_request(
                            &method,
                            &params,
                            &worker_identity,
                            expires,
                            &is_cancelled,
                        ) {
                            Ok(value) => json!({"type": "ok", "value": value}),
                            Err(message) => json!({"type": "error", "message": message}),
                        };
                        if !is_cancelled() {
                            worker_handle.block_on(send_reply(
                                worker_client,
                                reply_url,
                                worker_origin,
                                worker_cookie,
                                body,
                            ));
                        }
                    });
                if spawned.is_err() {
                    crate::platform::spawn(send_reply(
                        reply_client.clone(),
                        fallback_reply_url,
                        origin.clone(),
                        cookie.clone(),
                        json!({"type": "error", "message": "Unable to spawn native automation worker"}),
                    ));
                }
            }
            _ => {
                if race_stop(&mut stop_rx, tokio::time::sleep(backoff))
                    .await
                    .is_none()
                {
                    break;
                }
                backoff = (backoff * 2).min(Duration::from_secs(2));
            }
        }
    }
}

async fn send_reply(
    client: reqwest::Client,
    url: String,
    origin: String,
    cookie: String,
    body: Value,
) {
    let _ = client
        .post(&url)
        .header(ORIGIN, origin)
        .header(COOKIE, cookie)
        .json(&body)
        .send()
        .await;
}
