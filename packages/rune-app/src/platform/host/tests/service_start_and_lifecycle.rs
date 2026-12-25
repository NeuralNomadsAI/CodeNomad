use super::*;

#[test]
fn opencode_service_start_contract_routes_fences_and_executes_bounded() {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let future_deadline = now_ms + 30_000;
    let valid_line = format!(
        r#"CODENOMAD_NATIVE_REQUEST:{{"v":1,"id":"start-1","method":"opencode.service.start","params":{{"file":"x","args":[],"env":{{}},"cwd":".","windowsVerbatimArguments":false}},"deadline":{future_deadline}}}"#
    );
    assert!(matches!(
        protocol::classify(&valid_line),
        protocol::Line::NativeServiceStart { ref id, deadline, .. }
            if id == "start-1" && deadline == future_deadline
    ));

    // Expired opencode.service.start is refused directly without spawning.
    let expired_line = r#"CODENOMAD_NATIVE_REQUEST:{"v":1,"id":"start-exp","method":"opencode.service.start","params":{"file":"x","args":[],"env":{},"cwd":".","windowsVerbatimArguments":false},"deadline":1}"#;
    let protocol::Line::Native { response, .. } = protocol::classify(expired_line) else {
        panic!("Expected immediate expiry refusal");
    };
    let expired_val: serde_json::Value = serde_json::from_str(
        response
            .trim()
            .strip_prefix("CODENOMAD_NATIVE_RESPONSE:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(expired_val["ok"], false);
    assert_eq!(
        expired_val["error"]["message"],
        "Native request expired before execution"
    );

    // Queued ok:true reply that expires before stdin write becomes ok:false expired error.
    let ok_reply = protocol::native_ok(
        "start-queued",
        serde_json::json!({"stdout":"ok","stderr":""}),
    );
    let fenced = protocol::fenced_response(ok_reply, Instant::now(), 1);
    let fenced_val: serde_json::Value = serde_json::from_str(
        fenced
            .trim()
            .strip_prefix("CODENOMAD_NATIVE_RESPONSE:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(fenced_val["id"], "start-queued");
    assert_eq!(fenced_val["ok"], false);
    assert_eq!(
        fenced_val["error"]["message"],
        "Native request expired before execution"
    );
    assert!(fenced_val.get("result").is_none());

    // Unknown params fields and pre-cancelled requests are refused cleanly.
    assert_eq!(
        service_start::run(
            serde_json::json!({
                "file": "x",
                "args": [],
                "env": {},
                "cwd": ".",
                "windowsVerbatimArguments": false,
                "unexpected": "SECRET"
            }),
            future_deadline,
            || false,
        ),
        Err(service_start::Error::Failed)
    );
    assert_eq!(
        service_start::run(
            serde_json::json!({
                "file": "x",
                "args": [],
                "env": {},
                "cwd": ".",
                "windowsVerbatimArguments": false
            }),
            future_deadline,
            || true,
        ),
        Err(service_start::Error::Cancelled)
    );

    // Bounded execution: stdout/stderr capture, non-zero exit redaction, output cap, and timeout.
    let temp = fresh_root("service-start");
    fs::create_dir_all(&temp).unwrap();
    let base_env: serde_json::Map<String, serde_json::Value> = std::env::vars()
        .map(|(k, v)| (k, serde_json::Value::String(v)))
        .collect();
    #[cfg(windows)]
    {
        let ok_cmd = temp.join("ok wrapper.cmd");
        fs::write(&ok_cmd, "@echo off\r\necho %~1\r\necho notice 1>&2\r\n").unwrap();
        let params = serde_json::json!({
            "file": "cmd.exe",
            "args": ["/d", "/s", "/c", format!("\"\"{}\" \"a b\"\"", ok_cmd.display())],
            "env": base_env,
            "cwd": temp,
            "windowsVerbatimArguments": true,
        });
        let result = service_start::run(params, future_deadline, || false).unwrap();
        assert_eq!(result["stdout"], "a b\r\n");
        assert!(result["stderr"].as_str().unwrap().contains("notice"));

        let fail_cmd = temp.join("fail.cmd");
        fs::write(&fail_cmd, "@echo off\r\necho SECRET 1>&2\r\nexit /b 1\r\n").unwrap();
        let fail_params = serde_json::json!({
            "file": "cmd.exe",
            "args": ["/d", "/c", fail_cmd],
            "env": base_env,
            "cwd": temp,
            "windowsVerbatimArguments": false,
        });
        assert_eq!(
            service_start::run(fail_params, future_deadline, || false),
            Err(service_start::Error::Failed)
        );
    }
    #[cfg(unix)]
    {
        let ok_params = serde_json::json!({
            "file": "/bin/sh",
            "args": ["-c", "printf 'started'; printf 'notice' >&2"],
            "env": base_env,
            "cwd": temp,
            "windowsVerbatimArguments": false,
        });
        let result = service_start::run(ok_params, future_deadline, || false).unwrap();
        assert_eq!(
            result,
            serde_json::json!({"stdout": "started", "stderr": "notice"})
        );

        let fail_params = serde_json::json!({
            "file": "/bin/sh",
            "args": ["-c", "printf 'SECRET' >&2; exit 1"],
            "env": base_env,
            "cwd": temp,
            "windowsVerbatimArguments": false,
        });
        assert_eq!(
            service_start::run(fail_params, future_deadline, || false),
            Err(service_start::Error::Failed)
        );
    }

    // Async dispatch_service_start delivers ok:true over Control::Native and fences stale generation.
    let active = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(AtomicBool::new(false));
    let authority = Arc::new(AtomicU64::new(1));
    let (tx, rx) = mpsc::sync_channel::<Control>(4);
    #[cfg(windows)]
    let dispatch_params = serde_json::json!({
        "file": "cmd.exe",
        "args": ["/d", "/c", "echo ok"],
        "env": base_env,
        "cwd": temp,
        "windowsVerbatimArguments": false,
    });
    #[cfg(unix)]
    let dispatch_params = serde_json::json!({
        "file": "/bin/sh",
        "args": ["-c", "printf ok"],
        "env": base_env,
        "cwd": temp,
        "windowsVerbatimArguments": false,
    });
    dispatch_service_start(
        "async-start".into(),
        dispatch_params,
        Instant::now() + Duration::from_secs(10),
        future_deadline,
        &active,
        &shutdown,
        &authority,
        1,
        &tx,
    );
    let Control::Native { response, .. } = rx.recv_timeout(Duration::from_secs(30)).unwrap() else {
        panic!("Expected Control::Native reply");
    };
    let dispatched: serde_json::Value = serde_json::from_str(
        response
            .trim()
            .strip_prefix("CODENOMAD_NATIVE_RESPONSE:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(dispatched["id"], "async-start");
    assert_eq!(dispatched["ok"], true);
    assert!(
        dispatched["result"]["stdout"]
            .as_str()
            .unwrap()
            .contains("ok")
    );
    assert_eq!(active.load(Ordering::SeqCst), 0);

    // Concurrency cap returns an immediate failure without spawning.
    active.store(MAX_CONCURRENT_SERVICE_STARTS, Ordering::SeqCst);
    dispatch_service_start(
        "capped-start".into(),
        serde_json::json!({}),
        Instant::now() + Duration::from_secs(10),
        future_deadline,
        &active,
        &shutdown,
        &authority,
        1,
        &tx,
    );
    let Control::Native { response, .. } = rx.recv_timeout(Duration::from_secs(1)).unwrap() else {
        panic!("Expected capped error reply");
    };
    let capped: serde_json::Value = serde_json::from_str(
        response
            .trim()
            .strip_prefix("CODENOMAD_NATIVE_RESPONSE:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(capped["id"], "capped-start");
    assert_eq!(capped["ok"], false);
    assert_eq!(capped["error"]["message"], "OpenCode service start failed");
    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn service_start_strips_family_tree_markers_from_request_env() {
    let root = fresh_root("service-start-env");
    fs::create_dir_all(&root).unwrap();
    let params = serde_json::json!({
        "file": "opencode",
        "args": ["service", "start"],
        "cwd": root.to_string_lossy(),
        "env": {
            "PATH": "/usr/bin",
            "OPENCODE_PROFILE": "default",
            "CODENOMAD_FIXTURE_TREE_1234_1": "987654321",
            "codenomad_fixture_tree_5678_2": "1"
        },
        "windowsVerbatimArguments": false
    });
    let request = service_start::Request::parse(params).expect("valid service start request");
    let command = service_start::build_command(&request);
    let envs: std::collections::BTreeMap<String, Option<String>> = command
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|val| val.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(
        envs.get("PATH").and_then(|v| v.as_deref()),
        Some("/usr/bin")
    );
    assert_eq!(
        envs.get("OPENCODE_PROFILE").and_then(|v| v.as_deref()),
        Some("default")
    );
    assert!(
        !envs
            .keys()
            .any(|k| codenomad_host_process::is_family_marker_env(k)),
        "service_start must never forward CODENOMAD_FIXTURE_TREE_* markers: {envs:?}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn trial_launch_has_explicit_isolated_profile_and_no_parent_secrets() {
    let root = fresh_root("config");
    let config =
        LaunchConfig::trial(std::env::current_exe().unwrap(), &root, "trial-host-config").unwrap();
    let document: serde_json::Value =
        serde_json::from_slice(&fs::read(&config.config_file).unwrap()).unwrap();
    let native_binary = PathBuf::from(document["server"]["opencodeBinary"].as_str().unwrap());
    assert!(native_binary.is_absolute() && native_binary.starts_with(&root));
    assert!(
        !native_binary.exists(),
        "trial native discovery must remain closed"
    );
    assert_ne!(native_binary.file_name().unwrap(), "opencode2");
    assert_ne!(native_binary.file_name().unwrap(), "opencode");
    fs::write(
        &config.config_file,
        serde_json::to_vec(&serde_json::json!({
            "server": {"opencodeBinary": native_binary, "listeningMode": "all"}
        }))
        .unwrap(),
    )
    .unwrap();
    let command = config.command("owned-cookie").unwrap();
    assert_eq!(command.get_args().nth(2).unwrap(), "127.0.0.1");
    let env: std::collections::BTreeMap<_, _> = command
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(
        env["CODENOMAD_PROFILE"].as_deref(),
        Some("trial-host-config")
    );
    assert_eq!(env["CODENOMAD_NATIVE_PARENT"].as_deref(), Some("1"));
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "CLI_CONFIG",
        "TEMP",
    ] {
        assert!(PathBuf::from(env[name].as_ref().unwrap()).starts_with(&root));
    }
    assert!(!env.contains_key("OPENAI_API_KEY"));
    assert!(
        !env.contains_key("CNRS_FIXTURE_URL"),
        "serve uses the explicit custom binary contract"
    );
    assert!(
        LaunchConfig::trial(
            std::env::current_exe().unwrap(),
            &fresh_root("invalid"),
            "stable"
        )
        .is_err()
    );
}

#[test]
fn trial_roots_cannot_enable_service_resolver_fallback() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/.local/share/codenomad/opencode/trial-refused-root");
    assert!(LaunchConfig::trial(std::env::current_exe().unwrap(), &root, "trial-host").is_err());
    assert!(!root.exists());
}

/// Set CODENOMAD_HOST_TEST_SERVER to the separately built real codenomad-rs.
/// The trial's absent custom CLI prevents discovery of an installed daemon.
#[test]
#[ignore = "requires an explicit real Rust server executable"]
fn real_serve_bootstrap_stop_and_new_generation() {
    let executable = PathBuf::from(
        std::env::var_os("CODENOMAD_HOST_TEST_SERVER").expect("Explicit real server executable"),
    );
    assert!(executable.is_absolute() && executable.is_file());
    let root = fresh_root("real-serve");
    let config = LaunchConfig::trial(executable, &root, "trial-rune-host").unwrap();
    let controller = Controller::default();
    let mut first = controller.launch(config.clone()).unwrap();
    let first_generation = first.generation();
    let backend = first.connect().unwrap();
    assert_eq!(
        crate::platform::block_on(async {
            backend
                .client
                .get(format!("{}api/meta", backend.base))
                .send()
                .await
        })
        .unwrap()
        .status(),
        200
    );
    assert!(
        first.connect().is_err(),
        "Bootstrap token consumed only once"
    );
    let report = first.stop().unwrap();
    assert!(!report.forced);
    assert!(report.native_cleanup_confirmed);
    assert_eq!(report.exit_code, Some(0));
    let mut second = controller.launch(config).unwrap();
    assert!(second.generation() > first_generation);
    assert!(
        first.connect().is_err(),
        "Previous generation cannot authenticate"
    );
    let _backend = second.connect().unwrap();
    let report = second.stop().unwrap();
    assert!(!report.forced && report.native_cleanup_confirmed);
}

#[test]
fn launch_cancellable_aborts_slow_startup_promptly_without_waiting_startup_timeout() {
    let root = fresh_root("cancel-slow-boot");
    let config_dir = root.join("config");
    let working_dir = root.join("working");
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&working_dir).unwrap();
    let config_file = config_dir.join("config.yaml");
    fs::write(&config_file, b"{}\n").unwrap();

    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join("slow-server");
        // Ignore stdin shutdown so the test proves fast abort during unready startup.
        fs::write(&path, "#!/bin/sh\nsleep 60\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    #[cfg(windows)]
    let executable = {
        std::env::var_os("COMSPEC")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
    };

    let mut env = std::collections::BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        let upper = k.to_string_lossy().to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "PATH" | "PATHEXT" | "SYSTEMROOT" | "WINDIR" | "COMSPEC" | "SYSTEMDRIVE"
        ) {
            env.insert(k, v);
        }
    }
    let mut config = LaunchConfig::explicit(
        executable,
        working_dir,
        config_file,
        "trial-slow-cancel",
        env,
    )
    .unwrap();
    config.startup_timeout = Duration::from_secs(60);

    let cancel = Arc::new(AtomicBool::new(false));
    let trigger = cancel.clone();
    let stopper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        trigger.store(true, Ordering::SeqCst);
    });

    let started = Instant::now();
    let err = Controller::default()
        .launch_cancellable(config, &cancel, || {})
        .err()
        .expect("cancelled slow boot must return Interrupted");
    let elapsed = started.elapsed();
    assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    assert!(
        elapsed < Duration::from_secs(5),
        "cancelled startup blocked for {elapsed:?} instead of exiting promptly"
    );
    stopper.join().unwrap();
    let _ = fs::remove_dir_all(&root);
}
