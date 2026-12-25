use super::*;
use crate::opencode::{Native, daemon, regression_daemon::sandbox};
use tokio::time::Instant;

fn cli(dir: &Path, name: &str, status: &str) -> String {
    fs::create_dir_all(dir.join("config")).unwrap();
    fs::create_dir_all(dir.join("state")).unwrap();
    fs::write(dir.join("config/service.json"), r#"{"password":"secret"}"#).unwrap();
    fs::write(dir.join("password.txt"), "secret\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{status}\n")).unwrap();
    // Fail any unexpected start locally, before the service route can check npm.
    fs::write(dir.join("start.txt"), "unexpected-start\n").unwrap();
    write_fake_cli(dir, name, "2.6.7")
}

async fn action(app: &Arc<App>, body: Value) -> Status {
    let request = axum::http::Request::post("/api/opencode/service")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    opencode::service_action::handle(axum::extract::State(app.clone()), request).await.status()
}

#[tokio::test]
async fn d2_reload_does_not_start_a_disappearing_service() {
    let Some(dir) = sandbox().await else { return };
    let status_file = dir.join("status.txt");
    let info = axum::routing::get(move || {
        let file = status_file.clone();
        async move {
            fs::write(file, "stopped\n").unwrap();
            axum::Json(json!({"version":"2.6.7", "pid":17, "urls":[]}))
        }
    });
    let contract = axum::routing::get(|| async { axum::Json(super::openapi(true)) });
    let router = Router::new().route("/api/info", info).route("/openapi.json", contract);
    let (url, server) = start_server(router).await;
    let binary = cli(&dir, "fixture", &url);
    let (app, _) = test_app(&dir, &binary);
    app.native.pin_binary();
    let status = action(&app, json!({"reload":true})).await;
    server.abort();
    assert!(!status.is_success());
    assert!(!dir.join("stop.log").exists());
    assert!(!dir.join("start.log").exists(), "reload invoked service start after /api/info changed status to stopped");
    assert_eq!(fs::read_to_string(dir.join("status.txt")).unwrap().trim(), "stopped");
}

#[tokio::test]
async fn d2_reload_does_not_follow_a_replacement_at_the_same_url() {
    let Some(dir) = sandbox().await else { return };
    let pid = Arc::new(AtomicUsize::new(17));
    let reloads = Arc::new(AtomicUsize::new(0));
    let seen = reloads.clone();
    let info = axum::routing::get(move || {
        let pid = pid.fetch_add(1, Ordering::SeqCst);
        async move { axum::Json(json!({"version":"2.6.7", "pid":pid, "urls":[]})) }
    });
    let reload = axum::routing::post(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        async { Status::OK }
    });
    let contract = axum::routing::get(|| async { axum::Json(super::openapi(true)) });
    let router =
        Router::new().route("/api/info", info).route("/openapi.json", contract).route("/api/location/reload", reload);
    let (url, server) = start_server(router).await;
    let binary = cli(&dir, "fixture", &url);
    let (app, _) = test_app(&dir, &binary);
    app.native.pin_binary();
    assert_eq!(action(&app, json!({"reload":true})).await, Status::BAD_GATEWAY);
    assert_eq!(reloads.load(Ordering::SeqCst), 0);
    server.abort();
}

#[tokio::test]
async fn d3_unreadable_profile_blocks_stop() {
    let Some(dir) = sandbox().await else { return };
    let running = spawn_daemon("2.6.7", 17, true).await;
    let binary = cli(&dir, "fixture", &running.url);
    let profile = dir.join("config.yaml");
    assert!(opencode::launch::daemon_environment_from_config(Some(&profile)).is_ok());
    let (app, _) = test_app(&dir, &binary);
    app.native.pin_binary();
    assert_eq!(app.native.acquire(Instant::now() + daemon::TIMEOUT).await.unwrap().pid, 17);
    for contents in [
        "server:\n  environmentVariables:\n    BAD=KEY: x\n",
        "server: [\n",
        "server: []\n",
        "server: {environmentVariables: []}\n",
        "server: {environmentVariables: {VAR: 42}}\n",
    ] {
        fs::write(&profile, contents).unwrap();
        assert!(!action(&app, json!({"restart":true})).await.is_success());
        assert!(!dir.join("stop.log").exists(), "service stop invoked for {contents}");
    }
    running.task.abort();
}

#[tokio::test]
async fn d4_new_selection_does_not_inherit_pending_discovery_error() {
    let Some(dir) = sandbox().await else { return };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let first = cli(&dir.join("a"), "old", &format!("http://{}", listener.local_addr().unwrap()));
    let second = spawn_daemon("2.6.7", 22, true).await;
    let next = cli(&dir.join("b"), "new", &second.url);
    let native = Native::connect(&first).unwrap();
    let acquire = |n: Native| async move { n.acquire(Instant::now() + daemon::TIMEOUT).await.map(|ep| ep.pid) };
    let pending = tokio::spawn(acquire(native.clone()));
    let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept()).await.unwrap().unwrap();
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        request.push(socket.read_u8().await.unwrap());
    }
    assert!(request.starts_with(b"GET /api/info "));
    native.adopt_binary(&next);
    let (joined, _) = tokio::join!(
        biased;
        acquire(native.clone()),
        socket.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    );
    assert_eq!(pending.await.unwrap(), Ok(22));
    let retry = acquire(native).await;
    second.task.abort();
    assert_eq!(retry, Ok(22), "B must be independently usable");
    assert_eq!(joined, retry, "first acquisition after selecting B inherited A's HTTP 503");
}

#[tokio::test]
async fn opening_a_folder_finds_opencode_installed_since_the_start() {
    let Some(dir) = sandbox().await else { return };
    let (app, _) = test_app(&dir, &dir.join("absent-opencode").to_string_lossy());
    let folder = dir.to_str().unwrap();
    let refusal = crate::workspaces::open(&app, folder).await.unwrap_err();
    assert!(refusal.contains("ENOENT"), "{refusal}");
    let running = spawn_daemon("2.6.7", 22, true).await;
    let installed = cli(&dir.join("installed"), "opencode", &running.url);
    assert!(app.settings.patch(settings::Kind::Config, "server", &json!({"opencodeBinary": installed})).is_ok());
    let _ = crate::workspaces::open(&app, folder).await;
    let connected = app.native.acquire(Instant::now() + daemon::TIMEOUT).await;
    running.task.abort();
    assert_eq!(connected.unwrap().pid, 22);
}

#[tokio::test]
async fn d5_existing_workspace_follows_adopted_binary() {
    let Some(dir) = sandbox().await else { return };
    let a = spawn_daemon("2.6.7", 11, true).await;
    let b = spawn_daemon("2.6.7", 22, true).await;
    let old = cli(&dir.join("a"), "old", &a.url);
    let new = cli(&dir.join("b"), "new", &b.url);
    let (app, _) = test_app(&dir, &old);
    assert_eq!(app.native.acquire(Instant::now() + daemon::TIMEOUT).await.unwrap().pid, 11);
    app.inner.lock().unwrap().workspaces.push(crate::Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        path: dir.clone(),
        name: None,
        status: "ready",
        proxy_path: String::new(),
        binary_id: old.clone().into(),
        binary_label: Path::new(&old).file_name().unwrap().to_string_lossy().into_owned(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": dir}),
        temporary: None,
    });
    // Apply the persisted selection and its adoption directly, bypassing OS login refresh.
    assert!(app.settings.patch(settings::Kind::Config, "server", &json!({"opencodeBinary": new})).is_ok());
    opencode::adopt_configured_binary(&app).await;
    assert_eq!(app.native.acquire(Instant::now() + daemon::TIMEOUT).await.unwrap().pid, 22);
    assert_eq!(app.current_binary(), PathBuf::from(&new));
    let router = crate::workspaces::routes().with_state(app);
    let (base, server) = start_server(router).await;
    let (status, list) = send_json(&base, Method::GET, "/api/workspaces", None).await;
    server.abort();
    a.task.abort();
    b.task.abort();
    assert_eq!(status, Status::OK);
    let label = Path::new(&new).file_name().unwrap().to_string_lossy();
    assert_eq!((&list[0]["binaryId"], &list[0]["binaryLabel"]), (&json!(new), &json!(label)));
}
