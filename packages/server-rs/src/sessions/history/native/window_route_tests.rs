use super::{
    binding::{CachedCandidate, EndpointKey, FileIdentity},
    binding_cache,
    storage::storage_directory,
};
use crate::{App, Workspace, auth, files, opencode::Native, sessions, settings};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::any,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const BASE_DDL: &str = "
CREATE TABLE session_v2(
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT,
  directory TEXT NOT NULL, revert TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL
);
CREATE TABLE session_message(
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL
);
CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
CREATE TABLE space(
  space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL, PRIMARY KEY(space, key)
);
";

mod fork_boundary;
mod images_conversation;
mod proof_flight;

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        let dir = crate::shared::test_dir(&format!("cn-native-route-{label}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(&dir).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct SessionReply {
    updated: i64,
    revert: Option<Value>,
}

struct MockState {
    root: String,
    /// Every plugin call, whichever the method.
    rpc_calls: AtomicUsize,
    plugin_polls: AtomicUsize,
    filtered_rpc_calls: AtomicUsize,
    window_rpc_calls: AtomicUsize,
    session_get_calls: AtomicUsize,
    /// Sequence of `GET /api/session/ses_1` replies; last entry repeats once exhausted.
    session_replies: Mutex<Vec<SessionReply>>,
    /// The database `POST space/write` stores into.
    db: PathBuf,
    proof_writes: AtomicUsize,
    /// The bodies of `POST /api/session`.
    created: Mutex<Vec<Value>>,
    /// Told when a creation reaches OpenCode.
    creating: tokio::sync::Notify,
    /// The daemon writes another database than the candidate.
    writes_elsewhere: AtomicBool,
    /// How long OpenCode takes to answer a write, in milliseconds.
    write_takes: AtomicU64,
    /// Writes of another server still to land right after ours.
    overtaking: AtomicUsize,
    /// An OpenCode older than the route.
    route_missing: AtomicBool,
}

async fn fake_opencode(State(state): State<Arc<MockState>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    if path.starts_with("/api/rpc/") {
        state.rpc_calls.fetch_add(1, Relaxed);
    }
    // A fork OpenCode is still copying.
    if method == Method::POST && path == "/api/session/ses_1/fork" {
        state.creating.notify_one();
        std::future::pending::<()>().await;
    }
    if method == Method::POST && path == "/api/worktree/refresh" {
        return Status::NO_CONTENT.into_response();
    }
    if method == Method::GET && path == "/api/location" {
        return Json(json!({
            "directory": state.root,
            "project": { "id": "prj_1", "directory": state.root, "canonical": state.root }
        }))
        .into_response();
    }
    if method == Method::GET && path == "/api/worktree" {
        return Json(json!([{ "directory": state.root }])).into_response();
    }
    if method == Method::GET
        && let Some(id) = path.strip_prefix("/api/session/ses_1/message/")
    {
        let mut message = image_message();
        message["id"] = id.into();
        message["type"] = "assistant".into();
        return Json(json!({ "data": message })).into_response();
    }
    if path == "/api/config" || path == "/api/session" || path.starts_with("/api/session/ses_design_") {
        return images_conversation::fake_sessions(&state, req).await;
    }
    // Without `time.updated` the native reader cannot witness it: the plugin reads it, with no proof.
    if method == Method::GET && path == "/api/session/ses_plugin" {
        return Json(json!({ "data": {
            "id": "ses_plugin", "projectID": "prj_1", "location": { "directory": state.root }, "time": { "created": 1 }
        } }))
        .into_response();
    }
    if method == Method::GET && path == "/api/session/ses_1" {
        let call = state.session_get_calls.fetch_add(1, Relaxed);
        let (updated, revert) = {
            let replies = state.session_replies.lock().unwrap();
            let reply = replies.get(call).or_else(|| replies.last()).unwrap();
            (reply.updated, reply.revert.clone())
        };
        let mut data = json!({
            "id": "ses_1",
            "projectID": "prj_1",
            "location": { "directory": state.root },
            "time": { "created": 100, "updated": updated }
        });
        if let Some(rev) = revert {
            data["revert"] = rev;
        }
        return Json(json!({ "data": data })).into_response();
    }
    if method == Method::POST && path == "/api/experimental/space/write" {
        let mut revision = state.proof_writes.fetch_add(1, Relaxed) as i64 + 1;
        if state.route_missing.load(Relaxed) {
            return Status::NOT_FOUND.into_response();
        }
        let body = axum::body::to_bytes(req.into_body(), 4096).await.unwrap();
        let change = serde_json::from_slice::<Value>(&body).unwrap()["changes"][0].clone();
        let answered = revision;
        let store = |value: Option<&str>, revision: i64| {
            Connection::open(&state.db)
                .unwrap()
                .execute(
                    "INSERT OR REPLACE INTO space VALUES(?1, ?2, ?3, ?4)",
                    rusqlite::params![change["space"].as_str(), change["key"].as_str(), value, revision],
                )
                .unwrap();
        };
        if !state.writes_elsewhere.load(Relaxed) {
            store(change["value"].as_str(), revision);
            if state.overtaking.try_update(Relaxed, Relaxed, |left| left.checked_sub(1)).is_ok() {
                revision = state.proof_writes.fetch_add(1, Relaxed) as i64 + 1;
                store(Some("another server's"), revision);
            }
        }
        // Long enough for a second first read to arrive: unless it waits, its write replaces this one.
        tokio::time::sleep(Duration::from_millis(state.write_takes.load(Relaxed))).await;
        return Json(json!({ "spaces": [{ "space": change["space"], "revision": answered }] })).into_response();
    }
    if method == Method::GET && path == "/api/plugin" {
        state.plugin_polls.fetch_add(1, Relaxed);
        return Json(json!({
            "location": { "directory": state.root },
            "data": [{ "id": "codenomad", "state": { "status": "active" } }]
        }))
        .into_response();
    }
    if method == Method::POST && path == "/api/rpc/codenomad.session-pruning/windowFilteredV1" {
        state.filtered_rpc_calls.fetch_add(1, Relaxed);
        return Json(json!({
            "output": {
                "status": "window",
                "messages": [{ "id": "m1", "type": "user", "time": { "created": 101 }, "text": "from-plugin-filtered" }],
                "older": null,
                "newer": null,
                "resume": { "kind": "latest" },
                "latest": true,
                "userFiles": "reference-v1"
            }
        }))
        .into_response();
    }
    if method == Method::POST
        && matches!(
            path.as_str(),
            "/api/rpc/codenomad.session-pruning/window" | "/api/rpc/codenomad.session-pruning/windowUserFilesV1"
        )
    {
        state.window_rpc_calls.fetch_add(1, Relaxed);
        let mut out = json!({
            "status": "window",
            "messages": [{ "id": "m1", "type": "user", "time": { "created": 101 }, "text": "from-plugin-fallback" }],
            "older": null,
            "newer": null,
            "resume": { "kind": "latest" },
            "latest": true
        });
        if path.ends_with("windowUserFilesV1") {
            out["userFiles"] = Value::String("reference-v1".into());
        }
        return Json(json!({ "output": out })).into_response();
    }
    (Status::NOT_FOUND, format!("unexpected {method} {path}")).into_response()
}

struct RouteHarness {
    _dir: TempDir,
    state: Arc<MockState>,
    base: String,
    client: reqwest::Client,
    ep_key: EndpointKey,
    canonical_db: PathBuf,
    app: Arc<App>,
    server_task: JoinHandle<()>,
    native_task: JoinHandle<()>,
}

impl RouteHarness {
    async fn start(label: &str, seed_db: impl FnOnce(&Connection, &str), replies: Vec<SessionReply>) -> Self {
        let dir = TempDir::new(label);
        let workspace_dir = dir.0.join("repo");
        let config_dir = dir.0.join("config");
        let blobs_dir = dir.0.join("blobs");
        fs::create_dir_all(&workspace_dir).unwrap();
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&blobs_dir).unwrap();
        let workspace_dir = dunce::canonicalize(&workspace_dir).unwrap();
        let root_str = workspace_dir.to_string_lossy().into_owned();

        let db_path = dir.0.join("opencode.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(BASE_DDL).unwrap();
            seed_db(&conn, &root_str);
        }
        let canonical_db = dunce::canonicalize(&db_path).unwrap();

        let state = Arc::new(MockState {
            root: root_str.clone(),
            rpc_calls: AtomicUsize::new(0),
            plugin_polls: AtomicUsize::new(0),
            filtered_rpc_calls: AtomicUsize::new(0),
            window_rpc_calls: AtomicUsize::new(0),
            session_get_calls: AtomicUsize::new(0),
            session_replies: Mutex::new(replies),
            db: canonical_db.clone(),
            proof_writes: AtomicUsize::new(0),
            created: Mutex::new(Vec::new()),
            creating: tokio::sync::Notify::new(),
            writes_elsewhere: AtomicBool::new(false),
            write_takes: AtomicU64::new(300),
            overtaking: AtomicUsize::new(0),
            route_missing: AtomicBool::new(false),
        });
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_addr = native_listener.local_addr().unwrap();
        let native_state = state.clone();
        let native_task = tokio::spawn(async move {
            axum::serve(native_listener, Router::new().fallback(any(fake_opencode)).with_state(native_state))
                .await
                .unwrap();
        });

        let native = Native::test_connection_with_identity(native_addr, u64::from(std::process::id()), "2.6.7");
        let ep = native.endpoint().unwrap();
        let ep_key = EndpointKey {
            url: ep.url.to_string(),
            pid: ep.pid,
            version: ep.version.clone(),
            generation: native.generation(),
        };
        binding_cache().lock().unwrap_or_else(|e| e.into_inner()).set_candidate(
            ep_key.clone(),
            CachedCandidate::Resolved { db_path: canonical_db.clone(), blobs_dir: Some(blobs_dir) },
        );

        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();
        let auth = auth::Auth::new(auth::Settings {
            username: "test".into(),
            password: None,
            file: None,
            cookie: "win_route_test".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let settings = settings::Settings::new(settings::document::Location::resolve(
            config_dir.join("config.yaml").to_str().unwrap(),
        ));
        let (tx, _) = tokio::sync::mpsc::channel(1);
        let app = Arc::new(App::new(
            auth,
            server_addr.port(),
            config_dir,
            workspace_dir.clone(),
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
            path: workspace_dir,
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: now.clone(),
            updated_at: now,
            location: json!({ "directory": root_str }),
            temporary: None,
        });
        let router = Router::new()
            .route("/api/workspaces/{id}/session-history/{action}", axum::routing::post(sessions::history::handle))
            .route(
                "/api/workspaces/{id}/session-attachment/{session}/{message}/{index}/{sha}",
                axum::routing::get(sessions::history::attachment),
            )
            .route(
                "/api/workspaces/{id}/session-media/{session}/{message}/{part}/{index}/{sha}",
                axum::routing::get(sessions::media::route),
            )
            .merge(crate::extensions::routes())
            .layer(from_fn_with_state(app.clone(), |mut req: Request, next: axum::middleware::Next| async move {
                req.extensions_mut().insert(auth::Principal(CancellationToken::new()));
                next.run(req).await
            }))
            .with_state(app.clone());
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, router).await.unwrap();
        });

        Self {
            _dir: dir,
            state,
            base: format!("http://{server_addr}/api/workspaces/{ws_id}/session-history"),
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
            ep_key,
            canonical_db,
            app,
            server_task,
            native_task,
        }
    }
}

impl Drop for RouteHarness {
    fn drop(&mut self) {
        self.server_task.abort();
        self.native_task.abort();
    }
}

fn seed_default(conn: &Connection, root_str: &str) {
    conn.execute("INSERT INTO session_v2 VALUES('ses_1','prj_1',NULL,?,NULL,100,200)", [storage_directory(root_str)])
        .unwrap();
    let big_img = format!("data:image/png;base64,{}", "A".repeat(40 * 1024));
    conn.execute(
        "INSERT INTO session_message VALUES('m1','ses_1','user',1,101,101,?)",
        [json!({
            "time": { "created": 101 },
            "text": "hello native",
            "files": [{ "name": "a.txt", "mime": "text/plain", "data": STANDARD.encode(b"abc") }]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m2','ses_1','assistant',2,102,102,?)",
        [json!({
            "time": { "created": 102, "completed": 103 },
            "content": [
                { "type": "text", "text": "native reply" },
                { "type": "tool", "id": "t1", "name": "read", "state": { "status": "completed", "content": [{ "type": "file", "mime": "image/png", "uri": big_img }] } }
            ]
        })
        .to_string()],
    )
    .unwrap();
}

#[tokio::test]
async fn windows_filtered_or_not_and_previews_are_answered_natively() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h =
        RouteHarness::start("filter-and-native", seed_default, vec![SessionReply { updated: 200, revert: None }]).await;

    let win_resp: Value = h
        .client
        .post(format!("{}/window", h.base))
        .header("x-codenomad-user-files", "reference-v1")
        .header("x-codenomad-media", "deferred")
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(win_resp["status"], "window");
    assert_eq!(win_resp["userFiles"], "reference-v1");
    assert_eq!(win_resp["messages"][0]["files"][0]["source"]["type"], "deferred");
    let deferred_uri = win_resp["messages"][1]["content"][1]["state"]["content"][0]["uri"].as_str().unwrap();
    assert!(deferred_uri.starts_with("/api/workspaces/"), "deferred media rewrite must run on native window");
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 0);
    assert_eq!(h.state.filtered_rpc_calls.load(Relaxed), 0);

    let prev_resp: Value = h
        .client
        .post(format!("{}/outlinePreview", h.base))
        .json(&json!({ "sessionID": "ses_1", "messageIDs": ["m1", "m2"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(prev_resp["status"], "previews");
    assert_eq!(prev_resp["entries"][0]["text"], "hello native");
    assert_eq!(prev_resp["entries"][1]["text"], "native reply");
    assert_eq!(prev_resp["entries"][1]["tools"], "**read**");
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 0);

    let filt_resp: Value = h
        .client
        .post(format!("{}/window", h.base))
        .header("x-codenomad-user-files", "reference-v1")
        .header("x-codenomad-window-filter", "tools=all")
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filt_resp["status"], "window");
    assert_eq!(filt_resp["userFiles"], "reference-v1");
    assert_eq!(filt_resp["messages"][1]["content"], json!([{ "type": "text", "text": "native reply" }]));
    assert_eq!(filt_resp["messages"][1]["hiddenTechnicalAfter"], 1);
    assert_eq!(h.state.filtered_rpc_calls.load(Relaxed), 0);
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 0);
}

/// `seed_default`, then `shot.png` generated in the location, its completion notice and its read.
fn seed_gallery(conn: &Connection, root_str: &str) {
    seed_default(conn, root_str);
    let file = std::path::Path::new(root_str).join("shot.png").to_string_lossy().into_owned();
    // A generation records its path without the extension.
    let stem = &file[..file.len() - ".png".len()];
    let png = format!("data:image/png;base64,{}", STANDARD.encode(b"\x89PNG\r\n\x1a\n"));
    let generated = json!({ "time": { "created": 110, "completed": 112 }, "content": [{
        "type": "tool", "id": "g1", "name": "generate_image", "time": { "ran": 110, "completed": 111 },
        "state": { "status": "completed", "input": { "prompt": "a shot" },
            "metadata": { "jobID": "job_1", "path": stem }, "content": [] }
    }] });
    let notice = json!({
        "time": { "created": 120 },
        "text": format!("Saved image: {file} (model)"),
        "metadata": { "source": "generate_image", "jobID": "job_1", "state": "completed", "path": stem }
    });
    let read = json!({ "time": { "created": 130, "completed": 132 }, "content": [{
        "type": "tool", "id": "t2", "name": "read", "time": { "ran": 130, "completed": 131 },
        "state": { "status": "completed",
            "content": [{ "type": "file", "mime": "image/png", "uri": png, "name": "shot.png" }] }
    }] });
    for (id, kind, seq, time, data) in
        [("m3", "assistant", 3, 110, generated), ("m4", "synthetic", 4, 120, notice), ("m5", "assistant", 5, 130, read)]
    {
        conn.execute(
            "INSERT INTO session_message VALUES(?1,'ses_1',?2,?3,?4,?4,?5)",
            rusqlite::params![id, kind, seq, time, data.to_string()],
        )
        .unwrap();
    }
}

/// A wrong routing would stay invisible behind the plugin, which answers the same: there is none here.
#[tokio::test]
async fn attachment_image_gallery_and_reference_routes_are_answered_natively() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h =
        RouteHarness::start("lookups-native", seed_gallery, vec![SessionReply { updated: 200, revert: None }]).await;
    let digest = "a".repeat(64);
    let panel = json!({ "version": 1, "records": [{
        "manifest": {
            "id": "fixture.images", "name": "Fixture Images", "version": "1.0.0", "apiVersion": 1,
            "author": "Fixture", "license": "MIT", "repository": "https://github.com/fixture/images",
            "permissions": ["session.context", "session.images.read", "composer.prefill"]
        },
        "files": { "init.js": "module.exports = {};" },
        "digest": digest,
        "enabled": true
    }] });
    fs::write(h.app.data.join("panel-scripts.json"), panel.to_string()).unwrap();
    // A navigation read proves the database with the whole deadline; the single reads reuse the proof.
    let window = h.client.post(format!("{}/window", h.base));
    let window = window.json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }));
    assert_eq!(window.send().await.unwrap().status(), Status::OK);

    let workspace = h.app.inner.lock().unwrap().workspaces[0].id;
    let origin = h.base.split("/api/").next().unwrap();
    let sha = crate::sessions::user_files::digest(b"abc");
    let attachment = h
        .client
        .get(format!("{origin}/api/workspaces/{workspace}/session-attachment/ses_1/m1/0/{sha}"))
        .send()
        .await
        .unwrap();
    assert_eq!(attachment.status(), Status::OK);
    assert_eq!(attachment.bytes().await.unwrap().as_ref(), b"abc");

    let panel_call = async |method: &str, input: Value| -> Value {
        let body = json!({
            "instanceId": workspace.to_string(), "digest": digest, "method": method, "sessionID": "ses_1",
            "input": input
        });
        let request = h.client.post(format!("{origin}/api/panel-scripts/fixture.images/call")).json(&body);
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), Status::OK, "{method}");
        response.json().await.unwrap()
    };
    let page = panel_call("images.list", Value::Null).await;
    assert_eq!(page["status"], "page");
    assert_eq!(page["entries"][0]["origin"], "proven", "{page}");
    let target = page["entries"][0]["target"].clone();
    let image = panel_call("images.read", json!({ "target": target })).await;
    assert_eq!(image["status"], "asset", "{image}");
    let references = panel_call("composer.references", json!([target])).await;
    assert_eq!(references, json!({ "paths": ["shot.png"] }));
    assert_eq!(h.state.rpc_calls.load(Relaxed), 0);
    assert_eq!(h.state.plugin_polls.load(Relaxed), 0, "nothing waits for the plugin");
}

/// A PNG large enough for its data URI to be deferred.
fn large_png() -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(26 * 1024, 0);
    png
}

fn large_png_uri() -> String {
    format!("data:image/png;base64,{}", STANDARD.encode(large_png()))
}

/// What an assistant message holding that image stores.
fn image_message() -> Value {
    json!({ "time": { "created": 103, "completed": 104 }, "content": [{
        "type": "tool", "id": "t3", "name": "read",
        "state": { "status": "completed",
            "content": [{ "type": "file", "mime": "image/png", "uri": large_png_uri() }] }
    }] })
}

/// `seed_default`, then an image on each side of a staged undo.
fn seed_staged_undo(conn: &Connection, root_str: &str) {
    seed_default(conn, root_str);
    let image = image_message().to_string();
    let prompt = json!({ "time": { "created": 104 }, "text": "undone" }).to_string();
    for (id, kind, seq, data) in
        [("m3", "assistant", 3, &image), ("m4", "user", 4, &prompt), ("m5", "assistant", 5, &image)]
    {
        conn.execute(
            "INSERT INTO session_message VALUES(?1,'ses_1',?2,?3,103,103,?4)",
            rusqlite::params![id, kind, seq, data],
        )
        .unwrap();
    }
    conn.execute("UPDATE session_v2 SET revert=?1", [json!({ "messageID": "m4" }).to_string()]).unwrap();
}

#[tokio::test]
async fn media_under_a_staged_undo_is_checked_natively() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let undo = Some(json!({ "messageID": "m4" }));
    let h =
        RouteHarness::start("media-undo", seed_staged_undo, vec![SessionReply { updated: 200, revert: undo }]).await;
    // A navigation read proves the database with the whole deadline; the media check reuses the proof.
    let window = h.client.post(format!("{}/window", h.base));
    let window = window.json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }));
    assert_eq!(window.send().await.unwrap().status(), Status::OK);

    let workspace = h.app.inner.lock().unwrap().workspaces[0].id.to_string();
    let origin = h.base.split("/api/").next().unwrap();
    let uri = large_png_uri();
    let media = async |message: &str| {
        let path = sessions::media::defer_uri(&workspace, "ses_1", message, 0, 0, "file", "image/png", &uri).unwrap();
        h.client.get(format!("{origin}{path}")).send().await.unwrap()
    };
    let kept = media("m3").await;
    assert_eq!(kept.status(), Status::OK);
    assert_eq!(kept.bytes().await.unwrap().as_ref(), large_png().as_slice());
    assert_eq!(media("m5").await.status(), Status::NOT_FOUND);
    assert_eq!(h.state.rpc_calls.load(Relaxed), 0);
}

#[tokio::test]
async fn only_the_database_the_daemon_writes_is_read_and_it_is_proven_once() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = RouteHarness::start("proof", seed_default, vec![SessionReply { updated: 200, revert: None }]).await;
    let window = || async {
        let request = h.client.post(format!("{}/window", h.base)).json(&json!({
            "sessionID": "ses_1", "target": { "kind": "latest" }
        }));
        request.send().await.unwrap().json::<Value>().await.unwrap()["messages"][0]["text"].clone()
    };
    let preview = || async {
        let request = h.client.post(format!("{}/outlinePreview", h.base)).json(&json!({
            "sessionID": "ses_1", "messageIDs": ["m1"]
        }));
        request.send().await.unwrap().json::<Value>().await.unwrap()["entries"][0]["text"].clone()
    };

    // A file that matches the session in everything but does not receive the write.
    h.state.writes_elsewhere.store(true, Relaxed);
    assert_eq!(window().await, "from-plugin-fallback");

    // Refusals are retried, concurrent first reads share one write, later reads make none. However long
    // that write takes, a read that stops waiting is the plugin's and a later one finds the proof done.
    h.state.writes_elsewhere.store(false, Relaxed);
    tokio::join!(window(), preview());
    let native = json!("hello native");
    let proven = async { while window().await != native || preview().await != native {} };
    tokio::time::timeout(Duration::from_secs(60), proven).await.expect("a later read finds the proof");
    assert_eq!(h.state.proof_writes.load(Relaxed), 2);
}

#[tokio::test]
async fn an_opencode_without_the_route_is_asked_once_and_keeps_its_database_path() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = RouteHarness::start("no-route", seed_default, vec![SessionReply { updated: 200, revert: None }]).await;
    h.state.route_missing.store(true, Relaxed);
    for _ in 0..2 {
        let request = h.client.post(format!("{}/window", h.base)).json(&json!({
            "sessionID": "ses_1", "target": { "kind": "latest" }
        }));
        let reply = request.send().await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(reply["messages"][0]["text"], "from-plugin-fallback");
    }
    assert_eq!(h.state.proof_writes.load(Relaxed), 1);
    // The Missions import of the plugin's files reads this path.
    let endpoint = h.app.native.endpoint().unwrap();
    assert_eq!(super::database(&h.app, &endpoint).await, Ok(h.canonical_db.clone()));
}

#[tokio::test]
async fn revert_conflict_after_native_read_returns_blocked_conflict() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = RouteHarness::start(
        "revert-conflict",
        seed_default,
        vec![
            SessionReply { updated: 200, revert: None },
            SessionReply { updated: 205, revert: Some(json!({ "messageID": "m2" })) },
        ],
    )
    .await;

    let resp: Value = h
        .client
        .post(format!("{}/window", h.base))
        .header("x-codenomad-user-files", "reference-v1")
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp, json!({ "status": "blocked", "reason": "conflict" }));
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 0);
}

#[tokio::test]
async fn an_undo_cancelled_under_the_native_read_is_a_conflict_without_the_plugin() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    // The capture sees an undo the database no longer holds.
    let h = RouteHarness::start(
        "moved-under-read",
        seed_default,
        vec![
            SessionReply { updated: 200, revert: Some(json!({ "messageID": "m2" })) },
            SessionReply { updated: 205, revert: None },
        ],
    )
    .await;

    let window = h.client.post(format!("{}/window", h.base));
    let window = window.json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }));
    let resp: Value = window.send().await.unwrap().json().await.unwrap();
    assert_eq!(resp, json!({ "status": "blocked", "reason": "conflict" }));
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 0);
}

#[tokio::test]
async fn confirm_after_read_failure_falls_back_to_plugin_and_invalidates_binding() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    // DB has time_updated = 200; pre-read reports 200 (matches DB >= 200),
    // post-read reports 150 (< 200 -> confirm_after_read fails -> fallback to plugin).
    let h = RouteHarness::start(
        "confirm-after-fail",
        seed_default,
        vec![
            SessionReply { updated: 200, revert: None },
            SessionReply { updated: 150, revert: None },
            SessionReply { updated: 150, revert: None },
        ],
    )
    .await;
    let file_id = FileIdentity::read(&h.canonical_db).unwrap();
    binding_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(
        h.ep_key.clone(),
        h.canonical_db.clone(),
        file_id.clone(),
    );

    let resp: Value = h
        .client
        .post(format!("{}/window", h.base))
        .header("x-codenomad-user-files", "reference-v1")
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp["status"], "window");
    assert_eq!(resp["messages"][0]["text"], "from-plugin-fallback");
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 1);
    let still_bound =
        binding_cache().lock().unwrap_or_else(|e| e.into_inner()).contains(&h.ep_key, &h.canonical_db, &file_id);
    assert!(!still_bound, "confirm_after_read failure must invalidate cached binding");
}

#[tokio::test]
async fn native_to_plugin_fallback_through_handle_releases_memory_permits() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    // Seed an unsafe integer (> 2^53 - 1) so native::execute returns Fallback and history::handle
    // must drop its 32 MiB + 64 KiB native permit before falling back to the plugin.
    let h = RouteHarness::start(
        "fallback-permits",
        |conn, root_str| {
            conn.execute(
                "INSERT INTO session_v2 VALUES('ses_1','prj_1',NULL,?,NULL,100,200)",
                [storage_directory(root_str)],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session_message VALUES('m2','ses_1','assistant',1,101,101,?)",
                [r#"{"time":{"created":101},"unsafe":9007199254740992}"#],
            )
            .unwrap();
        },
        vec![SessionReply { updated: 200, revert: None }],
    )
    .await;

    let resp: Value = h
        .client
        .post(format!("{}/window", h.base))
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp["status"], "window");
    assert_eq!(resp["messages"][0]["text"], "from-plugin-fallback");
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 1);

    // Full 40 MiB HistoryWindow pool must be immediately acquirable (no leaked permit).
    let permit = tokio::time::timeout(
        Duration::from_secs(1),
        crate::shared::reserve_response_memory(crate::shared::ResponsePool::HistoryWindow, 40 * 1024 * 1024),
    )
    .await
    .expect("native-to-plugin fallback must release its HistoryWindow memory permit")
    .unwrap();
    drop(permit);
}

#[tokio::test]
async fn native_window_succeeds_during_streaming_and_concurrent_windows_never_starve_filtered() {
    use crate::shared::{ResponsePool, reserve_response_memory};
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;

    let h =
        RouteHarness::start("streaming-and-filter", seed_default, vec![SessionReply { updated: 200, revert: None }])
            .await;

    // 1. Two deferred responses still hold streaming permits (~4 MiB total): a native window
    // reserves 32 MiB + 64 KiB (leaving ~8 MiB margin) and succeeds natively without waiting.
    let stream_a = reserve_response_memory(ResponsePool::HistoryWindow, 2 * 1024 * 1024).await.unwrap();
    let stream_b = reserve_response_memory(ResponsePool::HistoryWindow, 2 * 1024 * 1024).await.unwrap();
    let native_resp: Value = tokio::time::timeout(
        Duration::from_secs(2),
        h.client
            .post(format!("{}/window", h.base))
            .header("x-codenomad-user-files", "reference-v1")
            .header("x-codenomad-media", "deferred")
            .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
            .send(),
    )
    .await
    .expect("native window must not block while streaming permits <= 8 MiB are held")
    .unwrap()
    .json()
    .await
    .unwrap();
    assert_eq!(native_resp["status"], "window");
    assert_eq!(h.state.window_rpc_calls.load(Relaxed), 0);
    drop((stream_a, stream_b));

    // 2. When streaming holds > 8 MiB (e.g. 12 MiB, leaving 28 MiB free), a non-deferred window
    // falls back quickly to the plugin (which needs 24 MiB + 64 KiB) instead of hanging 15 s,
    // and two concurrent windows do not starve a filtered window.
    let heavy_stream = reserve_response_memory(ResponsePool::HistoryWindow, 12 * 1024 * 1024).await.unwrap();
    let (w1, w2, filt) = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::join!(
            h.client
                .post(format!("{}/window", h.base))
                .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
                .send(),
            h.client
                .post(format!("{}/window", h.base))
                .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
                .send(),
            h.client
                .post(format!("{}/window", h.base))
                .header("x-codenomad-user-files", "reference-v1")
                .header("x-codenomad-window-filter", "tools=all")
                .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
                .send(),
        )
    })
    .await
    .expect("concurrent windows under pool pressure must fall back promptly and never starve filtered");
    assert_eq!(w1.unwrap().json::<Value>().await.unwrap()["status"], "window");
    assert_eq!(w2.unwrap().json::<Value>().await.unwrap()["status"], "window");
    let filt_json: Value = filt.unwrap().json().await.unwrap();
    assert_eq!(filt_json["status"], "window");
    assert_eq!(filt_json["messages"][0]["text"], "from-plugin-filtered");
    assert_eq!(h.state.filtered_rpc_calls.load(Relaxed), 1);
    assert!(h.state.window_rpc_calls.load(Relaxed) >= 2);
    drop(heavy_stream);
}
