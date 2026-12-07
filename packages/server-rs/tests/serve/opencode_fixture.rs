use super::*;
use serde_json::{Value, json};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        for _ in 0..10 {
            match fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
}

#[tokio::test]
async fn injected_opencode_cannot_use_host_setup() {
    let scratch = Scratch(scratch("private-opencode"));
    let root = &scratch.0;
    let fixture = root.join("fixture");
    fs::create_dir_all(&fixture).unwrap();
    let foreign = root.join("home");
    fs::create_dir_all(&foreign).unwrap();
    let name = if cfg!(windows) { "opencode2.cmd" } else { "opencode2-shim" };
    let shim = foreign.join(name);
    let marker = foreign.join("ran");
    let contents = if cfg!(windows) {
        format!("@echo off\r\necho ran>\"{}\"\r\necho 2.4.5\r\n", marker.display())
    } else {
        format!("#!/bin/sh\nprintf ran > '{}'\nprintf '2.4.5\\n'\n", marker.display())
    };
    fs::write(&shim, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let registry = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let registry_url = format!("http://{}/", registry.local_addr().unwrap());
    let routes = axum::Router::new().fallback(|| async { axum::Json(json!({"dist-tags": {"latest": "2.4.99"}})) });
    tokio::spawn(async move { axum::serve(registry, routes).await.unwrap() });
    let npmrc = fixture.join("user.npmrc");
    fs::write(&npmrc, "@opencode:registry=http://127.0.0.1:9/\n").unwrap();

    let identity = fixture.join("identity.json");
    let args = [fixture.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"];
    let mut server = Server::start_with(root.clone(), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |cmd| {
        cmd.env_clear()
            .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env("CNRS_FIXTURE_STDIN_STOP", "1")
            .env("npm_config_registry", &registry_url)
            .env("npm_config_prefix", fixture.join("other-npm"))
            .env("npm_config_userconfig", &npmrc);
        #[cfg(windows)]
        {
            let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            cmd.env("SystemRoot", &system).env("ComSpec", system.join(r"System32\cmd.exe"));
        }
    });
    let url = server.line().await;
    assert!(url.starts_with("http://127.0.0.1:"));
    let client = client();
    let login = client
        .post(format!("{url}/api/auth/login"))
        .json(&json!({"username": "codenomad", "password": "fixture-only"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let cookie = login.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    let get = |path| client.get(format!("{url}{path}")).header("cookie", cookie);
    let post = |path| client.post(format!("{url}{path}")).header("cookie", cookie);

    // The test home confines POSIX login files even if the guard regresses. The
    // Windows task is account-wide, so avoid requesting its removal in this test.
    #[cfg(not(windows))]
    {
        let state: Value = get("/api/opencode/login-start").send().await.unwrap().json().await.unwrap();
        assert_eq!(state, json!({"state": "unavailable"}));
        let disable = post("/api/opencode/login-start").json(&json!({"enabled": false})).send().await.unwrap();
        assert_eq!(disable.status(), 503);
    }
    for candidate in [name, shim.to_str().unwrap()] {
        let probe: Value = post("/api/storage/binaries/validate")
            .json(&json!({"path": candidate}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(probe["valid"], false, "{candidate}: {probe}");
        assert_eq!(probe["error"], "OpenCode fixture requires an executable in its private root");
    }
    assert!(!marker.exists());
    let update: Value = get("/api/opencode/update").send().await.unwrap().json().await.unwrap();
    assert_eq!(update["latestVersion"], "2.4.99", "{update}");
    let prefix = dunce::canonicalize(fixture).unwrap().join("npm-prefix");
    let binary = Path::new(update["binaryPath"].as_str().unwrap());
    assert!(binary.starts_with(&prefix), "{update}");

    let linked = if cfg!(windows) { prefix.join("node_modules") } else { prefix.join("lib/node_modules") };
    fs::create_dir_all(linked.parent().unwrap()).unwrap();
    let foreign_package = foreign.join("@opencode/cli");
    fs::create_dir_all(&foreign_package).unwrap();
    let witness = foreign_package.join("unchanged");
    fs::write(&witness, "foreign package").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&foreign, &linked).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd.exe")
            .creation_flags(0x0800_0000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&linked)
            .arg(&foreign)
            .output()
            .await
            .unwrap()
            .status
            .success()
    );
    let rejected = post("/api/opencode/update").json(&json!({})).send().await.unwrap();
    assert!(!rejected.status().is_success());
    let result: Value = rejected.json().await.unwrap();
    assert_eq!(result["error"], "binary_unavailable", "{result}");
    assert_eq!(fs::read_to_string(witness).unwrap(), "foreign package");
    assert!(!prefix.join(".codenomad-opencode-install.lock").exists());
    #[cfg(windows)]
    fs::remove_dir(&linked).unwrap();
    #[cfg(unix)]
    fs::remove_file(&linked).unwrap();

    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
}

#[tokio::test]
async fn injected_opencode_refuses_host_locations_before_startup() {
    let scratch = Scratch(scratch("fixture-env-refusal"));
    let fixture = scratch.0.join("fixture");
    let foreign = scratch.0.join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    let identity = fixture.join("identity.json");
    for (variable, message) in [
        ("HOME", "Fixture HOME must resolve inside its private root"),
        ("LOCALAPPDATA", "Fixture LOCALAPPDATA must resolve inside its private root"),
        ("PATH", "Fixture PATH directory is not allowlisted"),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command.env_clear();
        private_fixture_environment(&mut command, &fixture);
        command
            .args([fixture.as_os_str(), identity.as_os_str(), "0".as_ref(), "fixture".as_ref()])
            .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env(variable, &foreign)
            .kill_on_drop(true);
        let result = timeout(Duration::from_secs(10), command.output()).await.unwrap().unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success() && result.stdout.is_empty(), "{variable}: {stderr}");
        assert!(stderr.contains(message), "{variable}: {stderr}");
        assert!(!identity.with_extension("data").exists());
    }
}

#[tokio::test]
async fn inherited_fixture_url_does_not_change_opencode_subcommand() {
    let scratch = Scratch(scratch("opencode-subcommand"));
    let prefix = scratch.0.join("npm");
    fs::create_dir_all(&prefix).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_codenomad-rs"));
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let run = command
        .args(["opencode", "status"])
        .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
        .env("npm_config_prefix", &prefix)
        .env("PATH", &scratch.0)
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(30), run.output()).await.unwrap().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let status: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(status["plan"], prefix.to_str().unwrap(), "{status}");
}
