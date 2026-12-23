//! Loopback HTTP long-poll channel for `developer.*` desktop automation when `codenomad-rs` runs
//! detached from `CODENOMAD_NATIVE_PARENT=1`.
use std::{
    collections::{HashMap, VecDeque},
    net::SocketAddr,
    sync::Mutex,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Request, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    sync::{Notify, oneshot},
    time::Instant,
};
use uuid::Uuid;

use crate::{
    Shared,
    auth_types::{Channel as RemoteChannel, Principal},
};

pub const CHANNEL_PATH: &str = "/api/native-developer/channel";
pub const REPLY_PATH: &str = "/api/native-developer/channel/{id}/reply";

const POLL_TIMEOUT: Duration = Duration::from_secs(10);
const ATTACH_TTL: Duration = Duration::from_secs(15);
const MAX_PENDING: usize = 32;
// Matches `native_browser/channel.rs` for PNG screenshots and full UI snapshots.
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(in crate::automation) struct Channel {
    inner: Mutex<ChannelState>,
    wake: Notify,
}

#[derive(Default)]
struct ChannelState {
    active_polls: usize,
    last_seen: Option<Instant>,
    detached: bool,
    closed: bool,
    queue: VecDeque<Queued>,
    pending: HashMap<Uuid, oneshot::Sender<Result<Value, String>>>,
}

struct Queued {
    id: Uuid,
    method: String,
    params: Value,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Reply {
    Ok { value: Value },
    Error { message: String },
}

struct PendingGuard<'a> {
    channel: &'a Channel,
    id: Uuid,
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.channel.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.pending.remove(&self.id);
        state.queue.retain(|item| item.id != self.id);
    }
}

struct PollGuard<'a> {
    channel: &'a Channel,
    touch_on_drop: bool,
}

impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        let mut state = self.channel.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.active_polls = state.active_polls.saturating_sub(1);
        if self.touch_on_drop && !state.detached && !state.closed {
            state.last_seen = Some(Instant::now());
        }
    }
}

impl Channel {
    pub(in crate::automation) fn is_attached(&self) -> bool {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        !state.closed
            && !state.detached
            && (state.active_polls > 0 || state.last_seen.is_some_and(|seen| seen.elapsed() < ATTACH_TTL))
    }

    pub(in crate::automation) fn close(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        state.detached = true;
        state.last_seen = None;
        state.queue.clear();
        for (_, tx) in state.pending.drain() {
            let _ = tx.send(Err("Native parent is shutting down".into()));
        }
        drop(state);
        self.wake.notify_waiters();
    }

    pub(in crate::automation) fn detach(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.detached = true;
        state.last_seen = None;
        state.queue.clear();
        for (_, tx) in state.pending.drain() {
            let _ = tx.send(Err("Native desktop window detached".into()));
        }
        drop(state);
        self.wake.notify_waiters();
    }

    pub(in crate::automation) async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !self.is_attached() {
            return crate::host::native_parent::request(method, params, timeout).await;
        }
        let id = Uuid::new_v4();
        let (tx, rx) = oneshot::channel();
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return Err("Native parent is shutting down".into());
            }
            if state.detached {
                return Err("Native desktop window detached".into());
            }
            if state.pending.len() >= MAX_PENDING {
                return Err("Too many pending native requests".into());
            }
            state.pending.insert(id, tx);
            state.queue.push_back(Queued { id, method: method.to_owned(), params });
        }
        self.wake.notify_one();
        let _guard = PendingGuard { channel: self, id };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("Native desktop window detached".into()),
            Err(_) => Err(format!("Native request timed out: {method}")),
        }
    }

    fn deliver(&self, id: Uuid, reply: Reply) -> bool {
        let sender = self.inner.lock().unwrap_or_else(|e| e.into_inner()).pending.remove(&id);
        let Some(tx) = sender else { return false };
        let value = match reply {
            Reply::Ok { value } => Ok(value),
            Reply::Error { message } => Err(message),
        };
        let _ = tx.send(value);
        true
    }
}

/// Mounted only on the local HTTP listener behind `auth::admit`.
pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route(CHANNEL_PATH, get(poll).delete(detach_route))
        .route(REPLY_PATH, post(reply).layer(DefaultBodyLimit::max(MAX_REPLY_BYTES)))
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn admit_local_human(app: &Shared, req: &Request) -> Result<(), Response> {
    let loopback =
        req.extensions().get::<ConnectInfo<SocketAddr>>().is_some_and(|peer| peer.0.ip().to_canonical().is_loopback());
    let remote = req.extensions().get::<RemoteChannel>().is_some();
    let forwarded = ["x-codenomad-server-request", "via"].iter().any(|name| req.headers().contains_key(*name));
    if !loopback || remote || forwarded {
        return Err(no_store(
            (Status::FORBIDDEN, Json(json!({ "error": "Local loopback required", "code": "loopback_required" })))
                .into_response(),
        ));
    }
    let human = req.extensions().get::<Principal>().is_some_and(|principal| app.auth.human(principal));
    if !human {
        return Err(no_store(
            (Status::UNAUTHORIZED, Json(json!({ "error": "Human session required", "code": "human_required" })))
                .into_response(),
        ));
    }
    Ok(())
}

async fn poll(State(app): State<Shared>, req: Request) -> Response {
    poll_with_timeout(app, req, POLL_TIMEOUT).await
}

async fn poll_with_timeout(app: Shared, req: Request, wait: Duration) -> Response {
    if let Err(res) = admit_local_human(&app, &req) {
        return res;
    }
    let channel = &app.automation_pins.channel;
    {
        let mut state = channel.inner.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return no_store(Status::GONE.into_response());
        }
        state.detached = false;
        state.active_polls += 1;
        state.last_seen = Some(Instant::now());
    }
    let mut guard = PollGuard { channel, touch_on_drop: false };
    let deadline = Instant::now() + wait;
    loop {
        let notified = channel.wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let next = {
            let mut state = channel.inner.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return no_store(Status::GONE.into_response());
            }
            if state.detached {
                return no_store(Status::NO_CONTENT.into_response());
            }
            state.queue.pop_front()
        };
        if let Some(item) = next {
            guard.touch_on_drop = true;
            return no_store(
                (
                    Status::OK,
                    Json(json!({
                        "id": item.id.to_string(),
                        "method": item.method,
                        "params": item.params,
                    })),
                )
                    .into_response(),
            );
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            guard.touch_on_drop = true;
            return no_store(Status::NO_CONTENT.into_response());
        }
        tokio::select! {
            biased;
            _ = notified => {}
            _ = tokio::time::sleep(remaining) => {
                guard.touch_on_drop = true;
                return no_store(Status::NO_CONTENT.into_response());
            }
        }
    }
}

async fn reply(State(app): State<Shared>, Path(raw_id): Path<String>, req: Request) -> Response {
    if let Err(res) = admit_local_human(&app, &req) {
        return res;
    }
    let Ok(id) = Uuid::parse_str(&raw_id) else {
        return no_store((Status::BAD_REQUEST, Json(json!({ "error": "Invalid request id" }))).into_response());
    };
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), MAX_REPLY_BYTES).await else {
        return no_store(Status::PAYLOAD_TOO_LARGE.into_response());
    };
    let Ok(reply) = serde_json::from_slice::<Reply>(&bytes) else {
        return no_store((Status::BAD_REQUEST, Json(json!({ "error": "Invalid reply payload" }))).into_response());
    };
    if app.automation_pins.channel.deliver(id, reply) {
        no_store(Status::NO_CONTENT.into_response())
    } else {
        no_store(Status::NOT_FOUND.into_response())
    }
}

async fn detach_route(State(app): State<Shared>, req: Request) -> Response {
    if let Err(res) = admit_local_human(&app, &req) {
        return res;
    }
    app.automation_pins.detach_channel();
    no_store(Status::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, auth, files, opencode, settings};
    use axum::middleware::from_fn_with_state;
    use std::{path::Path as FsPath, sync::Arc};
    use tokio_util::sync::CancellationToken;

    fn test_app(dir: &FsPath, port: u16, skip: bool) -> Shared {
        let auth_svc = auth::Auth::new(auth::Settings {
            username: "codenomad".into(),
            password: (!skip).then(|| "local-secret-password".into()),
            file: None,
            cookie: auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        Arc::new(App::new(
            auth_svc,
            port,
            dir.to_path_buf(),
            dir.to_path_buf(),
            false,
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap())),
            Value::Null,
            opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            std::path::PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ))
    }

    #[tokio::test]
    async fn developer_channel_refuses_non_loopback_remote_and_non_human_callers() {
        let dir = crate::shared::test_dir("dev-channel-guards");
        let app = test_app(&dir, 0, false);

        let lan = Request::get(CHANNEL_PATH)
            .extension(ConnectInfo("192.0.2.5:1234".parse::<SocketAddr>().unwrap()))
            .extension(Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(poll_with_timeout(app.clone(), lan, Duration::from_millis(10)).await.status(), Status::FORBIDDEN);

        let remote = Request::get(CHANNEL_PATH)
            .extension(ConnectInfo("127.0.0.1:41234".parse::<SocketAddr>().unwrap()))
            .extension(RemoteChannel {
                origin: String::new(),
                origins: Arc::new([]),
                ingress: true,
                socket: CancellationToken::new(),
                principal: Default::default(),
            })
            .extension(Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(poll_with_timeout(app.clone(), remote, Duration::from_millis(10)).await.status(), Status::FORBIDDEN);

        let missing_principal = Request::get(CHANNEL_PATH)
            .extension(ConnectInfo("127.0.0.1:41234".parse::<SocketAddr>().unwrap()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            poll_with_timeout(app.clone(), missing_principal, Duration::from_millis(10)).await.status(),
            Status::UNAUTHORIZED
        );

        let skip_app = test_app(&dir, 0, true);
        let skip_req = Request::get(CHANNEL_PATH)
            .extension(ConnectInfo("127.0.0.1:41234".parse::<SocketAddr>().unwrap()))
            .extension(Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            poll_with_timeout(skip_app, skip_req, Duration::from_millis(10)).await.status(),
            Status::UNAUTHORIZED
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn developer_requests_refuse_without_window_then_succeed_after_http_attach_and_detach() {
        let dir = crate::shared::test_dir("dev-channel-e2e");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = test_app(&dir, addr.port(), false);
        let stop = CancellationToken::new();

        // 1. Without any attached window (and without native_parent), developer probe refuses cleanly.
        let before = super::super::handle(
            &app.automation_pins,
            "ses-1",
            "developer-probe",
            &json!({ "purpose": "targets" }),
            None,
        )
        .await;
        assert_eq!(before.status(), Status::NOT_FOUND);
        let before_body: Value =
            serde_json::from_slice(&axum::body::to_bytes(before.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(before_body["code"], "no-window");

        // 2. Serve the local HTTP developer channel and attach a mock local window.
        let router = auth::routes()
            .merge(auth::local_routes())
            .merge(routes())
            .layer(from_fn_with_state(app.clone(), auth::admit))
            .with_state(app.clone());
        let server = tokio::spawn(crate::shared::serve_local(listener, router, stop.clone(), || {}));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let base = format!("http://{addr}");

        let login = client
            .post(format!("{base}/api/auth/login"))
            .header(header::ORIGIN, &base)
            .json(&json!({"username":"codenomad","password":"local-secret-password"}))
            .send()
            .await
            .unwrap();
        assert_eq!(login.status(), Status::OK);
        let cookie = login.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();

        let window_stop = CancellationToken::new();
        let window_task = tokio::spawn({
            let client = client.clone();
            let base = base.clone();
            let cookie = cookie.clone();
            let window_stop = window_stop.clone();
            async move {
                loop {
                    let poll = tokio::select! {
                        _ = window_stop.cancelled() => break,
                        res = client
                            .get(format!("{base}{CHANNEL_PATH}"))
                            .header(header::COOKIE, &cookie)
                            .send() => res.unwrap(),
                    };
                    if poll.status() != Status::OK {
                        continue;
                    }
                    let req: Value = poll.json().await.unwrap();
                    let req_id = req["id"].as_str().unwrap();
                    let method = req["method"].as_str().unwrap();
                    let main = json!({"windowId":"main", "windowInstance":"m1", "focused":true, "title":"CodeNomad", "state":"open"});
                    let reply = match method {
                        "developer.targets" => json!({
                            "type": "ok",
                            "value": {
                                "status": {"nativeIdentity":"rune:http", "runId":"run-1", "state":"ready", "windowId":"main", "windowInstance":"m1"},
                                "windows": [main],
                            }
                        }),
                        "developer.execute" => json!({
                            "type": "ok",
                            "value": {
                                "context": {"windowId":"main", "windowInstance":"m1", "instanceId":"local", "sessionId":"ses-1", "tabId":"tab-1"},
                                "document": "doc-1",
                            }
                        }),
                        _ => json!({"type": "error", "message": "unexpected method"}),
                    };
                    let posted = client
                        .post(format!("{base}{CHANNEL_PATH}/{req_id}/reply"))
                        .header(header::ORIGIN, &base)
                        .header(header::COOKIE, &cookie)
                        .json(&reply)
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(posted.status(), Status::NO_CONTENT);
                }
            }
        });

        let wait_until = Instant::now() + Duration::from_secs(2);
        while !app.automation_pins.channel.is_attached() && Instant::now() < wait_until {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(app.automation_pins.channel.is_attached());

        // 3. Developer probe now succeeds over the HTTP window channel.
        let attached = super::super::handle(
            &app.automation_pins,
            "ses-1",
            "developer-probe",
            &json!({ "purpose": "targets" }),
            None,
        )
        .await;
        assert_eq!(attached.status(), Status::OK);
        let attached_body: Value =
            serde_json::from_slice(&axum::body::to_bytes(attached.into_body(), 8192).await.unwrap()).unwrap();
        assert_eq!(attached_body["result"]["available"], true);
        assert_eq!(attached_body["result"]["nativeIdentity"], "rune:http");
        assert_eq!(attached_body["result"]["windows"][0]["target"], "rune:http/run-1/main/m1");

        // 4. Detach the window -> developer probe refuses cleanly again.
        window_stop.cancel();
        let _ = window_task.await;
        let detached = client
            .delete(format!("{base}{CHANNEL_PATH}"))
            .header(header::ORIGIN, &base)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(detached.status(), Status::NO_CONTENT);

        let after = super::super::handle(
            &app.automation_pins,
            "ses-1",
            "developer-probe",
            &json!({ "purpose": "targets" }),
            None,
        )
        .await;
        assert_eq!(after.status(), Status::NOT_FOUND);

        app.automation_pins.close_channel();
        stop.cancel();
        server.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
