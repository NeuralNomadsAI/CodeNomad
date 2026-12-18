use super::*;

#[tokio::test]
async fn desktop_launch_contract() {
    let root = scratch("serve");
    // The packaged layout: the executable with the UI bundle in `public/` beside it.
    let app = root.join("app");
    fs::create_dir_all(app.join("public/assets")).unwrap();
    let exe = app.join(Path::new(env!("CARGO_BIN_EXE_codenomad-rs")).file_name().unwrap());
    fs::copy(env!("CARGO_BIN_EXE_codenomad-rs"), &exe).unwrap();
    fs::write(app.join("public/index.html"), "<!doctype html><title>ui</title>").unwrap();
    fs::write(app.join("public/assets/app.js"), "console.log(1)").unwrap();
    fs::write(app.join("public/ui-version.json"), r#"{"uiVersion":"9.9.9"}"#).unwrap();
    fs::write(app.join("public/.secret"), "hidden").unwrap();
    let mut server = Server::start(root, &exe, &PROD);
    fs::write(server.root.join("cwd/plain.txt"), "outside").unwrap();
    let (token, url, remote) = server.ready().await;
    assert!(remote.starts_with("Remote Connection URL : https://localhost:"), "{remote}");
    // The plugin bridge is advertised in the private home only, never in the user's registry.
    assert_eq!(published(&server.bridges(), server.pid).len(), 1);
    if let Some(user) = user_bridges() {
        assert!(published(&user, server.pid).is_empty(), "registration in {}", user.display());
    }
    for file in ["ca-cert.pem", "server-cert.pem", "server-key.pem"] {
        assert!(server.config.join("tls").join(file).is_file(), "{file}");
    }

    let client = client();
    let get = |path: &str, cookie: Option<&str>| {
        let request = client.get(format!("{url}{path}")).header("accept", "text/html");
        match cookie {
            Some(cookie) => request.header("cookie", cookie),
            None => request,
        }
    };
    let page = get("/", None).send().await.unwrap();
    assert_eq!((page.status().as_u16(), page.headers()["location"].to_str().unwrap()), (302, "/login"));
    let login = get("/login", None).send().await.unwrap();
    assert_eq!(login.headers()["cache-control"], "no-store");
    assert!(login.text().await.unwrap().contains(r#"value="codenomad""#));
    assert_eq!(get("/auth/token", None).send().await.unwrap().status(), 200);
    let unauthorized = client.get(format!("{url}/api/meta")).send().await.unwrap();
    assert_eq!(unauthorized.status(), 401);

    // `exchange_bootstrap_token`: Tauri's own HTTP/1.1 request, read to the end of the connection.
    let set = tauri_exchange(&url, &token).await;
    let set = set.lines().find_map(|l| l.strip_prefix("set-cookie: ")).expect("200 with a cookie").to_owned();
    assert!(
        set.starts_with(&format!("{COOKIE}=")) && set.ends_with("; HttpOnly; Path=/; SameSite=Lax; Max-Age=604800")
    );
    let cookie = set.split(';').next().unwrap().to_owned();
    assert!(tauri_exchange(&url, &token).await.starts_with("HTTP/1.1 401 "));

    let status: serde_json::Value = get("/api/auth/status", Some(&cookie)).send().await.unwrap().json().await.unwrap();
    assert_eq!(
        status,
        serde_json::json!({"authenticated": true, "username": "codenomad", "passwordUserProvided": false})
    );
    let meta: serde_json::Value = get("/api/meta", Some(&cookie)).send().await.unwrap().json().await.unwrap();
    let identity = fs::read_to_string(server.config.join("config.yaml.server-id")).unwrap();
    assert_eq!(meta["serverId"], identity.trim());
    assert_eq!(meta["ui"], serde_json::json!({"source": "bundled", "version": "9.9.9"}));
    assert_eq!(get("/", Some(&cookie)).send().await.unwrap().text().await.unwrap(), "<!doctype html><title>ui</title>");
    let asset = get("/assets/app.js", Some(&cookie)).send().await.unwrap();
    assert_eq!(asset.headers()["content-type"], "application/javascript; charset=utf-8");
    assert_eq!(asset.text().await.unwrap(), "console.log(1)");
    let spa = get("/workspace/route", Some(&cookie)).send().await.unwrap();
    assert!(spa.text().await.unwrap().contains("<title>ui</title>"));
    let long_sidecar = format!("/sidecars/{}/app", "i".repeat(101));
    for path in ["/sidecars", "/sidecars?x=1", &long_sidecar] {
        let fallback = get(path, Some(&cookie)).send().await.unwrap();
        assert_eq!(fallback.status(), 200, "{path}");
        assert_eq!(fallback.headers()["content-type"], "text/html; charset=utf-8", "{path}");
        assert!(fallback.text().await.unwrap().contains("<title>ui</title>"), "{path}");
    }
    for hidden in ["/.secret", "/assets%5C..%5C..%5C..%5Ccwd%5Cplain.txt"] {
        let body = get(hidden, Some(&cookie)).send().await.unwrap().text().await.unwrap();
        assert!(body.contains("<title>ui</title>"), "{hidden}: {body}");
    }

    // An event stream stays open during the stop; it must not hold the drain.
    let events = get("/api/events?clientId=c&connectionId=s", Some(&cookie)).send().await.unwrap();
    assert_eq!(events.status(), 200);
    server.stop(b"CODENOMAD_NATIVE_RESPONSE:{\"v\":1,\"id\":\"stale\",\"ok\":true}\n").await;
    drop(events);
}

#[tokio::test]
async fn packed_rune_wasm_serves_brotli_and_identity_from_the_same_file() {
    let root = scratch("packed-wasm");
    let ui = root.join("public");
    fs::create_dir_all(&ui).unwrap();
    fs::write(ui.join("index.html"), "<!doctype html><title>Rune</title>").unwrap();
    fs::write(ui.join("boot.js"), "").unwrap();
    let raw = b"\0asm\x01\0\0\0".repeat(16385);
    let mut encoder = async_compression::tokio::write::BrotliEncoder::new(Vec::new());
    encoder.write_all(&raw).await.unwrap();
    encoder.shutdown().await.unwrap();
    let compressed = encoder.into_inner();
    fs::write(ui.join("app_bg.wasm.br"), &compressed).unwrap();
    let modules = ["highlights.wasm", "mermaid.wasm"];
    for module in modules {
        fs::write(ui.join(module), &raw).unwrap();
    }
    let manifest = serde_json::json!({
        "wasmStorage": "brotli",
        "files": [{"file": "app_bg.wasm", "raw": raw.len(), "brotli": compressed.len()}]
    });
    fs::write(ui.join("bundle-manifest.json"), manifest.to_string()).unwrap();

    let args = [&PROD[..], &["--ui-dir", ui.to_str().unwrap(), "--http-port", "0"]].concat();
    let mut server = Server::start(root, Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args);
    let (_, url, _) = server.ready().await;
    let client = reqwest::Client::builder().no_proxy().no_brotli().no_gzip().no_deflate().build().unwrap();
    for module in modules {
        let response = client.get(format!("{url}/{module}")).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "application/wasm");
        assert_eq!(response.bytes().await.unwrap().as_ref(), raw);
    }
    let url = format!("{url}/app_bg.wasm");
    let mut tags = Vec::new();
    for (encoding, content_encoding, expected) in [(None, None, &raw), (Some("br"), Some("br"), &compressed)] {
        let request = |method| {
            let request = client.request(method, &url);
            match encoding {
                Some(encoding) => request.header("accept-encoding", encoding),
                None => request,
            }
        };
        let response = request(reqwest::Method::GET).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "application/wasm");
        assert_eq!(response.headers()["vary"], "Origin, Accept-Encoding");
        assert_eq!(response.headers().get("content-encoding").and_then(|v| v.to_str().ok()), content_encoding);
        let tag = response.headers()["etag"].clone();
        assert_eq!(response.bytes().await.unwrap().as_ref(), expected);
        let head = request(reqwest::Method::HEAD).send().await.unwrap();
        assert_eq!(head.status(), 200);
        assert_eq!(head.headers()["content-length"], expected.len().to_string());
        assert_eq!(head.headers()["etag"], tag);
        assert!(head.bytes().await.unwrap().is_empty());
        let cached = request(reqwest::Method::GET).header("if-none-match", &tag).send().await.unwrap();
        assert_eq!(cached.status(), 304);
        tags.push(tag);
    }
    assert_ne!(tags[0], tags[1]);
    let refused = client.get(&url).header("accept-encoding", "gzip, identity;q=0").send().await.unwrap();
    assert_eq!(refused.status(), 406);
    server.stop(b"").await;
}

/// Tauri's development launch: loopback HTTP on any port, the UI from the Vite server.
#[tokio::test]
async fn desktop_dev_launch_proxies_the_ui() {
    let vite = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dev = format!("http://localhost:{}", vite.local_addr().unwrap().port());
    let app = axum::Router::new().fallback(|request: axum::extract::Request| async move {
        let seen = format!("{} {}", request.method(), request.uri());
        ([("content-type", "text/html"), ("x-vite", "1")], seen)
    });
    tokio::spawn(async move { axum::serve(vite, app).await });
    let args = [&PROD[..], &["--http-port", "0"]].concat();
    let args = [&args[..], &["--ui-dev-server", &dev, "--log-level", "info"]].concat();
    let mut server = Server::start(scratch("dev"), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args);
    let (token, url, _) = server.ready().await;
    let client = client();
    let set = client.post(format!("{url}/api/auth/token")).json(&serde_json::json!({ "token": token })).send().await;
    let cookie = set.unwrap().headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let page = client.get(format!("{url}/src/main.tsx?t=1")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(page.headers()["x-vite"], "1");
    assert_eq!(page.text().await.unwrap(), "GET /src/main.tsx?t=1");
    let meta: serde_json::Value =
        client.get(format!("{url}/api/meta")).header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert_eq!(meta["ui"], serde_json::json!({"source": "dev-proxy"}));
    server.stop(b"").await;
}

/// Tauri's "all interfaces" listening mode (`--host 0.0.0.0`): HTTPS binds the wildcard while native
/// desktop HTTP stays on 127.0.0.1, matching `packages/server/src/index.ts`.
#[tokio::test]
async fn desktop_launch_accepts_wildcard_host_and_keeps_http_on_loopback() {
    // Binding `--host 0.0.0.0` triggers the Windows Firewall prompt for each new test binary; run in CI only.
    if !ci_enabled() {
        return;
    }
    let args = [
        "serve",
        "--host",
        "0.0.0.0",
        "--auth-cookie-name",
        COOKIE,
        "--generate-token",
        "--unrestricted-root",
        "--https",
        "true",
        "--http",
        "true",
        "--http-port",
        "0",
        "--https-port",
        "0",
    ];
    let mut server = Server::start(scratch("wildcard"), Path::new(env!("CARGO_BIN_EXE_codenomad-rs")), &args);
    let (token, url, remote) = server.ready().await;
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let remote_url = remote.strip_prefix("Remote Connection URL : ").expect(&remote);
    assert!(remote_url.starts_with("https://") && !remote_url.contains("0.0.0.0"), "{remote}");
    for file in ["ca-cert.pem", "server-cert.pem", "server-key.pem"] {
        assert!(server.config.join("tls").join(file).is_file(), "{file}");
    }
    let client = client();
    let set = client.post(format!("{url}/api/auth/token")).json(&serde_json::json!({ "token": token })).send().await;
    let cookie = set.unwrap().headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let meta: serde_json::Value =
        client.get(format!("{url}/api/meta")).header("cookie", &cookie).send().await.unwrap().json().await.unwrap();
    assert_eq!(meta["host"], "0.0.0.0");
    assert_eq!(meta["listeningMode"], "all");
    assert_eq!(meta["remoteUrl"], remote_url);
    let remote_port = meta["remotePort"].as_u64().expect("remotePort");
    assert!(remote_port > 0, "{meta}");
    assert!(meta["addresses"].as_array().is_some_and(|a| !a.is_empty()), "{meta}");

    // Verify the wildcard HTTPS listener answers real TLS requests on 127.0.0.1 and rejects rogue Host headers.
    let ca_pem = fs::read(server.config.join("tls").join("ca-cert.pem")).unwrap();
    let ca = reqwest::Certificate::from_pem(&ca_pem).unwrap();
    let https = reqwest::Client::builder().no_proxy().add_root_certificate(ca).build().unwrap();
    let tls_status = https.get(format!("https://127.0.0.1:{remote_port}/api/auth/status")).send().await.unwrap();
    assert_eq!(tls_status.status(), 200);
    let tls_body: serde_json::Value = tls_status.json().await.unwrap();
    assert_eq!(tls_body["authenticated"], false);
    let misdirected = https
        .get(format!("https://127.0.0.1:{remote_port}/api/auth/status"))
        .header("host", format!("rogue.invalid:{remote_port}"))
        .send()
        .await
        .unwrap();
    assert_eq!(misdirected.status(), 421);

    server.stop(b"").await;
}
