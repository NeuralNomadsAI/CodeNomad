//! Long-poll bridge for `developer.*` and `preview.*` requests (`/api/native-developer/channel`):
//! this PC's detached desktop server, and every other computer's server the window is connected
//! to. A phone has only the latter.

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use codenomad_client::{
    http::{is_loopback_http_url, random_uuid_v4},
    native_developer::{answer_developer_request, detach_developer_window, next_developer_request},
};
#[cfg(not(mobile))]
use codenomad_client::{
    native_developer::report_download, settings::server_admin::INSTALL_TIMEOUT,
};
use serde_json::Value;
use tokio::sync::watch;

use super::{HostIdentity, global, handle_native_request, lock_recover};
use crate::{State, backend::Backend, platform};

const MAX_CONCURRENT_REQUESTS: usize = 8;
const RETRY: Duration = Duration::from_millis(250);
const LOCAL_RETRY_MAX: Duration = Duration::from_secs(2);
/// Also the pace at which a server without this route is asked again.
const REMOTE_RETRY_MAX: Duration = Duration::from_secs(10);
const DETACH_TIMEOUT: Duration = Duration::from_millis(500);
const REFUSAL_TIMEOUT: Duration = Duration::from_secs(10);
const UNSENT: &str = "The window answered, but its reply was too large or could not be sent; inspect the window before retrying";

struct Attachment {
    backend: Backend,
    remote: bool,
    identity: Arc<HostIdentity>,
    /// `true` cancels the commands in progress; dropping it ends the polling after the current poll.
    stop: watch::Sender<bool>,
}

impl Attachment {
    fn start(backend: Backend, remote: bool, identity: Arc<HostIdentity>) -> Self {
        let (stop, stopped) = watch::channel(false);
        // Named on the caller's thread: UIKit answers the main one.
        let computer = remote.then(this_computer);
        platform::spawn(run_loop(
            backend.clone(),
            computer,
            identity.clone(),
            stopped,
        ));
        Self {
            backend,
            remote,
            identity,
            stop,
        }
    }

    async fn detach(self) {
        let computer = self.remote.then(this_computer);
        let _ = detach_developer_window(&self.backend, &self.identity.run_id, computer).await;
    }
}

static ATTACHMENTS: Mutex<Vec<Attachment>> = Mutex::new(Vec::new());

/// This window as other computers' servers know it. The scope survives a relaunch; the run does not.
fn remote_identity() -> Arc<HostIdentity> {
    static IDENTITY: OnceLock<Arc<HostIdentity>> = OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            Arc::new(HostIdentity {
                native_identity: "rune:remote".into(),
                run_id: random_uuid_v4().unwrap_or_else(|_| format!("run-{}", std::process::id())),
            })
        })
        .clone()
}

pub(crate) fn this_computer() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(device_name)
}

#[cfg(not(mobile))]
fn device_name() -> String {
    codenomad_client::pairing::computer_name().unwrap_or_else(|| "unnamed computer".into())
}

#[cfg(target_os = "android")]
fn device_name() -> String {
    codenomad_client::pairing::native_device_name().unwrap_or_else(|| "Android".into())
}

#[cfg(target_os = "ios")]
fn device_name() -> String {
    platform::ios_device_name::name().unwrap_or_else(|| "iOS".into())
}

fn same_server(a: &Backend, b: &Backend) -> bool {
    a.base == b.base
        && (a.client.same_connection(&b.client) || a.client.same_relay_generation(&b.client))
}

/// Attaches the desktop windows' automation to this PC's detached `codenomad-rs` server. Replaces
/// the previous session without a `DELETE`, so proactive renewal stays seamlessly attached.
#[cfg(not(mobile))]
pub(crate) fn attach(url: String, cookie_name: &str, session_id: &str, identity: HostIdentity) {
    let Ok(backend) = Backend::connect_with_session_cookie(&url, cookie_name, session_id) else {
        return;
    };
    let mut attached = lock_recover(&ATTACHMENTS);
    if let Some(index) = attached.iter().position(|window| !window.remote) {
        drop(attached.remove(index));
    }
    attached.push(Attachment::start(backend, false, Arc::new(identity)));
}

/// Follows the window's connections to other computers' servers: the selected one, its home one and
/// those of its project tabs. An unreachable server stays attached; one that needs a sign-in does not.
pub(crate) fn sync(s: &State) {
    if global().active_window().is_none() {
        return;
    }
    let launcher = s.screen.launcher();
    let selected = launcher.and_then(|launcher| launcher.connection.as_ref());
    let home = launcher.and_then(|launcher| launcher.host());
    let signed_out = [
        selected.filter(|_| launcher.is_some_and(|launcher| launcher.authentication_required)),
        home.filter(|_| s.direct_authentication.active()),
    ];
    let projects = s.workspace.iter().flat_map(|ui| ui.project_connections());
    let mut servers: Vec<Backend> = Vec::new();
    for backend in selected.into_iter().chain(home).chain(projects) {
        if (backend.client.relayed() || !is_loopback_http_url(&backend.base))
            && !signed_out
                .iter()
                .flatten()
                .any(|expired| expired.client.same_connection(&backend.client))
            && servers.iter().all(|known| known.base != backend.base)
        {
            servers.push(backend.clone());
        }
    }
    let mut attached = lock_recover(&ATTACHMENTS);
    let (kept, left): (Vec<_>, Vec<_>) =
        std::mem::take(&mut *attached)
            .into_iter()
            .partition(|window| {
                !window.remote
                    || servers
                        .iter()
                        .any(|server| same_server(server, &window.backend))
            });
    *attached = kept;
    for window in left {
        // Otherwise a renewed connection to the same server takes over below, along with the
        // replies of the commands in progress.
        if servers
            .iter()
            .all(|server| server.base != window.backend.base)
        {
            let _ = window.stop.send(true);
            platform::spawn(window.detach());
        }
    }
    for server in servers {
        if !attached
            .iter()
            .any(|window| same_server(&server, &window.backend))
        {
            attached.push(Attachment::start(server, true, remote_identity()));
        }
    }
}

/// Detaches from every server before the process exits or relaunches.
pub(crate) fn detach() {
    let attached = std::mem::take(&mut *lock_recover(&ATTACHMENTS));
    if attached.is_empty() {
        return;
    }
    platform::block_on(async {
        let _ = tokio::time::timeout(DETACH_TIMEOUT, async {
            let mut detaching = Vec::new();
            for window in attached {
                let _ = window.stop.send(true);
                detaching.push(tokio::spawn(window.detach()));
            }
            for task in detaching {
                let _ = task.await;
            }
        })
        .await;
    });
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

/// `None` once the commands in progress are cancelled; a dropped sender lets `fut` finish.
async fn race_stop<F: std::future::Future>(
    stop_rx: &mut watch::Receiver<bool>,
    fut: F,
) -> Option<F::Output> {
    let mut stop_fut = std::pin::pin!(async {
        let replaced = stop_rx.wait_for(|stop| *stop).await.is_err();
        if replaced {
            std::future::pending::<()>().await;
        }
    });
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
    backend: Backend,
    computer: Option<&'static str>,
    identity: Arc<HostIdentity>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let runtime_handle = tokio::runtime::Handle::current();
    let active = Arc::new(AtomicUsize::new(0));
    let mut backoff = RETRY;
    let remote = computer.is_some();
    let desktop_update = !remote && platform::updater::in_place_ready();
    loop {
        // Replaced: the last poll's command has started and the successor receives the next ones.
        if stop_rx.has_changed().is_err() {
            return;
        }
        let poll = next_developer_request(&backend, &identity.run_id, computer, desktop_update);
        let payload = match race_stop(&mut stop_rx, poll).await {
            None => return,
            Some(Ok(payload)) => payload,
            // A renewed local session attaches again.
            Some(Err(error)) if !remote && refused(&error) => return,
            Some(Err(_)) => {
                if race_stop(&mut stop_rx, tokio::time::sleep(backoff))
                    .await
                    .is_none()
                {
                    return;
                }
                backoff = (backoff * 2).min(if remote {
                    REMOTE_RETRY_MAX
                } else {
                    LOCAL_RETRY_MAX
                });
                continue;
            }
        };
        backoff = RETRY;
        let Some(payload) = payload else {
            continue;
        };
        let (Some(id), Some(method)) = (payload["id"].as_str(), payload["method"].as_str()) else {
            continue;
        };
        let (id, method) = (id.to_owned(), method.to_owned());
        let expires = payload["timeoutMs"].as_u64().map_or_else(
            || deadline_instant(payload["deadline"].as_u64().unwrap_or(0)),
            |remaining| Instant::now() + Duration::from_millis(remaining),
        );
        let Some(permit) = ConcurrencyPermit::try_acquire(&active, MAX_CONCURRENT_REQUESTS) else {
            platform::spawn(refuse(
                backend.clone(),
                id,
                "Too many concurrent native automation requests",
            ));
            continue;
        };
        let params = payload["params"].clone();
        let worker_backend = backend.clone();
        #[cfg(not(mobile))]
        if desktop_update && method == "desktop.update" {
            platform::spawn(async move {
                let _permit = permit;
                let (accepted, receipt) = tokio::sync::oneshot::channel();
                let mut until = expires;
                let result = platform::updater::remote::request(
                    &worker_backend,
                    &params,
                    &mut until,
                    receipt,
                    |deadline| renew_download(&worker_backend, &id, deadline),
                )
                .await;
                // The server expires the pending ID. A reply started on time still
                // needs enough time to read its acknowledgement over loopback.
                let now = Instant::now();
                if now < until
                    && answer(
                        worker_backend,
                        &id,
                        result,
                        until.max(now + REFUSAL_TIMEOUT),
                    )
                    .await
                {
                    let _ = accepted.send(());
                }
            });
            continue;
        }
        let worker_identity = identity.clone();
        let worker_handle = runtime_handle.clone();
        let worker_stop = stop_rx.clone();
        let worker_id = id.clone();
        let spawned = thread::Builder::new()
            .name("codenomad-http-developer".into())
            .spawn(move || {
                let _permit = permit;
                let is_cancelled = || *worker_stop.borrow();
                let result = handle_native_request(
                    &method,
                    &params,
                    &worker_identity,
                    expires,
                    &is_cancelled,
                );
                if !is_cancelled() {
                    worker_handle.block_on(answer(worker_backend, &worker_id, result, expires));
                }
            });
        if spawned.is_err() {
            platform::spawn(refuse(
                backend.clone(),
                id,
                "Unable to spawn native automation worker",
            ));
        }
    }
}

fn refused(error: &codenomad_client::history::Error) -> bool {
    matches!(status(error), Some(401 | 403 | 404 | 410))
}

fn status(error: &codenomad_client::history::Error) -> Option<u16> {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .map(|code| code.as_u16())
}

async fn refuse(backend: Backend, id: String, message: &'static str) {
    let _ = answer_developer_request(&backend, &id, Err(message.into()), REFUSAL_TIMEOUT).await;
}

/// A renewed sign-in may have replaced the command's connection during the download.
fn current_backend(backend: &Backend) -> Backend {
    lock_recover(&ATTACHMENTS)
        .iter()
        .find(|window| window.backend.base == backend.base)
        .map_or_else(|| backend.clone(), |window| window.backend.clone())
}

#[cfg(not(mobile))]
async fn renew_download(backend: &Backend, id: &str, deadline: Instant) -> Instant {
    let sent = Instant::now();
    match report_download(&current_backend(backend), id, REFUSAL_TIMEOUT).await {
        Ok(()) => sent + INSTALL_TIMEOUT,
        Err(error) if matches!(status(&error), Some(404 | 410)) => sent,
        Err(_) => deadline, // A renewed sign-in can restore the next report.
    }
}

async fn answer(
    backend: Backend,
    id: &str,
    result: Result<Value, String>,
    expires: Instant,
) -> bool {
    let backend = current_backend(&backend);
    let remaining = expires.saturating_duration_since(Instant::now());
    if answer_developer_request(&backend, id, result, remaining)
        .await
        .is_err()
    {
        refuse(backend, id.to_owned(), UNSENT).await;
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replaced_attachment_finishes_its_poll_and_a_stopped_one_does_not() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let poll = |cancel: bool| {
            let (stop, mut stopped) = watch::channel(false);
            runtime.block_on(race_stop(&mut stopped, async move {
                if cancel {
                    stop.send(true).unwrap();
                }
                drop(stop);
                tokio::task::yield_now().await;
                "command"
            }))
        };
        assert_eq!(poll(false), Some("command"));
        assert_eq!(poll(true), None);
    }
}
