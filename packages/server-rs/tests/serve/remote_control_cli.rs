use super::{Server, client, scratch};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use tokio::{process::Command, time::timeout};

const EXE: &str = env!("CARGO_BIN_EXE_codenomad-rs");
const LISTEN: &[&str] = &["--host=127.0.0.1", "--http=true", "--http-port=0", "--https=true", "--https-port=0"];

fn command(root: &Path) -> Command {
    let mut command = Command::new(EXE);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    command
        .env_clear()
        .envs(std::env::vars_os().filter(|(key, _)| {
            matches!(key.to_string_lossy().to_ascii_uppercase().as_str(), "PATH" | "SYSTEMROOT" | "WINDIR")
        }))
        .current_dir(root)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("CLI_CONFIG", root.join("config"))
        .kill_on_drop(true);
    command
}

async fn refused(command: &mut Command, expected: &str) {
    let result = timeout(Duration::from_secs(10), command.output()).await.unwrap().unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success() && stderr.contains(expected), "{stderr}");
}

#[tokio::test]
async fn cli_remote_control_parses_strict_switch_and_pair_config() {
    let root = scratch("rc-cli-parsing");
    fs::create_dir_all(&root).unwrap();
    refused(
        command(&root).args(["serve", "--remote-control=1"]),
        "option '--remote-control' does not take an argument",
    )
    .await;
    refused(
        command(&root).env("CLI_REMOTE_CONTROL", "typo").args(["serve", "--remote-control"]),
        "CLI_REMOTE_CONTROL must be",
    )
    .await;
    refused(
        command(&root).env("CODENOMAD_REMOTE_CONTROL", "DISABLED").args(["serve", "--remote-control"]),
        "Remote Control is disabled by the administrator",
    )
    .await;
    refused(command(&root).args(["pair", "--config"]), "option '--config <value>' argument missing").await;
    refused(command(&root).args(["pair", "--remote-control"]), "unknown option '--remote-control'").await;
    refused(
        command(&root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").args(["pair"]),
        "pair command is unavailable in a bench launch",
    )
    .await;
    refused(
        command(&root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").env("CLI_REMOTE_CONTROL", "on").arg("serve"),
        "No server password configured",
    )
    .await;
    refused(command(&root).arg("pair"), "No running Remote Control tunnel for this configuration").await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn cli_remote_control_allows_passwordless_start_without_opening_local_ui() {
    let root = scratch("rc-cli-passwordless");
    fs::create_dir_all(&root).unwrap();
    refused(command(&root).arg("serve").args(LISTEN), "No server password configured").await;
    let args = ["serve"].into_iter().chain(LISTEN.iter().copied()).collect::<Vec<_>>();
    let mut server = Server::start_with(root.clone(), Path::new(EXE), &args, |command| {
        command.env("CLI_REMOTE_CONTROL", " YeS ").env("CODENOMAD_REMOTE_CONTROL_API", "invalid-url");
    });
    let ready = server.line().await;
    let local = ready.strip_prefix("Local Connection URL : ").unwrap();
    let remote_ready = server.line().await;
    let remote = remote_ready.strip_prefix("Remote Connection URL : ").unwrap();
    let client = client();
    let auth_status: serde_json::Value =
        client.get(format!("{local}/api/auth/status")).send().await.unwrap().json().await.unwrap();
    assert_eq!(auth_status["authenticated"], false);
    let login = client
        .post(format!("{local}/api/auth/login"))
        .json(&serde_json::json!({"username": "codenomad", "password": "unconfigured"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 401);
    assert_eq!(client.get(format!("{local}/api/workspaces")).send().await.unwrap().status(), 401);
    let ca = reqwest::Certificate::from_pem(&fs::read(server.config.join("tls/ca-cert.pem")).unwrap()).unwrap();
    let https = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    assert_eq!(https.get(format!("{remote}/api/workspaces")).send().await.unwrap().status(), 401);
    assert!(!server.config.join("auth.json").exists());
    let config_file = server.config.join("config.yaml");
    let pair_registration = server.config.join("remote-control-cli.json");
    assert!(!pair_registration.exists());
    refused(
        command(&root).env("CLI_CONFIG", root.join("other")).arg("pair").arg("--config").arg(config_file),
        "No running Remote Control tunnel for this configuration",
    )
    .await;
    server.stop_without_cleanup(b"").await;
    assert!(!pair_registration.exists());
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn malformed_allowed_origins_refuse_startup_even_without_https() {
    let root = scratch("invalid-allowed-origins");
    fs::create_dir_all(&root).unwrap();
    refused(
        command(&root)
            .env("CODENOMAD_ALLOWED_ORIGINS", "https://internal.vpn.example.com,https://*.example.com")
            .args(["serve", "--generate-token", "--https=false", "--http=true", "--http-port=0"]),
        "CODENOMAD_ALLOWED_ORIGINS must contain comma-separated HTTP(S) origins",
    )
    .await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn allowed_origins_use_direct_https_admission_and_pairing() {
    const ALIAS: &str = "https://internal.vpn.example.com";
    const HOST: &str = "internal.vpn.example.com";
    const OTHER_HTTPS: &str = "https://second.example.com:8443";
    const HTTP: &str = "http://ui.example.com:8080";
    const LOOPBACK: &str = "https://app.localhost";

    let args = ["serve", "--generate-token"].into_iter().chain(LISTEN.iter().copied()).collect::<Vec<_>>();
    let mut server = Server::start_with(scratch("allowed-origins"), Path::new(EXE), &args, |command| {
        command
            .env("CODENOMAD_NATIVE_PARENT", "1")
            .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env("CODENOMAD_ALLOWED_ORIGINS", format!(" {ALIAS}, {HTTP}, {OTHER_HTTPS}, {LOOPBACK}, {ALIAS} "));
    });
    let (token, local, ready) = server.ready().await;
    let remote = ready.strip_prefix("Remote Connection URL : ").unwrap();
    let http = client();
    let ca = reqwest::Certificate::from_pem(&fs::read(server.config.join("tls/ca-cert.pem")).unwrap()).unwrap();
    // Connect by the backend's address and verify its generated CA, as a proxy would.
    let https = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    let auth = http.post(format!("{local}/api/auth/token")).json(&json!({"token": token})).send().await.unwrap();
    let local_cookie = auth.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    let send = |method, path: &str, host: &str| https.request(method, format!("{remote}{path}")).header("host", host);
    let get = |path: &str, host: &str| send(reqwest::Method::GET, path, host);
    let post = |path: &str, host: &str| send(reqwest::Method::POST, path, host);

    let status_path = "/api/auth/status";
    let unpaired = get(status_path, &format!("{HOST}:443"))
        .header("cookie", local_cookie)
        .header("origin", ALIAS)
        .send()
        .await
        .unwrap();
    assert_eq!(unpaired.status(), 200);
    assert_eq!(unpaired.headers()["access-control-allow-origin"], ALIAS);
    assert_eq!(unpaired.headers()["access-control-allow-credentials"], "true");
    assert_eq!(unpaired.json::<Value>().await.unwrap()["authenticated"], false);
    for host in ["unlisted.example.com", "internal.vpn.example.com:9898", "ui.example.com:8080", "second.example.com"] {
        let response = get(status_path, host).header("x-forwarded-host", HOST).send().await.unwrap();
        assert_eq!(response.status(), 421, "{host}");
    }
    assert_eq!(get(status_path, "second.example.com:8443").send().await.unwrap().status(), 200);
    for origin in [OTHER_HTTPS, HTTP, "null"] {
        let response = get(status_path, HOST).header("origin", origin).send().await.unwrap();
        assert_eq!(response.status(), 403, "{origin}");
        assert!(!response.headers().contains_key("access-control-allow-origin"));
    }

    let direct = http
        .get(format!("{local}/api/remote-control/status"))
        .header("cookie", local_cookie)
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(direct["directOrigins"], json!([ALIAS, OTHER_HTTPS]));
    let pairings = "/api/remote-control/pairings";
    let issue = |origin: &str| {
        http.post(format!("{local}{pairings}")).header("cookie", local_cookie).json(&json!({"origin": origin}))
    };
    for origin in [HTTP, LOOPBACK, "https://unlisted.example.com"] {
        assert_eq!(issue(origin).send().await.unwrap().status(), 409, "{origin}");
    }
    let pairing = issue(ALIAS).send().await.unwrap();
    assert_eq!(pairing.status(), 200);
    let link = pairing.json::<Value>().await.unwrap();
    let (page, code) = link["url"].as_str().unwrap().split_once('#').unwrap();
    assert_eq!(page, format!("{ALIAS}/remote-pair"));
    let paired = post("/api/remote-control/pair", HOST)
        .header("origin", ALIAS)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), 200);
    assert_eq!(paired.headers()["access-control-allow-origin"], ALIAS);
    let cookie = paired.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap();
    for (host, expected) in [(HOST, true), ("second.example.com:8443", false)] {
        let status = get(status_path, host).header("cookie", cookie).send().await.unwrap();
        assert_eq!(status.json::<Value>().await.unwrap()["authenticated"], expected, "{host}");
    }
    let meta = get("/api/meta", HOST).header("cookie", cookie).send().await.unwrap();
    assert_eq!(meta.json::<Value>().await.unwrap()["localRequest"], false);
    let host_only = post(pairings, HOST).header("cookie", cookie).header("origin", ALIAS).send().await.unwrap();
    assert_eq!(host_only.status(), 404);

    let logout = || post("/api/auth/logout", HOST).header("cookie", cookie);
    let referer = format!("{ALIAS}/");
    for request in [
        logout(),
        logout().header("referer", &referer),
        logout().header("origin", OTHER_HTTPS).header("referer", &referer),
        logout().header("origin", ALIAS).header("referer", OTHER_HTTPS),
    ] {
        let response = request.send().await.unwrap();
        assert_eq!(response.status(), 403);
        assert!(!response.headers().contains_key("access-control-allow-origin"));
    }
    let response = logout().header("origin", ALIAS).header("referer", referer).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["access-control-allow-origin"], ALIAS);
    server.stop(b"").await;
}
