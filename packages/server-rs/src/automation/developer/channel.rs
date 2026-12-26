//! HTTP long-poll channel for `developer.*` desktop automation: one [`Channel`] per attached
//! window, on this PC or on a connected computer.
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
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
pub(super) const DETACHED_ERROR: &str = "Native desktop window detached";

const POLL_TIMEOUT: Duration = Duration::from_secs(10);
const ATTACH_TTL: Duration = Duration::from_secs(15);
const MAX_PENDING: usize = 32;
// Matches `native_browser/channel.rs` for PNG screenshots and full UI snapshots.
const MAX_REPLY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Channel {
    inner: Mutex<ChannelState>,
    wake: Notify,
}

#[derive(Default)]
struct ChannelState {
    active_polls: usize,
    desktop_update: bool,
    last_seen: Option<Instant>,
    epoch: u64,
    detached: bool,
    closed: bool,
    queue: VecDeque<Queued>,
    pending: HashMap<Uuid, oneshot::Sender<Result<Value, String>>>,
}

impl ChannelState {
    fn attached(&self) -> bool {
        !self.closed
            && !self.detached
            && (self.active_polls > 0 || self.last_seen.is_some_and(|seen| seen.elapsed() < ATTACH_TTL))
    }
}

struct Queued {
    id: Uuid,
    method: String,
    params: Value,
    deadline_ms: u64,
    expires: Instant,
}

/// The polling window. One that predates the query is this PC's own.
#[derive(Deserialize)]
struct Caller {
    window: Option<String>,
    /// Names the computer of a remote window.
    computer: Option<String>,
    #[serde(default, rename = "desktopUpdate")]
    desktop_update: bool,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(super) enum Reply {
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
    epoch: u64,
    touch_on_drop: bool,
}

impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        let wake_peer = {
            let mut state = self.channel.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.active_polls = state.active_polls.saturating_sub(1);
            if self.touch_on_drop && !state.detached && !state.closed && state.epoch == self.epoch {
                state.last_seen = Some(Instant::now());
            }
            !state.closed && !state.detached && !state.queue.is_empty() && state.active_polls > 0
        };
        if wake_peer {
            self.channel.wake.notify_one();
        }
    }
}

impl Channel {
    pub(super) fn updates_desktop(&self) -> bool {
        let state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.desktop_update && state.attached()
    }

    pub(super) fn attached(&self) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).attached()
    }

    pub(super) fn awaits(&self, id: Uuid) -> bool {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).pending.contains_key(&id)
    }

    pub(super) fn close(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        state.detached = true;
        state.epoch = state.epoch.wrapping_add(1);
        state.last_seen = None;
        state.queue.clear();
        for (_, tx) in state.pending.drain() {
            let _ = tx.send(Err("Native parent is shutting down".into()));
        }
        drop(state);
        self.wake.notify_waiters();
    }

    pub(super) fn detach(&self) {
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.detached = true;
        state.epoch = state.epoch.wrapping_add(1);
        state.last_seen = None;
        state.queue.clear();
        for (_, tx) in state.pending.drain() {
            let _ = tx.send(Err(DETACHED_ERROR.into()));
        }
        drop(state);
        self.wake.notify_waiters();
    }

    pub(super) async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = Uuid::new_v4();
        let (tx, rx) = oneshot::channel();
        // The lock must end with this block: it cannot be held across an await.
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !state.attached() {
                return Err(DETACHED_ERROR.into());
            }
            if state.pending.len() >= MAX_PENDING {
                return Err("Too many pending native requests".into());
            }
            let deadline_ms = std::time::SystemTime::now()
                .checked_add(timeout)
                .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
            state.pending.insert(id, tx);
            let expires = Instant::now() + timeout;
            state.queue.push_back(Queued { id, method: method.to_owned(), params, deadline_ms, expires });
        }
        self.wake.notify_one();
        let _guard = PendingGuard { channel: self, id };
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(DETACHED_ERROR.into()),
            Err(_) => Err(format!("Native request timed out: {method}")),
        }
    }

    pub(super) fn deliver(&self, id: Uuid, reply: Reply) -> bool {
        let sender = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let sender = state.pending.remove(&id);
            if sender.is_some() && !state.closed && !state.detached {
                state.last_seen = Some(Instant::now());
            }
            sender
        };
        let Some(tx) = sender else { return false };
        let value = match reply {
            Reply::Ok { value } => Ok(value),
            Reply::Error { message } => Err(message),
        };
        tx.send(value).is_ok()
    }
}

/// Mounted on the local listener behind `auth::admit` and on the remote one behind `auth::remote::admit`.
pub(crate) fn routes() -> Router<Shared> {
    Router::new()
        .route(CHANNEL_PATH, get(poll).delete(detach_route))
        .route(REPLY_PATH, post(reply).layer(DefaultBodyLimit::max(MAX_REPLY_BYTES)))
}

fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// A signed-in local session or, past the remote gate, a paired device.
fn admit(app: &Shared, req: &Request) -> Result<(Principal, Caller), Response> {
    let paired = req.extensions().get::<RemoteChannel>().is_some();
    let Some(principal) = req
        .extensions()
        .get::<Principal>()
        .cloned()
        .filter(|principal| if paired { principal.live().is_ok() } else { app.auth.human(principal) })
    else {
        return Err(no_store(
            (Status::UNAUTHORIZED, Json(json!({ "error": "Human session required", "code": "human_required" })))
                .into_response(),
        ));
    };
    match Query::try_from_uri(req.uri()) {
        Ok(Query(caller)) => Ok((principal, caller)),
        Err(error) => Err(no_store(error.into_response())),
    }
}

async fn poll(State(app): State<Shared>, req: Request) -> Response {
    poll_with_timeout(app, req, POLL_TIMEOUT).await
}

async fn poll_with_timeout(app: Shared, req: Request, wait: Duration) -> Response {
    let (principal, caller) = match admit(&app, &req) {
        Ok(admitted) => admitted,
        Err(res) => return res,
    };
    let desktop_update =
        caller.desktop_update && caller.computer.is_none() && req.extensions().get::<RemoteChannel>().is_none();
    let Some(window) = app.automation_pins.windows.join(caller.window, caller.computer) else {
        return no_store(Status::GONE.into_response());
    };
    let channel = &window.channel;
    let epoch = {
        let mut state = channel.inner.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return no_store(Status::GONE.into_response());
        }
        state.detached = false;
        state.desktop_update = desktop_update;
        state.active_polls += 1;
        state.last_seen = Some(Instant::now());
        state.epoch
    };
    let mut guard = PollGuard { channel, epoch, touch_on_drop: false };
    let deadline = Instant::now() + wait;
    loop {
        let notified = channel.wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if principal.live().is_err() {
            return no_store(Status::UNAUTHORIZED.into_response());
        }
        let next = {
            let mut state = channel.inner.lock().unwrap_or_else(|e| e.into_inner());
            if state.closed {
                return no_store(Status::GONE.into_response());
            }
            if state.detached || state.epoch != epoch {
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
                        "deadline": item.deadline_ms,
                        // Another computer's clock can disagree with the absolute deadline.
                        "timeoutMs": item.expires.saturating_duration_since(Instant::now()).as_millis() as u64,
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
            _ = principal.0.cancelled() => {
                return no_store(Status::UNAUTHORIZED.into_response());
            }
            _ = notified => {}
            _ = tokio::time::sleep(remaining) => {
                guard.touch_on_drop = true;
                return no_store(Status::NO_CONTENT.into_response());
            }
        }
    }
}

async fn reply(State(app): State<Shared>, Path(raw_id): Path<String>, req: Request) -> Response {
    let (principal, _) = match admit(&app, &req) {
        Ok(admitted) => admitted,
        Err(res) => return res,
    };
    let Ok(id) = Uuid::parse_str(&raw_id) else {
        return no_store((Status::BAD_REQUEST, Json(json!({ "error": "Invalid request id" }))).into_response());
    };
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), MAX_REPLY_BYTES).await else {
        return no_store(Status::PAYLOAD_TOO_LARGE.into_response());
    };
    if principal.live().is_err() {
        return no_store(Status::UNAUTHORIZED.into_response());
    }
    let Ok(reply) = serde_json::from_slice::<Reply>(&bytes) else {
        return no_store((Status::BAD_REQUEST, Json(json!({ "error": "Invalid reply payload" }))).into_response());
    };
    if app.automation_pins.windows.deliver(id, reply) {
        no_store(Status::NO_CONTENT.into_response())
    } else {
        no_store(Status::NOT_FOUND.into_response())
    }
}

async fn detach_route(State(app): State<Shared>, req: Request) -> Response {
    let (_, caller) = match admit(&app, &req) {
        Ok(admitted) => admitted,
        Err(res) => return res,
    };
    app.automation_pins.windows.detach(caller.window.as_deref());
    no_store(Status::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, auth, files, opencode, settings};
    use axum::{http::Method, middleware::from_fn_with_state};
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

    #[test]
    fn a_late_install_reply_cannot_acknowledge_an_expired_request() {
        let channel = Channel::default();
        let (sender, receiver) = oneshot::channel();
        let id = Uuid::new_v4();
        channel.inner.lock().unwrap().pending.insert(id, sender);
        drop(receiver);
        assert!(!channel.deliver(id, Reply::Ok { value: json!({"restarting":true}) }));
    }

    #[tokio::test]
    async fn developer_channel_refuses_callers_without_a_session() {
        let dir = crate::shared::test_dir("dev-channel-guards");
        let anonymous = Request::get(CHANNEL_PATH).body(axum::body::Body::empty()).unwrap();
        assert_eq!(
            poll_with_timeout(test_app(&dir, 0, false), anonymous, Duration::from_millis(10)).await.status(),
            Status::UNAUTHORIZED
        );
        let skipped = Request::get(CHANNEL_PATH)
            .extension(Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(
            poll_with_timeout(test_app(&dir, 0, true), skipped, Duration::from_millis(10)).await.status(),
            Status::UNAUTHORIZED
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A paired computer's window as the remote gate admits it, answering every request with its run.
    async fn remote_window(app: Shared, run: &'static str) {
        let request = |method: Method, path: String, body: Value| {
            Request::builder()
                .method(method)
                .uri(path)
                .extension(RemoteChannel {
                    origin: String::new(),
                    origins: Arc::new([]),
                    ingress: true,
                    socket: CancellationToken::new(),
                    principal: Default::default(),
                })
                .extension(Principal(CancellationToken::new()))
                .body(axum::body::Body::from(body.to_string()))
                .unwrap()
        };
        loop {
            let path = format!("{CHANNEL_PATH}?window={run}&computer=Studio%20PC&desktopUpdate=true");
            let polled = poll(State(app.clone()), request(Method::GET, path, Value::Null)).await;
            assert_eq!(polled.status(), Status::OK);
            let bytes = axum::body::to_bytes(polled.into_body(), 4096).await.unwrap();
            let id = serde_json::from_slice::<Value>(&bytes).unwrap()["id"].as_str().unwrap().to_owned();
            let answer = request(Method::POST, "/".into(), json!({"type": "ok", "value": {"run": run}}));
            assert_eq!(reply(State(app.clone()), Path(id), answer).await.status(), Status::NO_CONTENT);
        }
    }

    #[tokio::test]
    async fn a_command_reaches_its_own_window_and_this_pcs_window_is_the_default() {
        let dir = crate::shared::test_dir("dev-channel-two-windows");
        let app = test_app(&dir, 0, false);
        let ask = async |params: Value| {
            app.automation_pins.windows.request("developer.status", params, Duration::from_secs(2)).await
        };
        let first = tokio::spawn(remote_window(app.clone(), "remote-1"));
        let second = tokio::spawn(remote_window(app.clone(), "remote-2"));
        while app.automation_pins.windows.count() < 2 {
            tokio::task::yield_now().await;
        }
        assert!(!app.automation_pins.desktop_update_available());
        for run in ["remote-1", "remote-2"] {
            assert_eq!(ask(json!({"runId": run})).await, Ok(json!({"run": run, "computer": "Studio PC"})));
        }
        assert!(ask(json!({"runId": "gone"})).await.is_err());

        let own = app.automation_pins.windows.join(Some("own".into()), None).unwrap();
        let polled = Request::get(format!("{CHANNEL_PATH}?window=own&desktopUpdate=true"))
            .extension(Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        let polled = tokio::spawn(poll(State(app.clone()), polled));
        while !own.channel.attached() {
            tokio::task::yield_now().await;
        }
        assert!(app.automation_pins.desktop_update_available());
        let asked = ask(json!({}));
        let answered = async {
            let bytes = axum::body::to_bytes(polled.await.unwrap().into_body(), 4096).await.unwrap();
            let id = serde_json::from_slice::<Value>(&bytes).unwrap()["id"].as_str().unwrap().parse().unwrap();
            assert!(own.channel.deliver(id, Reply::Ok { value: json!("own") }));
        };
        assert_eq!(tokio::join!(asked, answered).0, Ok(json!("own")));
        let next = Request::get(format!("{CHANNEL_PATH}?window=own&desktopUpdate=true"))
            .extension(Principal(CancellationToken::new()))
            .body(axum::body::Body::empty())
            .unwrap();
        let params = json!({"feed":"preview","version":"2.2.0"});
        let update = app.automation_pins.desktop_update(params.clone(), Duration::from_secs(2));
        let answer = async {
            let polled = poll(State(app.clone()), next).await;
            let bytes = axum::body::to_bytes(polled.into_body(), 4096).await.unwrap();
            let job = serde_json::from_slice::<Value>(&bytes).unwrap();
            assert_eq!(job["method"], "desktop.update");
            assert_eq!(job["params"], params);
            let id = job["id"].as_str().unwrap().parse().unwrap();
            assert!(own.channel.deliver(id, Reply::Ok { value: json!("installing") }));
        };
        assert_eq!(tokio::join!(update, answer).0, Ok(json!("installing")));
        own.channel.detach();
        assert!(app.automation_pins.desktop_update(params, Duration::from_secs(2)).await.is_err());
        first.abort();
        second.abort();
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
        while !app.automation_pins.windows.is_attached() && Instant::now() < wait_until {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(app.automation_pins.windows.is_attached());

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

    #[tokio::test(start_paused = true)]
    async fn deliver_refreshes_last_seen_after_long_command() {
        let dir = crate::shared::test_dir("dev-channel-deliver-ttl");
        let app = test_app(&dir, 0, false);
        let principal = Principal(CancellationToken::new());
        let poll_req = Request::get(CHANNEL_PATH).extension(principal).body(axum::body::Body::empty()).unwrap();
        let poll_task = tokio::spawn(poll_with_timeout(app.clone(), poll_req, Duration::from_secs(10)));
        tokio::task::yield_now().await;

        let req_task = tokio::spawn({
            let app = app.clone();
            async move { app.automation_pins.windows.request("developer.execute", json!({}), Duration::from_secs(90)).await }
        });
        let poll_res = poll_task.await.unwrap();
        assert_eq!(poll_res.status(), Status::OK);
        let body: Value =
            serde_json::from_slice(&axum::body::to_bytes(poll_res.into_body(), 4096).await.unwrap()).unwrap();
        let id = Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();

        // Simulate a slow command (> ATTACH_TTL) with no active poll in flight.
        tokio::time::advance(ATTACH_TTL + Duration::from_secs(5)).await;
        assert!(!app.automation_pins.windows.is_attached());

        assert!(app.automation_pins.windows.deliver(id, Reply::Ok { value: json!({"ok": true}) }));
        assert_eq!(req_task.await.unwrap().unwrap(), json!({"ok": true}));
        assert!(app.automation_pins.windows.is_attached(), "deliver() must refresh last_seen");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn poll_exits_unauthorized_on_session_revocation() {
        let dir = crate::shared::test_dir("dev-channel-revoke");
        let app = test_app(&dir, 0, false);
        let token = CancellationToken::new();
        let req =
            Request::get(CHANNEL_PATH).extension(Principal(token.clone())).body(axum::body::Body::empty()).unwrap();
        let poll_task = tokio::spawn(poll_with_timeout(app.clone(), req, Duration::from_secs(10)));
        let wait = Instant::now() + Duration::from_secs(1);
        while !app.automation_pins.windows.is_attached() && Instant::now() < wait {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        token.cancel();
        let res = poll_task.await.unwrap();
        assert_eq!(res.status(), Status::UNAUTHORIZED);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn detach_during_restart_returns_outcome_unknown() {
        let dir = crate::shared::test_dir("dev-channel-restart-detach");
        let app = test_app(&dir, 0, false);
        let target = super::super::Target {
            native_identity: "rune:http".into(),
            run_id: "run-1".into(),
            window: super::super::Window { window_id: "main".into(), window_instance: Some("m1".into()) },
        };
        let ticket = app.automation_pins.begin("ses-1", None).unwrap();
        let version = app.automation_pins.access("run-1", false).unwrap();
        let pin = app
            .automation_pins
            .publish("ses-1", ticket, version, super::super::Pin { target, document: Some("doc-1".into()) })
            .unwrap();

        let stop = CancellationToken::new();
        let responder = tokio::spawn({
            let app = app.clone();
            let stop = stop.clone();
            async move {
                loop {
                    let req = Request::get(CHANNEL_PATH)
                        .extension(Principal(CancellationToken::new()))
                        .body(axum::body::Body::empty())
                        .unwrap();
                    let res = tokio::select! {
                        _ = stop.cancelled() => break,
                        res = poll_with_timeout(app.clone(), req, Duration::from_secs(2)) => res,
                    };
                    if res.status() != Status::OK {
                        continue;
                    }
                    let body: Value =
                        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
                    let id = Uuid::parse_str(body["id"].as_str().unwrap()).unwrap();
                    match body["method"].as_str().unwrap() {
                        "developer.status" => {
                            app.automation_pins.windows.deliver(
                                id,
                                Reply::Ok {
                                    value: json!({
                                        "status": {"nativeIdentity":"rune:http", "runId":"run-1", "state":"ready", "windowId":"main", "windowInstance":"m1"},
                                    }),
                                },
                            );
                        }
                        "developer.execute" => {
                            app.automation_pins.windows.deliver(
                                id,
                                Reply::Ok {
                                    value: json!({
                                        "context": {"windowId":"main", "windowInstance":"m1", "instanceId":"local", "sessionId":"ses-1", "tabId":"tab-1"},
                                        "document": "doc-1",
                                    }),
                                },
                            );
                        }
                        "developer.restartScope" => {
                            app.automation_pins.windows.detach(None);
                            break;
                        }
                        _ => {}
                    }
                }
            }
        });

        let wait = Instant::now() + Duration::from_secs(2);
        while !app.automation_pins.windows.is_attached() && Instant::now() < wait {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(app.automation_pins.windows.is_attached());

        let restart_id = Uuid::new_v4().to_string();
        let body = json!({
            "pin": pin,
            "command": {
                "nativeIdentity": "rune:http",
                "runId": "run-1",
                "windowId": "main",
                "windowInstance": "m1",
                "restartId": restart_id,
            }
        });
        let res = super::super::restart::dispatch(&app.automation_pins, "ses-1", &body).await;
        assert_eq!(res.status(), Status::BAD_GATEWAY);
        let payload: Value =
            serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
        assert_eq!(payload["code"], "restart-outcome-unknown");

        stop.cancel();
        let _ = responder.await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
