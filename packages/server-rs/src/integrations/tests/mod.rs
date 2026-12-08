mod attachments_and_remote;
mod catalog_and_install;
mod http_contracts;

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::{
    App, Shared, Workspace, auth, files,
    opencode::Native,
    plugin_controls::catalog::{
        IntegrationCatalog, IntegrationCatalogApp, IntegrationCatalogEntry, IntegrationCatalogSources,
    },
    settings,
};

const SECRET: &str = "SECRET_SENTINEL_TOKEN_SCRIPT_BINDING_PORT";
const GIT_PREFIX: &str = "github:NeuralNomadsAI/opencode-integrations#";

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn entry(id: &str, family: &str) -> IntegrationCatalogEntry {
    IntegrationCatalogEntry {
        id: id.into(),
        family: family.into(),
        package: format!("@neuralnomads/opencode-{id}"),
        range: "^0.1".into(),
        display_name: format!("OpenCode for {id}"),
        plugin: format!("neuralnomads.{id}"),
        rpc: format!("neuralnomads.{id}"),
        summary: BTreeMap::from([("en".into(), format!("{id} summary"))]),
        app: IntegrationCatalogApp { name: id.into(), versions: Some(">=4.2".into()) },
        docs: format!("https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/{id}"),
        status: "preview".into(),
        sources: Some(IntegrationCatalogSources { git: vec![GIT_PREFIX.into()] }),
    }
}

fn ok_status(id: &str, family: &str) -> Value {
    json!({
        "contract": 1,
        "integration": { "id": id, "version": "0.1.0", "family": family, "spec": 0 },
        "host": { "state": "ok" },
        "connection": { "state": "available", "offers": 1, "attachedSessions": 2 },
        "extraSecret": SECRET
    })
}

fn ok_offer() -> Value {
    json!({
        "offerID": "offer_fixture",
        "label": "Blender window",
        "document": "Scene.blend",
        "appVersion": "5.2.0",
        "protocol": "ok",
        "token": SECRET,
        "port": 9999,
        "script_handle": SECRET
    })
}

fn binding_authority() -> Value {
    json!({
        "serviceGeneration": "service_gen_1",
        "registryGeneration": "registry_gen_1",
        "revision": 1
    })
}

#[derive(Clone)]
struct SessionMock {
    id: String,
    directory: String,
    workspace_id: Option<String>,
    metadata: Value,
    missing: bool,
}

#[allow(clippy::type_complexity)]
struct MockNative {
    global_dir: PathBuf,
    project_dir: PathBuf,
    global_file: PathBuf,
    project_file: PathBuf,
    runtime: Vec<Value>,
    rpc_outputs: HashMap<(String, String), (Status, Value)>,
    rpc_calls: Vec<(String, String, Value)>,
    sessions: HashMap<String, SessionMock>,
    session_gets: Vec<String>,
    metadata_writes: Vec<(String, Value)>,
    update_fail: bool,
    patch_status: Option<Status>,
    raw_session: bool,
    plain_session: bool,
    plain_rpc: bool,
    stall_rpc_body: Option<(String, Arc<Notify>, Arc<Notify>)>,
    hide_project_doc: bool,
    on_config_read: Option<Arc<dyn Fn() + Send + Sync>>,
    on_rpc: Option<Arc<dyn Fn(&str, &str) + Send + Sync>>,
    hang_rpc: Option<(String, Arc<Notify>, Arc<Notify>)>,
}

async fn mock_native_handler(State(state): State<Arc<Mutex<MockNative>>>, req: Request) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let body_bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024).await.unwrap_or_default();
    let body: Value = serde_json::from_slice(&body_bytes).unwrap_or(Value::Null);

    if method == Method::GET && path == "/api/config" {
        let on_cfg = state.lock().unwrap().on_config_read.clone();
        if let Some(cb) = on_cfg {
            cb();
        }
        let g = state.lock().unwrap();
        let mut docs = vec![json!({ "type": "directory", "path": g.global_dir })];
        if let Ok(text) = fs::read_to_string(&g.global_file)
            && let Ok(info) = serde_json::from_str::<Value>(&text)
        {
            docs.push(json!({ "type": "document", "path": g.global_file, "info": info }));
        }
        if !g.hide_project_doc
            && let Ok(text) = fs::read_to_string(&g.project_file)
            && let Ok(info) = serde_json::from_str::<Value>(&text)
        {
            docs.push(json!({ "type": "document", "path": g.project_file, "info": info }));
        }
        return Json(Value::Array(docs)).into_response();
    }
    if method == Method::GET && path == "/api/plugin" {
        let rt = state.lock().unwrap().runtime.clone();
        return Json(json!({ "data": rt })).into_response();
    }
    if method == Method::GET && path == "/api/location" {
        let dir = state.lock().unwrap().project_dir.clone();
        return Json(json!({ "directory": dir, "project": { "id": "prj_int", "directory": dir, "canonical": dir } }))
            .into_response();
    }
    if method == Method::GET && path == "/api/worktree" {
        let dir = state.lock().unwrap().project_dir.clone();
        return Json(json!([{ "directory": dir }])).into_response();
    }
    if method == Method::POST && path == "/api/worktree/refresh" {
        return Status::NO_CONTENT.into_response();
    }
    if method == Method::GET
        && let Some(sid) = path.strip_prefix("/api/session/")
    {
        let (sess, raw_session, plain_session) = {
            let mut g = state.lock().unwrap();
            g.session_gets.push(sid.to_owned());
            (g.sessions.get(sid).cloned(), g.raw_session, g.plain_session)
        };
        let Some(sess) = sess else {
            return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": sid })))
                .into_response();
        };
        if sess.missing {
            return (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": sid })))
                .into_response();
        }
        let mut loc = json!({ "directory": sess.directory });
        if let Some(ws) = sess.workspace_id {
            loc["workspaceID"] = Value::String(ws);
        }
        let inner = json!({
            "id": sess.id,
            "location": loc,
            "metadata": sess.metadata,
        });
        let payload = if raw_session { inner } else { json!({ "data": inner }) };
        if plain_session {
            return (Status::OK, [(header::CONTENT_TYPE, "text/plain")], payload.to_string()).into_response();
        }
        return Json(payload).into_response();
    }
    if method == Method::PATCH
        && let Some(sid) = path.strip_prefix("/api/session/")
    {
        let mut g = state.lock().unwrap();
        if g.update_fail {
            return (Status::INTERNAL_SERVER_ERROR, Json(json!({ "error": SECRET }))).into_response();
        }
        let meta = body.get("metadata").cloned().unwrap_or(json!({}));
        g.metadata_writes.push((sid.to_owned(), meta.clone()));
        if let Some(s) = g.sessions.get_mut(sid) {
            s.metadata = meta;
        }
        return g.patch_status.unwrap_or(Status::NO_CONTENT).into_response();
    }
    if method == Method::POST
        && let Some(rest) = path.strip_prefix("/api/rpc/")
        && let Some((rpc_id, rpc_method)) = rest.split_once('/')
    {
        let (hook, hang, stall_body) = {
            let mut g = state.lock().unwrap();
            g.rpc_calls.push((rpc_id.to_owned(), rpc_method.to_owned(), body.clone()));
            let hang = g
                .hang_rpc
                .as_ref()
                .filter(|(m, _, _)| m == rpc_method)
                .map(|(_, entered, release)| (entered.clone(), release.clone()));
            let stall_body = g
                .stall_rpc_body
                .as_ref()
                .filter(|(m, _, _)| m == rpc_method)
                .map(|(_, entered, release)| (entered.clone(), release.clone()));
            (g.on_rpc.clone(), hang, stall_body)
        };
        if let Some((entered, release)) = stall_body {
            entered.notify_one();
            let stream = futures_util::stream::once(async move {
                release.notified().await;
                Ok::<axum::body::Bytes, std::io::Error>(axum::body::Bytes::from_static(b"{}"))
            });
            return (Status::OK, [(header::CONTENT_TYPE, "application/json")], axum::body::Body::from_stream(stream))
                .into_response();
        }
        if let Some((entered, release)) = hang {
            entered.notify_one();
            release.notified().await;
        }
        if let Some(hook) = hook {
            hook(rpc_id, rpc_method);
        }
        let g = state.lock().unwrap();
        if let Some((status, val)) = g.rpc_outputs.get(&(rpc_id.to_owned(), rpc_method.to_owned())) {
            if g.plain_rpc {
                return (*status, [(header::CONTENT_TYPE, "text/plain")], val.to_string()).into_response();
            }
            return (*status, Json(val.clone())).into_response();
        }
        let default = match rpc_method {
            "status" => json!({ "output": ok_status("fixture", "native") }),
            "hosts" => json!({ "output": { "offers": [ok_offer()] } }),
            "attachHost" => json!({ "output": { "outcome": "attached" } }),
            "detachHost" => json!({ "output": { "outcome": "detached" } }),
            "installHost" => json!({ "output": { "outcome": "installed", "detail": "Installed add-on" } }),
            "bindingRead" => json!({
                "output": {
                    "state": "attached",
                    "authority": binding_authority(),
                    "binding": { "offerID": "offer_fixture", "label": "Blender window" }
                }
            }),
            _ => json!({ "output": {} }),
        };
        if g.plain_rpc {
            return (Status::OK, [(header::CONTENT_TYPE, "text/plain")], default.to_string()).into_response();
        }
        return Json(default).into_response();
    }
    Status::NOT_FOUND.into_response()
}

struct Harness {
    _tmp: TempDir,
    root: PathBuf,
    project_dir: PathBuf,
    global_file: PathBuf,
    project_file: PathBuf,
    ws_id: Uuid,
    app: Shared,
    mock: Arc<Mutex<MockNative>>,
    base: String,
    client: Client,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Harness {
    async fn new() -> Self {
        let tmp = TempDir(crate::shared::test_dir("integrations-http"));
        let root = dunce::canonicalize(&tmp.0).unwrap();
        let data = root.join("data");
        let global_dir = root.join("global");
        let project_dir = root.join("project");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&global_dir).unwrap();
        fs::create_dir_all(project_dir.join(".opencode")).unwrap();
        let global_file = global_dir.join("opencode.jsonc");
        let project_file = project_dir.join(".opencode").join("opencode.jsonc");

        let mut sessions = HashMap::new();
        sessions.insert(
            "ses_1".into(),
            SessionMock {
                id: "ses_1".into(),
                directory: project_dir.to_string_lossy().into_owned(),
                workspace_id: None,
                metadata: json!({ "codenomad.other": "keep", "nested": { "ok": true } }),
                missing: false,
            },
        );
        let mock = Arc::new(Mutex::new(MockNative {
            global_dir,
            project_dir: project_dir.clone(),
            global_file: global_file.clone(),
            project_file: project_file.clone(),
            runtime: Vec::new(),
            rpc_outputs: HashMap::new(),
            rpc_calls: Vec::new(),
            sessions,
            session_gets: Vec::new(),
            metadata_writes: Vec::new(),
            update_fail: false,
            patch_status: None,
            raw_session: false,
            plain_session: false,
            plain_rpc: false,
            stall_rpc_body: None,
            hide_project_doc: false,
            on_config_read: None,
            on_rpc: None,
            hang_rpc: None,
        }));

        let native_router = Router::new().fallback(any(mock_native_handler)).with_state(mock.clone());
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_addr = native_listener.local_addr().unwrap();
        let native_task = tokio::spawn(async move { axum::serve(native_listener, native_router).await.unwrap() });

        let auth = auth::Auth::new(auth::Settings {
            username: auth::DEFAULT_USERNAME.into(),
            password: Some("test-pass".into()),
            file: None,
            cookie: auth::DEFAULT_COOKIE.into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(3600),
            absolute: Duration::from_secs(7200),
        })
        .unwrap();
        let settings = settings::Settings::new(settings::document::Location::resolve(&data.to_string_lossy()));
        let (tx, _rx) = tokio::sync::mpsc::channel(8);
        let app = Arc::new(App::new(
            auth,
            0,
            data,
            root.clone(),
            false,
            settings,
            json!({}),
            Native::test_connection(native_addr),
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ));
        let ws_id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: ws_id,
            request_id: None,
            path: project_dir.clone(),
            name: Some("test".into()),
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: "opencode".into(),
            created_at: crate::now(),
            updated_at: crate::now(),
            location: json!({ "directory": project_dir }),
            temporary: None,
        });

        let router = super::routes().with_state(app.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        Self {
            _tmp: tmp,
            root,
            project_dir,
            global_file,
            project_file,
            ws_id,
            app,
            mock,
            base: format!("http://{addr}"),
            client: Client::builder().no_proxy().build().unwrap(),
            tasks: vec![native_task, server_task],
        }
    }

    fn dir(&self) -> String {
        self.project_dir.to_string_lossy().into_owned()
    }

    fn url(&self, suffix: &str) -> String {
        format!("{}/api/workspaces/{}/integrations{suffix}", self.base, self.ws_id)
    }

    async fn seed_loaded_fixture(&self) {
        self.app
            .integration_catalog
            .seed_for_test(IntegrationCatalog { integrations: vec![entry("fixture", "native"), entry("mail", "api")] })
            .await;
        fs::write(&self.global_file, r#"{"plugins":["@neuralnomads/opencode-fixture@0.1.0"]}"#).unwrap();
        self.mock.lock().unwrap().runtime = vec![json!({
            "id": "neuralnomads.fixture",
            "features": { "rpc": true },
            "source": { "type": "package", "target": "@neuralnomads/opencode-fixture@0.1.0", "version": "0.1.0" },
            "state": { "status": "active" }
        })];
    }
}
