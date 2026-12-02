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
    http::Method,
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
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
    plugin_polls: AtomicUsize,
    plugins: Mutex<Box<dyn FnMut(usize) -> Value + Send>>,
    goal_output: Mutex<Value>,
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
            "project": { "id": "prj_goal", "directory": state.root, "canonical": state.root }
        }))
        .into_response();
    }
    if method == Method::GET && path == "/api/worktree" {
        return Json(json!([{ "directory": state.root }])).into_response();
    }
    if method == Method::POST && path == "/api/worktree/refresh" {
        return axum::http::StatusCode::NO_CONTENT.into_response();
    }
    if method == Method::GET && path == "/api/session/ses_goal" {
        return Json(json!({
            "data": {
                "id": "ses_goal",
                "projectID": "prj_goal",
                "location": { "directory": state.root },
                "metadata": {},
                "model": { "providerID": "openai", "id": "gpt" },
                "time": { "created": 1 }
            }
        }))
        .into_response();
    }
    if method == Method::GET && path == "/api/plugin" {
        let poll = state.plugin_polls.fetch_add(1, Relaxed) + 1;
        let data = (state.plugins.lock().unwrap())(poll);
        return Json(json!({
            "location": { "directory": dir_param },
            "data": data
        }))
        .into_response();
    }
    if method == Method::POST && path == "/api/rpc/opencode.goal/get" {
        let output = state.goal_output.lock().unwrap().clone();
        return Json(json!({ "output": output })).into_response();
    }
    axum::http::StatusCode::NOT_FOUND.into_response()
}

struct Harness {
    _dir: TempDir,
    state: Arc<MockState>,
    base: String,
    workspace_id: String,
    client: reqwest::Client,
    native_task: tokio::task::JoinHandle<()>,
    server_task: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn new(plugins: impl FnMut(usize) -> Value + Send + 'static) -> Self {
        let dir = TempDir::new("cn-goal");
        let workspace_dir = dir.0.join("repo");
        let config_dir = dir.0.join("config");
        fs::create_dir_all(&workspace_dir).unwrap();
        fs::create_dir_all(&config_dir).unwrap();
        let workspace_dir = dunce::canonicalize(&workspace_dir).unwrap();
        let state = Arc::new(MockState {
            root: workspace_dir.to_string_lossy().into_owned(),
            plugin_polls: AtomicUsize::new(0),
            plugins: Mutex::new(Box::new(plugins)),
            goal_output: Mutex::new(Value::Null),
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
            None,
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
            .with_state(app);
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, router).await.unwrap();
        });
        Self {
            _dir: dir,
            state,
            base: format!("http://{server_addr}"),
            workspace_id: ws_id.to_string(),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            native_task,
            server_task,
        }
    }

    async fn read_goal(&self) -> Value {
        let resp = self
            .client
            .get(format!("{}/api/workspaces/{}/sessions/ses_goal/goal", self.base, self.workspace_id))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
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
async fn absent_goal_plugin_in_settled_catalogue_resolves_immediately_without_poll_storm() {
    let h = Harness::new(|_| json!([{ "id": "codenomad-session-pruning", "state": { "status": "active" } }])).await;
    let started = Instant::now();
    let body = h.read_goal().await;
    assert_eq!(body, json!({ "status": "unavailable" }));
    assert_eq!(h.state.plugin_polls.load(Relaxed), 1, "must stop on the first settled catalogue without opencode.goal");
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
}

#[tokio::test]
async fn disabled_goal_plugin_stops_immediately_without_poll_storm() {
    let h = Harness::new(|_| json!([{ "id": "opencode.goal", "state": { "status": "disabled" } }])).await;
    let started = Instant::now();
    let body = h.read_goal().await;
    assert_eq!(body, json!({ "status": "unavailable" }));
    assert_eq!(h.state.plugin_polls.load(Relaxed), 1);
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
}

#[tokio::test]
async fn cold_empty_catalogue_retries_briefly_and_succeeds_when_goal_activates() {
    let h = Harness::new(|poll| {
        if poll == 1 { json!([]) } else { json!([{ "id": "opencode.goal", "state": { "status": "active" } }]) }
    })
    .await;
    *h.state.goal_output.lock().unwrap() = json!({
        "id": "g1",
        "objective": "Ship it",
        "status": "active",
        "rounds": 1,
        "maxRounds": 10,
        "updatedAt": 42
    });
    let body = h.read_goal().await;
    assert_eq!(body["status"], "goal");
    assert_eq!(body["goal"]["id"], "g1");
    assert_eq!(h.state.plugin_polls.load(Relaxed), 2);
}

#[tokio::test]
async fn permanently_empty_catalogue_stops_within_short_bound() {
    let h = Harness::new(|_| json!([])).await;
    let started = Instant::now();
    let body = h.read_goal().await;
    assert_eq!(body, json!({ "status": "unavailable" }));
    let polls = h.state.plugin_polls.load(Relaxed);
    assert!(polls <= 15, "expected bounded empty-catalogue polling, saw {polls} polls");
    assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());
}

#[tokio::test]
async fn loading_goal_plugin_keeps_polling_until_active() {
    let h = Harness::new(|poll| {
        if poll == 1 {
            json!([{ "id": "opencode.goal", "state": { "status": "pending" } }])
        } else {
            json!([{ "id": "opencode.goal", "state": { "status": "active" } }])
        }
    })
    .await;
    let body = h.read_goal().await;
    assert_eq!(body, json!({ "status": "goal", "goal": null }));
    assert_eq!(h.state.plugin_polls.load(Relaxed), 2);
}
