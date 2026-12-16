//! Focused parity tests for `#1856` session-list proxy hardening (`session-list-proxy.ts`):
//! - bracket-only `GET /api/session?location[directory]=...` 400 rejection
//! - cold-cache & warm-cache live Git enforcement on non-root lists, cursors, and project narrowing
//! - `cn_sl_` HMAC continuation handles, multi-page `project=global` / `project=<owned>` / mixed
//!   filtering, cross-workspace 403 fencing, and malformed/error response sanitization.

use super::{TEST_GIT_AVAILABLE, TEST_GIT_PROBE_COUNT, host_git_available};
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

#[tokio::test]
async fn bracket_only_location_directory_is_rejected_with_400() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-bracket-only").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();
    let foreign = h.foreign.to_string_lossy().into_owned();

    // Bracket-only `location[directory]` without `project` or `cursor` must fail with 400
    // (never admitted or rewritten into `directory`).
    for suffix in [
        format!("/api/session?location%5Bdirectory%5D={}", enc(&root)),
        format!("/api/session?location%5Bdirectory%5D={}", enc(&linked)),
        format!("/api/session?location%5Bdirectory%5D={}", enc(&foreign)),
        format!("/api/session?directory={}&location%5Bdirectory%5D={}", enc(&root), enc(&root)),
    ] {
        let (status, _) = h.get(&suffix, true).await;
        assert_eq!(status, Status::BAD_REQUEST, "{suffix}");
    }
    assert_eq!(h.query_count(), 0, "rejected bracket-only requests must not hit upstream");

    // `project=global` with bracket-only `location[directory]` or `subpath` stays 403.
    for suffix in [
        format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&root)),
        "/api/session?project=global".into(),
        "/api/session?project=global&subpath=repo".into(),
        format!("/api/session?project=global&directory={}&subpath=sub", enc(&root)),
    ] {
        let (status, _) = h.get(&suffix, true).await;
        assert_eq!(status, Status::FORBIDDEN, "{suffix}");
    }
    assert_eq!(h.query_count(), 0);

    // Trailing-slash session list injects native `directory` rather than `location[directory]`.
    let (status, _) = h.get("/api/session/", true).await;
    assert_eq!(status, Status::OK);
    let trailing_url =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    let pairs: Vec<_> = trailing_url.query_pairs().into_owned().collect();
    assert!(pairs.iter().any(|(k, v)| k == "directory" && v == &root), "{pairs:?}");
    assert!(!pairs.iter().any(|(k, _)| k == "location[directory]"), "{pairs:?}");
}

#[tokio::test]
async fn cold_cache_git_loss_narrows_owned_project_and_rejects_foreign_project() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-cold-git-loss").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();

    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "inventory cache must start cold");

    // Non-root directory lists on a cold cache with Git unavailable must fail with 403
    // before admission (never hitting owns_checked / MissingGit -> 502).
    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "cold-cache non-root must return 403: {suffix}");
    }
    assert_eq!(h.query_count(), 0);
    assert_eq!(h.project_request_count(), 0);
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "admission must not warm inventory on cold Git loss");

    // Forbidden `project=global` forms with Git unavailable (even when `/api/project` includes
    // `{"id": "global", "canonical": root}`) must fail with 403 and zero upstream requests.
    for suffix in [
        "/api/session?project=global".into(),
        format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&root)),
        "/api/session?project=global&subpath=.".into(),
        format!("/api/session?project=global&directory={}&subpath=.", enc(&root)),
        format!("/api/session?project=global&directory={}&subpath=", enc(&root)),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "forbidden project=global must return 403: {suffix}");
    }
    assert_eq!(h.query_count(), 0);
    assert_eq!(h.project_request_count(), 0, "forbidden project=global must never query /api/project");

    // No prior warm Git scan: owned project narrows cleanly on cold Git loss.
    let (status, _) = h.get("/api/session?project=proj_owned&limit=25", false).await;
    assert_eq!(status, Status::OK);
    let narrowed_url =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    let pairs: Vec<_> = narrowed_url.query_pairs().into_owned().collect();
    assert!(!pairs.iter().any(|(k, _)| k == "project"), "must drop project: {pairs:?}");
    assert!(pairs.iter().any(|(k, v)| k == "directory" && v == &root), "must target exact root: {pairs:?}");
    assert!(pairs.iter().any(|(k, v)| k == "limit" && v == "25"), "must preserve pagination params: {pairs:?}");

    // Owned project with exact-root directory also narrows cleanly on cold Git loss.
    let (status, _) = h.get(&format!("/api/session?project=proj_owned&directory={}", enc(&root)), false).await;
    assert_eq!(status, Status::OK);

    // Foreign project is rejected on cold Git loss.
    let before = h.query_count();
    let (status, _) = h.get("/api/session?project=proj_foreign", false).await;
    assert_eq!(status, Status::FORBIDDEN);
    assert_eq!(h.query_count(), before);
}

#[tokio::test]
async fn cached_worktrees_and_cursors_do_not_survive_git_loss() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-loss").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();
    let foreign = h.foreign.to_string_lossy().into_owned();

    // Warm the 10-second worktree inventory cache with Git available.
    let (status, _) = h.get(&format!("/api/session?directory={}", enc(&linked)), true).await;
    assert_eq!(status, Status::OK);
    let (status, _) = h.get(&format!("/api/session?project=global&directory={}", enc(&linked)), true).await;
    assert_eq!(status, Status::OK);
    let (status, _, proj_page1) = h.get_for(&h.ws, "/api/session?project=proj_owned", true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    let proj_cn_sl = proj_page1["cursor"]["next"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&proj_cn_sl));

    let wt_global_cursor = cursor(json!({
        "project": "global",
        "directory": linked,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let wt_dir_cursor = cursor(json!({
        "directory": linked,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let root_global_cursor = cursor(json!({
        "project": "global",
        "directory": root,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let root_dir_cursor = cursor(json!({
        "directory": root,
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));
    let proj_cursor = cursor(json!({
        "project": "proj_owned",
        "anchor": {"id": "ses_1", "time": 1, "direction": "next"}
    }));

    // With Git available, worktree cursor succeeds and strips caller-supplied foreign `directory`.
    let (status, _) = h.get(&format!("/api/session?cursor={wt_global_cursor}&directory={}", enc(&foreign)), true).await;
    assert_eq!(status, Status::OK);
    assert_eq!(h.last_query().as_deref(), Some(format!("cursor={wt_global_cursor}").as_str()));

    // Whitespace-padded cursor directories are rejected even with Git available.
    for padded in [
        cursor(
            json!({"project":"global","directory":format!("{root} "),"anchor":{"id":"ses_1","time":1,"direction":"next"}}),
        ),
        cursor(json!({"directory":format!("{root} "),"anchor":{"id":"ses_1","time":1,"direction":"next"}})),
        cursor(json!({"directory":format!("{linked} "),"anchor":{"id":"ses_1","time":1,"direction":"next"}})),
    ] {
        let (status, _) = h.get(&format!("/api/session?cursor={padded}"), true).await;
        assert_eq!(status, Status::FORBIDDEN, "padded cursor must be rejected");
    }

    let queries_before_git_loss = h.query_count();

    // Lose Git while the worktree cache is still warm: all non-root directory lists and
    // non-root / project / `cn_sl_` cursors MUST fail with 403 without dispatching upstream.
    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
        format!("/api/session?cursor={proj_cursor}"),
        format!("/api/session?cursor={proj_cn_sl}"),
        format!("/api/session?cursor={wt_global_cursor}"),
        format!("/api/session?cursor={wt_dir_cursor}"),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "must reject after Git loss: {suffix}");
    }
    assert_eq!(h.query_count(), queries_before_git_loss, "rejected requests must not hit upstream");

    // Exact-root directory lists and cursors continue working without Git.
    for suffix in [
        format!("/api/session?directory={}", enc(&root)),
        format!("/api/session?project=global&directory={}", enc(&root)),
        format!("/api/session?cursor={root_global_cursor}"),
        format!("/api/session?cursor={root_dir_cursor}"),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::OK, "exact root must remain allowed after Git loss: {suffix}");
    }
    assert_eq!(h.query_count(), queries_before_git_loss + 4);
}

#[tokio::test]
async fn filtered_session_lists_preserve_global_and_project_scope_across_pages_and_block_cross_workspace_handles() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-continuations").await;
    let root = h.root.to_string_lossy().into_owned();

    // 1. Multi-page `project=global&directory=<root>`: OpenCode 2.4.2 native cursor drops
    // `project: "global"`, so the proxy must preserve it across pages via `cn_sl_` handles.
    let (status, headers, page1) = h
        .get_for(
            &h.ws,
            &format!("/api/session?project=global&directory={}&order=desc&limit=1", enc(&root)),
            true,
            Some("pages"),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    assert_eq!(row_ids(&page1), vec!["ses_owned_global_1"]);
    let next1 = page1["cursor"]["next"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&next1), "expected cn_sl_ handle, got {next1}");

    // Cross-workspace `cn_sl_` handle replay must fail with 403.
    let (cross_status, _, _) =
        h.get_for(&h.other_ws, &format!("/api/session?cursor={next1}"), true, Some("pages")).await;
    assert_eq!(cross_status, Status::FORBIDDEN);

    // Page 2 continues working even without Git (root `project=global` has `requires_git = false`).
    let (status, _, page2) =
        h.get_for(&h.ws, &format!("/api/session?cursor={next1}&limit=5"), false, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&page2), vec!["ses_owned_global_2"]);
    let expected_native = cursor(json!({
        "directory": root,
        "anchor": {"id": "ses_owned_global_1", "time": 1, "direction": "next"}
    }));
    let page2_upstream =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    assert_eq!(
        page2_upstream.query_pairs().find(|(k, _)| k == "cursor").map(|(_, v)| v.into_owned()).as_deref(),
        Some(expected_native.as_str())
    );
    let prev2 = page2["cursor"]["previous"].as_str().unwrap();
    let next2 = page2["cursor"]["next"].as_str().unwrap();
    assert!(is_cn_sl_handle(prev2));
    assert!(is_cn_sl_handle(next2));

    let (status, _, terminal) = h.get_for(&h.ws, &format!("/api/session?cursor={next2}"), false, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(terminal, json!({"data": [], "cursor": {"previous": null, "next": null}}));

    // 2. Plain directory listing is NOT filtered to global and keeps native cursors unwrapped.
    let (status, _, plain) =
        h.get_for(&h.ws, &format!("/api/session?directory={}&limit=2", enc(&root)), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&plain), vec!["ses_owned_global_1", "ses_owned_project_1"]);
    assert_eq!(plain["cursor"]["next"].as_str(), Some(expected_native.as_str()));

    // 3. Project-scoped multi-page listing filters out foreign-clone rows and wraps cursors.
    let (status, _, proj1) = h.get_for(&h.ws, "/api/session?project=proj_owned&limit=2", true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&proj1), vec!["ses_owned_project_1", "ses_owned_wt_1"]);
    let proj_next = proj1["cursor"]["next"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&proj_next));
    let (cross_status, _, _) =
        h.get_for(&h.other_ws, &format!("/api/session?cursor={proj_next}"), true, Some("pages")).await;
    assert_eq!(cross_status, Status::FORBIDDEN);

    let (status, _, proj2) =
        h.get_for(&h.ws, &format!("/api/session?cursor={proj_next}&limit=2"), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&proj2), vec!["ses_owned_project_2"]);
    let proj_prev = proj2["cursor"]["previous"].as_str().unwrap().to_owned();
    assert!(is_cn_sl_handle(&proj_prev));
    let (status, _, prev_page) =
        h.get_for(&h.ws, &format!("/api/session?cursor={proj_prev}&limit=1"), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert!(row_ids(&prev_page).is_empty());
    assert!(is_cn_sl_handle(prev_page["cursor"]["previous"].as_str().unwrap()));

    // 4. Mixed `project=proj_owned&directory=<root>` keeps only matching directory across pages.
    let (status, _, mixed1) = h
        .get_for(
            &h.ws,
            &format!("/api/session?project=proj_owned&directory={}&limit=1", enc(&root)),
            true,
            Some("pages"),
        )
        .await;
    assert_eq!(status, Status::OK);
    assert_eq!(row_ids(&mixed1), vec!["ses_owned_project_1"]);
    let mixed_next = mixed1["cursor"]["next"].as_str().unwrap().to_owned();
    let (status, _, mixed2) = h.get_for(&h.ws, &format!("/api/session?cursor={mixed_next}"), true, Some("pages")).await;
    assert_eq!(status, Status::OK);
    assert!(row_ids(&mixed2).is_empty(), "linked worktree row must be filtered out of root-scoped mixed continuation");
}

#[tokio::test]
async fn filtered_session_lists_sanitize_malformed_and_error_upstream_responses() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-sanitize").await;
    let root = h.root.to_string_lossy().into_owned();
    let url = format!("/api/session?project=global&directory={}", enc(&root));

    for shape in ["text", "malformed", "array", "no-cursor", "bad-cursor", "error"] {
        let (status, headers, body) = h.get_for(&h.ws, &url, true, Some(shape)).await;
        assert_eq!(status, Status::BAD_GATEWAY, "{shape}");
        assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
        assert_eq!(body, json!({"error": "Invalid upstream session list response"}), "{shape}");
    }

    let (status, headers, body) = h.get_for(&h.ws, &url, true, Some("native-error")).await;
    assert_eq!(status, Status::BAD_REQUEST);
    assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    assert_eq!(body, json!({"_tag": "InvalidCursorError", "message": "Invalid session list cursor"}));

    let (status, headers, body) = h.get_for(&h.ws, &url, true, Some("unauthorized-error")).await;
    assert_eq!(status, Status::UNAUTHORIZED);
    assert_eq!(headers.get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));
    assert_eq!(body, json!({"_tag": "UnauthorizedError", "message": "Unauthorized"}));
}

#[tokio::test]
async fn live_host_git_probe_succeeds_and_respects_cancellation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-probe").await;
    let endpoint = h.app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(5)).await.unwrap();
    let live_principal = Principal(CancellationToken::new());
    let available = tokio::time::timeout(
        Duration::from_secs(10),
        host_git_available(&h.app, &endpoint, &live_principal, &h.ws.id.to_string(), &h.ws),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(available, "host git --version probe should succeed in the test environment");

    let cancelled_token = CancellationToken::new();
    cancelled_token.cancel();
    let cancelled_principal = Principal(cancelled_token);
    let err =
        host_git_available(&h.app, &endpoint, &cancelled_principal, &h.ws.id.to_string(), &h.ws).await.unwrap_err();
    assert_eq!(err.0, Status::UNAUTHORIZED);
}

#[tokio::test]
async fn malformed_queries_and_root_aliases_validate_before_admission() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-intake-order").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();
    let foreign = h.foreign.to_string_lossy().into_owned();

    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "inventory cache must start cold");

    // Malformed `project`/`subpath` with non-root or foreign `directory` must fail with 400
    // before Git probing or worktree admission, regardless of Git availability.
    for dir in [&linked, &foreign] {
        let encoded = enc(dir);
        for git_available in [false, true] {
            for suffix in [
                format!("/api/session?subpath=foo&directory={encoded}"),
                format!("/api/session?project=&directory={encoded}"),
                format!("/api/session?project=a&project=b&directory={encoded}"),
                format!("/api/session?project=proj_owned&subpath=..%2Fescape&directory={encoded}"),
                format!("/api/session?project=proj_owned&subpath=a&subpath=b&directory={encoded}"),
            ] {
                let (status, _) = h.get(&suffix, git_available).await;
                assert_eq!(status, Status::BAD_REQUEST, "git={git_available} {suffix}");
            }
        }
    }

    // Statically forbidden `project=global` with non-root directory must fail with 403
    // before Git probing or worktree admission, regardless of Git availability.
    for git_available in [false, true] {
        for suffix in [
            format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&linked)),
            format!("/api/session?project=global&directory={}&subpath=.", enc(&linked)),
            format!("/api/session?project=global&location%5Bdirectory%5D={}", enc(&foreign)),
        ] {
            let (status, _) = h.get(&suffix, git_available).await;
            assert_eq!(status, Status::FORBIDDEN, "git={git_available} {suffix}");
        }
    }

    // Canonical root aliases (`req_dir != req.opened`, e.g. trailing slash or Windows `/`
    // separator) must not bypass the cold-cache Git-loss gate into `owns_proof` (`MissingGit -> 502`).
    let mut root_aliases = vec![format!("{root}/"), format!("{root}/.")];
    let slash_alias = root.replace('\\', "/");
    if slash_alias != root {
        root_aliases.push(slash_alias);
    }
    for alias in root_aliases {
        let encoded = enc(&alias);
        for suffix in [
            format!("/api/session?directory={encoded}"),
            format!("/api/session?project=global&directory={encoded}"),
            format!("/api/session?project=proj_owned&directory={encoded}"),
        ] {
            let (status, _) = h.get(&suffix, false).await;
            assert_eq!(status, Status::FORBIDDEN, "cold-cache root alias must return 403: {suffix}");
        }
    }

    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "rejected queries must leave inventory cold");
    assert_eq!(h.query_count(), 0);
    assert_eq!(h.project_request_count(), 0);
}

#[tokio::test]
async fn non_root_session_list_requests_probe_host_git_once_per_request() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-probe-dedup").await;
    let root = h.root.to_string_lossy().into_owned();
    let linked = h.linked.to_string_lossy().into_owned();

    let count_probes = |suffix: String| {
        let h = &h;
        async move {
            let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let (status, _) = TEST_GIT_PROBE_COUNT.scope(Arc::clone(&probes), h.get(&suffix, true)).await;
            (status, probes.load(std::sync::atomic::Ordering::Relaxed))
        }
    };

    let (status, probes) = count_probes(format!("/api/session?directory={}", enc(&root))).await;
    assert_eq!(status, Status::OK);
    assert_eq!(probes, 0, "exact root directory must not probe host git");

    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
        "/api/session?project=proj_owned".to_owned(),
    ] {
        let (status, probes) = count_probes(suffix.clone()).await;
        assert_eq!(status, Status::OK, "{suffix}");
        assert_eq!(probes, 1, "each request must probe host git at most once: {suffix}");
    }
}

#[tokio::test]
async fn host_git_cache_keeps_newer_checkout_proof_for_waiters_and_future_reads() {
    use super::HostGitLookup::{Hit, InFlight};

    let cache = Arc::new(super::HostGitCache::new(super::HOST_GIT_CACHE_TTL));
    let (release, held) = tokio::sync::oneshot::channel();
    let InFlight(first) = cache.get_or_start(move || async move {
        held.await.unwrap();
        Ok(false)
    }) else {
        panic!("cold cache must start a probe");
    };
    let InFlight(second) = cache.get_or_start(|| async { unreachable!("must share the probe") }) else {
        panic!("second reader must join the probe");
    };

    let generation = cache.generation();
    cache.record_available_if_current(generation);
    release.send(()).unwrap();
    assert_eq!(first.await, Some(Ok(true)));
    assert_eq!(second.await, Some(Ok(true)));
    assert!(matches!(cache.get_or_start(|| async { unreachable!() }), Hit(true)));

    cache.invalidate();
    cache.record_available_if_current(generation);
    assert_eq!(cache.cached(), None, "invalidation must fence earlier checkout proofs");
}

#[tokio::test]
async fn host_git_cache_reuses_probe_coalesces_concurrent_callers_and_invalidates() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let cache = Arc::new(super::HostGitCache::new(Duration::from_secs(10)));
    let runs = Arc::new(AtomicUsize::new(0));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());

    // 1. Concurrent callers coalesce onto a single probe flight.
    let mut flights = Vec::new();
    for _ in 0..6 {
        let runs = Arc::clone(&runs);
        let entered = Arc::clone(&entered);
        let release = Arc::clone(&release);
        let super::HostGitLookup::InFlight(flight) = cache.get_or_start(move || async move {
            runs.fetch_add(1, Ordering::SeqCst);
            entered.notify_one();
            release.notified().await;
            Ok(true)
        }) else {
            panic!("cold cache must start or join a flight");
        };
        flights.push(flight);
    }
    tokio::time::timeout(Duration::from_secs(2), entered.notified()).await.unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1, "concurrent callers must share one probe");
    release.notify_waiters();
    for flight in flights {
        assert_eq!(flight.await, Some(Ok(true)));
    }
    assert_eq!(cache.cached(), Some(true));
    assert!(matches!(
        cache.get_or_start(|| async { unreachable!("cache hit must not probe") }),
        super::HostGitLookup::Hit(true)
    ));
    assert_eq!(runs.load(Ordering::SeqCst), 1);

    // 2. Explicit invalidation clears the cached value and forces a fresh probe.
    cache.invalidate();
    assert_eq!(cache.cached(), None);
    let runs_after = Arc::clone(&runs);
    let super::HostGitLookup::InFlight(fresh_flight) = cache.get_or_start(move || async move {
        runs_after.fetch_add(1, Ordering::SeqCst);
        Ok(false)
    }) else {
        panic!("invalidated cache must re-probe");
    };
    assert_eq!(fresh_flight.await, Some(Ok(false)));
    assert_eq!(cache.cached(), Some(false));
    assert_eq!(runs.load(Ordering::SeqCst), 2);

    // 3. Invalidation mid-flight discards stale completion without poisoning the cache.
    cache.invalidate();
    let entered_mid = Arc::new(tokio::sync::Notify::new());
    let release_mid = Arc::new(tokio::sync::Notify::new());
    let entered_probe = Arc::clone(&entered_mid);
    let release_probe = Arc::clone(&release_mid);
    let super::HostGitLookup::InFlight(stale_flight) = cache.get_or_start(move || async move {
        entered_probe.notify_one();
        release_probe.notified().await;
        Ok(true)
    }) else {
        panic!("invalidated cache must start a flight");
    };
    tokio::time::timeout(Duration::from_secs(2), entered_mid.notified()).await.unwrap();
    cache.invalidate();
    release_mid.notify_waiters();
    assert_eq!(stale_flight.await, None, "superseded flight must signal retry instead of publishing stale data");
    assert_eq!(cache.cached(), None, "superseded flight must not populate cache");

    // 4. Transient probe errors are never cached.
    let super::HostGitLookup::InFlight(err_flight) = cache.get_or_start(|| async { Err(()) }) else {
        panic!("empty cache must start a flight");
    };
    assert_eq!(err_flight.await, Some(Err(())));
    assert_eq!(cache.cached(), None, "transient probe failure must not be cached");

    // 5. Short TTL expiry clears the cache hit.
    let short = Arc::new(super::HostGitCache::new(Duration::from_millis(25)));
    let super::HostGitLookup::InFlight(short_flight) = short.get_or_start(|| async { Ok(true) }) else {
        panic!("empty short cache must start a flight");
    };
    assert_eq!(short_flight.await, Some(Ok(true)));
    assert_eq!(short.cached(), Some(true));
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(short.cached(), None);

    // 6. A panicked probe cleans up `inflight` via RAII guard so later callers can recover.
    let panic_cache = Arc::new(super::HostGitCache::new(Duration::from_secs(10)));
    let super::HostGitLookup::InFlight(panicked) = panic_cache.get_or_start(|| async {
        panic!("simulated probe panic");
    }) else {
        panic!("empty panic cache must start a flight");
    };
    assert_eq!(panicked.await, Some(Err(())));
    assert_eq!(panic_cache.cached(), None);
    let super::HostGitLookup::InFlight(recovered) = panic_cache.get_or_start(|| async { Ok(true) }) else {
        panic!("inflight slot must be cleared after panic");
    };
    assert_eq!(recovered.await, Some(Ok(true)));
    assert_eq!(panic_cache.cached(), Some(true));
}

#[tokio::test]
async fn live_host_git_probe_caches_spawns_and_invalidation_forces_reprobe() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-git-cache-live").await;
    let endpoint = h.app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(5)).await.unwrap();
    let principal = Principal(CancellationToken::new());
    let ws_id = h.ws.id.to_string();

    super::invalidate_host_git_cache();
    let before = super::test_host_git_spawn_count();

    let first = host_git_available(&h.app, &endpoint, &principal, &ws_id, &h.ws).await.unwrap();
    let second = host_git_available(&h.app, &endpoint, &principal, &ws_id, &h.ws).await.unwrap();
    assert!(first && second);
    assert_eq!(
        super::test_host_git_spawn_count() - before,
        1,
        "repeated host_git_available calls within TTL must reuse cached result without spawning git again"
    );

    super::invalidate_host_git_cache();
    let third = host_git_available(&h.app, &endpoint, &principal, &ws_id, &h.ws).await.unwrap();
    assert!(third);
    assert_eq!(super::test_host_git_spawn_count() - before, 2, "invalidation must force a fresh git --version spawn");
}

#[tokio::test]
async fn cold_project_session_list_avoids_redundant_git_version_and_warms_host_git_cache() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-cold-project-no-git-version").await;

    super::invalidate_host_git_cache();
    assert!(!crate::worktrees::is_inventory_warm(&h.app, &h.ws), "inventory cache must start cold");
    let spawns_before = super::test_host_git_spawn_count();

    let send_live = |suffix: &str| {
        let app = h.app.clone();
        let uri = format!("{}{suffix}", h.ws.proxy_path);
        async move {
            let mut req = Request::builder().method(Method::GET).uri(uri).body(Body::empty()).unwrap();
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            let resp = match super::super::relay(State(app), req).await {
                Ok(resp) => resp,
                Err(err) => err.into_response(),
            };
            resp.status()
        }
    };

    // 1. Cold `GET /api/session?project=proj_owned` proves Git via the fresh worktree scan
    //    without spawning a separate `git --version`, and populates `HOST_GIT_CACHE`.
    assert_eq!(send_live("/api/session?project=proj_owned").await, Status::OK);
    assert_eq!(
        super::test_host_git_spawn_count(),
        spawns_before,
        "cold project session list must not spawn a redundant git --version"
    );
    assert_eq!(super::HOST_GIT_CACHE.cached(), Some(true), "successful worktree Git probe must warm HOST_GIT_CACHE");

    // 2. If `HOST_GIT_CACHE` is explicitly invalidated while the worktree cache stays warm,
    //    the next project session list still probes live host Git availability.
    super::invalidate_host_git_cache();
    assert!(crate::worktrees::is_inventory_warm(&h.app, &h.ws));
    assert_eq!(send_live("/api/session?project=proj_owned").await, Status::OK);
    assert_eq!(
        super::test_host_git_spawn_count(),
        spawns_before + 1,
        "invalidated HOST_GIT_CACHE with warm worktree snapshot must re-probe live host Git"
    );
}

#[tokio::test]
async fn fallback_non_git_probes_host_git_available_instead_of_returning_fresh_foreign() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("session-list-fallback-non-git").await;
    let broken_dir = h._dir.0.join("broken-gitfile");
    std::fs::create_dir_all(&broken_dir).unwrap();
    std::fs::write(broken_dir.join(".git"), "not-a-gitdir-header\n").unwrap();
    let broken_canon = dunce::canonicalize(&broken_dir).unwrap();
    let broken_id = Uuid::new_v4();
    let broken_ws = crate::Workspace {
        id: broken_id,
        request_id: None,
        path: broken_canon.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{broken_id}/instance"),
        binary_id: PathBuf::from("opencode"),
        binary_label: "opencode".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        location: json!({"directory": broken_canon}),
        temporary: None,
    };
    h.app.inner.lock().unwrap().workspaces.push(broken_ws.clone());

    super::invalidate_host_git_cache();
    let status = crate::worktrees::native_project_with_git_status(&h.app, &broken_ws, "proj_owned").await;
    assert!(
        matches!(status, crate::worktrees::NativeProjectStatus::NeedsHostGitProbe { cached_match: Some(false) }),
        "FallbackNonGit must require host_git_available instead of claiming FreshForeign"
    );

    // Cold project session list against FallbackNonGit must invoke host_git_available (`git --version`),
    // ensuring a broken host Git binary/shim surfaces 503 rather than collapsing into 403.
    crate::worktrees::linked::invalidate_blocking(&h.app);
    super::invalidate_host_git_cache();
    let spawns_before = super::test_host_git_spawn_count();
    let mut req = Request::builder()
        .method(Method::GET)
        .uri(format!("{}/api/session?project=proj_owned", broken_ws.proxy_path))
        .body(Body::empty())
        .unwrap();
    req.extensions_mut().insert(Principal(CancellationToken::new()));
    let resp = match super::super::relay(State(h.app.clone()), req).await {
        Ok(resp) => resp,
        Err(err) => err.into_response(),
    };
    assert_eq!(resp.status(), Status::FORBIDDEN);
    assert_eq!(
        super::test_host_git_spawn_count(),
        spawns_before + 1,
        "FallbackNonGit with cold HOST_GIT_CACHE must probe host_git_available"
    );
}
