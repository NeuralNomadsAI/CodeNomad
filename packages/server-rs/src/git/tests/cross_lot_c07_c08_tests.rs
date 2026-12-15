use super::*;
use crate::{
    auth::Principal,
    worktrees::{fence, fence_test_trace::Pause},
};
use axum::{Extension, extract::Query};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn unstage_aborts_before_publish_when_workspace_changes_and_retries_cleanly() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("c07-c08-unstage-ws-change");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    raw_git(&repo, &["init", "-q"]);
    raw_git(&repo, &["config", "user.name", "test"]);
    raw_git(&repo, &["config", "user.email", "test@example.com"]);
    raw_git(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("a.txt"), "base\n").unwrap();
    raw_git(&repo, &["add", "a.txt"]);
    raw_git(&repo, &["commit", "-qm", "initial"]);

    let (app, id, _guard) = build_git_fixture("c07-c08-unstage", &repo).await;
    std::fs::write(repo.join("a.txt"), "staged\n").unwrap();
    let _ = stage(State(app.clone()), Route((id.clone(), "root".into())), Json(Paths { paths: vec!["a.txt".into()] }))
        .await
        .unwrap();
    assert_eq!(raw_git(&repo, &["diff", "--cached", "--name-only"]), b"a.txt\n");

    // Pause unstage right before lock.publish() while workspace identity changes concurrently.
    let (w, tree, origin) = repo_target(&app, &id, "root").await.unwrap();
    let pause = Arc::new(Pause { reached: Semaphore::new(0), release: Semaphore::new(0) });
    let paths = vec!["a.txt".to_owned()];
    let restore = unstage::BEFORE_PUBLISH.scope(
        pause.clone(),
        apply_paths_with(
            &w.path,
            false,
            &paths,
            || {
                if !tree.contains_live(&w.path) || !app.workspace_current(&origin) {
                    return Err(conflict("Worktree changed"));
                }
                Ok(())
            },
            |_| {},
        ),
    );
    let replace_workspace = async {
        pause.reached.acquire().await.unwrap().forget();
        assert!(repo.join(".git/index.lock").exists());
        app.inner.lock().unwrap().workspaces[0].created_at = "replaced".into();
        pause.release.add_permits(1);
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(restore, replace_workspace) })
            .await
            .unwrap();
    assert_eq!(result.unwrap_err().0, Status::CONFLICT);
    assert_eq!(
        raw_git(&repo, &["diff", "--cached", "--name-only"]),
        b"a.txt\n",
        "aborted unstage must not publish index changes"
    );
    assert!(!repo.join(".git/index.lock").exists(), "index.lock must be cleaned up on abort");

    // Restoring workspace identity and retrying unstage succeeds cleanly.
    app.inner.lock().unwrap().workspaces[0].created_at = origin.created_at;
    let _ =
        unstage(State(app.clone()), Route((id.clone(), "root".into())), Json(Paths { paths: vec!["a.txt".into()] }))
            .await
            .unwrap();
    assert!(raw_git(&repo, &["diff", "--cached", "--name-only"]).is_empty());
}

#[tokio::test]
async fn linked_worktree_remove_fence_blocks_git_discard_and_clean_retry_after_rollback_succeeds() {
    let _serial = test_git_serial().await;
    let dir = crate::shared::test_dir("c07-c08-remove-discard-retry");
    let main_repo = dir.join("repo");
    std::fs::create_dir_all(&main_repo).unwrap();
    raw_git(&main_repo, &["init", "-q", "-b", "main"]);
    raw_git(&main_repo, &["config", "user.name", "test"]);
    raw_git(&main_repo, &["config", "user.email", "test@example.com"]);
    raw_git(&main_repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(main_repo.join("README.md"), "ok\n").unwrap();
    raw_git(&main_repo, &["add", "README.md"]);
    raw_git(&main_repo, &["commit", "-qm", "init"]);

    let wt_linked = dir.join("wt-linked");
    raw_git(&main_repo, &["worktree", "add", "-q", "-b", "linked", wt_linked.to_str().unwrap()]);
    let main_canon = dunce::canonicalize(&main_repo).unwrap();
    let linked_canon = dunce::canonicalize(&wt_linked).unwrap();

    struct CrossFixture {
        root: PathBuf,
        target: PathBuf,
        sessions: Mutex<Vec<Value>>,
        evacuated: AtomicBool,
        paused_once: AtomicBool,
        fence_entered: Notify,
        fence_release: Notify,
    }

    let fixture = Arc::new(CrossFixture {
        root: main_canon.clone(),
        target: linked_canon.clone(),
        sessions: Mutex::new(vec![json!({
            "id": "ses_c07_c08_linked",
            "projectID": "prj_c07_c08",
            "location": { "directory": linked_canon.to_str().unwrap() },
        })]),
        evacuated: AtomicBool::new(false),
        paused_once: AtomicBool::new(false),
        fence_entered: Notify::new(),
        fence_release: Notify::new(),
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
                            "project": {"id": "prj_c07_c08", "directory": f.root, "canonical": f.root}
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
                        if f.evacuated.load(Ordering::SeqCst)
                            && fence::is_blocked(&fence::identity(&f.target))
                            && !f.paused_once.swap(true, Ordering::SeqCst)
                        {
                            f.fence_entered.notify_one();
                            f.fence_release.notified().await;
                        }
                        Json(json!([])).into_response()
                    }
                    (Method::GET, "/api/project") => Json(json!([])).into_response(),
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
                        let sid = p.trim_start_matches("/api/session/");
                        let row = f.sessions.lock().unwrap().iter().find(|s| s["id"] == sid).cloned();
                        match row {
                            Some(row) => Json(json!({"data": row})).into_response(),
                            None => Status::NOT_FOUND.into_response(),
                        }
                    }
                    (Method::POST, p) if p.starts_with("/api/session/") && p.ends_with("/move") => {
                        let sid = p.trim_start_matches("/api/session/").trim_end_matches("/move");
                        let payload: Value = serde_json::from_slice(&body).unwrap();
                        let dest = payload["directory"].as_str().unwrap().to_owned();
                        if dest == f.root.to_str().unwrap() {
                            f.evacuated.store(true, Ordering::SeqCst);
                        }
                        for row in f.sessions.lock().unwrap().iter_mut() {
                            if row["id"] == sid {
                                row["location"]["directory"] = json!(dest);
                            }
                        }
                        Json(json!({"ok": true})).into_response()
                    }
                    (Method::DELETE, "/api/worktree") => {
                        let payload: Value = serde_json::from_slice(&body).unwrap();
                        let directory = payload["directory"].as_str().unwrap();
                        let out = crate::git::command(&f.root, &["worktree", "remove", directory])
                            .output()
                            .await
                            .unwrap();
                        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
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
    let _guard = FixtureGuard { dir: dir.clone(), http };

    let auth = auth::Auth::new(auth::Settings {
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
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        main_canon.clone(),
        false,
        settings,
        Value::Null,
        opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws_id = Uuid::new_v4();
    let ws = Workspace {
        id: ws_id,
        request_id: None,
        path: main_canon.clone(),
        name: Some("c07-c08".into()),
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({
            "directory": main_canon,
            "project": {"id": "prj_c07_c08", "directory": main_canon, "canonical": main_canon}
        }),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    let id = ws_id.to_string();

    let slug = worktrees::linked::catalogue(&app, &ws, false)
        .await
        .unwrap()
        .trees
        .iter()
        .find(|t| t.registered() == linked_canon)
        .unwrap()
        .slug
        .clone();

    // Start non-force worktree removal: evacuates session to root, then pauses inside checkout fence.
    let remove_first = worktrees::linked::remove(
        State(app.clone()),
        Route((id.clone(), slug.clone())),
        Query(serde_json::from_value(json!({})).unwrap()),
        Extension(Principal(CancellationToken::new())),
    );
    let concurrent_git = async {
        fixture.fence_entered.notified().await;
        // Dirty the linked worktree while the checkout fence is held, and verify C07 mutations are refused (409).
        std::fs::write(linked_canon.join("README.md"), "dirty during verify\n").unwrap();
        let stage_err = stage(
            State(app.clone()),
            Route((id.clone(), slug.clone())),
            Json(Paths { paths: vec!["README.md".into()] }),
        )
        .await
        .unwrap_err();
        assert_eq!(stage_err.0, Status::CONFLICT);
        let discard_err = discard::confirmed_discard(
            State(app.clone()),
            Route((id.clone(), slug.clone())),
            Json(discard::ConfirmedDiscard {
                discard: discard::Discard { paths: vec!["README.md".into()], staged: false },
                also_unstaged: vec![],
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(discard_err.0, Status::CONFLICT);
        assert_eq!(std::fs::read_to_string(linked_canon.join("README.md")).unwrap(), "dirty during verify\n");
        fixture.fence_release.notify_one();
    };
    let (first_outcome, ()) =
        tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(remove_first, concurrent_git) })
            .await
            .unwrap();
    // First remove fails on final clean check and rolls back the evacuated session to wt-linked.
    assert_eq!(first_outcome.unwrap_err().0, Status::CONFLICT);
    assert!(linked_canon.exists());
    assert_eq!(
        fixture.sessions.lock().unwrap()[0]["location"]["directory"].as_str(),
        Some(linked_canon.to_str().unwrap()),
        "rollback must restore evacuated session back to linked worktree"
    );

    // Consumer cleans the linked worktree with C07 discard, then retries C08 remove cleanly.
    let _ = discard::confirmed_discard(
        State(app.clone()),
        Route((id.clone(), slug.clone())),
        Json(discard::ConfirmedDiscard {
            discard: discard::Discard { paths: vec!["README.md".into()], staged: false },
            also_unstaged: vec![],
        }),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read_to_string(linked_canon.join("README.md")).unwrap(), "ok\n");

    let second_outcome = worktrees::linked::remove(
        State(app.clone()),
        Route((id.clone(), slug.clone())),
        Query(serde_json::from_value(json!({})).unwrap()),
        Extension(Principal(CancellationToken::new())),
    )
    .await
    .unwrap();
    assert_eq!(second_outcome, Status::NO_CONTENT);
    assert!(!linked_canon.exists());
    assert_eq!(
        fixture.sessions.lock().unwrap()[0]["location"]["directory"].as_str(),
        Some(main_canon.to_str().unwrap()),
        "retry remove must evacuate session to main checkout"
    );
}
