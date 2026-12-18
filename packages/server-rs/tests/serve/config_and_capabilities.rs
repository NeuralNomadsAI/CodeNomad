use super::*;

#[tokio::test]
async fn serve_selects_opencode_from_cli_config_before_path() {
    for (selection, marker) in [(true, "selected-cli"), (false, "automatic-cli")] {
        let root = scratch("opencode-selection");
        let bin = root.join("fixture-bin");
        let config = root.join("config");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&config).unwrap();
        let fixture = |name: &str, marker: &str| {
            let file = bin.join(if cfg!(windows) { format!("{name}.cmd") } else { name.to_owned() });
            let script = if cfg!(windows) {
                format!("@echo off\r\nif \"%1 %2\"==\"service status\" echo {marker}\r\nexit /b 7\r\n")
            } else {
                format!("#!/bin/sh\n[ \"$*\" = 'service status' ] && echo {marker}\nexit 7\n")
            };
            fs::write(&file, script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
            }
            file
        };
        let selected = fixture("custom opencode", "selected-cli");
        fixture("opencode2", "automatic-cli");
        let selected = if selection { selected.to_str().unwrap() } else { "opencode2" };
        fs::write(config.join("config.yaml"), serde_json::json!({"server": {"opencodeBinary": selected}}).to_string())
            .unwrap();
        let executable = Path::new(env!("CARGO_BIN_EXE_codenomad-rs"));
        let mut server = Server::start_with(
            root,
            executable,
            &["serve", "--generate-token", "--http", "true", "--http-port", "0", "--https", "false"],
            |command| {
                command.env_clear();
                #[cfg(windows)]
                {
                    let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
                    command.env("SystemRoot", &system).env("ComSpec", system.join(r"System32\cmd.exe"));
                }
                let home = bin.parent().unwrap().join("home");
                command
                    .env("PATH", &bin)
                    .env("PATHEXT", ".CMD")
                    .env("ProgramData", home.join("ProgramData"))
                    .env("TEMP", &home)
                    .env("TMP", &home)
                    .env("TMPDIR", &home);
            },
        );
        let (token, url, _) = server.ready().await;
        let client = client();
        let auth = client.post(format!("{url}/api/auth/token")).json(&serde_json::json!({ "token": token }));
        let token_response = auth.send().await.unwrap();
        let cookie = token_response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
        let response = client
            .post(format!("{url}/api/workspaces"))
            .header("cookie", cookie)
            .json(&serde_json::json!({"path": server.root.join("cwd")}))
            .timeout(Duration::from_secs(40))
            .send()
            .await
            .unwrap();
        let status = response.status();
        let body = response.text().await.unwrap();
        server.stop(b"").await;
        assert_eq!(status, 400, "{body}");
        assert!(body.contains(marker), "{body}");
    }
}

#[tokio::test]
async fn serve_declares_missions_capability_without_bench_env() {
    let executable = Path::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    let args =
        ["serve", "--host", "127.0.0.1", "--generate-token", "--http", "true", "--http-port", "0", "--https", "false"];
    for (label, block_bridge, fixture_run_env) in [
        ("clean-serve", false, false),
        ("bridge-unavailable", true, false),
        ("no-duplicate-with-fixture-env", false, true),
    ] {
        let root = scratch(&format!("missions-meta-{label}"));
        let bridge_path = if cfg!(windows) {
            root.join("home/AppData/Local/CodeNomad/automation-bridges")
        } else {
            root.join("home/.config/codenomad/automation-bridges")
        };
        let mut server = Server::start_with(root, executable, &args, |command| {
            if block_bridge {
                fs::create_dir_all(bridge_path.parent().unwrap()).unwrap();
                fs::write(&bridge_path, "blocked").unwrap();
            }
            if fixture_run_env {
                command.env("CNRS_FIXTURE_MISSIONS_RUN", "1");
            }
        });
        let (token, url, _) = server.ready().await;
        let client = client();
        let token_response = client
            .post(format!("{url}/api/auth/token"))
            .json(&serde_json::json!({ "token": token }))
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .unwrap();
        assert_eq!(token_response.status(), 200, "{label}");
        let cookie = token_response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let meta: serde_json::Value = client
            .get(format!("{url}/api/meta"))
            .header("cookie", &cookie)
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let capabilities = meta["capabilities"].as_array().expect("capabilities array");
        let missions_count = capabilities.iter().filter(|cap| *cap == "missions").count();
        assert_eq!(missions_count, 1, "{label}: expected exactly one missions capability, got {capabilities:?}");
        if block_bridge {
            assert!(published(&server.bridges(), server.pid).is_empty(), "blocked bridge must not publish");
        } else {
            assert_eq!(published(&server.bridges(), server.pid).len(), 1, "clean serve must publish its bridge");
        }
        server.stop(b"").await;
    }
}

#[tokio::test]
async fn serve_starts_with_corrupt_config_yaml_and_omits_server_id() {
    let executable = Path::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    let args =
        ["serve", "--host", "127.0.0.1", "--generate-token", "--http", "true", "--http-port", "0", "--https", "false"];
    let root = scratch("corrupt-config-startup");
    let config_dir = root.join("config");
    fs::create_dir_all(&config_dir).unwrap();
    let config_path = config_dir.join("config.yaml");
    let corrupt_contents = "server: [\n";
    fs::write(&config_path, corrupt_contents).unwrap();
    let mut server = Server::start(root, executable, &args);
    let (token, url, _) = server.ready().await;
    let client = client();
    let token_response = client
        .post(format!("{url}/api/auth/token"))
        .json(&serde_json::json!({ "token": token }))
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .unwrap();
    assert_eq!(token_response.status(), 200);
    let cookie = token_response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let meta: serde_json::Value = client
        .get(format!("{url}/api/meta"))
        .header("cookie", &cookie)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(meta.get("serverId").is_none(), "corrupt config.yaml must omit serverId from /api/meta: {meta}");
    assert_eq!(
        fs::read_to_string(&config_path).unwrap(),
        corrupt_contents,
        "corrupt config.yaml must not be overwritten"
    );
    assert!(!config_dir.join("config.yaml.server-id").exists(), "corrupt config.yaml must not claim a sidecar id");
    server.stop(b"").await;
}
