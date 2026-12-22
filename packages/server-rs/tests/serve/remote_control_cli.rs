use super::{Server, client, scratch};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use ring::hmac;
use rustls_pki_types::{CertificateDer, pem::PemObject};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{fs, path::Path, time::Duration};
use tokio::{process::Command, time::timeout};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::Role},
};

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
    refused(command(&root).args(["pair", "--address"]), "option '--address <value>' argument missing").await;
    refused(command(&root).args(["pair", "--address="]), "--address requires an HTTPS address or host").await;
    refused(command(&root).args(["pair", "--remote-control"]), "unknown option '--remote-control'").await;
    for args in [
        &["pair"][..],
        &["pair", "--address", "192.0.2.10"],
        &["pair", "--invite", "--name", "Ada"],
        &["pair", "--invites"],
        &["pair", "--revoke-invite", "Ada", "--with-devices"],
    ] {
        refused(
            command(&root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").args(args),
            "pair command is unavailable in a bench launch",
        )
        .await;
    }
    for (args, reason) in [
        (&["pair", "--invite"][..], "--invite requires --name"),
        (&["pair", "--invite", "--name", "Ada", "--days", "0"], "--days must be"),
        (&["pair", "--invite", "--name", "Ada", "--days", "31"], "--days must be"),
        (&["pair", "--invites", "--with-devices"], "Use --revoke-invite"),
        (&["pair", "--invites", "--revoke-invite", "Ada"], "Use --revoke-invite"),
        (&["pair", "--address", "192.0.2.10", "--invite", "--name", "Ada"], "--address cannot be used with invitation"),
        (&["pair", "--address", "192.0.2.10", "--invites"], "--address cannot be used with invitation"),
        (&["pair", "--address", "192.0.2.10", "--revoke-invite", "Ada"], "--address cannot be used with invitation"),
    ] {
        refused(command(&root).args(args), reason).await;
    }
    refused(
        command(&root).env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/").env("CLI_REMOTE_CONTROL", "on").arg("serve"),
        "No server password configured",
    )
    .await;
    refused(command(&root).arg("pair"), "codenomad-rs serve --remote-control").await;
    refused(command(&root).arg("pair"), "codenomad-rs serve --host 0.0.0.0").await;
    refused(command(&root).args(["pair", "--invites"]), "No running Remote Control tunnel for this configuration")
        .await;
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
        "codenomad-rs serve --host 0.0.0.0",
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
    const LOOPBACK_DOTTED: [&str; 2] = ["https://localhost.", "https://app.localhost.:8443"];

    let args = ["serve", "--generate-token"].into_iter().chain(LISTEN.iter().copied()).collect::<Vec<_>>();
    let root = scratch("allowed-origins");
    fs::create_dir_all(root.join("config")).unwrap();
    let sidecar_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sidecar_port = sidecar_listener.local_addr().unwrap().port();
    let sidecar_server = tokio::spawn(async move {
        let routes = axum::Router::new().route("/", axum::routing::get(|| async { "docs sidecar" }));
        axum::serve(sidecar_listener, routes).await.unwrap();
    });
    // The test only sends WebSocket control frames, so the provider is never contacted.
    let config_file = root.join("config/config.yaml");
    let config = format!(
        "server:\n  voiceConversation:\n    geminiLive:\n      apiKey: fixture-key\n      model: gemini-live\n  sidecars:\n    - {{ id: docs, name: Docs, kind: port, port: {sidecar_port}, insecure: true }}\n"
    );
    fs::write(&config_file, &config).unwrap();
    let mut server = Server::start_with(root, Path::new(EXE), &args, |command| {
        command
            .env("CODENOMAD_NATIVE_PARENT", "1")
            .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
            .env("CNRS_FIXTURE_PASSWORD", "placeholder")
            .env(
                "CODENOMAD_ALLOWED_ORIGINS",
                format!(" {ALIAS}, {HTTP}, {OTHER_HTTPS}, {LOOPBACK}, {ALIAS},{}", LOOPBACK_DOTTED.join(",")),
            );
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
    for origin in [HTTP, LOOPBACK, "https://unlisted.example.com"].into_iter().chain(LOOPBACK_DOTTED) {
        assert_eq!(issue(origin).send().await.unwrap().status(), 409, "{origin}");
    }
    let pairing = issue(ALIAS).send().await.unwrap();
    assert_eq!(pairing.status(), 200);
    let link = pairing.json::<Value>().await.unwrap();
    let (page, code) = link["url"].as_str().unwrap().split_once('#').unwrap();
    assert_eq!(page, format!("{ALIAS}/remote-pair"));
    let redeem =
        |code: &str| post("/api/remote-control/pair", HOST).header("origin", ALIAS).json(&json!({"code": code}));
    let server_pair = |code: &str| {
        post("/api/remote-control/server-pair", "second.example.com:8443")
            .header("x-codenomad-server-pairing", "1")
            .json(&json!({"code": code, "hostName": "fixture"}))
    };
    let wrong = "wrong-pairing-code-0000000000000";
    for response in [redeem(wrong).send().await.unwrap(), server_pair(code).send().await.unwrap()] {
        assert_eq!(response.status(), 401);
        assert_eq!(
            response.json::<Value>().await.unwrap(),
            json!({"error":"This pairing link is invalid, already used or expired"})
        );
    }
    let malformed = "malformed-pairing-code";
    let response = redeem(malformed).send().await.unwrap();
    assert_eq!(response.status(), 401);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({"error":"This pairing link is invalid, already used or expired"})
    );
    let response = server_pair(malformed).send().await.unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(response.json::<Value>().await.unwrap(), json!({"error":"Invalid server pairing body"}));
    let paired = redeem(code).send().await.unwrap();
    assert_eq!(paired.status(), 200);
    assert_eq!(paired.headers()["access-control-allow-origin"], ALIAS);
    let cookie = device_cookie(&paired);
    let device = paired.json::<Value>().await.unwrap();
    let cookie = cookie.as_str();
    assert_eq!(redeem(code).send().await.unwrap().status(), 401);
    let log_file = server.config.join("logs/server.log");
    let log = fs::read_to_string(&log_file).unwrap();
    let refusal_prefix = " [INFO] [remote-control] Pairing refused: ";
    let refusals =
        log.lines().filter_map(|line| line.split_once(refusal_prefix).map(|(_, details)| details)).collect::<Vec<_>>();
    assert_eq!(
        refusals,
        [
            format!("channel={ALIAS} reason=code mismatch"),
            format!("channel={OTHER_HTTPS} reason=other channel"),
            format!("channel={ALIAS} reason=invalid code format"),
            format!("channel={OTHER_HTTPS} reason=invalid code format"),
            format!("channel={ALIAS} reason=no pending link"),
        ]
    );
    assert!(!log.contains(code));
    assert!(!log.contains(wrong));
    assert!(!log.contains(malformed));
    assert!(!log.contains(cookie));
    for _ in refusals.len()..10 {
        assert_eq!(redeem(wrong).send().await.unwrap().status(), 401);
    }
    for response in [redeem(malformed).send().await.unwrap(), server_pair(malformed).send().await.unwrap()] {
        assert_eq!(response.status(), 429);
        assert_eq!(response.json::<Value>().await.unwrap(), json!({"error":"Pairing rate limited"}));
    }
    let log = fs::read_to_string(log_file).unwrap();
    assert_eq!(log.matches(refusal_prefix).count(), 10);
    for (host, expected) in [(HOST, true), ("second.example.com:8443", false)] {
        let status = get(status_path, host).header("cookie", cookie).send().await.unwrap();
        assert_eq!(status.json::<Value>().await.unwrap()["authenticated"], expected, "{host}");
    }
    let meta = get("/api/meta", HOST).header("cookie", cookie).send().await.unwrap();
    let meta = meta.json::<Value>().await.unwrap();
    assert_eq!(meta["localRequest"], false);
    assert_eq!(meta["sidecarsAllowed"], false);
    let sidecar = || get("/sidecars/docs/", HOST).header("cookie", cookie).header("origin", ALIAS);
    assert_eq!(sidecar().send().await.unwrap().status(), 404);
    fs::write(&config_file, format!("{config}  sidecarsOverDirectHttps: true\n")).unwrap();
    let meta = get("/api/meta", HOST).header("cookie", cookie).send().await.unwrap().json::<Value>().await.unwrap();
    assert_eq!(meta["sidecarsAllowed"], true);
    assert_eq!(sidecar().send().await.unwrap().text().await.unwrap(), "docs sidecar");
    assert_eq!(get("/sidecars/docs/", HOST).header("origin", ALIAS).send().await.unwrap().status(), 404);
    sidecar_server.abort();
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

    let next = issue(ALIAS).send().await.unwrap().json::<Value>().await.unwrap();
    let next = next["url"].as_str().unwrap().split_once('#').unwrap().1;
    let second = redeem(next).send().await.unwrap();
    assert_eq!(second.status(), 200);
    let second_cookie = device_cookie(&second);
    let second_device = second.json::<Value>().await.unwrap();

    // Send both clients down one TLS connection, without a client pool that could redial.
    let mut socket = proxy_connection(remote, &server.config).await;
    let request =
        |path: &str, credential: &str| hyper::Request::get(path).header("host", HOST).header("cookie", credential);
    let read = |path: &str, credential: &str| request(path, credential).body(axum::body::Body::empty()).unwrap();
    for credential in [cookie, &second_cookie, cookie] {
        let response = socket.send_request(read("/api/meta", credential)).await.unwrap();
        assert_eq!(response.status(), 200);
        axum::body::to_bytes(axum::body::Body::new(response.into_body()), 65536).await.unwrap();
    }

    let events = socket.send_request(read("/api/events?clientId=proxy&connectionId=one", cookie)).await.unwrap();
    assert_eq!(events.status(), 200);
    let revoke = |device: &Value| {
        let id = device["device"]["id"].as_str().unwrap();
        http.delete(format!("{local}/api/remote-control/devices/{id}")).header("cookie", local_cookie).send()
    };
    assert!(revoke(&device).await.unwrap().status().is_success());
    timeout(Duration::from_secs(5), axum::body::to_bytes(axum::body::Body::new(events.into_body()), 65536))
        .await
        .expect("revoking the device ends its SSE stream")
        .unwrap();
    for (credential, authenticated) in [(cookie, false), (second_cookie.as_str(), true)] {
        let response = socket.send_request(read(status_path, credential)).await.unwrap();
        assert_eq!(response.status(), 200);
        let body = axum::body::to_bytes(axum::body::Body::new(response.into_body()), 4096).await.unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["authenticated"], authenticated);
    }
    let upgrade = request("/api/speech/conversation/live?engine=gemini-live", &second_cookie)
        .header("origin", ALIAS)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .body(axum::body::Body::empty())
        .unwrap();
    let upgraded = socket.send_request(upgrade).await.unwrap();
    assert_eq!(upgraded.status(), 101);
    let stream = hyper_util::rt::TokioIo::new(hyper::upgrade::on(upgraded).await.unwrap());
    let mut ws = WebSocketStream::from_raw_socket(stream, Role::Client, None).await;
    ws.send(Message::Ping(bytes::Bytes::from_static(b"second device"))).await.unwrap();
    assert!(matches!(
        timeout(Duration::from_secs(5), ws.next()).await.unwrap(),
        Some(Ok(Message::Pong(payload))) if payload.as_ref() == b"second device"
    ));
    assert!(revoke(&second_device).await.unwrap().status().is_success());
    assert!(matches!(
        timeout(Duration::from_secs(5), ws.next()).await.unwrap(),
        Some(Ok(Message::Close(Some(frame)))) if frame.reason.as_str() == "revoked"
    ));
    drop(ws);
    server.stop(b"").await;
}

fn device_cookie(response: &reqwest::Response) -> String {
    response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned()
}

async fn proxy_connection(remote: &str, profile: &Path) -> hyper::client::conn::http1::SendRequest<axum::body::Body> {
    let mut roots = rustls::RootCertStore::empty();
    let pem = fs::read(profile.join("tls/ca-cert.pem")).unwrap();
    for cert in CertificateDer::pem_slice_iter(pem.as_slice()) {
        roots.add(cert.unwrap()).unwrap();
    }
    let tls =
        rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
    let port = reqwest::Url::parse(remote).unwrap().port().unwrap();
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let stream = tokio_rustls::TlsConnector::from(std::sync::Arc::new(tls))
        .connect("localhost".try_into().unwrap(), tcp)
        .await
        .unwrap();
    let (sender, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream)).await.unwrap();
    tokio::spawn(connection.with_upgrades());
    sender
}

#[derive(Deserialize)]
struct CliPairRecord {
    port: u16,
    secret: [u8; 32],
    pid: u32,
    tunnel: bool,
}

async fn local_pair_request(record: &CliPairRecord, body: &[u8]) -> Result<Value, String> {
    let nonce = [7u8; 32];
    let sign = |domain: &[u8], payload: &[u8]| {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &record.secret);
        let mut mac = hmac::Context::with_key(&key);
        mac.update(domain);
        mac.update(&nonce);
        mac.update(payload);
        mac.sign()
    };
    let proof = URL_SAFE_NO_PAD.encode(sign(b"request", body).as_ref());
    let host = format!("127.0.0.1:{}", record.port);
    let reply = client()
        .post(format!("http://{host}/api/remote-control/local-pair"))
        .header("host", host)
        .header("x-codenomad-local-pair", format!("{}.{proof}", URL_SAFE_NO_PAD.encode(nonce)))
        .body(body.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), 200);
    let reply_proof = reply.headers()["x-codenomad-local-pair"].to_str().unwrap().to_owned();
    let reply_body = reply.bytes().await.unwrap();
    assert_eq!(reply_proof, URL_SAFE_NO_PAD.encode(sign(b"reply", &reply_body).as_ref()));
    serde_json::from_slice::<Result<Value, String>>(&reply_body).unwrap()
}

#[tokio::test]
async fn direct_https_serve_publishes_cli_pair_registration_and_enforces_policy() {
    const PRIMARY: &str = "https://internal.vpn.example.com";
    const SECONDARY: &str = "https://second.example.com:8443";

    let root = scratch("rc-cli-direct-serve");
    fs::create_dir_all(&root).unwrap();
    let args = ["serve", "--password=direct-test-pass"].into_iter().chain(LISTEN.iter().copied()).collect::<Vec<_>>();
    let mut server = Server::start_with(root.clone(), Path::new(EXE), &args, |cmd| {
        cmd.env("CODENOMAD_ALLOWED_ORIGINS", format!("{PRIMARY},{SECONDARY}"));
    });
    let local = server.line().await.strip_prefix("Local Connection URL : ").unwrap().to_owned();
    let remote = server.line().await.strip_prefix("Remote Connection URL : ").unwrap().to_owned();
    assert!(local.starts_with("http://127.0.0.1:"));

    let registration_path = server.config.join("remote-control-cli.json");
    let record: CliPairRecord = serde_json::from_slice(&fs::read(&registration_path).unwrap()).unwrap();
    assert!(!record.tunnel);
    assert!(record.pid > 0);

    // Non-terminal stdout refuses before requesting a link; invitations remain tunnel-only.
    let config_file = server.config.join("config.yaml");
    refused(
        command(&root).env("CLI_CONFIG", root.join("other")).args(["pair", "--config"]).arg(&config_file),
        "in a terminal to see a pairing link",
    )
    .await;
    refused(
        command(&root).env("CLI_CONFIG", root.join("other")).args(["pair", "--invites", "--config"]).arg(&config_file),
        "No running Remote Control tunnel for this configuration",
    )
    .await;

    let direct = local_pair_request(&record, b"").await.unwrap();
    assert_eq!(direct["channel"], "direct");
    assert_eq!(direct["otherOrigins"], json!([SECONDARY]));
    let (page, code) = direct["url"].as_str().unwrap().split_once('#').unwrap();
    assert_eq!(page, format!("{PRIMARY}/remote-pair"));

    let ca = reqwest::Certificate::from_pem(&fs::read(server.config.join("tls/ca-cert.pem")).unwrap()).unwrap();
    let https = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    let paired = https
        .post(format!("{remote}/api/remote-control/pair"))
        .header("host", "internal.vpn.example.com")
        .header("origin", PRIMARY)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), 200);

    let chosen = local_pair_request(&record, br#"{"operation":"pair","address":"second.example.com"}"#).await.unwrap();
    assert!(chosen["url"].as_str().unwrap().starts_with(&format!("{SECONDARY}/remote-pair#")));
    assert!(chosen.get("otherOrigins").is_none());

    let unknown =
        local_pair_request(&record, br#"{"operation":"pair","address":"unknown.example.com"}"#).await.unwrap_err();
    assert!(unknown.contains(PRIMARY) && unknown.contains(SECONDARY), "{unknown}");

    server.stop_without_cleanup(b"").await;
    assert!(!registration_path.exists());

    // Administrator policy refuses direct CLI pairing and invitations.
    let mut disabled = Server::start_with(root.clone(), Path::new(EXE), &args, |cmd| {
        cmd.env("CODENOMAD_ALLOWED_ORIGINS", format!("{PRIMARY},{SECONDARY}"))
            .env("CODENOMAD_REMOTE_CONTROL", "disabled");
    });
    assert!(disabled.line().await.starts_with("Local Connection URL : "));
    assert!(disabled.line().await.starts_with("Remote Connection URL : "));
    let disabled_reg = disabled.config.join("remote-control-cli.json");
    let disabled_record: CliPairRecord = serde_json::from_slice(&fs::read(&disabled_reg).unwrap()).unwrap();
    assert_eq!(
        local_pair_request(&disabled_record, b"").await.unwrap_err(),
        "Remote Control is disabled by the administrator"
    );
    assert_eq!(
        local_pair_request(&disabled_record, br#"{"operation":"pair","address":"internal.vpn.example.com"}"#)
            .await
            .unwrap_err(),
        "Remote Control is disabled by the administrator"
    );
    refused(
        command(&root)
            .env("CLI_CONFIG", root.join("other"))
            .args(["pair", "--invites", "--config"])
            .arg(disabled.config.join("config.yaml")),
        "Remote Control is disabled by the administrator",
    )
    .await;
    disabled.stop_without_cleanup(b"").await;
    assert!(!disabled_reg.exists());
    fs::remove_dir_all(root).unwrap();
}
