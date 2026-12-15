//! Regression tests for worktree mutation concurrency, `same_destination` checks,
//! and rollback safety in `panel_items`, `remove`, and `placement`.
use super::{Move, catalogue, place, remove::remove_owned};
use crate::{App, Workspace, auth::Principal, extensions::work_items as panel_items, git::work_items::Target, worktrees::fence};
use axum::{
    Extension, Json, Router,
    extract::{Path as Route, Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

async fn run_git(dir: &Path, args: &[&str]) {
    let out = crate::git::command(dir, args).output().await.unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn make_app(dir: &Path, root: &Path, addr: std::net::SocketAddr, project_id: &str) -> (Arc<App>, Uuid, Workspace) {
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
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let dir_canon = dunce::canonicalize(dir).unwrap();
    let app = Arc::new(App::new(
        auth,
        0,
        dir.to_path_buf(),
        dir_canon,
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws_id = Uuid::new_v4();
    let ws = Workspace {
        id: ws_id,
        request_id: None,
        path: root.to_path_buf(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({
            "directory": root,
            "project": {"id": project_id, "directory": root, "canonical": root}
        }),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    (app, ws_id, ws)
}

fn session_row(id: &str, project_id: &str, parent: Option<&str>, dir: &str) -> Value {
    let mut row = json!({
        "id": id,
        "projectID": project_id,
        "location": { "directory": dir },
    });
    if let Some(parent_id) = parent {
        row["parentID"] = json!(parent_id);
    }
    row
}

fn cascade_move(rows: &mut [Value], id: &str, target_dir: &str) {
    let Some(prev_dir) =
        rows.iter().find(|s| s["id"] == id).and_then(|s| s["location"]["directory"].as_str()).map(str::to_owned)
    else {
        return;
    };
    let mut moving = HashSet::from([id.to_owned()]);
    loop {
        let mut grew = false;
        for row in rows.iter() {
            let rid = row["id"].as_str().unwrap();
            if !moving.contains(rid)
                && row["location"]["directory"].as_str() == Some(prev_dir.as_str())
                && row["parentID"].as_str().is_some_and(|p| moving.contains(p))
            {
                moving.insert(rid.to_owned());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for row in rows.iter_mut() {
        if row["id"].as_str().is_some_and(|rid| moving.contains(rid)) {
            row["location"]["directory"] = json!(target_dir);
        }
    }
}

fn touch_git_config(repo_root: &Path) {
    let config = repo_root.join(".git").join("config");
    let mut content = std::fs::read_to_string(&config).unwrap();
    content.push_str("\n# touched-by-regression-test\n");
    std::fs::write(&config, content).unwrap();
}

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

#[tokio::test]
async fn remove_rollback_guards_active_descendants_unexpected_children_and_placement_state() {
    let _serial = crate::git::test_git_serial().await;

    #[derive(Clone, Copy)]
    enum Mode {
        ActiveChild,
        UnexpectedDescendant,
        CleanRollbackChecksGuards,
    }

    for mode in [Mode::ActiveChild, Mode::UnexpectedDescendant, Mode::CleanRollbackChecksGuards] {
        let label = match mode {
            Mode::ActiveChild => "remove-rb-active-child",
            Mode::UnexpectedDescendant => "remove-rb-unexpected-child",
            Mode::CleanRollbackChecksGuards => "remove-rb-placement-guards",
        };
        let dir = crate::shared::test_dir(label);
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

        struct GuardFixture {
            root: PathBuf,
            target: PathBuf,
            mode: Mode,
            sessions: Mutex<Vec<Value>>,
            active: Mutex<HashMap<String, Value>>,
            moves: Mutex<Vec<(String, String)>>,
            delete_seen: AtomicBool,
            app_slot: Mutex<Option<Arc<App>>>,
            child_guard_observed: AtomicBool,
        }

        let fixture = Arc::new(GuardFixture {
            root: main_canon.clone(),
            target: target_canon.clone(),
            mode,
            sessions: Mutex::new(vec![
                session_row("ses_rb_guard_parent", "prj_rb_guard", None, target_canon.to_str().unwrap()),
                session_row(
                    "ses_rb_guard_child",
                    "prj_rb_guard",
                    Some("ses_rb_guard_parent"),
                    target_canon.to_str().unwrap(),
                ),
            ]),
            active: Mutex::new(HashMap::new()),
            moves: Mutex::new(Vec::new()),
            delete_seen: AtomicBool::new(false),
            app_slot: Mutex::new(None),
            child_guard_observed: AtomicBool::new(false),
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
                                "project": {"id": "prj_rb_guard", "directory": f.root, "canonical": f.root}
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => {
                            Json(json!([{"directory": f.root}, {"directory": f.target}])).into_response()
                        }
                        (Method::GET, "/api/debug/location" | "/api/project") => Json(json!([])).into_response(),
                        (Method::GET, "/api/shell" | "/api/pty") => Json(json!({"data": []})).into_response(),
                        (Method::GET, "/api/session/active") => {
                            let map = f.active.lock().unwrap().clone();
                            Json(json!({"data": map})).into_response()
                        }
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
                            let id = p.trim_start_matches("/api/session/").trim_end_matches("/move").to_owned();
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let dest = payload["directory"].as_str().unwrap().to_owned();
                            if f.delete_seen.load(Ordering::SeqCst)
                                && let Some(app) = f.app_slot.lock().unwrap().clone()
                            {
                                // Take snapshot during rollback move: `changed_since(now, ["ses_child"])` is true
                                // only when `ses_child` has an active in-flight placement mutation guard.
                                let rev = app.session_placement_snapshot();
                                if app.session_placement_changed_since(rev, &["ses_rb_guard_child".to_owned()]) {
                                    f.child_guard_observed.store(true, Ordering::SeqCst);
                                }
                            }
                            f.moves.lock().unwrap().push((id.clone(), dest.clone()));
                            cascade_move(&mut f.sessions.lock().unwrap(), &id, &dest);
                            Json(json!({"ok": true})).into_response()
                        }
                        (Method::DELETE, "/api/worktree") => {
                            f.delete_seen.store(true, Ordering::SeqCst);
                            match f.mode {
                                Mode::ActiveChild => {
                                    f.active
                                        .lock()
                                        .unwrap()
                                        .insert("ses_rb_guard_child".into(), json!({"status": "busy"}));
                                }
                                Mode::UnexpectedDescendant => {
                                    f.sessions.lock().unwrap().push(session_row(
                                        "ses_rb_guard_intruder",
                                        "prj_rb_guard",
                                        Some("ses_rb_guard_parent"),
                                        f.root.to_str().unwrap(),
                                    ));
                                }
                                Mode::CleanRollbackChecksGuards => {}
                            }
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
        let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_rb_guard");
        *fixture.app_slot.lock().unwrap() = Some(app.clone());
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
        let moves = fixture.moves.lock().unwrap().clone();
        match mode {
            Mode::ActiveChild => {
                assert_eq!(err.0, Status::CONFLICT);
                assert_eq!(err.1["error"], "Active sessions block this operation");
                assert_eq!(moves.len(), 1, "active child must block rollback before parent moves");
            }
            Mode::UnexpectedDescendant => {
                assert_eq!(err.0, Status::CONFLICT);
                assert_eq!(err.1["error"], "Evacuation rollback requires manual reconciliation");
                assert_eq!(moves.len(), 1, "unexpected descendant at root must block rollback before parent moves");
            }
            Mode::CleanRollbackChecksGuards => {
                assert_eq!(err.0, Status::BAD_GATEWAY);
                assert_eq!(moves.len(), 2, "evacuation + parent rollback move");
                assert!(
                    fixture.child_guard_observed.load(Ordering::SeqCst),
                    "rollback must hold family placement-mutation guards for descendants"
                );
            }
        }

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[tokio::test]
async fn place_rollback_checks_inactive_and_unexpected_descendants() {
    let _serial = crate::git::test_git_serial().await;

    #[derive(Clone, Copy)]
    enum Mode {
        ActiveChild,
        UnexpectedDescendant,
    }

    for mode in [Mode::ActiveChild, Mode::UnexpectedDescendant] {
        let label = match mode {
            Mode::ActiveChild => "place-rb-active-child",
            Mode::UnexpectedDescendant => "place-rb-unexpected-child",
        };
        let dir = crate::shared::test_dir(label);
        let main_repo = dir.join("repo");
        std::fs::create_dir_all(&main_repo).unwrap();
        run_git(&main_repo, &["init", "-q", "-b", "main"]).await;
        run_git(&main_repo, &["config", "user.email", "test@example.com"]).await;
        run_git(&main_repo, &["config", "user.name", "Test"]).await;
        std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
        run_git(&main_repo, &["add", "README.md"]).await;
        run_git(&main_repo, &["commit", "-q", "-m", "init"]).await;

        let wt_feature = dir.join("wt-feature");
        let wt_other = dir.join("wt-other");
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "feature", wt_feature.to_str().unwrap()]).await;
        run_git(&main_repo, &["worktree", "add", "-q", "-b", "other", wt_other.to_str().unwrap()]).await;
        let main_canon = dunce::canonicalize(&main_repo).unwrap();
        let feature_canon = dunce::canonicalize(&wt_feature).unwrap();
        let other_canon = dunce::canonicalize(&wt_other).unwrap();

        struct PlaceRollbackFixture {
            root: PathBuf,
            feature: PathBuf,
            other: PathBuf,
            mode: Mode,
            sessions: Mutex<Vec<Value>>,
            active: Mutex<HashMap<String, Value>>,
            moves: Mutex<Vec<String>>,
        }

        let fixture = Arc::new(PlaceRollbackFixture {
            root: main_canon.clone(),
            feature: feature_canon.clone(),
            other: other_canon.clone(),
            mode,
            sessions: Mutex::new(vec![
                session_row("ses_place_rb_root", "prj_place_rb", None, main_canon.to_str().unwrap()),
                session_row(
                    "ses_place_rb_child",
                    "prj_place_rb",
                    Some("ses_place_rb_root"),
                    main_canon.to_str().unwrap(),
                ),
                session_row(
                    "ses_place_rb_fail",
                    "prj_place_rb",
                    Some("ses_place_rb_root"),
                    other_canon.to_str().unwrap(),
                ),
            ]),
            active: Mutex::new(HashMap::new()),
            moves: Mutex::new(Vec::new()),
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
                                "project": {"id": "prj_place_rb", "directory": f.root, "canonical": f.root}
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => Json(json!([
                            {"directory": f.root},
                            {"directory": f.feature},
                            {"directory": f.other},
                        ]))
                        .into_response(),
                        (Method::GET, "/api/session/active") => {
                            let map = f.active.lock().unwrap().clone();
                            Json(json!({"data": map})).into_response()
                        }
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
                        (Method::GET, p) if p.starts_with("/api/session/") => {
                            let id = p.trim_start_matches("/api/session/");
                            let row = f.sessions.lock().unwrap().iter().find(|s| s["id"] == id).cloned();
                            match row {
                                Some(row) => Json(json!({"data": row})).into_response(),
                                None => Status::NOT_FOUND.into_response(),
                            }
                        }
                        (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                            let id = p.trim_start_matches("/api/session/").trim_end_matches("/move").to_owned();
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let dest = payload["directory"].as_str().unwrap().to_owned();
                            f.moves.lock().unwrap().push(id.clone());
                            if id == "ses_place_rb_fail" {
                                match f.mode {
                                    Mode::ActiveChild => {
                                        f.active
                                            .lock()
                                            .unwrap()
                                            .insert("ses_place_rb_child".into(), json!({"status": "busy"}));
                                    }
                                    Mode::UnexpectedDescendant => {
                                        f.sessions.lock().unwrap().push(session_row(
                                            "ses_place_rb_intruder",
                                            "prj_place_rb",
                                            Some("ses_place_rb_root"),
                                            f.feature.to_str().unwrap(),
                                        ));
                                    }
                                }
                                return Status::INTERNAL_SERVER_ERROR.into_response();
                            }
                            cascade_move(&mut f.sessions.lock().unwrap(), &id, &dest);
                            Json(json!({"ok": true})).into_response()
                        }
                        _ => Status::NOT_IMPLEMENTED.into_response(),
                    }
                }
            }
        }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let http = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let (app, ws_id, ws) = make_app(&dir, &main_canon, addr, "prj_place_rb");
        let feature_slug = catalogue(&app, &ws, false)
            .await
            .unwrap()
            .trees
            .iter()
            .find(|t| t.registered() == feature_canon)
            .unwrap()
            .slug
            .clone();

        let err = place(
            State(app.clone()),
            Route((ws_id.to_string(), "ses_place_rb_root".into())),
            Extension(Principal(CancellationToken::new())),
            Json(Move { worktree_slug: feature_slug }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::CONFLICT);
        match mode {
            Mode::ActiveChild => assert_eq!(err.1["error"], "Active sessions block this operation"),
            Mode::UnexpectedDescendant => assert_eq!(err.1["error"], "Session move requires manual recovery"),
        }
        assert_eq!(
            *fixture.moves.lock().unwrap(),
            vec!["ses_place_rb_root", "ses_place_rb_fail"],
            "rollback must abort before issuing a cascading move on ses_place_rb_root"
        );

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
