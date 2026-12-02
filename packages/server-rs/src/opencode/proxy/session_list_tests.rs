//! Focused parity tests for `#1856` session-list proxy hardening (`session-list-proxy.ts`):
//! - bracket-only `GET /api/session?location[directory]=...` 400 rejection
//! - live Git availability enforcement on non-root directory lists and cursors after cache warmup
//! - cursor/continuation fencing (`project=global`, `requires_git`, exact service directory,
//!   and project-only narrowing on Git loss).

use super::{TEST_GIT_AVAILABLE, host_git_available};
use crate::{auth::Principal, opencode::Native};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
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
    project_id: String,
    session_list_queries: Mutex<Vec<String>>,
}

async fn git_run(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

async fn fake_opencode(State(state): State<Arc<MockNative>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or("").to_owned();
    match (request.method().clone(), path.as_str()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| state.root.to_string_lossy().into_owned());
            Json(json!({
                "directory": requested,
                "project": {"id": state.project_id, "directory": state.root, "canonical": state.root}
            }))
            .into_response()
        }
        (Method::GET, "/api/worktree") => {
            Json(json!([{"directory": state.root}, {"directory": state.linked}])).into_response()
        }
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session") => {
            state.session_list_queries.lock().unwrap().push(query.clone());
            Json(json!({
                "data": [],
                "cursor": {"previous": null, "next": null},
                "seenQuery": query
            }))
            .into_response()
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
            project_id: "proj_owned".into(),
            session_list_queries: Mutex::new(Vec::new()),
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
            None,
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
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        Self { _dir: dir, root, linked, foreign, app, ws, mock, http }
    }

    async fn get(&self, suffix: &str, git_available: bool) -> (Status, Value) {
        let mut req = Request::builder()
            .method(Method::GET)
            .uri(format!("{}{suffix}", self.ws.proxy_path))
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(Principal(CancellationToken::new()));
        let res =
            TEST_GIT_AVAILABLE.scope(Some(git_available), super::super::relay(State(self.app.clone()), req)).await;
        let response = match res {
            Ok(resp) => resp,
            Err(err) => err.into_response(),
        };
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 128 * 1024).await.unwrap();
        let value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status, value)
    }

    fn last_query(&self) -> Option<String> {
        self.mock.session_list_queries.lock().unwrap().last().cloned()
    }

    fn query_count(&self) -> usize {
        self.mock.session_list_queries.lock().unwrap().len()
    }
}

fn enc(value: &str) -> String {
    utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()
}

fn cursor(payload: Value) -> String {
    URL_SAFE_NO_PAD.encode(payload.to_string())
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
    let (status, _) = h.get("/api/session?project=proj_owned", true).await;
    assert_eq!(status, Status::OK);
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
    // non-root / project cursors MUST fail with 403 without dispatching upstream.
    for suffix in [
        format!("/api/session?directory={}", enc(&linked)),
        format!("/api/session?project=global&directory={}", enc(&linked)),
        format!("/api/session?project=proj_owned&directory={}", enc(&linked)),
        format!("/api/session?cursor={proj_cursor}"),
        format!("/api/session?cursor={wt_global_cursor}"),
        format!("/api/session?cursor={wt_dir_cursor}"),
    ] {
        let (status, _) = h.get(&suffix, false).await;
        assert_eq!(status, Status::FORBIDDEN, "must reject after Git loss: {suffix}");
    }
    assert_eq!(h.query_count(), queries_before_git_loss, "rejected requests must not hit upstream");

    // Initial project-only listing narrows cleanly to exact root directory on Git loss.
    let (status, _) = h.get("/api/session?project=proj_owned&limit=25", false).await;
    assert_eq!(status, Status::OK);
    let narrowed_url =
        reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{}", h.last_query().unwrap())).unwrap();
    let pairs: Vec<_> = narrowed_url.query_pairs().into_owned().collect();
    assert!(!pairs.iter().any(|(k, _)| k == "project"), "narrowed query must drop project: {pairs:?}");
    assert!(pairs.iter().any(|(k, v)| k == "directory" && v == &root), "narrowed query must target root: {pairs:?}");
    assert!(
        pairs.iter().any(|(k, v)| k == "limit" && v == "25"),
        "narrowed query must keep pagination params: {pairs:?}"
    );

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
    assert_eq!(h.query_count(), queries_before_git_loss + 5);
}

#[tokio::test]
async fn live_host_git_probe_succeeds_when_git_is_installed() {
    let available = tokio::time::timeout(Duration::from_secs(10), host_git_available()).await.unwrap().unwrap();
    assert!(available, "host git --version probe should succeed in the test environment");
}
