use super::*;
use crate::opencode::admission::{Capabilities, Refusal, below_minimum, contract};
use std::{fs, path::PathBuf, sync::Arc};

#[test]
fn service_urls_are_loopback_origins_as_the_reference_admits_them() {
    for ok in ["http://127.0.0.1:4096", "http://localhost:1", "http://[::1]:2", "https://127.0.0.2:3/"] {
        assert!(service_url(ok).is_ok(), "{ok}");
    }
    assert_eq!(service_url("http://0.0.0.0:7").unwrap().as_str(), "http://127.0.0.1:7/");
    for bad in [
        "http://10.0.0.1:1",
        "http://u:p@127.0.0.1:1",
        "http://127.0.0.1:1/x",
        "http://127.0.0.1:1?q",
        "http://127.0.0.1:1 ",
        "ftp://127.0.0.1:1",
        "stopped",
    ] {
        assert_eq!(service_url(bad).unwrap_err(), "Host OpenCode service returned an invalid loopback URL", "{bad}");
    }
}

#[test]
fn cli_output_is_one_strict_line() {
    assert_eq!(single_line("http://x\r\n", "status").unwrap(), "http://x");
    assert_eq!(single_line("secret", "password").unwrap(), "secret");
    assert_eq!(single_line("a\nb\n", "status").unwrap_err(), "Host OpenCode service returned multiline status output");
    assert_eq!(
        single_line(" a\n", "password").unwrap_err(),
        "Host OpenCode service returned malformed password output"
    );
}

#[test]
fn a_v1_help_is_recognised_without_a_version_number() {
    let v1 = "\x1b[1mUsage\x1b[0m\r\nCommands:\n  opencode run   Run\n  opencode serve  Serve\n";
    assert!(service_unavailable(v1, ""));
    assert!(service_unavailable("", v1));
    assert!(!service_unavailable("Commands:\n  opencode service  Manage\n  opencode run\n", ""));
    assert!(!service_unavailable("stopped\n", "") && !service_unavailable("Commands:\n", ""));
}

#[test]
fn only_releases_below_the_minimum_are_refused() {
    for below in ["2.6.6", "2.4.3", "1.9.99", "2.2.10", "2.6.6+build.7", "0.0.0-beta-12"] {
        assert!(below_minimum(below), "{below}");
    }
    for admitted in ["2.6.7", "2.6.10", "3.0.0", "2.7.0+local", "dev", "2.6.6-rc.1", "2.6"] {
        assert!(!below_minimum(admitted), "{admitted}");
    }
    let refusal = Refusal::Unsupported { actual: "2.6.6".into(), reason: "native_contract" };
    assert_eq!(refusal.to_string(), "opencode_update_required: OpenCode 2.6.6; requires OpenCode 2.6.7 or later");
}

fn contract_document() -> Value {
    let body = |field: &str| json!({"requestBody": {"content": {"application/json": {"schema": {"properties": {field: {}}}}}}});
    json!({
        "paths": {
            "/api/session/{sessionID}": {"patch": {}},
            "/api/form": {"get": {}},
            "/api/session/{sessionID}/form/{formID}": {"delete": {}},
            "/api/experimental/session/{sessionID}/wait": {"post": {}},
            "/api/session/{sessionID}/fork": {"post": body("before")},
            "/api/session/{sessionID}/command": {"post": body("name")},
            "/api/session/{sessionID}/permission/{requestID}/reply": {"post": body("decision")},
            "/api/session/{sessionID}/environment": {"put": {"requestBody": {"content": {"application/json":
                {"schema": {"$ref": "#/components/schemas/Env"}}}}}},
        },
        "components": {"schemas": {
            "Env": {"properties": {"variables": {}}},
            "Session.Inbox.User": {"properties": {"time": {}}},
            "Session.Message.Assistant.Text": {"properties": {"native": {}}},
            "Session.Message.Compaction.Completed": {"properties": {"metadata": {}}},
        }},
    })
}

#[test]
fn the_declared_contract_is_negotiated_like_the_reference() {
    let modern = contract_document();
    assert_eq!(contract(&modern), Ok(Capabilities::default()));
    let mut reloadable = modern.clone();
    reloadable["paths"]["/api/location/reload"] = json!({"post": {}});
    reloadable["paths"]["/api/experimental/automation/{automationID}/run"] = json!({"post": {}});
    reloadable["paths"]["/api/experimental/job/{id}/cancel"] = json!({"post": {}});
    reloadable["paths"]["/api/experimental/automation/{automationID}"] = json!({"patch": {}});
    reloadable["paths"]["/api/experimental/session/import"] = json!({"post": {}});
    assert_eq!(
        contract(&reloadable),
        Ok(Capabilities {
            reload: true,
            automation_run: true,
            job_cancel: true,
            automation_update: true,
            session_import: true,
        })
    );
    let mut retired = modern.clone();
    retired["components"]["schemas"]["Session.Inbox.User"]["properties"]["timeCreated"] = json!({});
    assert_eq!(contract(&retired), Err("canonical_api"));
    let mut no_env = modern.clone();
    no_env["components"]["schemas"]["Env"]["properties"] = json!({});
    assert_eq!(contract(&no_env), Err("session_environment"));
    let mut replay = modern;
    replay["components"]["schemas"]["Session.Message.Assistant.Text"]["properties"]["state"] = json!({});
    assert_eq!(contract(&replay), Err("native_contract"));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cnrs-daemon-{name}-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(dir.join("state")).unwrap();
    fs::create_dir_all(dir.join("config")).unwrap();
    dir
}

#[test]
fn registration_follows_the_credential_scoped_channel() {
    let dir = scratch("registration");
    let (state, config) = (dir.join("state"), dir.join("config"));
    let s = |p: &PathBuf| p.to_string_lossy().into_owned();
    fs::write(config.join("service.json"), r#"{"password":"a","port":47000}"#).unwrap();
    fs::write(config.join("service-beta.json"), r#"{"password":"b"}"#).unwrap();
    assert_eq!(registration(&s(&state), &s(&config), "a").unwrap(), Some(("http://127.0.0.1:47000".into(), None)));
    assert_eq!(registration(&s(&state), &s(&config), "b").unwrap(), None);
    assert_eq!(
        registration(&s(&state), &s(&config), "c").unwrap_err(),
        "Cannot uniquely identify the selected OpenCode service channel"
    );
    fs::write(state.join("service.json"), r#"{"url":"http://127.0.0.1:47001","pid":12,"password":"a"}"#).unwrap();
    assert_eq!(registration(&s(&state), &s(&config), "a").unwrap(), Some(("http://127.0.0.1:47001".into(), Some(12))));
    fs::write(state.join("service.json"), r#"{"url":"http://127.0.0.1:47001","pid":12,"password":"x"}"#).unwrap();
    assert_eq!(
        registration(&s(&state), &s(&config), "a").unwrap_err(),
        "Invalid native service registration or credential mismatch"
    );
    fs::write(state.join("service.json"), "{").unwrap();
    assert_eq!(registration(&s(&state), &s(&config), "a").unwrap_err(), "Invalid native service metadata");
    fs::write(config.join("service-beta.json"), r#"{"password":"b","port":47002,"hostname":"10.0.0.1"}"#).unwrap();
    assert!(registration(&s(&state), &s(&config), "b").unwrap_err().contains("must be loopback"));
    assert_eq!(
        registration("relative", &s(&config), "a").unwrap_err(),
        "OpenCode returned an invalid native service directory"
    );
    fs::remove_dir_all(dir).unwrap();
}

/// A loopback daemon answering `/api/info` for `password` only, counting its reads.
async fn fake_daemon(password: &'static str, pid: u64) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = reads.clone();
    let auth = format!(
        "basic {}",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, format!("opencode:{password}"))
    );
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).await.is_ok_and(|n| n == 1) {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
            let auth = auth.to_ascii_lowercase();
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (status, body) = if !head.contains(&auth) {
                ("401 Unauthorized", String::new())
            } else if head.starts_with("get /api/info ") {
                ("200 OK", json!({"version": "2.6.7", "pid": pid, "urls": []}).to_string())
            } else if head.starts_with("get /openapi.json ") {
                ("200 OK", contract_document().to_string())
            } else {
                ("404 Not Found", String::new())
            };
            let response =
                format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = socket.write_all(response.as_bytes()).await;
        }
    });
    (url, reads)
}

/// A CLI answering from files beside it: `status.txt`, `start.txt`, `password.txt`, `help.txt`.
fn fake_cli(dir: &std::path::Path) -> String {
    #[cfg(windows)]
    {
        let script = dir.join("fake opencode.cmd");
        fs::write(
            &script,
            "@echo off\r\n\
             if exist \"%~dp0help.txt\" type \"%~dp0help.txt\" & exit /b 1\r\n\
             if \"%1 %2\"==\"service status\" type \"%~dp0status.txt\" & exit /b 0\r\n\
             if \"%1 %2 %3\"==\"service get password\" type \"%~dp0password.txt\" & exit /b 0\r\n\
             if \"%1 %2\"==\"service start\" echo start>>\"%~dp0started.log\" & type \"%~dp0start.txt\" & exit /b 0\r\n\
             if \"%1 %2 %3\"==\"debug paths state\" echo %~dp0state& exit /b 0\r\n\
             if \"%1 %2 %3\"==\"debug paths config\" echo %~dp0config& exit /b 0\r\n\
             exit /b 3\r\n",
        )
        .unwrap();
        script.to_string_lossy().into_owned()
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("fake-opencode");
        let d = dir.display();
        fs::write(
            &script,
            format!(
                "#!/bin/sh\n[ -f '{d}/help.txt' ] && {{ cat '{d}/help.txt'; exit 1; }}\ncase \"$*\" in\n\
                 'service status') cat '{d}/status.txt';;\n'service get password') cat '{d}/password.txt';;\n\
                 'service start') echo start >> '{d}/started.log'; cat '{d}/start.txt';;\n\
                 'debug paths state') echo '{d}/state';;\n'debug paths config') echo '{d}/config';;\n*) exit 3;;\nesac\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script.to_string_lossy().into_owned()
    }
}

fn client() -> Client {
    Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}
fn soon() -> Instant {
    Instant::now() + TIMEOUT
}

#[tokio::test]
async fn discovery_authenticates_a_running_daemon_and_starts_a_missing_one() {
    let dir = scratch("lifecycle");
    let (url, _) = fake_daemon("secret", 4242).await;
    let lifecycle = Lifecycle::new(fake_cli(&dir), client());
    fs::write(dir.join("password.txt"), "secret\n").unwrap();

    fs::write(dir.join("status.txt"), format!("{url}\n")).unwrap();
    let found = lifecycle.discover(soon()).await.unwrap().unwrap();
    assert_eq!((found.url.as_str(), found.version.as_str(), found.pid), (&*format!("{url}/"), "2.6.7", 4242));

    // Stopped, no registration and no configured port: absence, then one start.
    fs::write(dir.join("status.txt"), "stopped\n").unwrap();
    fs::write(dir.join("config").join("service.json"), r#"{"password":"secret"}"#).unwrap();
    fs::write(dir.join("start.txt"), format!("{url}\n")).unwrap();
    assert_eq!(lifecycle.discover(soon()).await.unwrap(), None);
    assert_eq!(lifecycle.ensure(soon()).await.unwrap(), found);
    assert_eq!(fs::read_to_string(dir.join("started.log")).unwrap().lines().count(), 1);

    // A stale registration whose listener is gone is absence; a wrong password is not.
    fs::write(dir.join("state").join("service.json"), r#"{"url":"http://127.0.0.1:9","pid":7,"password":"secret"}"#)
        .unwrap();
    assert_eq!(lifecycle.discover(soon()).await.unwrap(), None);
    fs::write(dir.join("password.txt"), "wrong\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{url}\n")).unwrap();
    assert_eq!(
        lifecycle.discover(soon()).await.unwrap_err(),
        format!("Host OpenCode service authentication failed at {url} (HTTP 401)")
    );

    fs::write(dir.join("help.txt"), "Commands:\n  opencode run  Run\n").unwrap();
    assert_eq!(lifecycle.discover(soon()).await.unwrap_err(), V2_REQUIRED);
    fs::remove_file(dir.join("help.txt")).unwrap();
    fs::write(dir.join("status.txt"), "a\nb\n").unwrap();
    assert_eq!(lifecycle.discover(soon()).await.unwrap_err(), "Host OpenCode service returned multiline status output");
    assert_eq!(
        lifecycle.discover(Instant::now()).await.unwrap_err(),
        format!("Host OpenCode service status timed out after {}ms", TIMEOUT.as_millis())
    );
    let missing = Lifecycle::new(dir.join("absent-opencode").to_string_lossy().into_owned(), client());
    let absent = Refusal::from(missing.discover(soon()).await.unwrap_err());
    assert!(matches!(absent, Refusal::Missing(_)), "{absent}");
    let wsl = Lifecycle::new(r"\\wsl$\Ubuntu\usr\bin\opencode".into(), client());
    assert_eq!(wsl.ensure(soon()).await.unwrap_err(), "WSL OpenCode is not supported by this backend");
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn the_shared_connection_is_kept_rechecked_and_replaced_after_a_restart() {
    let dir = scratch("native");
    let (first, first_reads) = fake_daemon("secret", 1).await;
    let (second, _) = fake_daemon("secret", 2).await;
    fs::write(dir.join("password.txt"), "secret\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{first}\n")).unwrap();
    let native = crate::opencode::Native::connect(&fake_cli(&dir)).unwrap();
    assert_eq!(native.url().as_str(), "http://127.0.0.1:0/");
    let connected = native.acquire(soon()).await.unwrap();
    assert_eq!(connected.pid, 1);
    assert_eq!(native.url(), connected.url);
    assert!(native.current(&connected));

    // Confirmed less than 30 s ago: no discovery at all.
    fs::write(dir.join("status.txt"), format!("{second}\n")).unwrap();
    let reads = first_reads.load(std::sync::atomic::Ordering::SeqCst);
    assert!(Arc::ptr_eq(&native.acquire(soon()).await.unwrap(), &connected));
    assert_eq!(first_reads.load(std::sync::atomic::Ordering::SeqCst), reads);

    // The stream ended (daemon restarted elsewhere): the next acquisition follows it.
    native.invalidate(&connected);
    assert!(!native.current(&connected));
    let replaced = native.acquire(soon()).await.unwrap();
    assert!(!native.current(&connected));
    assert!(native.current(&replaced));
    assert_eq!((replaced.pid, native.password()), (2, "secret".to_owned()));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn daemon_environment_honors_profile_vars_and_excludes_protected_keys() {
    let dir = scratch("daemon-env");
    let config = dir.join("config.yaml");
    fs::write(
        &config,
        "server:\n  environmentVariables:\n    MY_CUSTOM_FLAG: enabled\n    NODE_EXTRA_CA_CERTS: /tmp/profile-ca.pem\n    OPENCODE_DB: /evil/db\n    XDG_STATE_HOME: /evil/state\n    CODENOMAD_PROFILE: prod\n    ELECTRON_RUN_AS_NODE: \"1\"\n    ELECTRON_NO_ASAR: \"1\"\n    CNRS_TEST_SECRET: nope\n",
    )
    .unwrap();
    let env = launch::daemon_environment_from_config(Some(&config)).unwrap();
    let get = |name: &str| {
        env.iter()
            .find(|(k, _)| if cfg!(windows) { k.eq_ignore_ascii_case(name) } else { k == name })
            .map(|(_, v)| v.as_str())
    };
    assert_eq!(get("MY_CUSTOM_FLAG"), Some("enabled"));
    if std::env::var("NODE_EXTRA_CA_CERTS").is_err() {
        assert_eq!(get("NODE_EXTRA_CA_CERTS"), Some("/tmp/profile-ca.pem"));
    }
    assert_eq!(get("OPENCODE_DB"), None);
    assert_eq!(get("XDG_STATE_HOME"), None);
    assert_eq!(get("CODENOMAD_PROFILE"), None);
    assert_eq!(get("ELECTRON_RUN_AS_NODE"), None);
    assert_eq!(get("ELECTRON_NO_ASAR"), None);
    assert_eq!(get("CNRS_TEST_SECRET"), None);

    // Invalid variable names are rejected like TS `serviceStartupEnvironment`.
    let bad = dir.join("bad-config.yaml");
    fs::write(&bad, "server:\n  environmentVariables:\n    \"BAD=KEY\": nope\n").unwrap();
    assert_eq!(
        launch::daemon_environment_from_config(Some(&bad)).unwrap_err(),
        "Invalid OpenCode service environment variable name: BAD=KEY"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn restart_stops_running_daemon_and_passes_profile_env_on_start() {
    let dir = scratch("restart-env");
    let (url, _) = fake_daemon("secret", 77).await;
    let config = dir.join("config.yaml");
    fs::write(
        &config,
        "server:\n  environmentVariables:\n    CN_PROFILE_ENV_TEST: from-profile\n    OPENCODE_DB: blocked\n",
    )
    .unwrap();
    fs::write(dir.join("config").join("service.json"), r#"{"password":"secret"}"#).unwrap();
    fs::write(dir.join("password.txt"), "secret\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{url}\n")).unwrap();
    fs::write(dir.join("start.txt"), format!("{url}\n")).unwrap();
    #[cfg(windows)]
    let cli = {
        let script = dir.join("restart-opencode.cmd");
        fs::write(
            &script,
            "@echo off\r\n\
             if \"%1 %2\"==\"service stop\" ((echo stop)>>\"%~dp0stop.log\" & (echo stopped)>\"%~dp0status.txt\" & exit /b 0)\r\n\
             if \"%1 %2\"==\"service status\" (type \"%~dp0status.txt\" & exit /b 0)\r\n\
             if \"%1 %2 %3\"==\"service get password\" (type \"%~dp0password.txt\" & exit /b 0)\r\n\
             if \"%1 %2\"==\"service start\" ((echo %CN_PROFILE_ENV_TEST%^|%OPENCODE_DB%)>\"%~dp0start-env.txt\" & copy /y \"%~dp0start.txt\" \"%~dp0status.txt\" >nul & type \"%~dp0start.txt\" & exit /b 0)\r\n\
             if \"%1 %2 %3\"==\"debug paths state\" (echo %~dp0state& exit /b 0)\r\n\
             if \"%1 %2 %3\"==\"debug paths config\" (echo %~dp0config& exit /b 0)\r\n\
             exit /b 3\r\n",
        )
        .unwrap();
        script.to_string_lossy().into_owned()
    };
    #[cfg(not(windows))]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("restart-opencode");
        let d = dir.display();
        fs::write(
            &script,
            format!(
                "#!/bin/sh\ncase \"$*\" in\n\
                 'service stop') echo stop >> '{d}/stop.log'; echo stopped > '{d}/status.txt';;\n\
                 'service status') cat '{d}/status.txt';;\n\
                 'service get password') cat '{d}/password.txt';;\n\
                 'service start') printf '%s|%s\\n' \"$CN_PROFILE_ENV_TEST\" \"$OPENCODE_DB\" > '{d}/start-env.txt'; cp '{d}/start.txt' '{d}/status.txt'; cat '{d}/start.txt';;\n\
                 'debug paths state') echo '{d}/state';;\n\
                 'debug paths config') echo '{d}/config';;\n\
                 *) exit 3;;\nesac\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        script.to_string_lossy().into_owned()
    };
    let lifecycle = Lifecycle::with_config(cli.clone(), client(), Some(config.clone()));
    let restarted = lifecycle.restart(soon()).await.unwrap();
    assert_eq!(restarted.pid, 77);
    assert_eq!(fs::read_to_string(dir.join("stop.log")).unwrap().lines().count(), 1);
    assert_eq!(fs::read_to_string(dir.join("start-env.txt")).unwrap().trim(), "from-profile|");

    // Invalid profile environment must fail BEFORE calling `service stop`.
    fs::write(&config, "server:\n  environmentVariables:\n    \"BAD=KEY\": nope\n").unwrap();
    let err = lifecycle.restart(soon()).await.unwrap_err();
    assert!(err.contains("Invalid OpenCode service environment variable name"));
    assert_eq!(fs::read_to_string(dir.join("stop.log")).unwrap().lines().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

async fn gated_fake_daemon(
    password: &'static str,
    pid: u64,
    reached: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let info_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = info_hits.clone();
    let auth = format!(
        "basic {}",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, format!("opencode:{password}"))
    );
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let auth = auth.clone();
            let counter = counter.clone();
            let reached = reached.clone();
            let release = release.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).await.is_ok_and(|n| n == 1) {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                let auth = auth.to_ascii_lowercase();
                let (status, body) = if !head.contains(&auth) {
                    ("401 Unauthorized", String::new())
                } else if head.starts_with("get /api/info ") {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    reached.notify_waiters();
                    release.notified().await;
                    ("200 OK", json!({"version": "2.6.7", "pid": pid, "urls": []}).to_string())
                } else if head.starts_with("get /openapi.json ") {
                    ("200 OK", contract_document().to_string())
                } else {
                    ("404 Not Found", String::new())
                };
                let response =
                    format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (url, info_hits)
}

#[tokio::test]
async fn stale_recheck_serves_current_endpoint_without_blocking_and_replaces_in_background() {
    let dir = scratch("native-swr");
    let (first, _) = fake_daemon("secret", 101).await;
    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (second, second_hits) = gated_fake_daemon("secret", 202, reached.clone(), release.clone()).await;

    fs::write(dir.join("password.txt"), "secret\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{first}\n")).unwrap();
    let native = crate::opencode::Native::connect(&fake_cli(&dir)).unwrap();
    let ep1 = native.acquire(soon()).await.unwrap();
    assert_eq!(ep1.pid, 101);

    // Expire validation past the 30 s RECHECK window while discovery points at the gated daemon.
    fs::write(dir.join("status.txt"), format!("{second}\n")).unwrap();
    native.expire_validation_for_test();

    // Acquire must return `ep1` immediately (well under a tight deadline) without waiting on the
    // blocked background discovery, and concurrent stale acquires coalesce onto one flight.
    let reached_wait = reached.notified();
    tokio::pin!(reached_wait);
    reached_wait.as_mut().enable();
    let short_deadline = Instant::now() + Duration::from_millis(200);
    let swr_a = native.acquire(short_deadline).await.unwrap();
    let swr_b = native.acquire(short_deadline).await.unwrap();
    let swr_c = native.acquire(short_deadline).await.unwrap();
    assert!(Arc::ptr_eq(&swr_a, &ep1));
    assert!(Arc::ptr_eq(&swr_b, &ep1));
    assert!(Arc::ptr_eq(&swr_c, &ep1));

    // Confirm the single background discovery reached the replacement daemon.
    tokio::time::timeout(Duration::from_secs(5), reached_wait).await.expect("background recheck must run discovery");
    assert_eq!(second_hits.load(std::sync::atomic::Ordering::SeqCst), 1, "stale acquires must coalesce to one flight");

    // Releasing the replacement daemon retires `ep1` and switches `native` to `ep2`.
    let retired = {
        let native = native.clone();
        let ep1 = ep1.clone();
        tokio::spawn(async move { native.wait_retired(&ep1).await })
    };
    release.notify_waiters();
    tokio::time::timeout(Duration::from_secs(5), retired)
        .await
        .expect("background replacement must retire old endpoint")
        .unwrap();
    assert!(!native.current(&ep1));
    let ep2 = native.acquire(soon()).await.unwrap();
    assert_eq!(ep2.pid, 202);
    assert!(native.current(&ep2));

    // Failed/empty background recheck on unchanged generation must preserve the healthy endpoint.
    fs::write(dir.join("status.txt"), "bad\nmultiline\n").unwrap();
    native.expire_validation_for_test();
    let preserved = native.acquire(soon()).await.unwrap();
    assert!(Arc::ptr_eq(&preserved, &ep2));
    let wait_until = Instant::now() + Duration::from_secs(5);
    while native.has_inflight_acquire_for_test() && Instant::now() < wait_until {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(!native.has_inflight_acquire_for_test(), "background recheck should settle");
    assert!(native.current(&ep2), "failed periodic recheck must preserve healthy endpoint");

    // Explicit invalidation must still block until discovery resolves the replacement.
    fs::write(dir.join("status.txt"), format!("{first}\n")).unwrap();
    native.invalidate(&ep2);
    assert!(!native.current(&ep2));
    let recovered = native.acquire(soon()).await.unwrap();
    assert_eq!(recovered.pid, 101);
    assert!(native.current(&recovered));
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn pool_idle_timeout_is_below_keep_alive_and_reused_socket_reset_does_not_invalidate_live_daemon() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt;

    assert!(
        crate::opencode::POOL_IDLE_TIMEOUT < Duration::from_secs(4),
        "reqwest pool_idle_timeout must be strictly shorter than OpenCode's 4 s keep-alive"
    );

    let dir = scratch("native-pool-reset");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://{addr}");
    let info_hits = Arc::new(AtomicUsize::new(0));
    let info_seen = Arc::new(tokio::sync::Notify::new());
    let stop_accept = Arc::new(AtomicBool::new(false));
    let stop_notify = Arc::new(tokio::sync::Notify::new());
    let auth =
        format!("basic {}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "opencode:secret"));

    let server = tokio::spawn({
        let info_hits = info_hits.clone();
        let info_seen = info_seen.clone();
        let stop_accept = stop_accept.clone();
        let stop_notify = stop_notify.clone();
        async move {
            loop {
                if stop_accept.load(Ordering::SeqCst) {
                    break;
                }
                let accepted = tokio::select! {
                    biased;
                    _ = stop_notify.notified() => break,
                    res = listener.accept() => res,
                };
                let Ok((mut socket, _)) = accepted else { break };
                let auth = auth.clone();
                let info_hits = info_hits.clone();
                let info_seen = info_seen.clone();
                tokio::spawn(async move {
                    let mut reqs_on_socket = 0usize;
                    loop {
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        while !head.ends_with(b"\r\n\r\n") {
                            match socket.read(&mut byte).await {
                                Ok(1) => head.push(byte[0]),
                                _ => return,
                            }
                        }
                        reqs_on_socket += 1;
                        let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                        let auth_lc = auth.to_ascii_lowercase();
                        if head.starts_with("get /api/keepalive-drop ") {
                            if reqs_on_socket == 1 {
                                let body = "{}";
                                let response = format!(
                                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: keep-alive\r\n\r\n{body}",
                                    body.len()
                                );
                                if socket.write_all(response.as_bytes()).await.is_err() {
                                    return;
                                }
                                continue;
                            }
                            // Drop the reused keep-alive connection mid-request without a response.
                            drop(socket);
                            return;
                        }
                        let (status, body) = if !head.contains(&auth_lc) {
                            ("401 Unauthorized", String::new())
                        } else if head.starts_with("get /api/info ") {
                            info_hits.fetch_add(1, Ordering::SeqCst);
                            info_seen.notify_waiters();
                            ("200 OK", json!({"version": "2.6.7", "pid": 303, "urls": []}).to_string())
                        } else if head.starts_with("get /openapi.json ") {
                            ("200 OK", contract_document().to_string())
                        } else {
                            ("404 Not Found", String::new())
                        };
                        let response = format!(
                            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }
                });
            }
            drop(listener);
        }
    });

    fs::write(dir.join("password.txt"), "secret\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{url}\n")).unwrap();
    let native = crate::opencode::Native::connect(&fake_cli(&dir)).unwrap();
    let endpoint = native.acquire(soon()).await.unwrap();
    assert_eq!(endpoint.pid, 303);

    // 1. Prime a keep-alive connection in reqwest's pool, then trigger a reset on socket reuse.
    let drop_url = endpoint.url.join("/api/keepalive-drop").unwrap();
    let primed = native.client.get(drop_url.clone()).send().await.unwrap();
    assert_eq!(primed.status(), reqwest::StatusCode::OK);
    let _ = primed.bytes().await.unwrap();

    let reset_err = native
        .client
        .get(drop_url)
        .send()
        .await
        .expect_err("reused keep-alive socket closed by peer must return a transport error");
    assert!(
        !crate::opencode::is_connect_transport_error(&reset_err),
        "reused-socket close must not classify as a fresh connect error: {reset_err}"
    );

    let info_before = info_hits.load(Ordering::SeqCst);
    let info_wait = info_seen.notified();
    tokio::pin!(info_wait);
    info_wait.as_mut().enable();
    native.handle_transport_error(&endpoint, &reset_err);
    assert!(native.current(&endpoint), "reused-socket reset must not synchronously invalidate endpoint");
    tokio::time::timeout(Duration::from_secs(3), info_wait)
        .await
        .expect("reused-socket reset should verify liveness via /api/info");
    assert!(info_hits.load(Ordering::SeqCst) > info_before);
    let settle_until = Instant::now() + Duration::from_secs(3);
    while native.has_health_probe_for_test() && Instant::now() < settle_until {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!native.has_health_probe_for_test(), "background liveness probe should settle");
    assert!(native.current(&endpoint), "live daemon must stay valid after reused-socket reset");

    // 2. If the daemon actually died, a reused-socket reset triggers the background health probe
    // which retires the dead endpoint.
    stop_accept.store(true, Ordering::SeqCst);
    stop_notify.notify_waiters();
    server.await.unwrap();

    let retired = {
        let native = native.clone();
        let endpoint = endpoint.clone();
        tokio::spawn(async move { native.wait_retired(&endpoint).await })
    };
    native.handle_transport_error(&endpoint, &reset_err);
    tokio::time::timeout(Duration::from_secs(5), retired)
        .await
        .expect("background health probe must retire a dead daemon after reused-socket reset")
        .unwrap();
    assert!(!native.current(&endpoint));

    // 3. Re-acquire, then inject a fresh connection refusal from a separate reserved port.
    let (second_url, _) = fake_daemon("secret", 304).await;
    fs::write(dir.join("status.txt"), format!("{second_url}\n")).unwrap();
    let endpoint2 = native.acquire(soon()).await.unwrap();
    assert_eq!(endpoint2.pid, 304);
    let dead = crate::opencode::connection_tests::non_listening_socket();
    let dead_addr = dead.local_addr().unwrap();
    let connect_err = native
        .client
        .get(format!("http://{dead_addr}/api/info"))
        .send()
        .await
        .expect_err("closed port must fail connect");
    assert!(
        crate::opencode::is_connect_transport_error(&connect_err),
        "refused fresh connection must classify as connect error: {connect_err:?}"
    );
    native.handle_transport_error(&endpoint2, &connect_err);
    assert!(!native.current(&endpoint2), "connect failure must invalidate endpoint immediately");

    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn reused_socket_reset_probe_invalidates_on_pid_change_or_non_2xx_status() {
    use std::sync::atomic::{AtomicU8, Ordering};
    use tokio::io::AsyncWriteExt;

    // 0: healthy pid 401; 1: restarted on same port with pid 402; 2: 404 everywhere; 3: 500 on /api/info.
    let mode = Arc::new(AtomicU8::new(0));
    let dir = scratch("native-probe-identity");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let auth =
        format!("basic {}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "opencode:secret"));

    let server = tokio::spawn({
        let mode = mode.clone();
        async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let auth = auth.clone();
                let mode = mode.clone();
                tokio::spawn(async move {
                    let mut reqs_on_socket = 0usize;
                    loop {
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        while !head.ends_with(b"\r\n\r\n") {
                            match socket.read(&mut byte).await {
                                Ok(1) => head.push(byte[0]),
                                _ => return,
                            }
                        }
                        reqs_on_socket += 1;
                        let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
                        let auth_lc = auth.to_ascii_lowercase();
                        if head.starts_with("get /api/keepalive-drop ") {
                            if reqs_on_socket == 1 {
                                let response =
                                    "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: keep-alive\r\n\r\n{}";
                                if socket.write_all(response.as_bytes()).await.is_err() {
                                    return;
                                }
                                continue;
                            }
                            drop(socket);
                            return;
                        }
                        let (status, body) = if !head.contains(&auth_lc) {
                            ("401 Unauthorized", String::new())
                        } else if head.starts_with("get /api/info ") {
                            match mode.load(Ordering::SeqCst) {
                                0 => ("200 OK", json!({"version": "2.6.7", "pid": 401, "urls": []}).to_string()),
                                1 => ("200 OK", json!({"version": "2.6.7", "pid": 402, "urls": []}).to_string()),
                                2 => ("404 Not Found", String::new()),
                                _ => ("500 Internal Server Error", String::new()),
                            }
                        } else if head.starts_with("get /openapi.json ") {
                            ("200 OK", contract_document().to_string())
                        } else {
                            ("404 Not Found", String::new())
                        };
                        let response = format!(
                            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        return;
                    }
                });
            }
        }
    });

    fs::write(dir.join("password.txt"), "secret\n").unwrap();
    fs::write(dir.join("status.txt"), format!("{url}\n")).unwrap();
    let native = crate::opencode::Native::connect(&fake_cli(&dir)).unwrap();
    let ep1 = native.acquire(soon()).await.unwrap();
    assert_eq!(ep1.pid, 401);

    let drop_url = ep1.url.join("/api/keepalive-drop").unwrap();
    let primed = native.client.get(drop_url.clone()).send().await.unwrap();
    let _ = primed.bytes().await.unwrap();
    let reset_err = native.client.get(drop_url).send().await.unwrap_err();
    assert!(!crate::opencode::is_connect_transport_error(&reset_err));

    // (a) Same port and password, but a new daemon PID: probe must invalidate.
    mode.store(1, Ordering::SeqCst);
    let retired = {
        let native = native.clone();
        let ep1 = ep1.clone();
        tokio::spawn(async move { native.wait_retired(&ep1).await })
    };
    native.handle_transport_error(&ep1, &reset_err);
    tokio::time::timeout(Duration::from_secs(5), retired)
        .await
        .expect("probe must invalidate when same-port daemon PID changed")
        .unwrap();
    assert!(!native.current(&ep1));

    // (b) 404 across /api/info, /api/status, /api/health: probe must invalidate.
    mode.store(0, Ordering::SeqCst);
    let ep2 = native.acquire(soon()).await.unwrap();
    assert_eq!(ep2.pid, 401);
    mode.store(2, Ordering::SeqCst);
    let retired = {
        let native = native.clone();
        let ep2 = ep2.clone();
        tokio::spawn(async move { native.wait_retired(&ep2).await })
    };
    native.handle_transport_error(&ep2, &reset_err);
    tokio::time::timeout(Duration::from_secs(5), retired)
        .await
        .expect("probe must invalidate on 404 across info/status/health")
        .unwrap();
    assert!(!native.current(&ep2));

    // (c) 500 on /api/info: probe must invalidate.
    mode.store(0, Ordering::SeqCst);
    let ep3 = native.acquire(soon()).await.unwrap();
    assert_eq!(ep3.pid, 401);
    mode.store(3, Ordering::SeqCst);
    let retired = {
        let native = native.clone();
        let ep3 = ep3.clone();
        tokio::spawn(async move { native.wait_retired(&ep3).await })
    };
    native.handle_transport_error(&ep3, &reset_err);
    tokio::time::timeout(Duration::from_secs(5), retired)
        .await
        .expect("probe must invalidate on 500 from /api/info")
        .unwrap();
    assert!(!native.current(&ep3));

    server.abort();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn detached_daemon_starts_opencode_directly_without_native_parent_delegation() {
    assert!(!should_delegate_start(true, false, false), "non-parented daemon starts OpenCode directly");
    assert!(!should_delegate_start(false, true, false), "status/password commands never delegate");
    assert!(!should_delegate_start(true, true, true), "isolated bench fixtures never delegate");
    assert!(should_delegate_start(true, true, false), "legacy native_parent still delegates start");
}
