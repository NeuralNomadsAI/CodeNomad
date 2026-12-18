//! Focused parity tests for `#1856` session-list proxy hardening (`session-list-proxy.ts`):
//! - bracket-only `GET /api/session?location[directory]=...` 400 rejection
//! - cold-cache & warm-cache live Git enforcement on non-root lists, cursors, and project narrowing
//! - `cn_sl_` HMAC continuation handles, multi-page `project=global` / `project=<owned>` / mixed
//!   filtering, cross-workspace 403 fencing, and malformed/error response sanitization.

use super::TEST_GIT_AVAILABLE;
use crate::{auth::Principal, opencode::Native};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[path = "session_list_tests/admission_and_git_loss.rs"]
mod admission_and_git_loss;
#[path = "session_list_tests/continuations_and_sanitization.rs"]
mod continuations_and_sanitization;
#[path = "session_list_tests/host_git_probe.rs"]
mod host_git_probe;

struct MockNative {
    root: PathBuf,
    linked: PathBuf,
    foreign: PathBuf,
    project_id: String,
    session_list_queries: Mutex<Vec<String>>,
    project_list_requests: std::sync::atomic::AtomicUsize,
}

async fn git_run(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn enc(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn cursor(payload: Value) -> String {
    URL_SAFE_NO_PAD.encode(payload.to_string())
}

async fn fake_opencode(State(state): State<Arc<MockNative>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or("").to_owned();
    let mode = request.headers().get("x-test-session-pages").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let root = state.root.to_string_lossy().into_owned();
    let linked = state.linked.to_string_lossy().into_owned();
    let foreign = state.foreign.to_string_lossy().into_owned();
    match (request.method().clone(), path.as_str()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| root.clone());
            Json(json!({
                "directory": requested,
                "project": {"id": state.project_id, "directory": state.root, "canonical": state.root}
            }))
            .into_response()
        }
        (Method::GET, "/api/project") => {
            state.project_list_requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Json(json!([
                {"id": "global", "directory": state.root, "canonical": state.root, "sandboxes": []},
                {"id": state.project_id, "directory": state.root, "canonical": state.root, "sandboxes": [state.linked]},
                {"id": "proj_foreign", "directory": state.foreign, "canonical": state.foreign, "sandboxes": []}
            ]))
            .into_response()
        }
        (Method::GET, "/api/worktree") => {
            Json(json!([{"directory": state.root}, {"directory": state.linked}])).into_response()
        }
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session") => {
            state.session_list_queries.lock().unwrap().push(query.clone());
            match mode.as_deref() {
                Some("text") => ([(header::CONTENT_TYPE, "text/plain")], "not json").into_response(),
                Some("malformed") => ([(header::CONTENT_TYPE, "application/json")], "{broken").into_response(),
                Some("array") => Json(json!([])).into_response(),
                Some("no-cursor") => Json(json!({"data": []})).into_response(),
                Some("bad-cursor") => Json(json!({"data": [], "cursor": {"next": "not-a-cursor"}})).into_response(),
                Some("error") => {
                    (Status::INTERNAL_SERVER_ERROR, Json(json!({"error": "internal secret"}))).into_response()
                }
                Some("native-error") => (
                    Status::BAD_REQUEST,
                    Json(json!({"_tag": "InvalidCursorError", "message": "raw upstream details"})),
                )
                    .into_response(),
                Some("unauthorized-error") => {
                    (Status::UNAUTHORIZED, Json(json!({"_tag": "UnauthorizedError", "message": "raw auth secret"})))
                        .into_response()
                }
                Some("pages") => {
                    let parsed = reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{query}")).unwrap();
                    let cur = parsed.query_pairs().find(|(k, _)| k == "cursor").map(|(_, v)| v.into_owned());
                    let proj = parsed.query_pairs().find(|(k, _)| k == "project").map(|(_, v)| v.into_owned());
                    let dir = parsed.query_pairs().find(|(k, _)| k == "directory").map(|(_, v)| v.into_owned());

                    let dir_page2_cursor = cursor(json!({
                        "directory": root,
                        "anchor": {"id": "ses_owned_global_1", "time": 1, "direction": "next"}
                    }));
                    let dir_terminal_cursor = cursor(json!({
                        "directory": root,
                        "anchor": {"id": "ses_owned_global_2", "time": 2, "direction": "next"}
                    }));
                    let dir_prev_cursor = cursor(json!({
                        "directory": root,
                        "anchor": {"id": "ses_owned_global_2", "time": 2, "direction": "previous"}
                    }));
                    let proj_page2_cursor = cursor(json!({
                        "project": state.project_id,
                        "anchor": {"id": "ses_foreign_clone_1", "time": 1, "direction": "next"}
                    }));
                    let proj_prev_cursor = cursor(json!({
                        "project": state.project_id,
                        "anchor": {"id": "ses_owned_project_2", "time": 2, "direction": "previous"}
                    }));

                    if cur.as_deref() == Some(dir_page2_cursor.as_str()) {
                        return Json(json!({
                            "data": [
                                {"id": "ses_owned_global_2", "projectID": "global", "location": {"directory": root}},
                                {"id": "ses_owned_project_2", "projectID": state.project_id, "location": {"directory": root}}
                            ],
                            "cursor": {"previous": dir_prev_cursor, "next": dir_terminal_cursor}
                        }))
                        .into_response();
                    }
                    if cur.as_deref() == Some(dir_terminal_cursor.as_str()) {
                        return Json(json!({
                            "data": [],
                            "cursor": {"previous": null, "next": null}
                        }))
                        .into_response();
                    }
                    if cur.as_deref() == Some(proj_page2_cursor.as_str()) {
                        return Json(json!({
                            "data": [
                                {"id": "ses_owned_project_2", "projectID": state.project_id, "location": {"directory": linked}},
                                {"id": "ses_foreign_clone_2", "projectID": state.project_id, "location": {"directory": foreign}}
                            ],
                            "cursor": {"previous": proj_prev_cursor, "next": null}
                        }))
                        .into_response();
                    }
                    if cur.as_deref() == Some(proj_prev_cursor.as_str()) {
                        return Json(json!({
                            "data": [
                                {"id": "ses_foreign_clone_only", "projectID": state.project_id, "location": {"directory": foreign}}
                            ],
                            "cursor": {"previous": proj_prev_cursor, "next": null}
                        }))
                        .into_response();
                    }
                    if proj.as_deref() == Some(state.project_id.as_str()) {
                        return Json(json!({
                            "data": [
                                {"id": "ses_owned_project_1", "projectID": state.project_id, "location": {"directory": root}},
                                {"id": "ses_owned_wt_1", "projectID": state.project_id, "location": {"directory": linked}},
                                {"id": "ses_foreign_clone_1", "projectID": state.project_id, "location": {"directory": foreign}}
                            ],
                            "cursor": {"previous": null, "next": proj_page2_cursor}
                        }))
                        .into_response();
                    }
                    if proj.as_deref() == Some("global") && dir.as_deref() == Some(root.as_str()) {
                        return Json(json!({
                            "data": [
                                {"id": "ses_owned_global_1", "projectID": "global", "location": {"directory": root}},
                                {"id": "ses_owned_project_1", "projectID": state.project_id, "location": {"directory": root}},
                                {"id": "ses_foreign_global_1", "projectID": "global", "location": {"directory": foreign}}
                            ],
                            "cursor": {"previous": null, "next": dir_page2_cursor}
                        }))
                        .into_response();
                    }
                    Json(json!({
                        "data": [
                            {"id": "ses_owned_global_1", "projectID": "global", "location": {"directory": root}},
                            {"id": "ses_owned_project_1", "projectID": state.project_id, "location": {"directory": root}}
                        ],
                        "cursor": {"previous": null, "next": dir_page2_cursor}
                    }))
                    .into_response()
                }
                _ => Json(json!({
                    "data": [],
                    "cursor": {"previous": null, "next": null},
                    "seenQuery": query
                }))
                .into_response(),
            }
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Harness {
    _dir: TempDir,
    root: PathBuf,
    linked: PathBuf,
    foreign: PathBuf,
    app: crate::Shared,
    ws: crate::Workspace,
    other_ws: crate::Workspace,
    mock: Arc<MockNative>,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.http.abort();
    }
}

impl Harness {
    async fn new(label: &str) -> Self {
        let dir = TempDir(crate::shared::test_dir(label));
        let root = dir.0.join("repo");
        let linked = dir.0.join("repo-wt");
        let foreign = dir.0.join("other");
        let data = dir.0.join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        git_run(&root, &["init", "-b", "main"]).await;
        git_run(&root, &["config", "user.name", "Test"]).await;
        git_run(&root, &["config", "user.email", "test@example.com"]).await;
        std::fs::write(root.join("README.md"), "hello\n").unwrap();
        git_run(&root, &["add", "README.md"]).await;
        git_run(&root, &["commit", "-m", "init"]).await;
        git_run(&root, &["worktree", "add", "-b", "wt", linked.to_str().unwrap()]).await;

        let root = dunce::canonicalize(&root).unwrap();
        let linked = dunce::canonicalize(&linked).unwrap();
        let foreign = dunce::canonicalize(&foreign).unwrap();
        let mock = Arc::new(MockNative {
            root: root.clone(),
            linked: linked.clone(),
            foreign: foreign.clone(),
            project_id: "proj_owned".into(),
            session_list_queries: Mutex::new(Vec::new()),
            project_list_requests: std::sync::atomic::AtomicUsize::new(0),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = Router::new().fallback(any(fake_opencode)).with_state(Arc::clone(&mock));
        let http = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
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
            data.join("config.yaml").to_str().unwrap(),
        ));
        let app = Arc::new(crate::App::new(
            auth,
            0,
            data,
            dunce::canonicalize(&dir.0).unwrap(),
            true,
            settings,
            json!({}),
            Native::test_connection(addr),
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        let ws = crate::Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::from("opencode"),
            binary_label: "opencode".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            location: json!({"directory": root}),
            temporary: None,
        };
        let other_id = Uuid::new_v4();
        let other_ws = crate::Workspace {
            id: other_id,
            request_id: None,
            path: foreign.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{other_id}/instance"),
            binary_id: PathBuf::from("opencode"),
            binary_label: "opencode".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            location: json!({"directory": foreign}),
            temporary: None,
        };
        {
            let mut inner = app.inner.lock().unwrap();
            inner.workspaces.push(ws.clone());
            inner.workspaces.push(other_ws.clone());
        }
        Self { _dir: dir, root, linked, foreign, app, ws, other_ws, mock, http }
    }

    async fn get_for(
        &self,
        ws: &crate::Workspace,
        suffix: &str,
        git_available: bool,
        pages_mode: Option<&str>,
    ) -> (Status, HeaderMap, Value) {
        let mut builder = Request::builder().method(Method::GET).uri(format!("{}{suffix}", ws.proxy_path));
        if let Some(mode) = pages_mode {
            builder = builder.header("x-test-session-pages", mode);
        }
        let mut req = builder.body(Body::empty()).unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        let res =
            TEST_GIT_AVAILABLE.scope(Some(git_available), super::super::relay(State(self.app.clone()), req)).await;
        let response = match res {
            Ok(resp) => resp,
            Err(err) => err.into_response(),
        };
        let status = response.status();
        let headers = response.headers().clone();
        let body = axum::body::to_bytes(response.into_body(), 128 * 1024).await.unwrap();
        let value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status, headers, value)
    }

    async fn get(&self, suffix: &str, git_available: bool) -> (Status, Value) {
        let (status, _, value) = self.get_for(&self.ws, suffix, git_available, None).await;
        (status, value)
    }

    fn last_query(&self) -> Option<String> {
        self.mock.session_list_queries.lock().unwrap().last().cloned()
    }

    fn query_count(&self) -> usize {
        self.mock.session_list_queries.lock().unwrap().len()
    }

    fn project_request_count(&self) -> usize {
        self.mock.project_list_requests.load(std::sync::atomic::Ordering::SeqCst)
    }
}

fn is_cn_sl_handle(value: &str) -> bool {
    value.strip_prefix("cn_sl_").is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn row_ids(body: &Value) -> Vec<&str> {
    body["data"].as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap()).collect()
}
