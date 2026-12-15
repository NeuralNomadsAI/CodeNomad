//! Deterministic tests for warm `git-diff` / cold `git-status` filter-cache seeding and
//! target live-verification across root, subfolder, linked worktree, config edit, and removed HEAD.
use super::{FixtureGuard, raw_git, response_json};
use super::super::{GitTiming, config_guard, status_read, test_git_serial, with_timing};
use crate::{
    App, Workspace, auth, opencode, settings,
    worktrees::fence_test_trace::{REQUEST, Trace},
};
use axum::{
    Json, Router,
    extract::{Path as Route, Query, Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

struct MockWorktreeNative {
    main_root: PathBuf,
    extra: Mutex<Vec<PathBuf>>,
}

async fn mock_wt_native(State(state): State<Arc<MockWorktreeNative>>, request: Request) -> impl IntoResponse {
    match (request.method().clone(), request.uri().path()) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| state.main_root.to_string_lossy().into_owned());
            Json(json!({
                "directory": requested,
                "project": { "id": "project_diff_warm", "directory": state.main_root, "canonical": state.main_root },
            }))
            .into_response()
        }
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/worktree") => {
            let mut rows = vec![json!({"directory": state.main_root})];
            for dir in state.extra.lock().unwrap().iter() {
                rows.push(json!({"directory": dir}));
            }
            Json(json!(rows)).into_response()
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

fn count_cmd(trace: &Trace, label: &str, cmd: &str) -> usize {
    let needle = format!("{label} git command {cmd}");
    trace.lock().unwrap().iter().filter(|line| line.as_str() == needle).count()
}

fn push_workspace(app: &Arc<App>, path: PathBuf) -> String {
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: path.clone(),
        name: Some("repo".into()),
        status: "ready",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: "opencode".into(),
        created_at: "2026-01-01T00:00:00.000Z".into(),
        updated_at: "2026-01-01T00:00:00.000Z".into(),
        location: json!({"directory": path}),
        temporary: None,
    });
    id.to_string()
}

#[tokio::test]
async fn cold_status_reuses_inventory_config_and_warm_diff_verifies_root_subfolder_linked_and_mutations() {
    let _serial = test_git_serial().await;
    config_guard::clear_filter_cache();

    let dir = crate::shared::test_dir("git-diff-warm-perf");
    let repo_dir = dir.join("repo");
    let sub_dir = repo_dir.join("sub");
    std::fs::create_dir_all(&sub_dir).unwrap();
    raw_git(&repo_dir, &["init", "-q"]);
    raw_git(&repo_dir, &["config", "user.name", "tester"]);
    raw_git(&repo_dir, &["config", "user.email", "tester@example.com"]);
    std::fs::write(sub_dir.join("file.txt"), "base\n").unwrap();
    raw_git(&repo_dir, &["add", "sub/file.txt"]);
    raw_git(&repo_dir, &["commit", "-qm", "base"]);

    let wt_dir = dir.join("linked");
    raw_git(&repo_dir, &["worktree", "add", "--quiet", "--detach", wt_dir.to_str().unwrap()]);
    std::fs::write(sub_dir.join("file.txt"), "worktree\n").unwrap();
    std::fs::write(wt_dir.join("sub").join("file.txt"), "linked-worktree\n").unwrap();

    let main_root = dunce::canonicalize(&repo_dir).unwrap();
    let sub_root = dunce::canonicalize(&sub_dir).unwrap();
    let wt_root = dunce::canonicalize(&wt_dir).unwrap();

    let state = Arc::new(MockWorktreeNative { main_root: main_root.clone(), extra: Mutex::new(vec![wt_root.clone()]) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = opencode::Native::test_connection(listener.local_addr().unwrap());
    let http = tokio::spawn(async move {
        let _ = axum::serve(listener, Router::new().fallback(any(mock_wt_native)).with_state(state)).await;
    });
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
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let cfg = settings::Settings::new(settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dunce::canonicalize(&dir).unwrap(),
        true,
        cfg,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let root_ws_id = push_workspace(&app, main_root.clone());
    let sub_ws_id = push_workspace(&app, sub_root.clone());

    let trace = Trace::default();

    // 1. Cold git-status warms worktree inventory AND seeds filter_disables (only 1 `git config` total).
    let status_query: status_read::StatusQuery = serde_json::from_value(json!({})).unwrap();
    let resp = REQUEST
        .scope(
            ("cold-status", trace.clone()),
            status_read::status(State(app.clone()), Route((root_ws_id.clone(), "root".into())), Query(status_query)),
        )
        .await
        .unwrap();
    let (_, status_body) = response_json(resp).await;
    assert_eq!(status_body.as_array().unwrap().len(), 1);
    assert_eq!(
        count_cmd(&trace, "cold-status", "config"),
        1,
        "cold git-status must reuse EffectiveConfig::load listing in config_guard instead of spawning a second git config"
    );

    // 2. Warm git-diff on root checkout: 2 git calls (diff + cat-file), 0 rev-parse, 0 config.
    let diff_q = |path: &str, scope: &str| -> status_read::DiffQuery {
        serde_json::from_value(json!({"path": path, "scope": scope})).unwrap()
    };
    let root_timing = Arc::new(GitTiming::default());
    let root_diff = REQUEST
        .scope(
            ("warm-root", trace.clone()),
            with_timing(
                root_timing.clone(),
                status_read::diff(
                    State(app.clone()),
                    Route((root_ws_id.clone(), "root".into())),
                    Query(diff_q("sub/file.txt", "unstaged")),
                ),
            ),
        )
        .await
        .unwrap()
        .0;
    assert_eq!(root_diff["isBinary"], false);
    assert_eq!(root_diff["before"], "base\n");
    assert_eq!(root_diff["after"], "worktree\n");
    assert_eq!(root_timing.calls(), 2);
    assert_eq!(count_cmd(&trace, "warm-root", "rev-parse"), 0);
    assert_eq!(count_cmd(&trace, "warm-root", "config"), 0);

    // 3. Warm git-diff on a linked worktree slug via the root workspace.
    let wt_list_resp = crate::worktrees::list(
        State(app.clone()),
        Route(root_ws_id.clone()),
        Ok(Query(serde_json::from_value(json!({})).unwrap())),
    )
    .await
    .unwrap();
    let (_, wt_list) = response_json(wt_list_resp).await;
    let linked_slug = wt_list["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|row| row["slug"].as_str().filter(|&s| s != "root").map(str::to_owned))
        .expect("linked worktree slug must be present");

    // Warm filter_disables for the linked worktree path, then verify warm git-diff on linked slug.
    let _ = status_read::diff(
        State(app.clone()),
        Route((root_ws_id.clone(), linked_slug.clone())),
        Query(diff_q("sub/file.txt", "unstaged")),
    )
    .await
    .unwrap();
    let linked_timing = Arc::new(GitTiming::default());
    let linked_diff = REQUEST
        .scope(
            ("warm-linked", trace.clone()),
            with_timing(
                linked_timing.clone(),
                status_read::diff(
                    State(app.clone()),
                    Route((root_ws_id.clone(), linked_slug.clone())),
                    Query(diff_q("sub/file.txt", "unstaged")),
                ),
            ),
        )
        .await
        .unwrap()
        .0;
    assert_eq!(linked_diff["before"], "base\n");
    assert_eq!(linked_diff["after"], "linked-worktree\n");
    assert_eq!(linked_timing.calls(), 2);
    assert_eq!(count_cmd(&trace, "warm-linked", "rev-parse"), 0);
    assert_eq!(count_cmd(&trace, "warm-linked", "config"), 0);

    // 4. Warm git-diff on a subfolder workspace (`repo/sub`).
    let _ = status_read::diff(
        State(app.clone()),
        Route((sub_ws_id.clone(), "root".into())),
        Query(diff_q("file.txt", "unstaged")),
    )
    .await
    .unwrap();
    let sub_timing = Arc::new(GitTiming::default());
    let sub_diff = REQUEST
        .scope(
            ("warm-sub", trace.clone()),
            with_timing(
                sub_timing.clone(),
                status_read::diff(
                    State(app.clone()),
                    Route((sub_ws_id.clone(), "root".into())),
                    Query(diff_q("file.txt", "unstaged")),
                ),
            ),
        )
        .await
        .unwrap()
        .0;
    assert_eq!(sub_diff["before"], "base\n");
    assert_eq!(sub_diff["after"], "worktree\n");
    assert_eq!(sub_timing.calls(), 2);
    assert_eq!(count_cmd(&trace, "warm-sub", "rev-parse"), 0);
    assert_eq!(count_cmd(&trace, "warm-sub", "config"), 0);

    // 5. Editing `.git/config` invalidates the seeded filter cache immediately.
    raw_git(&repo_dir, &["config", "filter.b05probe.clean", "cat"]);
    let _ = REQUEST
        .scope(
            ("cfg-edit", trace.clone()),
            status_read::diff(
                State(app.clone()),
                Route((root_ws_id.clone(), "root".into())),
                Query(diff_q("sub/file.txt", "unstaged")),
            ),
        )
        .await
        .unwrap();
    assert!(count_cmd(&trace, "cfg-edit", "config") >= 1, "editing .git/config must re-read filter_disables");
    assert!(
        config_guard::filter_disables(&main_root).await.unwrap().iter().any(|arg| arg == "filter.b05probe.clean="),
        "newly added filter must be neutralized after .git/config edit"
    );

    // 6. Removing `.git/HEAD` invalidates the warm root proof and fails closed.
    std::fs::remove_file(main_root.join(".git").join("HEAD")).unwrap();
    let err = status_read::diff(
        State(app.clone()),
        Route((root_ws_id.clone(), "root".into())),
        Query(diff_q("sub/file.txt", "unstaged")),
    )
    .await
    .err()
    .expect("removing .git/HEAD must reject warm git-diff");
    assert_eq!(err.0, Status::BAD_REQUEST);
}
