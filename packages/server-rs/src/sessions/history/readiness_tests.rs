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
    session_reads: AtomicUsize,
    rpc_calls: AtomicUsize,
    fail_next_rpc: Mutex<Option<&'static str>>,
    plugin_reply: Mutex<Value>,
    hold_cold_plugin: Arc<Notify>,
    cold_entered: AtomicUsize,
    cold_entered_notify: Arc<Notify>,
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
        state.session_reads.fetch_add(1, Relaxed);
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
    if method == Method::POST
        && let Some(rpc) = path.strip_prefix("/api/rpc/codenomad.session-pruning/outline")
    {
        state.rpc_calls.fetch_add(1, Relaxed);
        match rpc {
            "LayoutToolsV1" | "Layout" => {
                return (Status::NOT_FOUND, Json(json!({"_tag":"RpcError","type":"rpc.method_not_found"})))
                    .into_response();
            }
            "" => {
                return Json(json!({"output":{
                    "status":"outline","entries":[{"id":"m","seq":0,"type":"assistant","tools":2,"reasoning":0}],
                    "total":1,"cursor":null,"checkpoints":[]
                }}))
                .into_response();
            }
            _ => return Status::NOT_FOUND.into_response(),
        }
    }
    if method == Method::POST && path == "/api/rpc/codenomad.session-pruning/window" {
        state.rpc_calls.fetch_add(1, Relaxed);
        if let Some(kind) = state.fail_next_rpc.lock().unwrap().take() {
            return (
                Status::BAD_REQUEST,
                Json(json!({
                    "_tag": "RpcError",
                    "type": kind,
                    "message": "scope disposed"
                })),
            )
                .into_response();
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
    Status::NOT_FOUND.into_response()
}

struct Harness {
    _dir: TempDir,
    app: Arc<App>,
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
            session_reads: AtomicUsize::new(0),
            rpc_calls: AtomicUsize::new(0),
            fail_next_rpc: Mutex::new(None),
            plugin_reply: Mutex::new(plugin_reply),
            hold_cold_plugin: Arc::new(Notify::new()),
            cold_entered: AtomicUsize::new(0),
            cold_entered_notify: Arc::new(Notify::new()),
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
    let _pool_guard = super::WINDOW_POOL_TEST_LOCK.lock().await;
    for reply in [
        json!([{ "id": "other.plugin", "state": { "status": "active" } }]),
        json!([{ "id": "codenomad", "state": { "status": "disabled" } }]),
    ] {
        let h = Harness::new(reply).await;
        let started = Instant::now();
        let body = h.window("ses_warm").await;
        // This daemon cannot be attested as local: with no plugin, nothing will ever read it.
        assert_eq!(body, json!({ "status": "blocked", "reason": "unavailable", "cause": "other_system" }));
        // The readiness poll, then the look for a plugin still there to answer.
        assert_eq!(h.state.plugin_polls.load(Relaxed), 2);
        assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
    }
}

#[tokio::test]
async fn a_plugin_still_loading_is_not_reported_absent() {
    let _pool_guard = super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = Harness::new(json!([{ "id": "other.plugin", "state": { "status": "active" } }])).await;
    let lease = h._dir.0.join("loading.lease");
    let _lease_guard =
        crate::bundled_plugins::lifecycle::install_test_readiness_lease(h.app.native.endpoint().unwrap(), lease);
    // No cause: the app keeps "Retry".
    assert_eq!(h.window("ses_warm").await, json!({ "status": "blocked", "reason": "unavailable" }));
}

#[tokio::test]
async fn cold_readiness_waits_do_not_starve_warm_window_slots() {
    let _pool_guard = super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = Arc::new(Harness::new(json!([{ "id": "codenomad", "state": { "status": "active" } }])).await);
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

#[tokio::test]
async fn cached_readiness_skips_plugin_poll_and_mid_recheck_and_retries_fail_closed_on_rpc_error() {
    let _pool_guard = super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = Harness::new(json!([{ "id": "codenomad", "state": { "status": "active" } }])).await;
    let presence_dir = h._dir.0.join("presence");
    fs::create_dir_all(&presence_dir).unwrap();
    let lease_path = presence_dir.join(format!("{}.lease", Uuid::new_v4()));
    fs::write(&lease_path, "").unwrap();
    let _lease_guard = crate::bundled_plugins::lifecycle::install_test_readiness_lease(
        h.app.native.endpoint().unwrap(),
        lease_path.clone(),
    );

    let stop_follower = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let challenges = Arc::new(AtomicUsize::new(0));
    let incarnation = Uuid::new_v4().to_string();
    let scope_path = lease_path.with_file_name(format!("{incarnation}.scope"));
    let follower = {
        let lease_path = lease_path.clone();
        let stop = stop_follower.clone();
        let challenges = challenges.clone();
        let incarnation = incarnation.clone();
        let scope_path = scope_path.clone();
        std::thread::spawn(move || {
            let folder = PathBuf::from(format!("{}.prepare", lease_path.display()));
            while !stop.load(Relaxed) {
                if let Ok(entries) = fs::read_dir(&folder) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().and_then(|x| x.to_str()) != Some("json") {
                            continue;
                        }
                        let ack_path = path.with_extension("ack");
                        if ack_path.exists() {
                            continue;
                        }
                        if let Ok(text) = fs::read_to_string(&path)
                            && let Ok(mut value) = serde_json::from_str::<Value>(&text)
                        {
                            let directory = value["directory"].as_str().unwrap().to_owned();
                            value["incarnation"] = json!(incarnation);
                            if !scope_path.exists() {
                                fs::write(
                                    &scope_path,
                                    json!({"version": 1, "directory": directory, "incarnation": incarnation})
                                        .to_string(),
                                )
                                .unwrap();
                            }
                            fs::write(&ack_path, value.to_string()).unwrap();
                            challenges.fetch_add(1, Relaxed);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };

    // 1. Cold call: full readiness (1 /api/plugin, 1 challenge, 3 session reads, 1 RPC).
    assert_eq!(h.window("ses_warm_1").await["status"], "window");
    assert_eq!(h.state.plugin_polls.load(Relaxed), 1);
    assert_eq!(challenges.load(Relaxed), 1);
    assert_eq!(h.state.session_reads.load(Relaxed), 3);
    assert_eq!(h.state.rpc_calls.load(Relaxed), 1);

    // 2. Warm call in the same directory: skips /api/plugin, challenge, and intermediate placement.current().
    assert_eq!(h.window("ses_warm_2").await["status"], "window");
    assert_eq!(h.state.plugin_polls.load(Relaxed), 1);
    assert_eq!(challenges.load(Relaxed), 1);
    assert_eq!(h.state.session_reads.load(Relaxed), 5);
    assert_eq!(h.state.rpc_calls.load(Relaxed), 2);

    // 3. Cached RPC failure (`rpc.unavailable` and `rpc.method_not_found`) invalidates cache,
    //    runs full readiness + intermediate placement.current(), and retries the RPC once.
    for (idx, kind) in ["rpc.unavailable", "rpc.method_not_found"].into_iter().enumerate() {
        *h.state.fail_next_rpc.lock().unwrap() = Some(kind);
        assert_eq!(h.window(&format!("ses_retry_{idx}")).await["status"], "window");
        assert_eq!(h.state.plugin_polls.load(Relaxed), 2 + idx);
        assert_eq!(challenges.load(Relaxed), 2 + idx);
        assert_eq!(h.state.session_reads.load(Relaxed), 5 + (idx + 1) * 3);
        assert_eq!(h.state.rpc_calls.load(Relaxed), 2 + (idx + 1) * 2);
    }

    // 4. Removing `<incarnation>.scope` on disk invalidates the cached readiness entry.
    fs::remove_file(&scope_path).unwrap();
    assert_eq!(h.window("ses_after_scope_rm").await["status"], "window");
    assert_eq!(h.state.plugin_polls.load(Relaxed), 4);
    assert_eq!(challenges.load(Relaxed), 4);
    assert_eq!(h.state.session_reads.load(Relaxed), 14);
    assert_eq!(h.state.rpc_calls.load(Relaxed), 7);

    // A warm legacy plugin can lack both newer methods. Keep the lease and validate
    // the response against the method that actually served it, without requiring tool names.
    let outline: Value = h
        .client
        .post(format!("{}/api/workspaces/{}/session-history/outline", h.base, h.workspace_id))
        .header("x-codenomad-outline-tools", "1")
        .json(&json!({"sessionID": "ses_warm_legacy"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(outline["entries"][0]["tools"], 2, "{outline}");
    assert_eq!(h.state.rpc_calls.load(Relaxed), 10);
    assert_eq!(h.state.plugin_polls.load(Relaxed), 4);
    assert_eq!(challenges.load(Relaxed), 4);

    stop_follower.store(true, Relaxed);
    follower.join().unwrap();
}
