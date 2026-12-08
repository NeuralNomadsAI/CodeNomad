use super::*;
use crate::{App, Workspace, auth, opencode::Native, settings::Settings};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode as Status,
    response::IntoResponse,
    routing::{get, patch},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;

struct FakeNative {
    workspace_root: String,
    linked_root: Option<String>,
    project_id: String,
    sessions: HashMap<String, Value>,
    config_entries: Vec<Value>,
    fail_patch: bool,
    fail_get_after_patch: bool,
    patch_seen: usize,
    get_counts: HashMap<String, usize>,
    state_during_patch: Option<Value>,
    settings_for_patch: Option<(Arc<App>, String)>,
}

impl FakeNative {
    fn new(workspace_root: String) -> Self {
        Self {
            workspace_root,
            linked_root: None,
            project_id: "prj_perm".into(),
            sessions: HashMap::new(),
            config_entries: Vec::new(),
            fail_patch: false,
            fail_get_after_patch: false,
            patch_seen: 0,
            get_counts: HashMap::new(),
            state_during_patch: None,
            settings_for_patch: None,
        }
    }
}

async fn spawn_native(state: Arc<Mutex<FakeNative>>) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let router = Router::new()
        .route(
            "/api/location",
            get(
                |State(st): State<Arc<Mutex<FakeNative>>>,
                 axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>| async move {
                    let g = st.lock().unwrap();
                    let dir = q
                        .get("location[directory]")
                        .filter(|s| !s.is_empty())
                        .cloned()
                        .unwrap_or_else(|| g.workspace_root.clone());
                    Json(json!({
                        "directory": dir,
                        "project": { "id": g.project_id, "directory": g.workspace_root, "canonical": g.workspace_root }
                    }))
                },
            ),
        )
        .route(
            "/api/worktree",
            get(|State(st): State<Arc<Mutex<FakeNative>>>| async move {
                let g = st.lock().unwrap();
                let mut rows = vec![json!({ "directory": g.workspace_root })];
                if let Some(linked) = &g.linked_root {
                    rows.push(json!({ "directory": linked }));
                }
                Json(json!(rows))
            }),
        )
        .route("/api/worktree/refresh", axum::routing::post(|| async { Status::NO_CONTENT }))
        .route(
            "/api/config",
            get(|State(st): State<Arc<Mutex<FakeNative>>>| async move {
                Json(json!(st.lock().unwrap().config_entries.clone()))
            }),
        )
        .route(
            "/api/session/{id}",
            get(|State(st): State<Arc<Mutex<FakeNative>>>, Path(id): Path<String>| async move {
                let mut g = st.lock().unwrap();
                *g.get_counts.entry(id.clone()).or_default() += 1;
                if g.fail_get_after_patch && g.patch_seen > 0 {
                    return (Status::SERVICE_UNAVAILABLE, Json(json!({"error":"down"}))).into_response();
                }
                match g.sessions.get(&id) {
                    Some(row) => (Status::OK, Json(json!({ "data": row }))).into_response(),
                    None => (Status::NOT_FOUND, Json(json!({ "_tag": "SessionNotFoundError", "sessionID": id })))
                        .into_response(),
                }
            }),
        )
        .route(
            "/api/session/{id}",
            patch(
                |State(st): State<Arc<Mutex<FakeNative>>>, Path(id): Path<String>, Json(body): Json<Value>| async move {
                    let mut g = st.lock().unwrap();
                    g.patch_seen += 1;
                    if let Some((app, key)) = &g.settings_for_patch {
                        g.state_during_patch = saved(&app.settings, key).ok().flatten();
                    }
                    if g.fail_patch {
                        return (Status::INTERNAL_SERVER_ERROR, Json(json!({"error":"patch failed"}))).into_response();
                    }
                    if let Some(row) = g.sessions.get_mut(&id) {
                        row["permissions"] = body["permissions"].clone();
                    }
                    Status::NO_CONTENT.into_response()
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (addr, task)
}

fn build_app(root: &PathBuf, addr: std::net::SocketAddr, workspaces: Vec<Workspace>) -> Arc<App> {
    let auth = auth::Auth::new(auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        skip: true,
        managed_local: false,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings =
        Settings::new(crate::settings::document::Location::resolve(root.join("config.yaml").to_str().unwrap()));
    let app = App::new(
        auth,
        0,
        root.clone(),
        root.clone(),
        false,
        settings,
        Value::Null,
        Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    );
    app.inner.lock().unwrap().workspaces = workspaces;
    Arc::new(app)
}

fn make_workspace(dir: &PathBuf) -> Workspace {
    let wid = uuid::Uuid::new_v4();
    let dir_str = dir.to_string_lossy().into_owned();
    Workspace {
        id: wid,
        request_id: None,
        path: dir.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_str }),
        temporary: None,
    }
}

fn init_git_repo(dir: &PathBuf) {
    assert!(std::process::Command::new("git").args(["init", "-q"]).current_dir(dir).status().unwrap().success());
    assert!(
        std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=t@e",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "init"
            ])
            .current_dir(dir)
            .status()
            .unwrap()
            .success()
    );
}

fn session_row(id: &str, dir: &str, created: u64, permissions: Value, fork: Value) -> Value {
    json!({
        "id": id,
        "projectID": "prj_perm",
        "parentID": Value::Null,
        "fork": fork,
        "time": { "created": created },
        "location": { "directory": dir },
        "permissions": permissions,
        "metadata": {}
    })
}

#[tokio::test]
async fn put_supervised_rolls_back_failed_patch_and_preserves_pending_for_unowned_fork() {
    let dir = dunce::canonicalize(crate::shared::test_dir("perm-write-rollback")).unwrap();
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let repo_str = repo.to_string_lossy().into_owned();

    let native = Arc::new(Mutex::new(FakeNative::new(repo_str.clone())));
    let (addr, server) = spawn_native(native.clone()).await;
    let app = build_app(&dir, addr, vec![make_workspace(&repo)]);
    let endpoint = app.native.endpoint().unwrap();
    let budget = ProofReadBudget::new();
    let authority = || true;

    // 1. Autonomous root where PATCH returns 500 without mutating OpenCode -> rolls back state.yaml.
    let root_row = session_row("ses_root_fail", &repo_str, 1_720_000_000_001, json!([]), Value::Null);
    let root_key = key(&root_row).unwrap();
    {
        let mut g = native.lock().unwrap();
        g.sessions.insert("ses_root_fail".into(), root_row.clone());
        g.fail_patch = true;
    }
    let target = Target {
        app: &app,
        endpoint: &endpoint,
        session: &root_row,
        authority: &authority,
        budget: &budget,
        dispatched: None,
    };
    assert!(mode(&target, Some(routes::Mode::Supervised)).await.is_err());
    assert_eq!(
        saved(&app.settings, &root_key).unwrap(),
        None,
        "failed PATCH with unchanged native rules must roll back phantom record"
    );

    // 2. Autonomous root where PATCH fails AND subsequent readback fails (unreachable OpenCode) ->
    //    keeps crash-safe record in state.yaml.
    {
        let mut g = native.lock().unwrap();
        g.patch_seen = 0;
        g.fail_patch = true;
        g.fail_get_after_patch = true;
    }
    assert!(mode(&target, Some(routes::Mode::Supervised)).await.is_err());
    assert!(
        saved(&app.settings, &root_key).unwrap().is_some(),
        "unreachable readback after PATCH dispatch must keep recovery record"
    );
    let _ = remember(&app.settings, &root_key, saved(&app.settings, &root_key).unwrap().as_ref(), None);

    // 3. Unowned Supervised fork: failed PATCH rolls back to prior (active: copy, fork: null),
    //    so additive deny refresh still recognizes the inherited copy.
    let inherited = rules::start();
    let fork_row = session_row(
        "ses_fork_unowned",
        &repo_str,
        1_720_000_000_002,
        json!(inherited),
        json!({ "sessionID": "ses_src" }),
    );
    let fork_key = key(&fork_row).unwrap();
    let prior_fork = record(&fork_row, &inherited, None);
    remember(&app.settings, &fork_key, None, Some(prior_fork.clone())).unwrap();
    {
        let mut g = native.lock().unwrap();
        g.sessions.insert("ses_fork_unowned".into(), fork_row.clone());
        g.patch_seen = 0;
        g.fail_patch = true;
        g.fail_get_after_patch = false;
        g.config_entries = vec![json!({
            "type": "document",
            "info": { "permissions": [{ "action": "shell", "resource": "git push *", "effect": "deny" }] }
        })];
        g.settings_for_patch = Some((app.clone(), fork_key.clone()));
    }
    let fork_target = Target {
        app: &app,
        endpoint: &endpoint,
        session: &fork_row,
        authority: &authority,
        budget: &budget,
        dispatched: None,
    };
    assert!(mode(&fork_target, Some(routes::Mode::Supervised)).await.is_err());
    // While PATCH was in flight, state.yaml held BOTH prior active and pending new block.
    let during = native.lock().unwrap().state_during_patch.clone().unwrap();
    assert_eq!(during["active"], json!(inherited));
    assert!(during["pending"].is_array());
    // After confirmed unchanged readback, state.yaml rolled back cleanly to prior.
    assert_eq!(saved(&app.settings, &fork_key).unwrap(), Some(prior_fork.clone()));

    // Additive deny refresh still recognizes the unowned fork copy after the rolled-back PUT.
    {
        let mut g = native.lock().unwrap();
        g.fail_patch = false;
        g.config_entries = vec![json!({
            "type": "document",
            "info": { "permissions": [{ "action": "shell", "resource": "rm *", "effect": "deny" }] }
        })];
    }
    refresh_before_send(&app, &endpoint, &fork_row, || true).await.unwrap();
    let refreshed_perms = native.lock().unwrap().sessions["ses_fork_unowned"]["permissions"].clone();
    assert_eq!(refreshed_perms.as_array().unwrap().len(), 3, "additive deny must be appended to fork copy");

    // 4. Unowned Supervised fork where explicit PUT Supervised succeeds: settles to active: block, pending: null.
    {
        let mut g = native.lock().unwrap();
        g.config_entries = vec![json!({
            "type": "document",
            "info": { "permissions": [{ "action": "shell", "resource": "git push *", "effect": "deny" }] }
        })];
    }
    let updated_fork_row = native.lock().unwrap().sessions["ses_fork_unowned"].clone();
    let fork_target2 = Target {
        app: &app,
        endpoint: &endpoint,
        session: &updated_fork_row,
        authority: &authority,
        budget: &budget,
        dispatched: None,
    };
    let settled_mode = mode(&fork_target2, Some(routes::Mode::Supervised)).await.unwrap();
    assert!(matches!(settled_mode, routes::Mode::Supervised));
    let final_record = saved(&app.settings, &fork_key).unwrap().unwrap();
    assert!(final_record["pending"].is_null(), "settled write must clear pending");
    assert!(final_record["fork"]["copy"].is_array(), "settled fork write must retain copy metadata");

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn server_connected_skips_closed_workspaces_and_benchmarks_100_stale_records() {
    let dir = dunce::canonicalize(crate::shared::test_dir("perm-refresh-scale")).unwrap();
    let open_ws = dir.join("open-ws");
    let open_sub = open_ws.join("nested");
    std::fs::create_dir_all(&open_sub).unwrap();
    init_git_repo(&open_ws);
    let linked_raw = dir.join("open-linked-wt");
    assert!(
        std::process::Command::new("git")
            .args(["worktree", "add", "-q", "-b", "perm-wt", linked_raw.to_str().unwrap()])
            .current_dir(&open_ws)
            .status()
            .unwrap()
            .success()
    );
    let open_linked = dunce::canonicalize(&linked_raw).unwrap();
    let open_ws_str = open_ws.to_string_lossy().into_owned();
    let open_sub_str = open_sub.to_string_lossy().into_owned();
    let open_linked_str = open_linked.to_string_lossy().into_owned();

    let native = Arc::new(Mutex::new(FakeNative::new(open_ws_str.clone())));
    native.lock().unwrap().linked_root = Some(open_linked_str.clone());
    let (addr, server) = spawn_native(native.clone()).await;
    let app = build_app(&dir, addr, vec![make_workspace(&open_ws)]);
    let endpoint = app.native.endpoint().unwrap();

    let initial = rules::start();
    // Seed 100 stale closed-workspace Supervised records across closed directories.
    for i in 0..100u64 {
        let closed_dir = dir.join(format!("closed-ws-{}", i % 10)).to_string_lossy().into_owned();
        let sid = format!("ses_stale_{i:03}");
        let row = session_row(&sid, &closed_dir, 1_720_000_100_000 + i, json!(initial), Value::Null);
        let k = key(&row).unwrap();
        remember(&app.settings, &k, None, Some(record(&row, &initial, None))).unwrap();
    }
    // Seed open-workspace root, subdirectory, and linked worktree sessions.
    let open_root = session_row("ses_open_root", &open_ws_str, 1_720_000_200_001, json!(initial), Value::Null);
    let open_subdir = session_row("ses_open_sub", &open_sub_str, 1_720_000_200_002, json!(initial), Value::Null);
    let open_wt = session_row("ses_open_wt", &open_linked_str, 1_720_000_200_003, json!(initial), Value::Null);
    remember(&app.settings, &key(&open_root).unwrap(), None, Some(record(&open_root, &initial, None))).unwrap();
    remember(&app.settings, &key(&open_subdir).unwrap(), None, Some(record(&open_subdir, &initial, None))).unwrap();
    remember(&app.settings, &key(&open_wt).unwrap(), None, Some(record(&open_wt, &initial, None))).unwrap();
    {
        let mut g = native.lock().unwrap();
        g.sessions.insert("ses_open_root".into(), open_root);
        g.sessions.insert("ses_open_sub".into(), open_subdir);
        g.sessions.insert("ses_open_wt".into(), open_wt);
        g.config_entries = vec![json!({
            "type": "document",
            "info": { "permissions": [{ "action": "shell", "resource": "rm *", "effect": "deny" }] }
        })];
    }

    let stream = CancellationToken::new();
    let started = Instant::now();
    observed::process_for_test(&app, &endpoint, &stream, &json!({ "type": "server.connected" })).await;
    let elapsed = started.elapsed();

    let g = native.lock().unwrap();
    let stale_gets: usize = g.get_counts.iter().filter(|(id, _)| id.starts_with("ses_stale_")).map(|(_, c)| *c).sum();
    let open_gets: usize = g.get_counts.iter().filter(|(id, _)| id.starts_with("ses_open_")).map(|(_, c)| *c).sum();
    eprintln!(
        "BENCH_SERVER_CONNECTED_100_STALE elapsed_ms={:.3} stale_gets={} open_gets={}",
        elapsed.as_secs_f64() * 1000.0,
        stale_gets,
        open_gets
    );
    assert_eq!(stale_gets, 0, "closed-workspace records must be skipped before GET /api/session/:id");
    // Open workspace root, subdirectory, and linked worktree sessions must all be refreshed.
    assert_eq!(g.sessions["ses_open_root"]["permissions"].as_array().unwrap().len(), 3);
    assert_eq!(g.sessions["ses_open_sub"]["permissions"].as_array().unwrap().len(), 3);
    assert_eq!(g.sessions["ses_open_wt"]["permissions"].as_array().unwrap().len(), 3);
    drop(g);

    // `config.updated` with alternate Windows path casing and forward slashes still matches and refreshes.
    {
        let mut g = native.lock().unwrap();
        g.config_entries = vec![json!({
            "type": "document",
            "info": {
                "permissions": [
                    { "action": "shell", "resource": "rm *", "effect": "deny" },
                    { "action": "edit", "resource": ".env*", "effect": "deny" }
                ]
            }
        })];
    }
    let variant_dir = if cfg!(windows) { open_ws_str.to_lowercase().replace('\\', "/") } else { open_ws_str.clone() };
    observed::process_for_test(
        &app,
        &endpoint,
        &stream,
        &json!({ "type": "config.updated", "location": { "directory": variant_dir } }),
    )
    .await;
    assert_eq!(
        native.lock().unwrap().sessions["ses_open_root"]["permissions"].as_array().unwrap().len(),
        4,
        "config.updated must match stored directory across Windows casing/separator variants"
    );

    // Steady-state timing (warm worktree inventory, 100 stale closed-workspace records, 3 open sessions unchanged).
    native.lock().unwrap().get_counts.clear();
    let warm_started = Instant::now();
    observed::process_for_test(&app, &endpoint, &stream, &json!({ "type": "server.connected" })).await;
    let warm_elapsed = warm_started.elapsed();
    {
        let g = native.lock().unwrap();
        let warm_stale_gets: usize =
            g.get_counts.iter().filter(|(id, _)| id.starts_with("ses_stale_")).map(|(_, c)| *c).sum();
        let warm_open_gets: usize =
            g.get_counts.iter().filter(|(id, _)| id.starts_with("ses_open_")).map(|(_, c)| *c).sum();
        assert_eq!(warm_stale_gets, 0);
        eprintln!(
            "BENCH_SERVER_CONNECTED_100_STALE_WARM elapsed_ms={:.3} stale_gets={} open_gets={}",
            warm_elapsed.as_secs_f64() * 1000.0,
            warm_stale_gets,
            warm_open_gets
        );
    }

    // With all workspaces closed, 100 stale records exit immediately with 0 HTTP GETs.
    app.inner.lock().unwrap().workspaces.clear();
    native.lock().unwrap().get_counts.clear();
    let closed_started = Instant::now();
    observed::process_for_test(&app, &endpoint, &stream, &json!({ "type": "server.connected" })).await;
    let closed_elapsed = closed_started.elapsed();
    assert!(native.lock().unwrap().get_counts.is_empty());
    eprintln!(
        "BENCH_SERVER_CONNECTED_100_STALE_NO_OPEN_WS elapsed_ms={:.3} total_gets=0",
        closed_elapsed.as_secs_f64() * 1000.0
    );

    server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
