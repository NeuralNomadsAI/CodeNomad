use super::*;

#[tokio::test]
async fn shutdown_cancels_pending_snapshot() {
    let root = scratch("pending-stop");
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    let directory = dunce::canonicalize(&project).unwrap();
    let waiting = std::sync::Arc::new(tokio::sync::Notify::new());
    let entered = waiting.clone();
    let stub = axum::Router::new()
        .route(
            "/api/location",
            axum::routing::get(move || async move { axum::Json(serde_json::json!({"directory":directory})) }),
        )
        .route(
            "/api/debug/location",
            axum::routing::get(move || async move {
                entered.notify_one();
                std::future::pending::<axum::http::StatusCode>().await
            }),
        );
    let (native_url, proof) = owned_mock(&root, stub).await;
    let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
        .env_clear()
        .envs(std::env::vars_os().filter(|(key, _)| {
            matches!(key.to_string_lossy().to_ascii_uppercase().as_str(), "PATH" | "SYSTEMROOT" | "WINDIR")
        }))
        .env("HOME", &root)
        .env("USERPROFILE", &root)
        .env("GIT_CEILING_DIRECTORIES", &root)
        .env("CNRS_SERVER_PASSWORD", "fixture-only")
        .env("CNRS_FIXTURE_URL", native_url)
        .env("CNRS_FIXTURE_PROOF", proof)
        .env("CNRS_FIXTURE_PASSWORD", "fixture-daemon")
        .env("CNRS_FIXTURE_STDIN_STOP", "1")
        .args([root.as_os_str(), root.join("identity.json").as_os_str(), "0".as_ref(), "fixture".as_ref()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    private_fixture_environment(&mut command, &root);
    if !ci_enabled() {
        assert_loopback_command(command.as_std());
    }
    let mut child = command.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
    let url = timeout(Duration::from_secs(30), stdout.next_line()).await.unwrap().unwrap().unwrap();
    let client = client();
    let login = client
        .post(format!("{url}/api/auth/login"))
        .json(&serde_json::json!({
            "username":"codenomad", "password":"fixture-only"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let workspace: serde_json::Value = client
        .post(format!("{url}/api/workspaces"))
        .header("cookie", &cookie)
        .json(&serde_json::json!({"path":project}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = workspace["id"].as_str().unwrap();
    let pending = tokio::spawn(
        client
            .get(format!("{url}/api/workspaces/{id}/pending-requests"))
            .header("cookie", cookie)
            .query(&[("directories", project.to_str().unwrap())])
            .send(),
    );
    timeout(Duration::from_secs(15), waiting.notified()).await.expect("snapshot reached OpenCode");
    child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    let response = timeout(Duration::from_secs(15), pending).await.expect("cancel pending snapshot").unwrap().unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(response.json::<serde_json::Value>().await.unwrap()["error"], "Server is shutting down");
    assert!(timeout(Duration::from_secs(15), child.wait()).await.unwrap().unwrap().success());
    let _ = fs::remove_dir_all(root);
}

/// A service installed by 2.0.7 is the application's server: it answers for Missions, and its update scripts roll the
/// release back unless the status file names the running one.
#[tokio::test]
async fn a_service_installed_by_2_0_7_is_updated_in_place() {
    let root = scratch("service-2-0-7");
    fs::create_dir_all(&root).unwrap();
    let identity = root.join("host.json");
    let project = root.join("project");
    fs::create_dir_all(&project).unwrap();
    fs::create_dir_all(root.join("host.data")).unwrap();
    // Already moved: a debug build takes nothing over by itself.
    drop(codenomad_missions::Store::open(&root.join("host.data/missions.sqlite")).unwrap());
    let directory = dunce::canonicalize(&project).unwrap();
    let location = serde_json::json!({ "directory": directory, "project": { "id": "prj", "canonical": directory } });
    let stub =
        axum::Router::new().route("/api/location", axum::routing::get(move || async move { axum::Json(location) }));
    let (native_url, proof) = owned_mock(&root, stub).await;
    // The positional launch of its unit, with the variable its installer wrote.
    let args = [root.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"];
    let mut server =
        Server::start_with(root.clone(), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |command| {
            command
                .env("CNRS_PROVISION_PLUGINS", "1")
                .env("CNRS_SERVER_PASSWORD", "fixture-only")
                .env("CNRS_FIXTURE_URL", native_url)
                .env("CNRS_FIXTURE_PROOF", proof)
                .env("CNRS_FIXTURE_PASSWORD", "fixture-daemon")
                .env("CNRS_FIXTURE_STDIN_STOP", "1");
        });
    let url = server.line().await;
    let status = fs::read(root.join("host.data/plugin-provision.json")).expect("the file those scripts read");
    let status: serde_json::Value = serde_json::from_slice(&status).unwrap();
    assert_eq!(status["state"], "provisioned");
    assert_eq!(status["pid"], server.pid);
    assert_eq!(status["features"].as_array().map(Vec::len), status["expected"].as_u64().map(|n| n as usize));

    let client = client();
    let login = serde_json::json!({ "username": "codenomad", "password": "fixture-only" });
    let login = client.post(format!("{url}/api/auth/login")).json(&login).send().await.unwrap();
    let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let get = |path: String| client.get(format!("{url}{path}")).header("cookie", &cookie).send();
    let meta: serde_json::Value = get("/api/meta".into()).await.unwrap().json().await.unwrap();
    assert!(meta["capabilities"].as_array().unwrap().contains(&"missions".into()), "{meta}");
    let body = serde_json::json!({ "path": project });
    let open = client.post(format!("{url}/api/workspaces")).header("cookie", &cookie).json(&body);
    let workspace: serde_json::Value = open.send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let id = workspace["id"].as_str().unwrap();
    let missions = get(format!("/api/workspaces/{id}/missions/v3")).await.unwrap();
    let (status, answer) = (missions.status(), missions.text().await.unwrap());
    assert_eq!(status, 200, "{answer}");

    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn managed_session_renews_over_parent_pipes_and_retires_on_logout() {
    let args = [&PROD[..], &["--https", "false", "--http-port", "0"]].concat();
    let mut server =
        Server::start_with(scratch("managed-renew"), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |cmd| {
            cmd.env("CODENOMAD_NATIVE_PARENT", "1")
                .env("CODENOMAD_SESSION_IDLE_SECONDS", "1")
                .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
                .env("CNRS_FIXTURE_PASSWORD", "placeholder");
        });
    let (token, url, _) = server.ready().await;
    let client = client();
    let set = client
        .post(format!("{url}/api/auth/token"))
        .json(&serde_json::json!({ "token": token }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let old_cookie = set.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    assert_eq!(client.get(format!("{url}/api/meta")).header("cookie", &old_cookie).send().await.unwrap().status(), 200);

    async fn ask(stdin: &mut tokio::process::ChildStdin, id: &str) {
        let line = format!("codenomad:renew-session {id}\n");
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.flush().await.unwrap();
    }
    async fn read_reply(server: &mut Server, id: &str) -> String {
        let prefix = format!("CODENOMAD_MANAGED_SESSION:{id} ");
        loop {
            let line = server.line().await;
            if let Some(value) = line.strip_prefix(&prefix) {
                return value.to_owned();
            }
        }
    }

    // Active delivered session must not renew.
    let id1 = "9d754f99-0b08-44d0-a99c-0d6c95229647";
    ask(server.child.stdin.as_mut().unwrap(), id1).await;
    assert_eq!(read_reply(&mut server, id1).await, "-");

    // Wait for the 1 s idle expiry, verify 401, then renew over parent stdin/stdout.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(client.get(format!("{url}/api/meta")).header("cookie", &old_cookie).send().await.unwrap().status(), 401);
    let id2 = "11111111-2222-4333-8444-555555555555";
    ask(server.child.stdin.as_mut().unwrap(), id2).await;
    let renewed = read_reply(&mut server, id2).await;
    assert_eq!(renewed.len(), 43);
    let new_cookie = format!("{COOKIE}={renewed}");
    assert_ne!(new_cookie, old_cookie);
    assert_eq!(client.get(format!("{url}/api/meta")).header("cookie", &new_cookie).send().await.unwrap().status(), 200);

    // Logout revokes the renewed session and retires the managed renewal right.
    assert_eq!(
        client.post(format!("{url}/api/auth/logout")).header("cookie", &new_cookie).send().await.unwrap().status(),
        200
    );
    assert_eq!(client.get(format!("{url}/api/meta")).header("cookie", &new_cookie).send().await.unwrap().status(), 401);
    let id3 = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";
    ask(server.child.stdin.as_mut().unwrap(), id3).await;
    assert_eq!(read_reply(&mut server, id3).await, "-");

    server.stop(b"").await;
}

#[tokio::test]
async fn serve_writes_timestamped_server_log_and_honors_log_destination() {
    let executable = Path::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    let base_args =
        ["serve", "--host", "127.0.0.1", "--generate-token", "--http", "true", "--http-port", "0", "--https", "false"];
    let start_re = regex::Regex::new(
        r"(?m)^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z \[INFO\] \[app\] Starting CodeNomad CLI server ",
    )
    .unwrap();
    let ready_re = regex::Regex::new(
        r"(?m)^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z \[INFO\] \[app\] Server ready local=http://127\.0\.0\.1:",
    )
    .unwrap();
    let stop_re =
        regex::Regex::new(r"(?m)^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z \[INFO\] \[app\] Shutdown complete$")
            .unwrap();

    // 1. Default destination: `<config_dir>/logs/server.log` beside isolated CLI_CONFIG.
    let root = scratch("server-log-default");
    let mut server = Server::start(root.clone(), executable, &base_args);
    let config = server.config.clone();
    let _ = server.ready().await;
    server.stop_without_cleanup(b"").await;
    let default_log = config.join("logs").join("server.log");
    let contents = fs::read_to_string(&default_log).unwrap();
    assert!(start_re.is_match(&contents), "missing startup line in default log:\n{contents}");
    assert!(ready_re.is_match(&contents), "missing ready line in default log:\n{contents}");
    assert!(stop_re.is_match(&contents), "missing shutdown line in default log:\n{contents}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(config.join("logs")).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&default_log).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let _ = fs::remove_dir_all(&root);

    // 2. Explicit `--log-destination <path>` replaces the default `<config_dir>/logs/server.log`.
    let root = scratch("server-log-explicit");
    let custom_log = root.join("custom").join("override.log");
    let custom_str = custom_log.to_str().unwrap().to_owned();
    let mut explicit_args: Vec<&str> = base_args.to_vec();
    explicit_args.extend(["--log-destination", custom_str.as_str()]);
    let mut server = Server::start(root.clone(), executable, &explicit_args);
    let config = server.config.clone();
    let _ = server.ready().await;
    server.stop_without_cleanup(b"").await;
    let contents = fs::read_to_string(&custom_log).unwrap();
    assert!(start_re.is_match(&contents), "missing startup line in override log:\n{contents}");
    assert!(ready_re.is_match(&contents), "missing ready line in override log:\n{contents}");
    assert!(stop_re.is_match(&contents), "missing shutdown line in override log:\n{contents}");
    assert!(!config.join("logs").join("server.log").exists(), "override must not create default logs/server.log");
    let _ = fs::remove_dir_all(&root);

    // 3. Explicit `--log-destination stdout` disables file logging.
    let root = scratch("server-log-stdout");
    let mut stdout_args: Vec<&str> = base_args.to_vec();
    stdout_args.extend(["--log-destination", "stdout"]);
    let mut server = Server::start(root.clone(), executable, &stdout_args);
    let config = server.config.clone();
    let _ = server.ready().await;
    server.stop_without_cleanup(b"").await;
    assert!(!config.join("logs").join("server.log").exists(), "stdout mode must not create default logs/server.log");
    let _ = fs::remove_dir_all(&root);

    // 4. Native parent close reason sent ahead of `codenomad:shutdown` lands in `logs/server.log` before shutdown.
    let root = scratch("server-log-close-reason");
    let mut server = Server::start_with(root.clone(), executable, &base_args, |cmd| {
        cmd.env("CODENOMAD_NATIVE_PARENT", "1");
    });
    let config = server.config.clone();
    let _ = server.ready().await;
    server.stop_without_cleanup(b"codenomad:close-reason cause=close_requested focused=false\n").await;
    let default_log = config.join("logs").join("server.log");
    let contents = fs::read_to_string(&default_log).unwrap();
    let close_re = regex::Regex::new(
        r"(?m)^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z \[INFO\] \[rune\] Main window closed: cause=close_requested focused=false$",
    )
    .unwrap();
    let close_pos = close_re.find(&contents).expect("missing Rune close reason line in server.log").start();
    let stop_pos = stop_re.find(&contents).expect("missing shutdown line in server.log").start();
    assert!(close_pos < stop_pos, "close reason must appear before Shutdown complete:\n{contents}");
    let _ = fs::remove_dir_all(&root);

    // 5. Standalone server (without `CODENOMAD_NATIVE_PARENT=1`) ignores `codenomad:close-reason`.
    let root = scratch("server-log-close-reason-standalone");
    let mut server = Server::start_with(root.clone(), executable, &base_args, |cmd| {
        cmd.env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").env("CNRS_FIXTURE_PASSWORD", "placeholder");
    });
    let config = server.config.clone();
    let _ = server.ready().await;
    server.stop_without_cleanup(b"codenomad:close-reason cause=close_requested focused=false\n").await;
    let contents = fs::read_to_string(config.join("logs").join("server.log")).unwrap();
    assert!(stop_re.is_match(&contents), "missing shutdown line in standalone log:\n{contents}");
    assert!(
        !contents.contains("Main window closed:"),
        "standalone server must ignore codenomad:close-reason:\n{contents}"
    );
    let _ = fs::remove_dir_all(&root);
}
