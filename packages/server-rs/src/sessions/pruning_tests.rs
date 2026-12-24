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
#[path = "pruning_tests/list.rs"]
mod list;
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
    session_gets: usize,
    session_project: String,
    /// The daemon's database, which cleanup writes and `space/write` proves.
    db: PathBuf,
    /// Every value stored through `space/write`, with its space.
    writes: Vec<(String, String)>,
    pause_write: bool,
    pause_location: bool,
    rpc_output: Option<Value>,
    pause_rpc: bool,
    rpc_started: Arc<Notify>,
    rpc_finished: Arc<Notify>,
    rpc_release: Arc<Notify>,
    calls: Vec<RpcCall>,
}

impl NativeMock {
    /// The values stored to prove the database, which every write and first read makes.
    fn proofs(&self) -> usize {
        self.writes.iter().filter(|(space, _)| space == "codenomad.database-proof").count()
    }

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
            session_gets: 0,

            session_project: "prj_1".into(),
            db: PathBuf::new(),
            writes: Vec::new(),
            pause_write: false,
            pause_location: false,
            rpc_output: None,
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
    if method == Method::POST && path == "/api/experimental/space/write" {
        return space_write(&mock, &body).await;
    }
    if method == Method::GET && path == "/api/location" {
        let paused = {
            let g = mock.lock().unwrap();
            g.pause_location.then(|| (g.rpc_started.clone(), g.rpc_release.clone()))
        };
        if let Some((started, release)) = paused {
            started.notify_one();
            release.notified().await;
        }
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
        return Json(json!({
            "location": { "directory": dir_param },
            "data": [{ "id": "codenomad", "state": { "status": "active" } }]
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
                    "projectID": g.session_project,
                    "parentID": Value::Null,
                    "fork": Value::Null,
                    "time": { "created": g.session_created, "updated": g.session_created },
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
        let (out, pause, started, release, finished) = {
            let mut g = mock.lock().unwrap();
            g.calls.push(RpcCall {
                method: rpc_method.to_owned(),
                directory: dir_param,
                input: parsed["input"].clone(),
            });
            (g.rpc_output.clone(), g.pause_rpc, g.rpc_started.clone(), g.rpc_release.clone(), g.rpc_finished.clone())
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
        let output = out.unwrap_or_else(|| json!({ "status": "blocked", "reason": "maintenance_required" }));
        return Json(json!({ "output": output })).into_response();
    }
    (Status::NOT_FOUND, Json(json!({ "error": format!("unhandled {method} {path}") }))).into_response()
}

/// OpenCode's `space.write`, into the database the server then reads.
async fn space_write(mock: &Arc<Mutex<NativeMock>>, body: &[u8]) -> Response {
    let change = &serde_json::from_slice::<Value>(body).unwrap_or_default()["changes"][0];
    let text = |field: &str| change[field].as_str().unwrap_or_default().to_owned();
    let (space, key, value) = (text("space"), text("key"), text("value"));
    let (db, paused) = {
        let g = mock.lock().unwrap();
        // Only a proof waits: the news of a committed cleanup is written too.
        let pause = g.pause_write && space == "codenomad.database-proof";
        (g.db.clone(), pause.then(|| (g.rpc_started.clone(), g.rpc_release.clone())))
    };
    if let Some((started, release)) = paused {
        started.notify_one();
        release.notified().await;
    }
    let revision: i64 = rusqlite::Connection::open(db)
        .unwrap()
        .query_row(
            "INSERT INTO space(space,key,value,revision) VALUES(?1,?2,?3,1) \
             ON CONFLICT(space,key) DO UPDATE SET value=excluded.value, revision=revision+1 RETURNING revision",
            [&space, &key, &value],
            |row| row.get(0),
        )
        .unwrap();
    mock.lock().unwrap().writes.push((space.clone(), value));
    Json(json!({ "spaces": [{ "space": space, "revision": revision, "cursor": "" }] })).into_response()
}

/// What a cleanup requires of the daemon's database.
const SCHEMA: &str = "PRAGMA journal_mode=WAL;
CREATE TABLE session_v2(id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT, directory TEXT NOT NULL,
  revert TEXT, fork_session_id TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL,
  time_suspended INTEGER, time_compacting INTEGER);
CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY, owner_id TEXT);
CREATE TABLE event(aggregate_id TEXT);
CREATE TABLE space(space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL,
  PRIMARY KEY(space, key));
CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT, time_created INTEGER, time_updated INTEGER);";

/// An answer with a tool call at 0, a text at 1 and a reasoning at 2.
const ANSWER: &str = r#"{"time":{"created":1,"completed":2},"content":[{"type":"tool","id":"c","name":"bash","state":{"status":"completed","input":{},"content":[]}},{"type":"text","text":"kept"},{"type":"reasoning","text":"thought"}]}"#;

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

pub(crate) struct Harness {
    dir: TempDir,
    workspace_dir: PathBuf,
    workspace_id: String,
    pub(crate) app: Shared,
    mock: Arc<Mutex<NativeMock>>,
    server_addr: SocketAddr,
    base: String,
    client: reqwest::Client,
    db: PathBuf,
    _readiness: Option<bundled_plugins::lifecycle::TestReadinessGuard>,
    follower_task: tokio::task::JoinHandle<()>,
    native_task: tokio::task::JoinHandle<()>,
    server_task: tokio::task::JoinHandle<()>,
}

impl Harness {
    pub(crate) async fn new(skip_auth: bool) -> Self {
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

        let db = dir.0.join("opencode.db");
        rusqlite::Connection::open(&db).unwrap().execute_batch(SCHEMA).unwrap();
        let mock = Arc::new(Mutex::new(NativeMock::new(&workspace_dir.to_string_lossy())));
        mock.lock().unwrap().db = db.clone();
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        // A write checks that the daemon's process is alive: this one.
        let address = native_listener.local_addr().unwrap();
        let native = Native::test_connection_with_identity(address, u64::from(std::process::id()), "2.6.7");
        sessions::history::name_test_database(&native, db.clone());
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
            db,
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

    fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.db).unwrap()
    }

    /// Gives a session of this workspace the answers `messages`.
    fn seed(&self, session: &str, messages: &[&str]) {
        let directory = self.workspace_dir.to_string_lossy();
        let directory = if cfg!(windows) { directory.replace('\\', "/") } else { directory.into_owned() };
        let conn = self.database();
        conn.execute(
            "INSERT OR IGNORE INTO session_v2(id,project_id,directory,time_created,time_updated) \
             VALUES(?1,'prj_1',?2,1,1)",
            [session, &directory],
        )
        .unwrap();
        conn.execute("INSERT OR IGNORE INTO event_sequence VALUES(?1,NULL)", [session]).unwrap();
        for message in messages {
            conn.execute(
                "INSERT INTO session_message SELECT ?1,?2,'assistant',count(*),1,1,?3 FROM session_message",
                [message, session, ANSWER],
            )
            .unwrap();
        }
    }

    /// The stored content of every answer: what a refused cleanup leaves as it was.
    fn stored(&self) -> String {
        let all = "SELECT coalesce(group_concat(data), '') FROM session_message";
        self.database().query_row(all, [], |row| row.get(0)).unwrap()
    }

    /// The revision a preview shows of `message`.
    async fn revision(&self, session: &str, message: &str) -> String {
        let target = json!({ "sessionID": session, "messageID": message });
        let request = self.client.post(self.url("/session-pruning/preview")).json(&target);
        let preview: Value = request.send().await.unwrap().json().await.unwrap();
        preview["revision"].as_str().unwrap_or_else(|| panic!("no preview: {preview}")).to_owned()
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
