//! Tests for MCP/plugin control routes, prompt dispatch gates, and `POST /api/session/:id/shell`.
mod instruction_entry_tests;
mod mcp_plugin_tests;
mod prompt_dispatch_tests;
mod prompt_relay_dedup_tests;
mod session_shell_tests;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    App, Shared, Workspace,
    auth::{Principal, devices},
    opencode::Native,
};

#[derive(Clone, Debug)]
struct RecordedCall {
    method: String,
    path: String,
    query: Option<String>,
    dir_header: Option<String>,
    content_type: Option<String>,
    body: Vec<u8>,
}

struct FakeNative {
    root: PathBuf,
    root_sub: PathBuf,
    linked: PathBuf,
    foreign: PathBuf,
    calls: Mutex<Vec<RecordedCall>>,
    fail_environment: Mutex<bool>,
    worktree_status: Mutex<Status>,
    worktree_refreshes: std::sync::atomic::AtomicUsize,
    session_reads: std::sync::atomic::AtomicUsize,
    location_reads: std::sync::atomic::AtomicUsize,
    memory_deletes: std::sync::atomic::AtomicUsize,
    memory_puts: std::sync::atomic::AtomicUsize,
    /// The memory entry's writes, in the order OpenCode applied them.
    memory_writes: Mutex<Vec<Method>>,
    guide_puts: std::sync::atomic::AtomicUsize,
    fail_memory_delete: std::sync::atomic::AtomicBool,
    linked_registered: std::sync::atomic::AtomicBool,
    upstream_error: Mutex<Option<(Status, Value)>>,
    fail_next_session_read: std::sync::atomic::AtomicBool,
    stall_route: Mutex<Option<(String, Arc<tokio::sync::Notify>, Arc<tokio::sync::Notify>)>>,
}

async fn git_fixture(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

async fn fake_native(State(f): State<Arc<FakeNative>>, request: Request) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let dir_header = request.headers().get("x-opencode-directory").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let content_type = request.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let body = axum::body::to_bytes(request.into_body(), 512 * 1024).await.unwrap().to_vec();
    let ok = |v: Value| Json(v).into_response();
    let stall = f.stall_route.lock().unwrap().clone();
    if let Some((target_path, entered, release)) = stall
        && target_path == path
    {
        entered.notify_one();
        release.notified().await;
    }

    match (method.clone(), path.as_str()) {
        (Method::GET, "/api/location") => {
            f.location_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ok(json!({
                "directory": f.root,
                "project": {"id": "project_shell_proxy", "directory": f.root, "canonical": f.root}
            }))
        }
        (Method::GET, "/api/worktree") => {
            let status = *f.worktree_status.lock().unwrap();
            if status == Status::OK {
                let mut entries = vec![json!({"directory": f.root})];
                if f.linked_registered.load(std::sync::atomic::Ordering::Relaxed) {
                    entries.push(json!({"directory": f.linked}));
                }
                ok(json!(entries))
            } else {
                status.into_response()
            }
        }
        (Method::POST, "/api/worktree/refresh") => {
            f.worktree_refreshes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, p) if p.starts_with("/api/session/") => {
            f.session_reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if f.fail_next_session_read.swap(false, std::sync::atomic::Ordering::Relaxed) {
                return Status::SERVICE_UNAVAILABLE.into_response();
            }
            let id = p.trim_start_matches("/api/session/");
            let session = |dir: &Path, extra_meta: Option<Value>, title: &str| {
                let mut data = json!({
                    "id": id,
                    "projectID": "project_shell_proxy",
                    "location": {"directory": dir},
                    "model": {"providerID": "openai", "id": "gpt-5"},
                    "title": title,
                    "time": {"created": 1, "busy": 2}
                });
                if let Some(meta) = extra_meta {
                    data["metadata"] = meta;
                }
                ok(json!({"data": data}))
            };
            match id {
                "ses_shell_owned" => session(&f.root, None, id),
                "ses_shell_sub" => session(&f.root_sub, None, id),
                "ses_shell_linked" => session(&f.linked, None, id),
                "ses_shell_foreign" => session(&f.foreign, None, id),
                "ses_shell_carrier_marker" => session(&f.root, Some(json!({"codenomad.schedule-carrier": true})), id),
                "ses_shell_carrier_rpc" => session(&f.root, None, "Mission schedule carrier"),
                "ses_cn_schedule_1" => session(&f.root, None, id),
                _ => (
                    Status::NOT_FOUND,
                    Json(json!({"_tag": "SessionNotFoundError", "sessionID": id, "message": "Session not found"})),
                )
                    .into_response(),
            }
        }
        (Method::PUT, p) if p.starts_with("/api/session/") && p.ends_with("/environment") => {
            f.calls.lock().unwrap().push(RecordedCall {
                method: method.to_string(),
                path,
                query,
                dir_header,
                content_type,
                body,
            });
            if *f.fail_environment.lock().unwrap() {
                Status::INTERNAL_SERVER_ERROR.into_response()
            } else {
                Status::NO_CONTENT.into_response()
            }
        }
        (Method::PUT, p) if p.ends_with("/instructions/entries/codenomad.session-placement") => {
            f.calls.lock().unwrap().push(RecordedCall {
                method: method.to_string(),
                path,
                query,
                dir_header,
                content_type,
                body,
            });
            Status::NO_CONTENT.into_response()
        }
        (Method::DELETE, p) if p.ends_with("/instructions/entries/codenomad.memory") => {
            f.memory_deletes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            f.memory_writes.lock().unwrap().push(method);
            if f.fail_memory_delete.load(std::sync::atomic::Ordering::Relaxed) {
                Status::INTERNAL_SERVER_ERROR.into_response()
            } else {
                Status::NO_CONTENT.into_response()
            }
        }
        (Method::PUT, p) if p.ends_with("/instructions/entries/codenomad.memory") => {
            f.memory_puts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            f.memory_writes.lock().unwrap().push(method);
            Status::NO_CONTENT.into_response()
        }
        (Method::PUT, p) if p.ends_with("/instructions/entries/codenomad.browser") => {
            f.guide_puts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Status::NO_CONTENT.into_response()
        }
        (Method::GET, "/openapi.json") => {
            let entries = "/api/experimental/session/{sessionID}/instructions/entries";
            let item = json!({"put": {}, "delete": {}});
            ok(json!({"openapi": "3.1.0", "paths": {entries: {"get": {}}, format!("{entries}/{{key}}"): item}}))
        }
        (Method::POST, p)
            if (p.starts_with("/api/session/") && (p.ends_with("/shell") || p.ends_with("/prompt")))
                || (p.starts_with("/api/experimental/mcp/")
                    && (p.ends_with("/connect") || p.ends_with("/disconnect")))
                || matches!(p, "/api/plugin/check" | "/api/plugin/update") =>
        {
            f.calls.lock().unwrap().push(RecordedCall {
                method: method.to_string(),
                path: path.clone(),
                query,
                dir_header,
                content_type,
                body,
            });
            if let Some((status, payload)) = f.upstream_error.lock().unwrap().clone() {
                if p.ends_with("/prompt") {
                    return (status, [("x-codenomad-before-dispatch", "1")], Json(payload)).into_response();
                }
                return (status, Json(payload)).into_response();
            }
            if p.ends_with("/shell") { Status::NO_CONTENT.into_response() } else { ok(json!({"ok": true})) }
        }
        (Method::GET, p) if p.starts_with("/api/integration/mcp_") => {
            f.calls.lock().unwrap().push(RecordedCall {
                method: method.to_string(),
                path: path.clone(),
                query,
                dir_header,
                content_type,
                body,
            });
            ok(json!({
                "location": { "directory": f.root },
                "data": {
                    "id": p.trim_start_matches("/api/integration/"),
                    "name": "org/linear",
                    "methods": [{ "id": p.trim_start_matches("/api/integration/"), "type": "oauth", "label": "org/linear" }],
                    "connections": []
                }
            }))
        }
        (Method::GET | Method::POST, p)
            if p.starts_with("/api/provider")
                || p.starts_with("/api/integration")
                || p.starts_with("/api/credential") =>
        {
            f.calls.lock().unwrap().push(RecordedCall {
                method: method.to_string(),
                path,
                query,
                dir_header,
                content_type,
                body,
            });
            Status::INTERNAL_SERVER_ERROR.into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct Harness {
    dir: PathBuf,
    root: PathBuf,
    root_sub: PathBuf,
    linked: PathBuf,
    foreign: PathBuf,
    native: Arc<FakeNative>,
    app: Shared,
    ws_id: Uuid,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.http.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Harness {
    async fn new(label: &str) -> Self {
        Self::new_with_ingress(label, false).await
    }

    async fn new_with_ingress(label: &str, ingress: bool) -> Self {
        let dir = crate::shared::test_dir(label);
        let root = dir.join("project");
        let linked = dir.join("linked");
        let foreign = dir.join("foreign");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&foreign).unwrap();
        git_fixture(&root, &["init", "--quiet"]).await;
        git_fixture(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "fixture",
            ],
        )
        .await;
        git_fixture(&root, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
        let root = dunce::canonicalize(&root).unwrap();
        let root_sub = root.join("packages").join("app");
        std::fs::create_dir_all(&root_sub).unwrap();
        let root_sub = dunce::canonicalize(&root_sub).unwrap();
        let linked = dunce::canonicalize(&linked).unwrap();
        let foreign = dunce::canonicalize(&foreign).unwrap();

        let native = Arc::new(FakeNative {
            root: root.clone(),
            root_sub: root_sub.clone(),
            linked: linked.clone(),
            foreign: foreign.clone(),
            calls: Mutex::new(Vec::new()),
            fail_environment: Mutex::new(false),
            worktree_status: Mutex::new(Status::OK),
            worktree_refreshes: std::sync::atomic::AtomicUsize::new(0),
            session_reads: std::sync::atomic::AtomicUsize::new(0),
            location_reads: std::sync::atomic::AtomicUsize::new(0),
            memory_deletes: std::sync::atomic::AtomicUsize::new(0),
            memory_puts: std::sync::atomic::AtomicUsize::new(0),
            memory_writes: Mutex::new(Vec::new()),
            guide_puts: std::sync::atomic::AtomicUsize::new(0),
            fail_memory_delete: std::sync::atomic::AtomicBool::new(false),
            linked_registered: std::sync::atomic::AtomicBool::new(true),
            upstream_error: Mutex::new(None),
            fail_next_session_read: std::sync::atomic::AtomicBool::new(false),
            stall_route: Mutex::new(None),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native_conn = Native::test_connection(listener.local_addr().unwrap());
        let state = native.clone();
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(state)).await.unwrap()
        });
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let devices = if ingress {
            devices::open_ingress_for_test(&dir, "https://10.0.0.5:9898".into())
        } else {
            devices::open_for_test(&dir, "https://10.0.0.5:9898".into(), vec!["https://10.0.0.5:9898".into()])
        };
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            false,
            settings,
            Value::Null,
            native_conn,
            PathBuf::new(),
            Some(devices),
            crate::files::watch::Watches::new(tx),
        ));
        let ws_id = Uuid::new_v4();
        let ws = Workspace {
            id: ws_id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws);
        Self { dir, root, root_sub, linked, foreign, native, app, ws_id, http }
    }

    fn post_req(
        &self,
        api_path: &str,
        query: Option<&str>,
        content_type: Option<&str>,
        body: Option<Vec<u8>>,
        location_header: Option<&Path>,
    ) -> Request {
        let mut uri = format!("/workspaces/{}/instance{api_path}", self.ws_id);
        if let Some(q) = query {
            uri.push('?');
            uri.push_str(q);
        }
        let mut builder = Request::builder().method(Method::POST).uri(uri);
        if let Some(ct) = content_type {
            builder = builder.header(header::CONTENT_TYPE, ct);
        }
        if let Some(dir) = location_header {
            let encoded = percent_encoding::utf8_percent_encode(
                &json!({"directory": dir}).to_string(),
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string();
            builder = builder.header("x-codenomad-location", encoded);
        }
        let mut req = builder.body(body.map(Body::from).unwrap_or_else(Body::empty)).unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        req
    }

    fn get_req(&self, api_path: &str, query: Option<&str>, location_header: Option<&Path>) -> Request {
        let mut uri = format!("/workspaces/{}/instance{api_path}", self.ws_id);
        if let Some(q) = query {
            uri.push('?');
            uri.push_str(q);
        }
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        if let Some(dir) = location_header {
            let encoded = percent_encoding::utf8_percent_encode(
                &json!({"directory": dir}).to_string(),
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string();
            builder = builder.header("x-codenomad-location", encoded);
        }
        let mut req = builder.body(Body::empty()).unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        req
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.native.calls.lock().unwrap().clone()
    }

    fn clear_calls(&self) {
        self.native.calls.lock().unwrap().clear();
    }
}

fn enc(path: &Path) -> String {
    percent_encoding::utf8_percent_encode(path.to_string_lossy().as_ref(), percent_encoding::NON_ALPHANUMERIC)
        .to_string()
}
