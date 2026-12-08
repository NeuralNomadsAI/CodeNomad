use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{App, Workspace, auth, files, opencode::Native, sessions, settings};

const HISTORY_REQUEST_BUDGET: Duration = Duration::from_secs(30);

tokio::task_local! {
    static HELD_RECHECK: (&'static str, Arc<Notify>);
}

pub(super) async fn hold_recheck(stage: &str) {
    if let Ok(Some(entered)) = HELD_RECHECK.try_with(|(held, entered)| (*held == stage).then(|| entered.clone())) {
        entered.notify_one();
        std::future::pending::<()>().await;
    }
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = crate::shared::test_dir(prefix);
        fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(&dir).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct MockState {
    root: String,
    cold_dir: String,
    plugin_polls: AtomicUsize,
    plugin_reply: Mutex<Value>,
    hold_cold_plugin: Arc<Notify>,
    cold_entered: AtomicUsize,
    cold_entered_notify: Arc<Notify>,
    slow_reads: std::sync::atomic::AtomicBool,
    window_calls: AtomicUsize,
    outline_entered: Notify,
}

async fn fake_native(State(state): State<Arc<MockState>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();
    let dir_param = reqwest::Url::parse(&format!("http://127.0.0.1/?{query}"))
        .ok()
        .and_then(|u| u.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned()))
        .unwrap_or_default();

    if method == Method::GET && path == "/api/location" {
        let dir = if dir_param.is_empty() { state.root.clone() } else { dir_param };
        return Json(json!({
            "directory": dir,
            "project": { "id": "prj_hist", "directory": state.root, "canonical": state.root }
        }))
        .into_response();
    }
    if method == Method::GET && path == "/api/worktree" {
        return Json(json!([{ "directory": state.root }, { "directory": state.cold_dir }])).into_response();
    }
    if method == Method::POST && path == "/api/worktree/refresh" {
        return Status::NO_CONTENT.into_response();
    }
    if method == Method::GET
        && let Some(sid) = path.strip_prefix("/api/session/")
    {
        if state.slow_reads.load(Relaxed) {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let dir = if sid.starts_with("ses_cold") { state.cold_dir.clone() } else { state.root.clone() };
        return Json(json!({
            "data": {
                "id": sid,
                "projectID": "prj_hist",
                "location": { "directory": dir },
                "time": { "created": 1 }
            }
        }))
        .into_response();
    }
    if method == Method::GET && path == "/api/plugin" {
        state.plugin_polls.fetch_add(1, Relaxed);
        if dir_param == state.cold_dir {
            state.cold_entered.fetch_add(1, Relaxed);
            state.cold_entered_notify.notify_waiters();
            state.hold_cold_plugin.notified().await;
        }
        let data = state.plugin_reply.lock().unwrap().clone();
        return Json(json!({
            "location": { "directory": dir_param },
            "data": data
        }))
        .into_response();
    }
    if method == Method::POST && path == "/api/rpc/codenomad.session-pruning/windowFilteredV1" {
        return (
            Status::BAD_REQUEST,
            Json(json!({
                "_tag": "RpcError", "type": "rpc.method_not_found", "message": "Unavailable method"
            })),
        )
            .into_response();
    }
    if method == Method::POST && path == "/api/rpc/codenomad.session-pruning/window" {
        state.window_calls.fetch_add(1, Relaxed);
        if state.slow_reads.load(Relaxed) {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        return Json(json!({
            "output": {
                "status": "window",
                "messages": [],
                "older": null,
                "newer": null,
                "resume": { "kind": "latest" },
                "latest": true
            }
        }))
        .into_response();
    }
    if method == Method::POST && path == "/api/rpc/codenomad.session-pruning/outlineLayout" {
        state.outline_entered.notify_one();
        return std::future::pending().await;
    }
    Status::NOT_FOUND.into_response()
}

struct Harness {
    _dir: TempDir,
    app: crate::Shared,
    state: Arc<MockState>,
    base: String,
    workspace_id: String,
    client: reqwest::Client,
    native_task: tokio::task::JoinHandle<()>,
    server_task: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn new(plugin_reply: Value) -> Self {
        let dir = TempDir::new("cn-history-ready");
        let workspace_dir = dir.0.join("repo");
        let cold_dir = workspace_dir.join("sub");
        let config_dir = dir.0.join("config");
        fs::create_dir_all(&cold_dir).unwrap();
        fs::create_dir_all(&config_dir).unwrap();
        let workspace_dir = dunce::canonicalize(&workspace_dir).unwrap();
        let cold_dir = dunce::canonicalize(&cold_dir).unwrap();
        let state = Arc::new(MockState {
            root: workspace_dir.to_string_lossy().into_owned(),
            cold_dir: cold_dir.to_string_lossy().into_owned(),
            plugin_polls: AtomicUsize::new(0),
            plugin_reply: Mutex::new(plugin_reply),
            hold_cold_plugin: Arc::new(Notify::new()),
            cold_entered: AtomicUsize::new(0),
            cold_entered_notify: Arc::new(Notify::new()),
            slow_reads: std::sync::atomic::AtomicBool::new(false),
            window_calls: AtomicUsize::new(0),
            outline_entered: Notify::new(),
        });
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(native_listener.local_addr().unwrap());
        let native_state = state.clone();
        let native_task = tokio::spawn(async move {
            axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(native_state))
                .await
                .unwrap();
        });
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();
        let auth = auth::Auth::new(auth::Settings {
            username: "fixture".into(),
            password: Some("secret-pass".into()),
            file: None,
            cookie: "codenomad_session".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let settings = settings::Settings::new(settings::document::Location::resolve(
            config_dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(App::new(
            auth,
            server_addr.port(),
            dir.0.clone(),
            dir.0.clone(),
            false,
            settings,
            json!({}),
            native,
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ));
        let ws_id = Uuid::new_v4();
        let now = crate::now();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: workspace_dir.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: now.clone(),
            updated_at: now,
            location: json!({ "directory": workspace_dir.to_string_lossy() }),
            temporary: None,
        });
        let router = Router::new()
            .merge(sessions::routes(CancellationToken::new()))
            .layer(from_fn_with_state(app.clone(), auth::admit))
            .with_state(app.clone());
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, router).await.unwrap();
        });
        Self {
            _dir: dir,
            app,
            state,
            base: format!("http://{server_addr}"),
            workspace_id: ws_id.to_string(),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            native_task,
            server_task,
        }
    }

    async fn window(&self, session: &str) -> Value {
        let resp = self
            .client
            .post(format!("{}/api/workspaces/{}/session-history/window", self.base, self.workspace_id))
            .timeout(HISTORY_REQUEST_BUDGET)
            .json(&json!({ "sessionID": session, "target": { "kind": "latest" } }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), Status::OK);
        resp.json().await.unwrap()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server_task.abort();
        self.native_task.abort();
    }
}

#[tokio::test]
async fn absent_or_disabled_pruning_plugin_fails_fast_without_five_second_wait() {
    for reply in [
        json!([{ "id": "other.plugin", "state": { "status": "active" } }]),
        json!([{ "id": "codenomad-session-pruning", "state": { "status": "disabled" } }]),
    ] {
        let h = Harness::new(reply).await;
        let started = Instant::now();
        let body = h.window("ses_warm").await;
        assert_eq!(body, json!({ "status": "blocked", "reason": "unavailable" }));
        assert_eq!(h.state.plugin_polls.load(Relaxed), 1);
        assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
    }
}

#[tokio::test]
async fn history_uses_separate_budgets_for_native_admission_rpc_and_publication() {
    let h = Harness::new(json!([{ "id": "codenomad-session-pruning", "state": { "status": "active" } }])).await;
    h.state.slow_reads.store(true, Relaxed);
    // Each read fits its stage, though their sum exceeds one RPC budget.
    let body = h.window("ses_warm").await;
    assert_eq!(body["status"], "window");
}

async fn hold_history_recheck(stage: &'static str, filter: bool) -> (Value, usize) {
    let h = Harness::new(json!([{ "id": "codenomad-session-pruning", "state": { "status": "active" } }])).await;
    let entered = Arc::new(Notify::new());
    let mut request = Request::builder().header("content-type", "application/json");
    if filter {
        request = request.header("x-codenomad-window-filter", "tools=all");
    }
    let request =
        request.body(axum::body::Body::from(r#"{"sessionID":"ses_warm","target":{"kind":"latest"}}"#)).unwrap();
    let wait = HELD_RECHECK.scope(
        (stage, entered.clone()),
        super::handle(
            State(h.app.clone()),
            axum::Extension(auth::Principal(CancellationToken::new())),
            axum::extract::Path((h.workspace_id.clone(), "window".into())),
            request,
        ),
    );
    tokio::pin!(wait);
    tokio::select! {
        started = tokio::time::timeout(Duration::from_secs(5), entered.notified()) => started.unwrap(),
        _ = &mut wait => panic!("history settled before the {stage} recheck"),
    }
    tokio::time::pause();
    tokio::time::advance(super::NAVIGATION_PUBLICATION_BUDGET + Duration::from_secs(1)).await;
    let response = tokio::time::timeout(Duration::from_secs(1), wait).await.unwrap().unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    (serde_json::from_slice(&bytes).unwrap(), h.state.window_calls.load(Relaxed))
}

#[tokio::test]
async fn history_expired_fallback_check_never_dispatches_the_fallback() {
    let (body, calls) = hold_history_recheck("fallback", true).await;
    assert_eq!(body, json!({"status":"blocked","reason":"unavailable"}));
    assert_eq!(calls, 0);
}

#[tokio::test]
async fn history_expired_publication_check_never_returns_the_page() {
    let (body, calls) = hold_history_recheck("publication", false).await;
    assert_eq!(body, json!({"status":"blocked","reason":"unavailable"}));
    assert_eq!(calls, 1);
}

#[tokio::test]
async fn history_refuses_an_outline_when_the_native_rpc_deadline_expires() {
    let h = Harness::new(json!([{ "id": "codenomad-session-pruning", "state": { "status": "active" } }])).await;
    let outline = h
        .client
        .post(format!("{}/api/workspaces/{}/session-history/outline", h.base, h.workspace_id))
        .timeout(HISTORY_REQUEST_BUDGET)
        .json(&json!({"sessionID":"ses_warm"}))
        .send();
    tokio::pin!(outline);
    tokio::select! {
        entered = tokio::time::timeout(Duration::from_secs(5), h.state.outline_entered.notified()) => entered.unwrap(),
        _ = &mut outline => panic!("outline settled before reaching native OpenCode"),
    }
    tokio::time::pause();
    tokio::time::advance(super::NAVIGATION_RPC_BUDGET + Duration::from_secs(1)).await;
    tokio::time::resume();
    let response = outline.await.unwrap();
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.json::<Value>().await.unwrap(), json!({"status":"blocked","reason":"unavailable"}));
}

#[tokio::test]
async fn history_refuses_an_outline_when_all_admission_slots_stay_held() {
    let h = Harness::new(json!([])).await;
    let _slots = super::OUTLINE_SLOTS.acquire_many(2).await.unwrap();
    let principal = auth::Principal(CancellationToken::new());
    let request = Request::builder()
        .header("content-type", "application/json")
        .body(axum::body::Body::from(r#"{"sessionID":"ses_waiting"}"#))
        .unwrap();
    let wait = super::handle(
        State(h.app.clone()),
        axum::Extension(principal),
        axum::extract::Path((h.workspace_id.clone(), "outline".into())),
        request,
    );
    tokio::pin!(wait);
    assert!(futures_util::poll!(&mut wait).is_pending());
    tokio::time::pause();
    tokio::time::advance(super::NAVIGATION_ADMISSION_BUDGET + Duration::from_secs(1)).await;
    let response = tokio::time::timeout(Duration::from_secs(1), wait).await.unwrap().unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json!({"status":"blocked","reason":"unavailable"}));
}

#[tokio::test]
async fn cold_readiness_waits_do_not_starve_warm_window_slots() {
    let h =
        Arc::new(Harness::new(json!([{ "id": "codenomad-session-pruning", "state": { "status": "active" } }])).await);
    let cold_a = {
        let h = h.clone();
        tokio::spawn(async move { h.window("ses_cold_a").await })
    };
    let cold_b = {
        let h = h.clone();
        tokio::spawn(async move { h.window("ses_cold_b").await })
    };
    tokio::time::timeout(Duration::from_secs(2), async {
        while h.state.cold_entered.load(Relaxed) < 2 {
            h.state.cold_entered_notify.notified().await;
        }
    })
    .await
    .expect("both cold requests must reach prepare_readiness concurrently");

    let warm = tokio::time::timeout(Duration::from_secs(2), h.window("ses_warm"))
        .await
        .expect("warm window must not starve behind two cold readiness waits");
    assert_eq!(warm["status"], "window");

    h.state.hold_cold_plugin.notify_waiters();
    assert_eq!(cold_a.await.unwrap()["status"], "window");
    assert_eq!(cold_b.await.unwrap()["status"], "window");
}
