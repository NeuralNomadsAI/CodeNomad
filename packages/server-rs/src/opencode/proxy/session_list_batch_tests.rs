//! Deterministic tests for zero-copy session-list filtering, batch worktree ownership,
//! and O(1) workspace-isolated continuation handles.

use super::TEST_GIT_AVAILABLE;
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
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct MockBatch {
    root: PathBuf,
    linked: PathBuf,
    foreign: PathBuf,
    project_id: String,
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

async fn fake_opencode(State(state): State<Arc<MockBatch>>, request: Request) -> Response {
    let path = request.uri().path().to_owned();
    let query = request.uri().query().unwrap_or("").to_owned();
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
        (Method::GET, "/api/project") => Json(json!([
            {"id": "global", "directory": state.root, "canonical": state.root, "sandboxes": []},
            {"id": state.project_id, "directory": state.root, "canonical": state.root, "sandboxes": [state.linked]},
            {"id": "proj_foreign", "directory": state.foreign, "canonical": state.foreign, "sandboxes": []}
        ]))
        .into_response(),
        (Method::GET, "/api/worktree") => {
            Json(json!([{"directory": state.root}, {"directory": state.linked}])).into_response()
        }
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session") => {
            let parsed = reqwest::Url::parse(&format!("http://127.0.0.1/api/session?{query}")).unwrap();
            let cur = parsed.query_pairs().find(|(k, _)| k == "cursor").map(|(_, v)| v.into_owned());
            let page2_cursor = cursor(json!({
                "project": state.project_id,
                "anchor": {"id": "ses_linked_rich", "time": 101, "direction": "next"}
            }));
            if cur.as_deref() == Some(page2_cursor.as_str()) {
                Json(json!({
                    "data": [
                        {
                            "id": "ses_linked_2",
                            "projectID": state.project_id,
                            "title": "Linked page 2",
                            "location": {"directory": linked}
                        },
                        {
                            "id": "ses_root_2",
                            "projectID": state.project_id,
                            "title": "Root page 2",
                            "location": {"directory": root}
                        }
                    ],
                    "cursor": {"previous": null, "next": null}
                }))
                .into_response()
            } else {
                Json(json!({
                    "data": [
                        {
                            "id": "ses_root_rich",
                            "projectID": state.project_id,
                            "title": "Café \"quoted\" \\\\ 🧪",
                            "meta": {"nested": [1, true, null]},
                            "location": {"directory": root}
                        },
                        {
                            "id": "ses_linked_rich",
                            "projectID": state.project_id,
                            "title": "Linked worktree session",
                            "location": {"directory": linked}
                        },
                        {
                            "id": "ses_foreign_clone",
                            "projectID": state.project_id,
                            "location": {"directory": foreign}
                        },
                        {
                            "id": "ses_workspace_null",
                            "projectID": state.project_id,
                            "location": {"directory": root, "workspaceID": null}
                        },
                        {
                            "id": "ses_wrong_proj",
                            "projectID": "proj_other",
                            "location": {"directory": root}
                        },
                        42
                    ],
                    "cursor": {"previous": null, "next": page2_cursor}
                }))
                .into_response()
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

fn make_workspace(path: PathBuf) -> crate::Workspace {
    let id = Uuid::new_v4();
    crate::Workspace {
        id,
        request_id: None,
        path: path.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::from("opencode"),
        binary_label: "opencode".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00Z".into(),
        location: json!({"directory": path}),
        temporary: None,
    }
}

#[tokio::test]
async fn batch_project_session_list_preserves_owned_rows_filters_invalid_and_isolates_handles() {
    let _git = crate::git::test_git_serial().await;
    let dir = TempDir(crate::shared::test_dir("session-list-batch-rich"));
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
    let mock = Arc::new(MockBatch {
        root: root.clone(),
        linked: linked.clone(),
        foreign: foreign.clone(),
        project_id: "proj_owned".into(),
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
    let ws = make_workspace(root.clone());
    let other_ws = make_workspace(foreign.clone());
    {
        let mut inner = app.inner.lock().unwrap();
        inner.workspaces.push(ws.clone());
        inner.workspaces.push(other_ws.clone());
    }

    let get_for = |target_ws: &crate::Workspace, suffix: &str| {
        let app = Arc::clone(&app);
        let uri = format!("{}{suffix}", target_ws.proxy_path);
        async move {
            let mut req = Request::builder().method(Method::GET).uri(uri).body(Body::empty()).unwrap();
            req.extensions_mut().insert(Principal(CancellationToken::new()));
            let res = TEST_GIT_AVAILABLE.scope(Some(true), super::super::relay(State(app), req)).await;
            let response = match res {
                Ok(resp) => resp,
                Err(err) => err.into_response(),
            };
            let status = response.status();
            let body = axum::body::to_bytes(response.into_body(), 128 * 1024).await.unwrap();
            let value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            (status, value)
        }
    };

    // Page 1: preserves exact nested/unicode/escaped fields on owned rows while excluding foreign
    // checkouts, workspaceID:null rows, mismatched projectIDs, and non-object entries.
    let (status, page1) = get_for(&ws, "/api/session?project=proj_owned").await;
    assert_eq!(status, Status::OK);
    let data1 = page1["data"].as_array().unwrap();
    let ids1: Vec<&str> = data1.iter().filter_map(|v| v["id"].as_str()).collect();
    assert_eq!(ids1, vec!["ses_root_rich", "ses_linked_rich"]);
    assert_eq!(data1[0]["title"], "Café \"quoted\" \\\\ 🧪");
    assert_eq!(data1[0]["meta"]["nested"], json!([1, true, null]));
    let next_handle = page1["cursor"]["next"].as_str().unwrap();
    assert!(next_handle.starts_with("cn_sl_"));

    // Cross-workspace handle replay must be rejected with 403 (no inter-workspace/server confusion).
    let (foreign_status, _) = get_for(&other_ws, &format!("/api/session?cursor={}", enc(next_handle))).await;
    assert_eq!(foreign_status, Status::FORBIDDEN);

    // Page 2 via continuation handle completes the full owned set with zero loss or duplication.
    let (status2, page2) = get_for(&ws, &format!("/api/session?cursor={}", enc(next_handle))).await;
    assert_eq!(status2, Status::OK);
    let ids2: Vec<&str> = page2["data"].as_array().unwrap().iter().filter_map(|v| v["id"].as_str()).collect();
    assert_eq!(ids2, vec!["ses_linked_2", "ses_root_2"]);
    assert!(page2["cursor"]["next"].is_null());

    let mut all_ids = ids1;
    all_ids.extend(ids2);
    let unique: HashSet<&str> = all_ids.iter().copied().collect();
    assert_eq!(all_ids.len(), 4);
    assert_eq!(unique.len(), 4);

    // Batch ownership helper verifies root + linked + foreign in one pass and enforces project scope.
    let root_s = root.to_string_lossy().into_owned();
    let linked_s = linked.to_string_lossy().into_owned();
    let foreign_s = foreign.to_string_lossy().into_owned();
    let batch = crate::worktrees::verify_session_list_batch(
        &app,
        &ws,
        "proj_owned",
        &[root_s.clone(), linked_s.clone(), foreign_s.clone()],
    )
    .await
    .unwrap();
    assert_eq!(batch.get(&root_s), Some(&true));
    assert_eq!(batch.get(&linked_s), Some(&true));
    assert_eq!(batch.get(&foreign_s), Some(&false));

    let foreign_proj =
        crate::worktrees::verify_session_list_batch(&app, &ws, "proj_foreign", std::slice::from_ref(&root_s)).await;
    assert!(matches!(foreign_proj, Err(crate::worktrees::SessionListBatchError::ForeignProject)));

    // O(1) continuation store preserves workspace isolation and deterministic handle stability.
    let store = super::SessionListContinuationStore::new();
    let entry = super::SessionListContinuation {
        workspace_id: ws.id,
        native_cursor: "tok_a".into(),
        filter: super::SessionListFilter { project_id: "proj_owned".into(), requires_git: true, directory: None },
    };
    let h1 = store.issue(entry.clone()).unwrap();
    let h2 = store.issue(entry).unwrap();
    assert_eq!(h1, h2);
    assert!(store.read(&h1, other_ws.id).is_none());
    let loaded = store.read(&h1, ws.id).unwrap();
    assert_eq!(loaded.native_cursor, "tok_a");

    http.abort();
}
