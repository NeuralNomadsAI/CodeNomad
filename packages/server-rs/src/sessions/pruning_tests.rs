use std::{
    fs,
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{App, Shared, Workspace, auth, bundled_plugins, extensions, files, opencode::Native, sessions, settings};

#[path = "pruning_tests/batch_and_history.rs"]
mod batch_and_history;
#[path = "pruning_tests/images.rs"]
mod images;
#[path = "pruning_tests/ownership_and_fences.rs"]
mod ownership_and_fences;
#[path = "pruning_tests/preview_and_prune.rs"]
mod preview_and_prune;
#[path = "pruning_tests/remote_auth.rs"]
mod remote_auth;

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(&dir).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct RpcCall {
    method: String,
    directory: String,
    input: Value,
}

struct NativeMock {
    workspace_root: String,
    linked_dir: Option<String>,
    session_dir: String,
    session_location_null: bool,
    session_workspace_id: Option<Value>,
    session_content_type: String,
    session_metadata: Value,
    session_model: Value,
    session_title: String,
    session_permissions: Value,
    session_created: u64,
    last_session_path: Option<String>,
    /// When set, switches `session_dir` on the N-th `GET /api/session/:id` call (1-based).
    move_on_get: Option<(usize, String)>,
    on_session_get: Option<Box<dyn FnOnce() + Send>>,
    session_gets: usize,
    plugin_status: String,
    plugin_polls: usize,
    on_plugin_poll: Option<Box<dyn FnOnce(&mut NativeMock) + Send>>,
    last_plugin_directory: Option<String>,
    cold_images_acks: Option<Arc<AtomicUsize>>,
    rpc_status: Status,
    stall_rpc_error_body: bool,
    rpc_content_type: String,
    rpc_output: Option<Value>,
    legacy_batch_cap: bool,
    pause_rpc: bool,
    rpc_started: Arc<Notify>,
    rpc_finished: Arc<Notify>,
    rpc_release: Arc<Notify>,
    calls: Vec<RpcCall>,
}

impl NativeMock {
    fn new(dir: &str) -> Self {
        Self {
            workspace_root: dir.to_owned(),
            linked_dir: None,
            session_dir: dir.to_owned(),
            session_location_null: false,
            session_workspace_id: None,
            session_content_type: "application/json".into(),
            session_metadata: json!({}),
            session_model: json!({ "providerID": "openai", "id": "gpt" }),
            session_title: "Ordinary".into(),
            session_permissions: json!([]),
            session_created: 1_720_000_000_000,
            last_session_path: None,
            move_on_get: None,
            on_session_get: None,
            session_gets: 0,
            plugin_status: "active".into(),
            plugin_polls: 0,
            on_plugin_poll: None,
            last_plugin_directory: None,
            cold_images_acks: None,
            rpc_status: Status::OK,
            stall_rpc_error_body: false,
            rpc_content_type: "application/json".into(),
            rpc_output: None,
            legacy_batch_cap: false,
            pause_rpc: false,
            rpc_started: Arc::new(Notify::new()),
            rpc_finished: Arc::new(Notify::new()),
            rpc_release: Arc::new(Notify::new()),
            calls: Vec::new(),
        }
    }
}

fn raw_response(status: Status, content_type: &str, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, content_type.to_owned())], body).into_response()
}

fn percent_decode(raw: &str) -> String {
    reqwest::Url::parse(&format!("http://127.0.0.1/?v={raw}"))
        .ok()
        .and_then(|u| u.query_pairs().next().map(|(_, v)| v.into_owned()))
        .unwrap_or_else(|| raw.to_owned())
}

async fn fake_native(State(mock): State<Arc<Mutex<NativeMock>>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();
    let body = axum::body::to_bytes(req.into_body(), 2 * 1024 * 1024).await.unwrap_or_default();
    let dir_param = reqwest::Url::parse(&format!("http://127.0.0.1/?{query}"))
        .ok()
        .and_then(|u| u.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned()))
        .unwrap_or_default();

    if method == Method::GET && path == "/api/config" {
        return Json(json!([])).into_response();
    }
    if method == Method::GET && path == "/api/location" {
        let root = mock.lock().unwrap().workspace_root.clone();
        let dir = if dir_param.is_empty() { root.clone() } else { dir_param };
        return Json(json!({
            "directory": dir,
            "project": { "id": "prj_1", "directory": root, "canonical": root }
        }))
        .into_response();
    }
    if method == Method::GET && path == "/api/worktree" {
        let (root, linked) = {
            let g = mock.lock().unwrap();
            (g.workspace_root.clone(), g.linked_dir.clone())
        };
        let mut rows = vec![json!({ "directory": root })];
        if let Some(linked) = linked {
            rows.push(json!({ "directory": linked }));
        }
        return Json(json!(rows)).into_response();
    }
    if method == Method::POST && path == "/api/worktree/refresh" {
        return Status::NO_CONTENT.into_response();
    }
    if method == Method::GET && path == "/api/plugin" {
        let status = {
            let mut g = mock.lock().unwrap();
            g.plugin_polls += 1;
            g.last_plugin_directory = Some(dir_param.clone());
            if let Some(action) = g.on_plugin_poll.take() {
                action(&mut g);
            }
            g.plugin_status.clone()
        };
        return Json(json!({
            "location": { "directory": dir_param },
            "data": [{ "id": "codenomad", "state": { "status": status } }]
        }))
        .into_response();
    }
    if method == Method::GET
        && let Some(raw_sid) = path.strip_prefix("/api/session/")
    {
        let sid = percent_decode(raw_sid);
        let (ct, payload) = {
            let mut g = mock.lock().unwrap();
            g.last_session_path = Some(path.clone());
            g.session_gets += 1;
            if let Some(action) = g.on_session_get.take() {
                action();
            }
            if let Some((at, next_dir)) = g.move_on_get.clone()
                && g.session_gets >= at
            {
                g.session_dir = next_dir;
            }
            let loc = if g.session_location_null {
                Value::Null
            } else {
                let mut l = json!({ "directory": g.session_dir });
                if let Some(ws) = &g.session_workspace_id {
                    l["workspaceID"] = ws.clone();
                }
                l
            };
            let p = json!({
                "data": {
                    "id": sid,
                    "projectID": "prj_1",
                    "parentID": Value::Null,
                    "fork": Value::Null,
                    "time": { "created": g.session_created },
                    "location": loc,
                    "permissions": g.session_permissions,
                    "metadata": g.session_metadata,
                    "model": g.session_model,
                    "title": g.session_title,
                }
            });
            (g.session_content_type.clone(), p.to_string())
        };
        return raw_response(Status::OK, &ct, payload);
    }
    if method == Method::POST
        && let Some(rpc_method) = path.strip_prefix("/api/rpc/codenomad.session-pruning/")
    {
        let parsed: Value = serde_json::from_slice(&body).unwrap_or_default();
        let (cold, legacy_cap, status, ct, out, pause, started, release, finished) = {
            let mut g = mock.lock().unwrap();
            let cold = rpc_method == "imagesConversation"
                && parsed["input"]["mode"] == "lookup"
                && g.cold_images_acks.as_ref().is_some_and(|acks| {
                    acks.load(Relaxed) == 0 || g.last_plugin_directory.as_deref() != Some(dir_param.as_str())
                });
            if rpc_method == "imagesConversation"
                && g.rpc_output.as_ref().is_some_and(|o| o["created"] == true)
                && parsed["input"]["permissions"].is_array()
            {
                g.session_permissions = parsed["input"]["permissions"].clone();
            }
            g.calls.push(RpcCall {
                method: rpc_method.to_owned(),
                directory: dir_param,
                input: parsed["input"].clone(),
            });
            if g.stall_rpc_error_body {
                let body = Body::from_stream(futures_util::stream::pending::<Result<Bytes, std::io::Error>>());
                return (g.rpc_status, [(header::CONTENT_TYPE, "application/json")], body).into_response();
            }
            (
                cold,
                g.legacy_batch_cap,
                g.rpc_status,
                g.rpc_content_type.clone(),
                g.rpc_output.clone(),
                g.pause_rpc,
                g.rpc_started.clone(),
                g.rpc_release.clone(),
                g.rpc_finished.clone(),
            )
        };
        if pause {
            struct OnDrop(Arc<Notify>);
            impl Drop for OnDrop {
                fn drop(&mut self) {
                    self.0.notify_one();
                }
            }
            let _finish = OnDrop(finished);
            started.notify_one();
            release.notified().await;
        }
        if cold {
            return (
                Status::BAD_REQUEST,
                Json(json!({
                    "_tag": "RpcError",
                    "type": "rpc.unavailable",
                    "message": "RPC is unavailable: codenomad.session-pruning"
                })),
            )
                .into_response();
        }
        if legacy_cap
            && rpc_method == "pruneBatch"
            && parsed["input"]["candidates"].as_array().is_some_and(|c| c.len() > 16)
        {
            return (
                Status::BAD_REQUEST,
                Json(json!({
                    "_tag": "RpcError",
                    "type": "rpc.invalid_input",
                    "message": "Array must contain at most 16 element(s)"
                })),
            )
                .into_response();
        }
        if !status.is_success() {
            return raw_response(status, &ct, json!({ "error": "rpc failure" }).to_string());
        }
        let output = if legacy_cap && rpc_method == "pruneBatch" {
            let results: Vec<Value> = parsed["input"]["candidates"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    let id = c["messageID"].as_str().unwrap_or_default();
                    let removed = c["toolCount"].as_u64().unwrap_or(0) + c["reasoningCount"].as_u64().unwrap_or(0);
                    json!({
                        "messageID": id,
                        "result": {
                            "status": "pruned",
                            "messageID": id,
                            "revision": "b".repeat(64),
                            "removedCount": removed,
                        }
                    })
                })
                .collect();
            json!({ "results": results })
        } else {
            out.unwrap_or_else(|| json!({ "status": "blocked", "reason": "maintenance_required" }))
        };
        return raw_response(status, &ct, json!({ "output": output }).to_string());
    }
    (Status::NOT_FOUND, Json(json!({ "error": format!("unhandled {method} {path}") }))).into_response()
}

fn spawn_readiness_follower(
    lease: PathBuf,
    enabled: Arc<AtomicBool>,
    acks: Arc<AtomicUsize>,
) -> tokio::task::JoinHandle<()> {
    let incarnation = Uuid::new_v4().to_string();
    let prepare_dir = PathBuf::from(format!("{}.prepare", lease.display()));
    let scope_file = lease.with_file_name(format!("{incarnation}.scope"));
    tokio::spawn(async move {
        let mut last_touch = tokio::time::Instant::now();
        loop {
            if enabled.load(Relaxed) {
                if last_touch.elapsed() >= Duration::from_secs(1) {
                    if let Ok(f) = fs::OpenOptions::new().write(true).open(&lease) {
                        let _ = f.set_modified(std::time::SystemTime::now());
                    }
                    last_touch = tokio::time::Instant::now();
                }
                if let Ok(entries) = fs::read_dir(&prepare_dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().and_then(|e| e.to_str()) != Some("json") {
                            continue;
                        }
                        let ack_path = path.with_extension("ack");
                        if ack_path.exists() {
                            continue;
                        }
                        if let Ok(raw) = fs::read(&path)
                            && let Ok(mut req) = serde_json::from_slice::<Value>(&raw)
                            && let Some(dir) = req["directory"].as_str().map(str::to_owned)
                        {
                            let scope = json!({ "version": 1, "directory": dir, "incarnation": incarnation });
                            let _ = fs::write(&scope_file, scope.to_string());
                            req["incarnation"] = json!(incarnation);
                            let _ = fs::write(&ack_path, req.to_string());
                            acks.fetch_add(1, Relaxed);
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
}

struct Harness {
    dir: TempDir,
    workspace_dir: PathBuf,
    workspace_id: String,
    app: Shared,
    mock: Arc<Mutex<NativeMock>>,
    server_addr: SocketAddr,
    base: String,
    client: reqwest::Client,
    lease_path: PathBuf,
    follower_enabled: Arc<AtomicBool>,
    readiness_acks: Arc<AtomicUsize>,
    _readiness: Option<bundled_plugins::lifecycle::TestReadinessGuard>,
    follower_task: tokio::task::JoinHandle<()>,
    native_task: tokio::task::JoinHandle<()>,
    server_task: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn new(skip_auth: bool) -> Self {
        let dir = TempDir::new("cn-pruning");
        let workspace_dir = dir.0.join("repo");
        let config_dir = dir.0.join("config");
        let leases_dir = dir.0.join("leases");
        fs::create_dir_all(&workspace_dir).unwrap();
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&leases_dir).unwrap();
        let workspace_dir = dunce::canonicalize(&workspace_dir).unwrap();
        let lease_path = leases_dir.join(format!("{}.lease", Uuid::new_v4()));
        fs::write(&lease_path, "{}").unwrap();

        let mock = Arc::new(Mutex::new(NativeMock::new(&workspace_dir.to_string_lossy())));
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(native_listener.local_addr().unwrap());
        let mock_clone = mock.clone();
        let native_task = tokio::spawn(async move {
            axum::serve(native_listener, Router::new().fallback(any(fake_native)).with_state(mock_clone))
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
            skip: skip_auth,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let remote_origin = "https://192.168.1.20:4443".to_owned();
        let devices = auth::devices::open_for_test(&config_dir, remote_origin.clone(), vec![remote_origin]);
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
            Some(devices),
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
        let workspace_id = ws_id.to_string();

        let readiness = bundled_plugins::lifecycle::install_test_readiness_lease(
            app.native.endpoint().unwrap(),
            lease_path.clone(),
        );
        let follower_enabled = Arc::new(AtomicBool::new(true));
        let readiness_acks = Arc::new(AtomicUsize::new(0));
        let follower_task =
            spawn_readiness_follower(lease_path.clone(), follower_enabled.clone(), readiness_acks.clone());

        let router = Router::new()
            .merge(sessions::routes(CancellationToken::new()))
            .merge(extensions::routes())
            .layer(from_fn_with_state(app.clone(), auth::admit))
            .with_state(app.clone());
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, router).await.unwrap();
        });

        Self {
            dir,
            workspace_dir,
            workspace_id,
            app,
            mock,
            server_addr,
            base: format!("http://{server_addr}"),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            lease_path,
            follower_enabled,
            readiness_acks,
            _readiness: Some(readiness),
            follower_task,
            native_task,
            server_task,
        }
    }

    fn url(&self, suffix: &str) -> String {
        format!("{}/api/workspaces/{}{suffix}", self.base, self.workspace_id)
    }

    fn path(&self, suffix: &str) -> String {
        format!("/api/workspaces/{}{suffix}", self.workspace_id)
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.follower_task.abort();
        self.server_task.abort();
        self.native_task.abort();
    }
}

fn rev(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}
