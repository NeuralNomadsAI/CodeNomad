use super::super::{catalogue, remove::remove_owned};
use super::{cascade_move, make_app, run_git, session_row, touch_git_config};
use crate::{auth::Principal, worktrees::fence};
use axum::{
    Json, Router,
    extract::Request,
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn remove_tolerates_config_touch_and_head_advance_during_delete_and_rollback() {
    let _serial = crate::git::test_git_serial().await;

    // Part A: touching .git/config and advancing HEAD on target during deletion still succeeds.
    {
        let dir = crate::shared::test_dir("remove-same-destination-delete");
        let main_repo = dir.join("repo");
        std::fs::create_dir_all(&main_repo).unwrap();
        run_git(&main_repo, &["init", "-q", "-b", "main"]).await;
        run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
        run_git(&main_repo, &["config", "user.name", "Test"]).await;
        std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
        run_git(&main_repo, &["add", "README.md"]).await;
        run_git(&main_repo, &["commit", "-q", "-m", "init"]).await;

        let wt_target = dir.join("wt-target");
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "target", wt_target.to_str().unwrap()]).await;
        let main_canon = dunce::canonicalize(&main_repo).unwrap();
        let target_canon = dunce::canonicalize(&wt_target).unwrap();

        struct DeleteFixture {
            root: PathBuf,
            target: PathBuf,
            mutated_before_fence: AtomicBool,
            mutated_before_delete: AtomicBool,
        }
        let fixture = Arc::new(DeleteFixture {
            root: main_canon.clone(),
            target: target_canon.clone(),
            mutated_before_fence: AtomicBool::new(false),
            mutated_before_delete: AtomicBool::new(false),
        });
        let router = Router::new().fallback(any({
            let f = fixture.clone();
            move |req: Request| {
                let f = f.clone();
                async move {
                    let method = req.method().clone();
                    let path = req.uri().path().to_owned();
                    let query = req.uri().query().unwrap_or_default().to_owned();
                    let body = axum::body::to_bytes(req.into_body(), 256 * 1024).await.unwrap_or_default();
                    match (method, path.as_str()) {
                        (Method::GET, "/api/location") => {
                            let requested = reqwest::Url::parse(&format!("http://localhost/?{query}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "location[directory]")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
                            Json(json!({
                                "directory": requested,
                                "project": {"id": "prj_touch_del", "directory": f.root, "canonical": f.root}
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => {
                            let mut list = vec![json!({"directory": f.root})];
                            if f.target.exists() {
                                list.push(json!({"directory": f.target}));
                            }
                            Json(Value::Array(list)).into_response()
                        }
                        (Method::GET, "/api/debug/location") => {
                            if fence::is_blocked(&fence::identity(&f.target))
                                && !f.mutated_before_delete.swap(true, Ordering::SeqCst)
                            {
                                touch_git_config(&f.root);
                                run_git(&f.target, &["commit", "-q", "--allow-empty", "-m", "advance-2"]).await;
                            }
                            Json(json!([])).into_response()
                        }
                        (Method::GET, "/api/project") => Json(json!([])).into_response(),
                        (Method::GET, "/api/shell" | "/api/pty") => Json(json!({"data": []})).into_response(),
                        (Method::GET, "/api/session") => {
                            if !fence::is_blocked(&fence::identity(&f.target))
                                && !f.mutated_before_fence.swap(true, Ordering::SeqCst)
                            {
                                touch_git_config(&f.root);
                                run_git(&f.target, &["commit", "-q", "--allow-empty", "-m", "advance-1"]).await;
                            }
                            Json(json!({"data": [], "cursor": {}})).into_response()
                        }
                        (Method::DELETE, "/api/worktree") => {
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let directory = payload["directory"].as_str().unwrap();
                            run_git(&f.root, &["worktree", "remove", directory]).await;
                            Status::NO_CONTENT.into_response()
                        }
                        _ => Status::NOT_IMPLEMENTED.into_response(),
                    }
                }
            }
        }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_touch_del");
        let slug = catalogue(&app, &ws, false)
            .await
            .unwrap()
            .trees
            .iter()
            .find(|t| t.registered() == target_canon)
            .unwrap()
            .slug
            .clone();

        let status = remove_owned(app, ws_id.to_string(), slug, false, Principal(CancellationToken::new()))
            .await
            .expect("benign .git/config touch and HEAD advance must not abort deletion");
        assert_eq!(status, Status::NO_CONTENT);
        assert!(fixture.mutated_before_fence.load(Ordering::SeqCst));
        assert!(fixture.mutated_before_delete.load(Ordering::SeqCst));

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // Part B: touching .git/config and advancing HEAD on target and sibling during rollback still restores sessions.
    {
        let dir = crate::shared::test_dir("remove-same-destination-rollback");
        let main_repo = dir.join("repo");
        std::fs::create_dir_all(&main_repo).unwrap();
        run_git(&main_repo, &["init", "-q", "-b", "main"]).await;
        run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
        run_git(&main_repo, &["config", "user.name", "Test"]).await;
        std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
        run_git(&main_repo, &["add", "README.md"]).await;
        run_git(&main_repo, &["commit", "-q", "-m", "init"]).await;

        let wt_target = dir.join("wt-target");
        let wt_sibling = dir.join("wt-sibling");
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "target", wt_target.to_str().unwrap()]).await;
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "sibling", wt_sibling.to_str().unwrap()]).await;
        let main_canon = dunce::canonicalize(&main_repo).unwrap();
        let target_canon = dunce::canonicalize(&wt_target).unwrap();
        let sibling_canon = dunce::canonicalize(&wt_sibling).unwrap();

        struct RollbackFixture {
            root: PathBuf,
            target: PathBuf,
            sibling: PathBuf,
            sessions: Mutex<Vec<Value>>,
        }
        let fixture = Arc::new(RollbackFixture {
            root: main_canon.clone(),
            target: target_canon.clone(),
            sibling: sibling_canon.clone(),
            sessions: Mutex::new(vec![
                session_row("ses_touch_rb_root", "prj_touch_rb", None, target_canon.to_str().unwrap()),
                session_row(
                    "ses_touch_rb_child",
                    "prj_touch_rb",
                    Some("ses_touch_rb_root"),
                    sibling_canon.to_str().unwrap(),
                ),
            ]),
        });
        let router = Router::new().fallback(any({
            let f = fixture.clone();
            move |req: Request| {
                let f = f.clone();
                async move {
                    let method = req.method().clone();
                    let path = req.uri().path().to_owned();
                    let query = req.uri().query().unwrap_or_default().to_owned();
                    let body = axum::body::to_bytes(req.into_body(), 256 * 1024).await.unwrap_or_default();
                    match (method, path.as_str()) {
                        (Method::GET, "/api/location") => {
                            let requested = reqwest::Url::parse(&format!("http://localhost/?{query}"))
                                .ok()
                                .and_then(|u| {
                                    u.query_pairs()
                                        .find(|(k, _)| k == "location[directory]")
                                        .map(|(_, v)| v.into_owned())
                                })
                                .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
                            Json(json!({
                                "directory": requested,
                                "project": {"id": "prj_touch_rb", "directory": f.root, "canonical": f.root}
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => Json(json!([
                            {"directory": f.root},
                            {"directory": f.target},
                            {"directory": f.sibling},
                        ]))
                        .into_response(),
                        (Method::GET, "/api/debug/location" | "/api/project") => Json(json!([])).into_response(),
                        (Method::GET, "/api/shell" | "/api/pty") => Json(json!({"data": []})).into_response(),
                        (Method::GET, "/api/session/active") => Json(json!({"data": {}})).into_response(),
                        (Method::GET, "/api/session") => {
                            let url = reqwest::Url::parse(&format!("http://localhost/?{query}")).unwrap();
                            let parent = url.query_pairs().find(|(k, _)| k == "parentID").map(|(_, v)| v.into_owned());
                            let rows: Vec<_> = f
                                .sessions
                                .lock()
                                .unwrap()
                                .iter()
                                .filter(|r| parent.as_deref().is_none_or(|p| r["parentID"] == p))
                                .cloned()
                                .collect();
                            Json(json!({"data": rows, "cursor": {}})).into_response()
                        }
                        (Method::GET, p) if p.starts_with("/api/experimental/session/") && p.ends_with("/terminal") => {
                            Json(json!({"data": []})).into_response()
                        }
                        (Method::GET, p) if p.starts_with("/api/session/") => {
                            let id = p.trim_start_matches("/api/session/");
                            let row = f.sessions.lock().unwrap().iter().find(|s| s["id"] == id).cloned();
                            match row {
                                Some(row) => Json(json!({"data": row})).into_response(),
                                None => Status::NOT_FOUND.into_response(),
                            }
                        }
                        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                            let id = p.trim_start_matches("/api/session/").trim_end_matches("/move");
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let dest = payload["directory"].as_str().unwrap();
                            cascade_move(&mut f.sessions.lock().unwrap(), id, dest);
                            Json(json!({"ok": true})).into_response()
                        }
                        (Method::DELETE, "/api/worktree") => {
                            touch_git_config(&f.root);
                            run_git(&f.target, &["commit", "-q", "--allow-empty", "-m", "target advance"]).await;
                            run_git(&f.sibling, &["commit", "-q", "--allow-empty", "-m", "sibling advance"]).await;
                            Status::BAD_REQUEST.into_response()
                        }
                        _ => Status::NOT_IMPLEMENTED.into_response(),
                    }
                }
            }
        }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_touch_rb");
        let slug = catalogue(&app, &ws, false)
            .await
            .unwrap()
            .trees
            .iter()
            .find(|t| t.registered() == target_canon)
            .unwrap()
            .slug
            .clone();

        let err =
            remove_owned(app, ws_id.to_string(), slug, false, Principal(CancellationToken::new())).await.unwrap_err();
        // Confirmed 400 from DELETE /api/worktree surfaces as 502 after clean rollback (not 409 reconcile error).
        assert_eq!(err.0, Status::BAD_GATEWAY, "unexpected rollback error: {err:?}");
        let rows = fixture.sessions.lock().unwrap();
        assert_eq!(
            rows.iter().find(|r| r["id"] == "ses_touch_rb_root").unwrap()["location"]["directory"],
            target_canon.to_str().unwrap()
        );
        assert_eq!(
            rows.iter().find(|r| r["id"] == "ses_touch_rb_child").unwrap()["location"]["directory"],
            sibling_canon.to_str().unwrap()
        );

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
