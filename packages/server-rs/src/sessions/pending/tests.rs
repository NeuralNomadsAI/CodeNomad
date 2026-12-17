use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use super::*;

#[test]
fn activation_timeout_is_15s_inside_30s_snapshot_deadline() {
    assert_eq!(PENDING_PLUGIN_ACTIVATION_TIMEOUT, Duration::from_secs(15));
    assert_eq!(SNAPSHOT_TIMEOUT, Duration::from_secs(30));
    assert!(PENDING_PLUGIN_ACTIVATION_TIMEOUT < SNAPSHOT_TIMEOUT);
}

#[tokio::test]
async fn warm_bootstrap_skips_plugin_poll_and_reactivates_once_on_rpc_unavailable() {
    use axum::{
        Router,
        extract::State as AxState,
        routing::{get, post},
    };

    #[derive(Default)]
    struct FakePending {
        plugin_calls: usize,
        snapshot_calls: usize,
        fail_once: bool,
        fail_always: bool,
    }

    let dir = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-warm-1807")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let st = Arc::new(Mutex::new(FakePending::default()));

    let d_plugin = dir_str.clone();
    let d_snap = dir_str.clone();
    let router = Router::new()
        .route(
            "/api/plugin",
            get(move |AxState(st): AxState<Arc<Mutex<FakePending>>>| {
                let d = d_plugin.clone();
                async move {
                    st.lock().unwrap().plugin_calls += 1;
                    Json(json!({
                        "location": { "directory": d },
                        "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "active" } }]
                    }))
                }
            }),
        )
        .route(
            "/api/rpc/codenomad.pending-requests/snapshot",
            post(move |AxState(st): AxState<Arc<Mutex<FakePending>>>| {
                let d = d_snap.clone();
                async move {
                    let mut g = st.lock().unwrap();
                    g.snapshot_calls += 1;
                    if g.fail_always {
                        return (
                            Status::BAD_REQUEST,
                            Json(json!({
                                "_tag": "RpcError",
                                "type": "rpc.unavailable",
                                "message": "Missing RPC"
                            })),
                        );
                    }
                    if g.fail_once {
                        g.fail_once = false;
                        return (
                            Status::BAD_REQUEST,
                            Json(json!({
                                "_tag": "RpcError",
                                "type": "rpc.unavailable",
                                "message": "Cold location"
                            })),
                        );
                    }
                    (
                        Status::OK,
                        Json(json!({
                            "output": {
                                "originDirectory": d,
                                "data": [{
                                    "directory": d,
                                    "status": "complete",
                                    "locations": [{
                                        "location": { "directory": d },
                                        "permissions": [],
                                        "forms": []
                                    }]
                                }]
                            }
                        })),
                    )
                }
            }),
        )
        .with_state(st.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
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
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = crate::App::new(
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
    );
    let wid = uuid::Uuid::new_v4();
    let ws = Workspace {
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
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    let app = Arc::new(app);
    let deadline = || tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
    let submitted = vec![dir_str.clone()];

    // 1. Cold call activates plugin and marks bootstrap warm.
    let r1 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(r1["supported"], true);
    assert_eq!(st.lock().unwrap().plugin_calls, 1);

    // 2. Warm call dispatches directly without polling /api/plugin.
    let r2 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(r2["supported"], true);
    assert_eq!(st.lock().unwrap().plugin_calls, 1, "warm bootstrap skips plugin activation");

    // 3. Evicted warm bootstrap (400 rpc.unavailable) re-activates once and retries.
    st.lock().unwrap().fail_once = true;
    let r3 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(r3["supported"], true);
    assert_eq!(st.lock().unwrap().plugin_calls, 2, "evicted warm bootstrap re-activates once");

    // 4. Persistent 400 rpc.unavailable after re-activation returns supported: false and clears warm cache.
    st.lock().unwrap().fail_always = true;
    let r4 = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(r4, json!({ "supported": false }));
    assert_eq!(st.lock().unwrap().plugin_calls, 3);
    let ep = app.native.endpoint().unwrap();
    assert!(!warm_cache().is_warm(&ep, &dir_str), "unsupported clears warm cache");
}

#[tokio::test]
async fn stale_closed_workspace_on_rpc_unavailable_does_not_poison_shared_endpoint_warm_cache() {
    use axum::{
        Router,
        extract::State as AxState,
        routing::{get, post},
    };

    struct FakeShared {
        close_wid: Option<uuid::Uuid>,
        app_slot: Option<Arc<App>>,
    }

    let dir_a = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-fence-a")).unwrap();
    let dir_a_str = dir_a.to_string_lossy().into_owned();
    let dir_b = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-fence-b")).unwrap();
    let dir_b_str = dir_b.to_string_lossy().into_owned();
    let st = Arc::new(Mutex::new(FakeShared { close_wid: None, app_slot: None }));

    let router = Router::new()
        .route(
            "/api/plugin",
            get(
                |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                    let d = q.get("location[directory]").cloned().unwrap_or_default();
                    Json(json!({
                        "location": { "directory": d },
                        "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "active" } }]
                    }))
                },
            ),
        )
        .route(
            "/api/rpc/codenomad.pending-requests/snapshot",
            post({
                let dir_b_str = dir_b_str.clone();
                move |AxState(st): AxState<Arc<Mutex<FakeShared>>>,
                      axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
                    let dir_b_str = dir_b_str.clone();
                    async move {
                        let d = q.get("location[directory]").cloned().unwrap_or_default();
                        if d == dir_b_str {
                            let g = st.lock().unwrap();
                            if let (Some(wid), Some(app)) = (g.close_wid, &g.app_slot) {
                                app.inner.lock().unwrap().workspaces.retain(|w| w.id != wid);
                            }
                            return (
                                Status::BAD_REQUEST,
                                Json(json!({
                                    "_tag": "RpcError",
                                    "type": "rpc.unavailable",
                                    "message": "Workspace closed"
                                })),
                            );
                        }
                        (
                            Status::OK,
                            Json(json!({
                                "output": {
                                    "originDirectory": d,
                                    "data": [{
                                        "directory": d,
                                        "status": "complete",
                                        "locations": [{
                                            "location": { "directory": d },
                                            "permissions": [],
                                            "forms": []
                                        }]
                                    }]
                                }
                            })),
                        )
                    }
                }
            }),
        )
        .with_state(st.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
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
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir_a.join("config.yaml").to_str().unwrap(),
    ));
    let scope_root = dir_a.parent().unwrap().to_path_buf();
    let app = Arc::new(crate::App::new(
        auth,
        0,
        scope_root.clone(),
        scope_root,
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let wid_a = uuid::Uuid::new_v4();
    let ws_a = Workspace {
        id: wid_a,
        request_id: None,
        path: dir_a.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid_a}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_a_str }),
        temporary: None,
    };
    let wid_b = uuid::Uuid::new_v4();
    let ws_b = Workspace {
        id: wid_b,
        request_id: None,
        path: dir_b.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid_b}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": dir_b_str }),
        temporary: None,
    };
    {
        let mut inner = app.inner.lock().unwrap();
        inner.workspaces.push(ws_a.clone());
        inner.workspaces.push(ws_b.clone());
    }
    {
        let mut g = st.lock().unwrap();
        g.close_wid = Some(wid_b);
        g.app_slot = Some(app.clone());
    }
    let deadline = || tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
    let ep = app.native.endpoint().unwrap();

    // Warm workspace A on the shared endpoint.
    let ok = read(&app, &wid_a.to_string(), &ws_a, std::slice::from_ref(&dir_a_str), &[], deadline()).await.unwrap();
    assert_eq!(ok["supported"], true);
    assert!(warm_cache().is_warm(&ep, &dir_a_str));

    // Workspace B closes mid-400 rpc.unavailable -> fails closed without poisoning A's warm cache.
    let closed = read(&app, &wid_b.to_string(), &ws_b, std::slice::from_ref(&dir_b_str), &[], deadline()).await;
    assert!(matches!(closed, Err(Err(Refusal::Unavailable))));
    assert!(warm_cache().is_warm(&ep, &dir_a_str), "stale/closed workspace must not poison shared endpoint warm_cache");
}

#[tokio::test]
async fn activate_bootstrap_aborts_on_endpoint_switch_without_polling_replacement() {
    use axum::{Router, extract::State as AxState, routing::get};

    let dir = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-pin-1807")).unwrap();
    let dir_str = dir.to_string_lossy().into_owned();
    let replacement_polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let replacement_router = Router::new()
        .route(
            "/api/plugin",
            get(|AxState(cnt): AxState<Arc<std::sync::atomic::AtomicUsize>>| async move {
                cnt.fetch_add(1, Relaxed);
                Json(json!({ "location": { "directory": "" }, "data": [] }))
            }),
        )
        .with_state(replacement_polls.clone());
    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = l2.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(l2, replacement_router).await.unwrap();
    });

    let app_slot: Arc<Mutex<Option<Arc<App>>>> = Arc::new(Mutex::new(None));
    let d1 = dir_str.clone();
    let primary_router = Router::new().route(
        "/api/plugin",
        get({
            let app_slot = app_slot.clone();
            move || {
                let d1 = d1.clone();
                let app_slot = app_slot.clone();
                async move {
                    if let Some(app) = app_slot.lock().unwrap().as_ref() {
                        app.native.replace_test_endpoint(addr2);
                    }
                    // Return pending status so poll_plugin_until_mode loops to its next iteration.
                    Json(json!({
                        "location": { "directory": d1 },
                        "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "loading" } }]
                    }))
                }
            }
        }),
    );
    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = l1.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(l1, primary_router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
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
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr1),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let wid = uuid::Uuid::new_v4();
    let ws = Workspace {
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
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    *app_slot.lock().unwrap() = Some(app.clone());

    let deadline = tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;
    let res = read(&app, &wid.to_string(), &ws, std::slice::from_ref(&dir_str), &[], deadline).await;
    assert!(matches!(res, Err(Err(Refusal::Unavailable))));
    assert_eq!(
        replacement_polls.load(Relaxed),
        0,
        "activate_bootstrap must never redirect /api/plugin polls to a replacement endpoint"
    );
}

#[tokio::test]
async fn transient_activation_revalidation_failure_reports_directory_error_and_skips_warm_cache() {
    use axum::{
        Router,
        extract::State as AxState,
        routing::{get, post},
    };

    let base = crate::fs_util::paths::canonicalize(crate::shared::test_dir("pending-activation-reval")).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    std::fs::create_dir_all(&repo).unwrap();
    assert_eq!(crate::git::run(&repo, &["init", "--quiet"], 4096).await.unwrap().code, 0);
    assert_eq!(crate::git::run(&repo, &["config", "user.email", "test@example.com"], 4096).await.unwrap().code, 0);
    assert_eq!(crate::git::run(&repo, &["config", "user.name", "Test"], 4096).await.unwrap().code, 0);
    assert_eq!(crate::git::run(&repo, &["commit", "--allow-empty", "-m", "init"], 4096).await.unwrap().code, 0);
    assert_eq!(
        crate::git::run(&repo, &["worktree", "add", "--quiet", wt.to_str().unwrap(), "-b", "wt-branch"], 4096)
            .await
            .unwrap()
            .code,
        0
    );
    let repo = crate::fs_util::paths::canonicalize(&repo).unwrap();
    let wt = crate::fs_util::paths::canonicalize(&wt).unwrap();
    let repo_str = repo.to_string_lossy().into_owned();
    let wt_str = wt.to_string_lossy().into_owned();
    let wt_git = wt.join(".git");
    let wt_git_hidden = wt.join(".git.hidden");

    struct FakeState {
        hide_on_plugin: bool,
        fail_snapshot_once: bool,
        explicit_root: bool,
        snapshot_dirs: Vec<Vec<String>>,
    }
    let st = Arc::new(Mutex::new(FakeState {
        hide_on_plugin: true,
        fail_snapshot_once: false,
        explicit_root: false,
        snapshot_dirs: Vec::new(),
    }));

    let router = Router::new()
        .route(
            "/api/location",
            get({
                let repo_str = repo_str.clone();
                move |axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>| {
                    let repo_str = repo_str.clone();
                    let requested = q.get("location[directory]").cloned().unwrap_or_else(|| repo_str.clone());
                    async move {
                        Json(json!({
                            "directory": requested,
                            "project": { "id": "project_test", "directory": repo_str, "canonical": repo_str }
                        }))
                    }
                }
            }),
        )
        .route(
            "/api/worktree",
            get({
                let (repo_str, wt_str) = (repo_str.clone(), wt_str.clone());
                move || {
                    let (repo_str, wt_str) = (repo_str.clone(), wt_str.clone());
                    async move { Json(json!([{ "directory": repo_str }, { "directory": wt_str }])) }
                }
            }),
        )
        .route("/api/worktree/refresh", post(|| async { Status::NO_CONTENT }))
        .route(
            "/api/plugin",
            get({
                let (repo_str, wt_git, wt_git_hidden) = (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                move |AxState(st): AxState<Arc<Mutex<FakeState>>>| {
                    let (repo_str, wt_git, wt_git_hidden) = (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                    async move {
                        if st.lock().unwrap().hide_on_plugin && wt_git.exists() {
                            std::fs::rename(&wt_git, &wt_git_hidden).unwrap();
                        }
                        Json(json!({
                            "location": { "directory": repo_str },
                            "data": [{ "id": CODENOMAD_PLUGIN, "state": { "status": "active" } }]
                        }))
                    }
                }
            }),
        )
        .route(
            "/api/rpc/codenomad.pending-requests/snapshot",
            post({
                let (repo_str, wt_git, wt_git_hidden) = (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                move |AxState(st): AxState<Arc<Mutex<FakeState>>>, Json(body): Json<Value>| {
                    let (repo_str, wt_git, wt_git_hidden) = (repo_str.clone(), wt_git.clone(), wt_git_hidden.clone());
                    async move {
                        let dirs: Vec<String> = body["input"]["directories"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_str().unwrap().to_owned())
                            .collect();
                        let mut g = st.lock().unwrap();
                        g.snapshot_dirs.push(dirs.clone());
                        if g.fail_snapshot_once {
                            g.fail_snapshot_once = false;
                            return (
                                Status::BAD_REQUEST,
                                Json(json!({
                                    "_tag": "RpcError",
                                    "type": "rpc.unavailable",
                                    "message": "Cold location"
                                })),
                            );
                        }
                        if wt_git_hidden.exists() {
                            std::fs::rename(&wt_git_hidden, &wt_git).unwrap();
                        }
                        let mut data: Vec<Value> = dirs
                            .iter()
                            .map(|d| {
                                json!({
                                    "directory": d,
                                    "status": "complete",
                                    "locations": [{
                                        "location": { "directory": d },
                                        "permissions": [],
                                        "forms": []
                                    }]
                                })
                            })
                            .collect();
                        if g.explicit_root {
                            let root = data.iter_mut().find(|row| row["directory"] == repo_str).unwrap();
                            root["locations"].as_array_mut().unwrap().push(json!({
                                "location": { "directory": repo_str, "workspaceID": "wrk_fixture" },
                                "permissions": [], "forms": []
                            }));
                        }
                        let body = json!({ "output": { "originDirectory": repo_str, "data": data } });
                        assert!(crate::sessions::history::pending_valid(&body));
                        (Status::OK, Json(body))
                    }
                }
            }),
        )
        .with_state(st.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let auth = crate::auth::Auth::new(crate::auth::Settings {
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
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        base.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(crate::App::new(
        auth,
        0,
        base.clone(),
        base.clone(),
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let wid = uuid::Uuid::new_v4();
    let ws = Workspace {
        id: wid,
        request_id: None,
        path: repo.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": repo_str }),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    let ep = app.native.endpoint().unwrap();
    let submitted = vec![repo_str.clone(), wt_str.clone()];
    let deadline = || tokio::time::Instant::now() + SNAPSHOT_TIMEOUT;

    // 1. Cold activation: wt fails activate_bootstrap revalidate, then recovers before final revalidate.
    let cold = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(cold["supported"], true);
    let cold_dirs = cold["directories"].as_array().unwrap();
    assert_eq!(cold_dirs.len(), 2, "submitted worktree must not be dropped: {cold}");
    assert!(cold_dirs.iter().any(|d| d["directory"] == repo_str && d["status"] == "ok"));
    assert!(
        cold_dirs.iter().any(|d| d["directory"] == wt_str && d["status"] == "error" && d["reason"] == "changed"),
        "transient activation failure must be reported as error: {cold}"
    );
    assert!(!warm_cache().is_warm(&ep, &repo_str), "incomplete activation must not warm bootstrap cache");

    // 2. Warm bootstrap succeeds cleanly when nothing fails, warming the cache.
    st.lock().unwrap().hide_on_plugin = false;
    let warm = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(warm["supported"], true);
    assert!(warm_cache().is_warm(&ep, &repo_str));

    // 3. Evicted warm bootstrap retries activation; transient failure on retry is also carried forward.
    {
        let mut g = st.lock().unwrap();
        g.hide_on_plugin = true;
        g.fail_snapshot_once = true;
    }
    let retried = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await.unwrap();
    assert_eq!(retried["supported"], true);
    let retried_dirs = retried["directories"].as_array().unwrap();
    assert_eq!(retried_dirs.len(), 2, "submitted worktree must not be dropped on retry: {retried}");
    assert!(
        retried_dirs.iter().any(|d| d["directory"] == wt_str && d["status"] == "error" && d["reason"] == "changed"),
        "transient retry activation failure must be reported as error: {retried}"
    );
    assert!(!warm_cache().is_warm(&ep, &repo_str), "incomplete retry activation must not warm bootstrap cache");

    // A second native Location at the root must leave the other directory covered.
    {
        let mut g = st.lock().unwrap();
        g.hide_on_plugin = false;
        g.explicit_root = true;
    }
    let mixed = read(&app, &wid.to_string(), &ws, &submitted, &[], deadline()).await;
    let _ = std::fs::remove_dir_all(&base);
    let mixed = mixed.expect("a workspaceID beside a directory-only Location must fail only its directory");
    assert_eq!(mixed["supported"], true);
    let dirs = mixed["directories"].as_array().unwrap();
    assert_eq!(dirs.len(), 2);
    assert!(dirs.iter().any(|d| d["directory"] == repo_str && d["status"] == "error" && d["reason"] == "not-owned"));
    assert!(dirs.iter().any(|d| d["directory"] == wt_str && d["status"] == "ok"));
    assert!(!warm_cache().is_warm(&ep, &repo_str));
}
