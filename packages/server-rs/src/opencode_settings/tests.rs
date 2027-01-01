mod config_and_panel;
mod contracts_and_auth;
mod image_settings;
mod websearch_settings;

use std::{
    fs,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    extract::{Request, State},
    http::StatusCode as Status,
    middleware::from_fn_with_state,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{App, Shared, Workspace, auth, files, opencode::Native, settings, subagent_depth::jsonc};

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

fn parse_jsonc_file(path: &PathBuf) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let parsed = jsonc::parse(&jsonc::utf16(trimmed), true).0?;
    serde_json::from_str(&jsonc::string(&jsonc::stringify(&parsed, None))).ok()
}

struct NativeMock {
    global_dir: PathBuf,
    global_file: PathBuf,
    lower_file: PathBuf,
    ancestor_file: PathBuf,
    project_file: PathBuf,
    include_lower: bool,
    include_ancestor: bool,
    stale_global: Option<Value>,
    stale_project: Option<Value>,
    schema: Value,
    model_status: Status,
    model_reads: usize,
    config_reads: usize,
    plugin_reads: usize,
    plugin_unavailable: bool,
    /// Optional hook triggered when `/api/model` is called (e.g. close workspace to simulate stale connection).
    on_model: Option<Box<dyn FnMut() + Send>>,
    /// Optional hook triggered on the N-th `/api/config` call (1-based).
    on_config: Option<(usize, Box<dyn FnMut(&mut NativeMock) + Send>)>,
    panel: Option<PanelLocations>,
}

struct PanelLocations {
    root: PathBuf,
    linked: PathBuf,
    session: Value,
    agent_reads: usize,
    move_on_agent: Option<Value>,
}

fn contract_with(experimental: Value) -> Value {
    json!({
        "components": {
            "schemas": {
                "Config.InfoEncoded": {
                    "properties": {
                        "experimental": {
                            "properties": experimental
                        }
                    }
                }
            }
        }
    })
}

fn both_capabilities() -> Value {
    json!({
        "image_generate": { "anyOf": [] },
        "media_blob": { "type": "boolean" }
    })
}

async fn fake_native(State(mock): State<Arc<Mutex<NativeMock>>>, req: Request) -> Response {
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or_default().to_owned();
    let mut g = mock.lock().unwrap();

    let url = reqwest::Url::parse(&format!("http://127.0.0.1/?{query}")).unwrap();
    let directory = url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned());
    let in_linked = g.panel.as_ref().is_some_and(|p| directory.as_deref() == p.linked.to_str());
    if let Some(panel) = g.panel.as_mut() {
        let body = match path.as_str() {
            "/api/session/ses_images" => json!({"data":{"id":"ses_images","location":panel.session}}),
            "/api/location" => json!({
                "directory": directory.as_deref().unwrap_or_else(|| panel.root.to_str().unwrap()),
                "project": {"id":"project_gallery","directory":panel.root,"canonical":panel.root}
            }),
            "/api/worktree" => json!([{"directory":panel.root},{"directory":panel.linked}]),
            "/api/worktree/refresh" => return Status::NO_CONTENT.into_response(),
            "/api/rpc/neuralnomads.fixture/viewportState" if in_linked => {
                json!({"output":{"status":"ready"}})
            }
            "/api/rpc/neuralnomads.fixture/viewportFrame" if in_linked => {
                json!({"output":{"status":"ready","width":1,"height":1,"data_base64":"AQID"}})
            }
            "/api/agent" => {
                panel.agent_reads += 1;
                if let Some(location) = panel.move_on_agent.take() {
                    panel.session = location;
                }
                json!({"data": if in_linked {
                    vec![json!({"id":"design","system":"codenomad-design-content: 4\n"})]
                } else {
                    vec![]
                }})
            }
            _ => Value::Null,
        };
        if !body.is_null() {
            return Json(body).into_response();
        }
    }

    if path == "/api/config" {
        g.config_reads += 1;
        let read_no = g.config_reads;
        if let Some((target_no, _)) = &g.on_config
            && *target_no == read_no
            && let Some((_, mut hook)) = g.on_config.take()
        {
            hook(&mut g);
        }
        let mut entries = vec![json!({ "type": "directory", "path": g.global_dir.to_string_lossy() })];
        if g.include_lower
            && let Some(info) = parse_jsonc_file(&g.lower_file)
        {
            entries.push(json!({ "type": "document", "path": g.lower_file.to_string_lossy(), "info": info }));
        }
        if let Some(stale) = g.stale_global.clone() {
            entries.push(json!({ "type": "document", "path": g.global_file.to_string_lossy(), "info": stale }));
        } else if let Some(info) = parse_jsonc_file(&g.global_file) {
            entries.push(json!({ "type": "document", "path": g.global_file.to_string_lossy(), "info": info }));
        }
        if g.include_ancestor
            && let Some(info) = parse_jsonc_file(&g.ancestor_file)
        {
            entries.push(json!({ "type": "document", "path": g.ancestor_file.to_string_lossy(), "info": info }));
        }
        let project_file = match &g.panel {
            Some(p) if in_linked => p.linked.join("opencode.jsonc"),
            _ => g.project_file.clone(),
        };
        if let Some(info) = g.stale_project.clone().or_else(|| parse_jsonc_file(&project_file)) {
            entries.push(json!({ "type": "document", "path": project_file, "info": info }));
        }
        return Json(Value::Array(entries)).into_response();
    }

    if path == "/api/plugin" {
        g.plugin_reads += 1;
        return if g.plugin_unavailable {
            Status::SERVICE_UNAVAILABLE.into_response()
        } else {
            Json(json!({ "data": [] })).into_response()
        };
    }

    if path == "/openapi.json" {
        return Json(contract_with(g.schema.clone())).into_response();
    }

    if path == "/api/model" {
        g.model_reads += 1;
        if let Some(mut hook) = g.on_model.take() {
            hook();
        }
        assert!(url.query_pairs().any(|(k, v)| k == "types" && v == "image"));
        if g.model_status != Status::OK {
            return (g.model_status, "unavailable").into_response();
        }
        if g.panel.is_some() && !in_linked {
            return Json(json!({"data":[]})).into_response();
        }
        return Json(json!({
            "data": [
                { "providerID": "openai", "id": "gpt-image-2", "name": "GPT Image 2" },
                { "providerID": "google", "id": "imagen" },
                { "bad": true }
            ]
        }))
        .into_response();
    }

    (Status::NOT_FOUND, Json(json!({ "error": "unexpected native path", "path": path }))).into_response()
}

fn encode_q(raw: &str) -> String {
    percent_encoding::utf8_percent_encode(raw, percent_encoding::NON_ALPHANUMERIC).to_string()
}

struct Harness {
    _dir: TempDir,
    global_file: PathBuf,
    lower_file: PathBuf,
    ancestor_file: PathBuf,
    project_dir: PathBuf,
    project_file: PathBuf,
    workspace_id: String,
    app: Shared,
    mock: Arc<Mutex<NativeMock>>,
    native_addr: SocketAddr,
    server_addr: SocketAddr,
    base: String,
    client: reqwest::Client,
    native_task: tokio::task::JoinHandle<()>,
    server_task: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.server_task.abort();
        self.native_task.abort();
    }
}

impl Harness {
    async fn new(with_auth: bool) -> Self {
        Self::new_with_version(with_auth, "").await
    }

    async fn new_with_version(with_auth: bool, version: &str) -> Self {
        let dir = TempDir::new("cn-opencode-settings");
        let root = dir.0.clone();
        let data = root.join("data");
        let global_dir = root.join("global");
        let project_dir = root.join("project");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&global_dir).unwrap();
        fs::create_dir_all(&project_dir).unwrap();

        let global_file = global_dir.join("opencode.jsonc");
        let lower_file = global_dir.join("opencode.json");
        let ancestor_file = root.join("opencode.json");
        let project_file = project_dir.join("opencode.jsonc");

        let mock = Arc::new(Mutex::new(NativeMock {
            global_dir: global_dir.clone(),
            global_file: global_file.clone(),
            lower_file: lower_file.clone(),
            ancestor_file: ancestor_file.clone(),
            project_file: project_file.clone(),
            include_lower: false,
            include_ancestor: false,
            stale_global: None,
            stale_project: None,
            schema: both_capabilities(),
            model_status: Status::OK,
            model_reads: 0,
            config_reads: 0,
            plugin_reads: 0,
            plugin_unavailable: false,
            on_model: None,
            on_config: None,
            panel: None,
        }));

        let native_router = Router::new().fallback(any(fake_native)).with_state(mock.clone());
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_addr = native_listener.local_addr().unwrap();
        let native_task = tokio::spawn(async move {
            axum::serve(native_listener, native_router).await.unwrap();
        });

        let auth_mgr = auth::Auth::new(auth::Settings {
            username: "codenomad".into(),
            password: Some("test-secret".into()),
            file: None,
            cookie: "cn_test".into(),
            token: false,
            managed_local: false,
            skip: !with_auth,
            idle: Duration::from_secs(600),
            absolute: Duration::from_secs(3600),
        })
        .unwrap();
        let remote_origin = "https://192.168.1.30:4443".to_owned();
        let devices = Some(auth::devices::open_for_test(&data, remote_origin.clone(), vec![remote_origin]));
        let (watch_tx, _watch_rx) = tokio::sync::mpsc::channel(8);
        let settings_mgr =
            settings::Settings::new(settings::document::Location::resolve(data.join("config.yaml").to_str().unwrap()));
        let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_listener.local_addr().unwrap();
        let app = Arc::new(App::new(
            auth_mgr,
            server_addr.port(),
            data,
            root.clone(),
            true,
            settings_mgr,
            json!({}),
            Native::test_connection_with_identity(native_addr, 0, version),
            "opencode".into(),
            devices,
            files::watch::Watches::new(watch_tx),
        ));

        let workspace_uuid = Uuid::new_v4();
        let workspace_id = workspace_uuid.to_string();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: workspace_uuid,
            request_id: None,
            path: project_dir.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{workspace_id}/instance"),
            binary_id: PathBuf::from("opencode"),
            binary_label: "opencode".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            location: json!({ "directory": project_dir.to_string_lossy() }),
            temporary: None,
        });

        let router = if with_auth {
            super::routes().layer(from_fn_with_state(app.clone(), auth::admit)).with_state(app.clone())
        } else {
            super::routes()
                .merge(crate::extensions::scripts::routes())
                .merge(settings::routes())
                .layer(Extension(auth::Principal(CancellationToken::new())))
                .with_state(app.clone())
        };
        let server_task = tokio::spawn(async move {
            axum::serve(server_listener, router).await.unwrap();
        });

        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        Self {
            _dir: dir,
            global_file,
            lower_file,
            ancestor_file,
            project_dir,
            project_file,
            workspace_id,
            app,
            mock,
            native_addr,
            server_addr,
            base: format!("http://{server_addr}"),
            client,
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

    fn project_str(&self) -> String {
        self.project_dir.to_string_lossy().into_owned()
    }
}
