use super::remove::{clean, no_blockers};
use super::{Catalogue, Create, Tree, create, family};
use crate::{App, Workspace};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[test]
fn family_requires_complete_acyclic_parentage() {
    let root = json!({"id":"root"});
    let child = json!({"id":"child","parentID":"root"});
    let orphan = json!({"id":"orphan","parentID":"missing"});
    let (id, members) = family(&[child.clone(), orphan.clone(), root.clone()], "child").unwrap();
    assert_eq!(id, "root");
    assert_eq!(members, [root, child.clone()]);
    assert!(family(&[child], "child").is_err());
    assert!(family(&[orphan], "orphan").is_err());
    let cycle = [json!({"id":"root","parentID":"child"}), json!({"id":"child","parentID":"root"})];
    assert!(family(&cycle, "child").is_err());
}

#[tokio::test]
async fn no_blockers_handles_large_daemon_inventory_above_legacy_caps() {
    use axum::{Router, extract::Request, response::IntoResponse, routing::any};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[derive(Clone)]
    struct State {
        target_dir: String,
        mode: Arc<AtomicUsize>, // 0 = clean, 1 = session #550 owns target, 2 = session #550 has running pty in target
    }

    async fn fake_native(
        axum::extract::State(st): axum::extract::State<State>,
        req: Request,
    ) -> axum::response::Response {
        let path = req.uri().path();
        match path {
            "/api/debug/location" => {
                let mode = st.mode.load(Ordering::Relaxed);
                let rows: Vec<Value> = (0..110)
                    .map(|i| {
                        if mode == 4 && i == 109 {
                            json!({"directory": format!("/remote/loc-{i}"), "workspaceID": "ws_remote"})
                        } else {
                            json!({"directory": format!("/other/loc-{i}")})
                        }
                    })
                    .collect();
                Json(json!(rows)).into_response()
            }
            "/api/shell" | "/api/pty" => Json(json!({"data": []})).into_response(),
            "/api/project" => {
                let rows: Vec<Value> = (0..40).map(|i| json!({"id": format!("prj_{i:02}")})).collect();
                Json(json!(rows)).into_response()
            }
            "/api/session" => {
                let query = req.uri().query().unwrap_or_default();
                let project = reqwest::Url::parse(&format!("http://localhost/?{query}"))
                    .ok()
                    .and_then(|u| u.query_pairs().find(|(k, _)| k == "project").map(|(_, v)| v.into_owned()))
                    .unwrap_or_default();
                let idx: usize = project.strip_prefix("prj_").and_then(|s| s.parse().ok()).unwrap_or(0);
                // 40 projects * 14 sessions = 560 sessions (> 512 legacy cap).
                let mode = st.mode.load(Ordering::Relaxed);
                let data: Vec<Value> = (0..14)
                    .map(|j| {
                        let sid = format!("ses_{idx:02}_{j:02}");
                        let dir = if matches!(mode, 1 | 3) && idx == 39 && j == 13 {
                            st.target_dir.clone()
                        } else {
                            format!("/other/prj-{idx}")
                        };
                        let location = if mode == 3 && idx == 39 && j == 13 {
                            json!({"directory": dir, "workspaceID": "ws_remote"})
                        } else {
                            json!({"directory": dir})
                        };
                        json!({
                            "id": sid,
                            "projectID": project,
                            "location": location
                        })
                    })
                    .collect();
                Json(json!({"data": data, "cursor": {"next": null}})).into_response()
            }
            p if p.starts_with("/api/experimental/session/") && p.ends_with("/terminal") => {
                let mode = st.mode.load(Ordering::Relaxed);
                if mode == 2 && p == "/api/experimental/session/ses_39_13/terminal" {
                    Json(json!({"data": [{"id": "pty_block", "status": "running", "cwd": st.target_dir}]}))
                        .into_response()
                } else {
                    Json(json!({"data": []})).into_response()
                }
            }
            _ => Status::NOT_FOUND.into_response(),
        }
    }

    let dir = crate::shared::test_dir("linked-m5-large-inventory");
    let main_dir = dir.join("main");
    let target_dir = dir.join("feature");
    std::fs::create_dir_all(&main_dir).unwrap();
    std::fs::create_dir_all(&target_dir).unwrap();
    let main_dir = dunce::canonicalize(&main_dir).unwrap();
    let target_dir = dunce::canonicalize(&target_dir).unwrap();
    let target_str = target_dir.to_string_lossy().into_owned();

    let mode = Arc::new(AtomicUsize::new(0));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = crate::opencode::Native::test_connection(listener.local_addr().unwrap());
    let st = State { target_dir: target_str.clone(), mode: Arc::clone(&mode) };
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(st)).await.unwrap()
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
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let target = Tree::test_stub(target_dir.clone(), main_dir.join(".git"), "worktree-feature", Some("feature"));
    let cat = Catalogue::new("prj_00".into(), vec![target.clone()], dir.clone(), main_dir, 0);

    // 1. 110 locations, 40 projects, 560 sessions with no blockers -> Ok(())
    no_blockers(&app, &target, &cat, false).await.unwrap();

    // 2. Session #560 in project #39 owns target -> 409 Conflict
    mode.store(1, Ordering::Relaxed);
    let err = no_blockers(&app, &target, &cat, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);

    // 3. Session #560 has a running persistent terminal in target -> 409 Conflict
    mode.store(2, Ordering::Relaxed);
    let err = no_blockers(&app, &target, &cat, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);

    // 4. Session #560 in project #39 carries workspaceID AND directory in target -> still 409 Conflict
    mode.store(3, Ordering::Relaxed);
    let err = no_blockers(&app, &target, &cat, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);

    // 5. Remote location with workspaceID in /api/debug/location -> fails closed (409 Conflict)
    mode.store(4, Ordering::Relaxed);
    let err = no_blockers(&app, &target, &cat, false).await.unwrap_err();
    assert_eq!(err.0, Status::CONFLICT);

    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn clean_never_runs_submodule_filter_driver() {
    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("linked-m4-submodule-clean");
    let sub_origin = dir.join("sub-origin");
    let parent = dir.join("parent");
    let marker = dir.join("submodule-filter-ran");
    std::fs::create_dir_all(&sub_origin).unwrap();
    std::fs::create_dir_all(&parent).unwrap();

    let run_git = |cwd: &Path, args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };

    run_git(&sub_origin, &["init", "-q"]);
    run_git(&sub_origin, &["config", "user.name", "test"]);
    run_git(&sub_origin, &["config", "user.email", "test@example.com"]);
    std::fs::write(sub_origin.join("data.txt"), "v1\n").unwrap();
    std::fs::write(sub_origin.join(".gitattributes"), "*.txt filter=subf -text\n").unwrap();
    run_git(&sub_origin, &["add", "."]);
    run_git(&sub_origin, &["commit", "-q", "-m", "sub init"]);

    run_git(&parent, &["init", "-q"]);
    run_git(&parent, &["config", "user.name", "test"]);
    run_git(&parent, &["config", "user.email", "test@example.com"]);
    run_git(
        &parent,
        &["-c", "protocol.file.allow=always", "submodule", "add", "-q", sub_origin.to_str().unwrap(), "sub"],
    );
    run_git(&parent, &["commit", "-q", "-m", "add submodule"]);

    // Configure filter ONLY inside the submodule and modify its tracked file.
    let sub_dir = parent.join("sub");
    let marker_posix = marker.to_string_lossy().replace('\\', "/");
    run_git(&sub_dir, &["config", "filter.subf.clean", &format!("sh -c 'touch \"{marker_posix}\" && cat'")]);
    std::fs::write(sub_dir.join("data.txt"), "v2\n").unwrap();

    let parent_canon = dunce::canonicalize(&parent).unwrap();
    let target = Tree::test_stub(parent_canon.clone(), parent_canon.join(".git"), "root", Some("main"));
    clean(&target).await.unwrap();
    assert!(!marker.exists(), "clean() must never execute a submodule-local filter driver");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn create_completes_when_caller_disconnects_mid_flight() {
    use axum::response::IntoResponse;
    use std::sync::Arc;
    use uuid::Uuid;

    let _serial = crate::git::test_git_serial().await;
    let dir = crate::shared::test_dir("linked-create-disconnect");
    let main_dir = dir.join("main");
    std::fs::create_dir_all(&main_dir).unwrap();

    let run_git = |cwd: &Path, args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(cwd).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };

    run_git(&main_dir, &["init", "-q", "-b", "main"]);
    run_git(&main_dir, &["config", "user.name", "test"]);
    run_git(&main_dir, &["config", "user.email", "test@example.com"]);
    std::fs::write(main_dir.join("README.md"), "hello\n").unwrap();
    run_git(&main_dir, &["add", "."]);
    run_git(&main_dir, &["commit", "-q", "-m", "init"]);
    let main_canon = dunce::canonicalize(&main_dir).unwrap();

    struct CreateFixture {
        root: PathBuf,
        created: std::sync::Mutex<Option<PathBuf>>,
        paused_once: std::sync::atomic::AtomicBool,
        after_post_reached: Arc<tokio::sync::Notify>,
        after_post_release: Arc<tokio::sync::Notify>,
    }

    let after_post_reached = Arc::new(tokio::sync::Notify::new());
    let after_post_release = Arc::new(tokio::sync::Notify::new());
    let fixture = Arc::new(CreateFixture {
        root: main_canon.clone(),
        created: std::sync::Mutex::new(None),
        paused_once: std::sync::atomic::AtomicBool::new(false),
        after_post_reached: after_post_reached.clone(),
        after_post_release: after_post_release.clone(),
    });

    let fake_router = axum::Router::new().fallback(axum::routing::any({
        let fixture = fixture.clone();
        move |req: axum::extract::Request| {
            let fixture = fixture.clone();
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
                            .unwrap_or_else(|| fixture.root.to_string_lossy().into_owned());
                        Json(json!({
                            "directory": requested,
                            "project": {
                                "id": "prj_create_disconnect",
                                "directory": fixture.root,
                                "canonical": fixture.root,
                            }
                        }))
                        .into_response()
                    }
                    (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                    (Method::GET, "/api/worktree") => {
                        let created = fixture.created.lock().unwrap().clone();
                        if created.is_some() && !fixture.paused_once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            fixture.after_post_reached.notify_one();
                            fixture.after_post_release.notified().await;
                        }
                        let mut items = vec![json!({"directory": fixture.root})];
                        if let Some(dir) = created {
                            items.push(json!({"directory": dir}));
                        }
                        Json(Value::Array(items)).into_response()
                    }
                    (Method::POST, "/api/worktree") => {
                        let payload: Value = serde_json::from_slice(&body).unwrap();
                        let rev = payload["branch"].as_str().unwrap();
                        let parent = PathBuf::from(payload["directory"].as_str().unwrap());
                        let name = payload["name"].as_str().unwrap();
                        let checkout = parent.join(name);
                        let out = crate::git::command(
                            &fixture.root,
                            &["worktree", "add", "--detach", checkout.to_str().unwrap(), rev],
                        )
                        .output()
                        .await
                        .unwrap();
                        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
                        let checkout_canon = dunce::canonicalize(&checkout).unwrap();
                        *fixture.created.lock().unwrap() = Some(checkout_canon.clone());
                        Json(json!({"directory": checkout_canon})).into_response()
                    }
                    _ => Status::NOT_IMPLEMENTED.into_response(),
                }
            }
        }
    }));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move { axum::serve(listener, fake_router).await.unwrap() });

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
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        main_canon.clone(),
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
        path: main_canon.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": main_canon, "project": {"id": "prj_create_disconnect", "directory": main_canon, "canonical": main_canon}}),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws);
    let sub = app.events.subscribe();

    let caller = tokio::spawn(create(
        State(app.clone()),
        Route(ws_id.to_string()),
        Json(Create { slug: "feature-detached".into(), branch: None, from_slug: None }),
    ));

    tokio::time::timeout(Duration::from_secs(15), after_post_reached.notified())
        .await
        .expect("create should reach post-POST inventory read");
    let checkout = fixture.created.lock().unwrap().clone().expect("POST /api/worktree must have run");
    assert!(run_git(&checkout, &["branch", "--show-current"]).is_empty(), "checkout starts detached");

    // Simulate an HTTP client disconnect mid-flight by dropping the handler future.
    caller.abort();
    let _ = caller.await;

    after_post_release.notify_one();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut announced = false;
    while tokio::time::Instant::now() < deadline {
        while let crate::events::Next::Frame(frame) = app.events.pop(&sub) {
            if let Ok(event) = serde_json::from_str::<Value>(&frame)
                && event["type"] == "workspace.worktreesChanged"
                && event["workspaceId"] == ws_id.to_string()
            {
                announced = true;
            }
        }
        if announced {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(announced, "detached create must still finish and announce workspace.worktreesChanged");
    assert_eq!(
        run_git(&checkout, &["branch", "--show-current"]),
        "feature-detached",
        "detached create must finish switching the new worktree onto the requested branch"
    );

    http.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn within_rejects_non_local_paths_and_matches_case_insensitively_on_windows() {
    let dir = crate::shared::test_dir("linked-within-paths");
    let root = dir.join("Repo");
    let wt = dir.join("WorkTree");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&wt).unwrap();
    let root_canon = dunce::canonicalize(&root).unwrap();
    let wt_canon = dunce::canonicalize(&wt).unwrap();
    let target = Tree::test_stub(wt_canon.clone(), root_canon.join(".git"), "worktree-wt", Some("wt"));

    for rejected in [
        r"\\evil-host\share\WorkTree",
        r"//evil-host/share/WorkTree",
        r"\\.\pipe\probe",
        r"\\?\C:\WorkTree",
        "relative/path",
        "",
    ] {
        assert!(!super::placement::within(&target, rejected), "must reject {rejected}");
    }
    let parent_escape = format!("{}\\..\\Repo", wt_canon.to_string_lossy());
    assert!(!super::placement::within(&target, &parent_escape));
    let sibling_prefix = format!("{}2\\sub", wt_canon.to_string_lossy());
    assert!(!super::placement::within(&target, &sibling_prefix));

    let missing_child = wt_canon.join("missing").join("sub");
    assert!(super::placement::within(&target, missing_child.to_str().unwrap()));

    #[cfg(windows)]
    {
        let toggled = missing_child.to_string_lossy().to_uppercase();
        assert!(super::placement::within(&target, &toggled), "must match non-existent case-differing subfolder");
        let lowered = missing_child.to_string_lossy().to_lowercase();
        assert!(super::placement::within(&target, &lowered), "must match lowercase non-existent subfolder");
        let device = format!("{}\\NUL", wt_canon.to_string_lossy());
        assert!(!super::placement::within(&target, &device), "must reject Windows device name");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn create_fast_rejects_empty_and_whitespace_branch() {
    use std::sync::Arc;

    let dir = crate::shared::test_dir("linked-create-empty-branch");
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
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));

    for slug in ["", "   ", "\t\n"] {
        let err = create(
            State(app.clone()),
            Route("missing-workspace".into()),
            Json(Create { slug: slug.into(), branch: None, from_slug: None }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::BAD_REQUEST, "slug={slug:?}");
        assert_eq!(err.1["error"], "Invalid worktree branch");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn create_rolls_back_worktree_when_verification_fails_after_post() {
    use axum::response::IntoResponse;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use uuid::Uuid;

    let _serial = crate::git::test_git_serial().await;

    for omit_on_scan in [2usize, 3usize] {
        let label = format!("linked-create-verify-rollback-{omit_on_scan}");
        let dir = crate::shared::test_dir(&label);
        let main_dir = dir.join("main");
        std::fs::create_dir_all(&main_dir).unwrap();

        let run_git = |cwd: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(cwd).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        run_git(&main_dir, &["init", "-q", "-b", "main"]);
        run_git(&main_dir, &["config", "user.name", "test"]);
        run_git(&main_dir, &["config", "user.email", "test@example.com"]);
        std::fs::write(main_dir.join("README.md"), "hello\n").unwrap();
        run_git(&main_dir, &["add", "."]);
        run_git(&main_dir, &["commit", "-q", "-m", "init"]);
        let main_canon = dunce::canonicalize(&main_dir).unwrap();

        struct VerifyFixture {
            root: PathBuf,
            created: Mutex<Option<PathBuf>>,
            deleted: Mutex<Vec<(String, bool)>>,
            worktree_gets: AtomicUsize,
            omit_on_scan: usize,
        }

        let fixture = Arc::new(VerifyFixture {
            root: main_canon.clone(),
            created: Mutex::new(None),
            deleted: Mutex::new(Vec::new()),
            worktree_gets: AtomicUsize::new(0),
            omit_on_scan,
        });

        let fake_router = axum::Router::new().fallback(axum::routing::any({
            let fixture = fixture.clone();
            move |req: axum::extract::Request| {
                let fixture = fixture.clone();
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
                                .unwrap_or_else(|| fixture.root.to_string_lossy().into_owned());
                            Json(json!({
                                "directory": requested,
                                "project": {
                                    "id": "prj_create_rollback",
                                    "directory": fixture.root,
                                    "canonical": fixture.root,
                                }
                            }))
                            .into_response()
                        }
                        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
                        (Method::GET, "/api/worktree") => {
                            let call = fixture.worktree_gets.fetch_add(1, Ordering::SeqCst);
                            let mut items = vec![json!({"directory": fixture.root})];
                            if call != fixture.omit_on_scan
                                && let Some(created) = fixture.created.lock().unwrap().clone()
                            {
                                items.push(json!({"directory": created}));
                            }
                            Json(Value::Array(items)).into_response()
                        }
                        (Method::POST, "/api/worktree") => {
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let rev = payload["branch"].as_str().unwrap();
                            let parent = PathBuf::from(payload["directory"].as_str().unwrap());
                            let name = payload["name"].as_str().unwrap();
                            let checkout = parent.join(name);
                            let out = crate::git::command(
                                &fixture.root,
                                &["worktree", "add", "--detach", checkout.to_str().unwrap(), rev],
                            )
                            .output()
                            .await
                            .unwrap();
                            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
                            let checkout_canon = dunce::canonicalize(&checkout).unwrap();
                            *fixture.created.lock().unwrap() = Some(checkout_canon.clone());
                            Json(json!({"directory": checkout_canon})).into_response()
                        }
                        (Method::DELETE, "/api/worktree") => {
                            let payload: Value = serde_json::from_slice(&body).unwrap();
                            let directory = payload["directory"].as_str().unwrap().to_owned();
                            let force = payload["force"].as_bool().unwrap();
                            fixture.deleted.lock().unwrap().push((directory.clone(), force));
                            let out = crate::git::command(&fixture.root, &["worktree", "remove", &directory])
                                .output()
                                .await
                                .unwrap();
                            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
                            *fixture.created.lock().unwrap() = None;
                            Status::NO_CONTENT.into_response()
                        }
                        _ => Status::NOT_IMPLEMENTED.into_response(),
                    }
                }
            }
        }));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let http = tokio::spawn(async move { axum::serve(listener, fake_router).await.unwrap() });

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
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            main_canon.clone(),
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
            path: main_canon.clone(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{ws_id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": main_canon, "project": {"id": "prj_create_rollback", "directory": main_canon, "canonical": main_canon}}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws);

        let err = create(
            State(app.clone()),
            Route(ws_id.to_string()),
            Json(Create { slug: format!("feature-rollback-{omit_on_scan}"), branch: None, from_slug: None }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, Status::BAD_GATEWAY);

        let deleted = fixture.deleted.lock().unwrap().clone();
        assert_eq!(deleted.len(), 1, "verification failure at scan {omit_on_scan} must delete leaked worktree");
        assert!(!deleted[0].1, "verification rollback delete must be non-forced");
        assert!(!Path::new(&deleted[0].0).exists(), "rolled-back worktree must be removed from disk");

        http.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
