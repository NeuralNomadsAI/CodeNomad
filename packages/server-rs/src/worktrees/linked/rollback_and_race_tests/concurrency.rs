use super::super::{catalogue, remove::remove_owned};
use super::{cascade_move, make_app, run_git, session_row};
use crate::extensions::work_items as panel_items;
use crate::{auth::Principal, git::work_items::Target, worktrees::fence};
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
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn panel_items_apply_does_not_deadlock_with_concurrent_remove() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("panel-items-remove-no-deadlock");
    let main_repo = dir.join("repo");
    std::fs::create_dir_all(&main_repo).unwrap();
    run_git(&main_repo, &["init", "-q", "-b", "main"]).await;
    run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
    run_git(&main_repo, &["config", "user.name", "Test"]).await;
    run_git(&main_repo, &["remote", "add", "origin", "https://github.com/owner/repo.git"]).await;
    std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
    run_git(&main_repo, &["add", "README.md"]).await;
    run_git(&main_repo, &["commit", "-q", "-m", "init"]).await;

    let wt_source = dir.join("wt-source");
    let wt_issue = dir.join("wt-issue");
    run_git(&main_repo, &["worktree", "add", "-q", "-b", "source", wt_source.to_str().unwrap()]).await;

    let target: Target =
        serde_json::from_value(json!({"kind": "issue", "number": 42, "repository": "github.com/owner/repo"})).unwrap();
    let _ = target.ensure_branch(&wt_source, || async { Ok(()) }).await.unwrap();
    run_git(&main_repo, &["worktree", "add", "-q", wt_issue.to_str().unwrap(), "issue-42"]).await;

    let main_canon = dunce::canonicalize(&main_repo).unwrap();
    let source_canon = dunce::canonicalize(&wt_source).unwrap();
    let issue_canon = dunce::canonicalize(&wt_issue).unwrap();

    struct Fixture {
        root: PathBuf,
        source: PathBuf,
        issue: PathBuf,
        sessions: Mutex<Vec<Value>>,
        session_gets: AtomicUsize,
        pause_on_get: AtomicUsize,
        admit_entered: Arc<Notify>,
        admit_release: Arc<Notify>,
    }

    let admit_entered = Arc::new(Notify::new());
    let admit_release = Arc::new(Notify::new());
    let fixture = Arc::new(Fixture {
        root: main_canon.clone(),
        source: source_canon.clone(),
        issue: issue_canon.clone(),
        sessions: Mutex::new(vec![session_row(
            "ses_panel_deadlock_item",
            "prj_panel_deadlock",
            None,
            source_canon.to_str().unwrap(),
        )]),
        session_gets: AtomicUsize::new(0),
        pause_on_get: AtomicUsize::new(usize::MAX),
        admit_entered: admit_entered.clone(),
        admit_release: admit_release.clone(),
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
                                u.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                            })
                            .unwrap_or_else(|| f.root.to_string_lossy().into_owned());
                        Json(json!({
                            "directory": requested,
                            "project": {"id": "prj_panel_deadlock", "directory": f.root, "canonical": f.root}
                        }))
                        .into_response()
                    }
                    (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        let mut list = vec![json!({"directory": f.root}), json!({"directory": f.issue})];
                        if f.source.exists() {
                            list.push(json!({"directory": f.source}));
                        }
                        Json(Value::Array(list)).into_response()
                    }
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
                    (Method::GET, "/api/session/ses_panel_deadlock_item") => {
                        let n = f.session_gets.fetch_add(1, Ordering::SeqCst);
                        if n == f.pause_on_get.load(Ordering::SeqCst) {
                            f.admit_entered.notify_one();
                            f.admit_release.notified().await;
                        }
                        let row = f
                            .sessions
                            .lock()
                            .unwrap()
                            .iter()
                            .find(|s| s["id"] == "ses_panel_deadlock_item")
                            .cloned()
                            .unwrap();
                        Json(json!({"data": row})).into_response()
                    }
                    (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                        let id = p.trim_start_matches("/api/session/").trim_end_matches("/move");
                        let payload: Value = serde_json::from_slice(&body).unwrap();
                        let dest = payload["directory"].as_str().unwrap();
                        cascade_move(&mut f.sessions.lock().unwrap(), id, dest);
                        Json(json!({"ok": true})).into_response()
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

    let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_panel_deadlock");
    let endpoint = app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(10)).await.unwrap();
    let cat = catalogue(&app, &ws, false).await.unwrap();
    let source_slug = cat.trees.iter().find(|t| t.registered() == source_canon).unwrap().slug.clone();

    let expected = panel_items::plan(&app, &ws, "ses_panel_deadlock_item", &target).await.unwrap();
    // Next GETs during `apply`: #1 = plan(), #2 = ensure_branch -> admit() while `hold` is held.
    let before = fixture.session_gets.load(Ordering::SeqCst);
    fixture.pause_on_get.store(before + 1, Ordering::SeqCst);

    let apply_task = tokio::spawn(panel_items::apply(
        app.clone(),
        ws.clone(),
        endpoint,
        Principal(CancellationToken::new()),
        "ses_panel_deadlock_item".into(),
        target,
        expected,
        |_| Ok(()),
    ));

    tokio::time::timeout(Duration::from_secs(10), admit_entered.notified())
        .await
        .expect("panel_items::apply must enter admit() while holding checkout fence");

    let remove_task = tokio::spawn(remove_owned(
        app.clone(),
        ws_id.to_string(),
        source_slug,
        false,
        Principal(CancellationToken::new()),
    ));

    let source_key = fence::identity(&source_canon);
    let wait_blocked = tokio::time::Instant::now() + Duration::from_secs(10);
    while !fence::is_blocked(&source_key) {
        assert!(tokio::time::Instant::now() < wait_blocked, "remove_owned must acquire topology and block fence");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    admit_release.notify_one();

    let (remove_res, apply_res) = tokio::time::timeout(Duration::from_secs(10), async {
        (remove_task.await.unwrap(), apply_task.await.unwrap())
    })
    .await
    .expect("concurrent panel_items::apply and remove_owned must not AB-BA deadlock");

    assert_eq!(remove_res.unwrap(), Status::NO_CONTENT);
    assert_eq!(apply_res.unwrap_err().0, Status::CONFLICT);

    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
