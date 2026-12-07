use super::*;
use serde_json::{Value, json};

#[tokio::test]
async fn injected_opencode_cannot_use_host_setup() {
    let root = scratch("private-opencode");
    let foreign = root.join("foreign");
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
    let npmrc = foreign.join("user.npmrc");
    fs::write(&npmrc, "@opencode:registry=http://127.0.0.1:9/\n").unwrap();

    let identity = root.join("identity.json");
    let args = [root.to_str().unwrap(), identity.to_str().unwrap(), "0", "fixture"];
    let mut server = Server::start_with(root.clone(), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args, |cmd| {
        cmd.env_clear()
            .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env("CNRS_SERVER_PASSWORD", "fixture-only")
            .env("CNRS_FIXTURE_STDIN_STOP", "1")
            .env("npm_config_registry", &registry_url)
            .env("npm_config_prefix", &foreign)
            .env("npm_config_userconfig", &npmrc)
            .env("TEMP", root.join("home"))
            .env("TMP", root.join("home"))
            .env("TMPDIR", root.join("home"))
            .env("PATH", &foreign);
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
        assert_eq!(probe["error"], "OpenCode fixture requires an executable in its private home");
    }
    assert!(!marker.exists());
    let update: Value = get("/api/opencode/update").send().await.unwrap().json().await.unwrap();
    assert_eq!(update["latestVersion"], "2.4.99", "{update}");
    let home = dunce::canonicalize(root.join("home")).unwrap();
    let binary = Path::new(update["binaryPath"].as_str().unwrap());
    assert!(binary.starts_with(home.join("npm-prefix")), "{update}");

    server.child.stdin.take().unwrap().write_all(b"shutdown\n").await.unwrap();
    assert!(timeout(Duration::from_secs(30), server.child.wait()).await.unwrap().unwrap().success());
    fs::remove_dir_all(&root).unwrap();
}
