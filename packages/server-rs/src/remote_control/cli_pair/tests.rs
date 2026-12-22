use super::{
    super::{
        lease::OwnerLease,
        tests::{FakeTunnel, build_test_app_with_port},
        tunnel::TunnelSession,
    },
    *,
};
use crate::host;
use std::sync::Arc;

fn backend(dir: &PathBuf, port: u16) -> Shared {
    let app = build_test_app_with_port(dir, port, vec![], false);
    app.remote_control.enable_cli_pairing(&app);
    app.remote_control.set_opener(Arc::new(|req| {
        Box::pin(async move {
            let (tunnel, _) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url().to_owned());
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    }));
    app
}

fn direct_backend(
    dir: &PathBuf,
    port: u16,
    origins: Vec<String>,
    disabled_by_admin: bool,
    lease: Option<OwnerLease>,
) -> Shared {
    let app = build_test_app_with_port(dir, port, origins, disabled_by_admin);
    if let Some(lease) = lease {
        app.remote_control.set_lease(lease);
    }
    app.remote_control.enable_cli_pairing(&app);
    app.remote_control.set_opener(Arc::new(|req| {
        Box::pin(async move {
            let (tunnel, _) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url().to_owned());
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    }));
    app
}

#[tokio::test]
async fn invitation_writes_without_an_authenticated_reply_report_unknown_outcome() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let record =
        Record { port: listener.local_addr().unwrap().port(), secret: random().unwrap(), pid: 0, tunnel: false };
    let (observed, mut requests) = tokio::sync::mpsc::channel(3);
    let routes = Router::new().route(
        PATH,
        post(move |body: axum::body::Bytes| async move {
            observed.send(serde_json::from_slice::<Operation>(&body).unwrap()).await.unwrap();
            StatusCode::OK
        }),
    );
    let stop = CancellationToken::new();
    let server = tokio::spawn(crate::shared::serve_local(listener, routes, stop.clone(), || {}));
    for (operation, expected) in [
        (Operation::Invite { name: "Ada".into(), days: 7 }, WRITE_UNCONFIRMED),
        (Operation::RevokeInvite { name: "Ada".into(), with_devices: false }, WRITE_UNCONFIRMED),
        (Operation::Invites, NO_TUNNEL),
    ] {
        assert_eq!(request(&record, &operation).await.unwrap_err(), expected);
        assert_eq!(requests.try_recv().unwrap().writes_invitation(), operation.writes_invitation());
    }
    stop.cancel();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn local_pair_requires_the_private_channel_and_current_secret() {
    let dir = crate::shared::test_dir("rc-cli-pair");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = backend(&dir, listener.local_addr().unwrap().port());
    let stop = CancellationToken::new();
    let server =
        tokio::spawn(crate::shared::serve_local(listener, routes().with_state(app.clone()), stop.clone(), || {}));

    assert!(!dir.join(RECORD).exists());
    app.remote_control.start_at_launch(&app).await.unwrap();
    let record = &read_record(&dir).unwrap();
    assert!(app.devices.as_ref().unwrap().lock().unwrap().starts_on_launch());
    show_startup_pairing(&app, false).unwrap();
    assert!(app.devices.as_ref().unwrap().lock().unwrap().tunnel_pairing_id().is_none());
    let first = request(record, &Operation::Pair { address: None }).await.unwrap();
    let next = request(record, &Operation::Pair { address: None }).await.unwrap();
    assert_ne!(first["url"], next["url"]);
    assert!(next["url"].as_str().unwrap().contains("/remote-pair#"));
    let expires: jiff::Timestamp = next["expiresAt"].as_str().unwrap().parse().unwrap();
    assert!((295..=300).contains(&expires.duration_since(jiff::Timestamp::now()).as_secs()));

    let wrong = Record { secret: random().unwrap(), ..record.clone() };
    assert_eq!(request(&wrong, &Operation::Pair { address: None }).await.unwrap_err(), NO_PAIR_SERVER);

    let request_with_peer = |peer: &str| {
        let nonce = [1; 32];
        let signature = URL_SAFE_NO_PAD.encode(record.proof(b"request", &nonce, b"").as_ref());
        Request::post(PATH)
            .header(header::HOST, record.host())
            .header(PROOF, format!("{}.{signature}", URL_SAFE_NO_PAD.encode(nonce)))
            .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
    };
    let body = axum::body::Body::empty;
    let lan = request_with_peer("192.0.2.1:1234").body(body()).unwrap();
    assert_eq!(handle(State(app.clone()), lan).await.status(), StatusCode::FORBIDDEN);
    let ingress = request_with_peer("127.0.0.1:1234")
        .extension(auth::tls::Channel {
            origin: String::new(),
            origins: std::sync::Arc::new([]),
            ingress: true,
            socket: CancellationToken::new(),
            principal: Default::default(),
        })
        .body(body())
        .unwrap();
    assert_eq!(handle(State(app.clone()), ingress).await.status(), StatusCode::FORBIDDEN);
    for (header, value) in [("cookie", "__Host-codenomad_device=device"), ("x-codenomad-server-request", "1")] {
        let device = request_with_peer("127.0.0.1:1234").header(header, value).body(body()).unwrap();
        assert_eq!(handle(State(app.clone()), device).await.status(), StatusCode::FORBIDDEN);
    }
    let changed = request_with_peer("127.0.0.1:1234").body(r#"{"operation":"invites"}"#.into()).unwrap();
    assert_eq!(handle(State(app.clone()), changed).await.status(), StatusCode::FORBIDDEN);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(dir.join(RECORD)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    stop.cancel();
    server.await.unwrap().unwrap();
    app.remote_control.shutdown(&app).await;
    assert!(!dir.join(RECORD).exists());
    // Drop the fixture router's shared application state before removing its open directories.
    app.remote_control.attach_router(Router::new());
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn invitations_survive_lease_handoff_and_redeem_once_through_tunnel() {
    use serde_json::json;
    use sha2::{Digest, Sha256};

    let dir = crate::shared::test_dir("rc-cli-invite");
    let listen = |pid| {
        let dir = &dir;
        async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let app = backend(dir, listener.local_addr().unwrap().port());
            app.remote_control.set_lease(OwnerLease::with_hooks(
                dir.join("remote-control.owner"),
                pid,
                Arc::new(|_| true),
            ));
            let stop = CancellationToken::new();
            let server = tokio::spawn(crate::shared::serve_local(
                listener,
                routes().with_state(app.clone()),
                stop.clone(),
                || {},
            ));
            (app, stop, server)
        }
    };
    let (app, stop, server) = listen(1).await;
    app.remote_control.start_at_launch(&app).await.unwrap();
    let record = read_record(&dir).unwrap();
    // The successor opens the profile before the owner persists the invitation.
    let successor = listen(2).await;
    let invite = Operation::Invite { name: "Ada".into(), days: 7 };
    let created = request(&record, &invite).await.unwrap();
    let link = reqwest::Url::parse(created["url"].as_str().unwrap()).unwrap();
    let code = link.fragment().unwrap();
    assert_eq!(link.path(), "/remote-pair");
    assert_eq!(link.query(), None);
    assert_eq!(URL_SAFE_NO_PAD.decode(code).unwrap().len(), 24);
    let disk = fs::read_to_string(dir.join("remote-control-devices.json")).unwrap();
    assert!(!disk.contains(code));
    let persisted: Value = serde_json::from_str(&disk).unwrap();
    assert_eq!(persisted["invitations"][0]["codeHash"], format!("{:x}", Sha256::digest(code)));
    let listed = request(&record, &Operation::Invites).await.unwrap();
    assert_eq!(listed[0]["name"], "Ada");
    assert_eq!(listed[0]["used"], false);
    assert_eq!(listed[0]["useCount"], 0);
    assert!(listed[0]["lastUsedAt"].is_null());
    let date = |key| listed[0][key].as_str().unwrap().parse::<jiff::Timestamp>().unwrap();
    assert_eq!((date("expiresAt") - date("createdAt")).as_secs() / 86_400, 7);
    assert!(!listed.to_string().contains(code) && listed[0].get("codeHash").is_none());
    assert!(request(&record, &invite).await.unwrap_err().contains("already exists"));

    stop.cancel();
    server.await.unwrap().unwrap();
    app.remote_control.shutdown(&app).await;
    app.remote_control.attach_router(Router::new());
    drop(app);
    let (app, stop, server) = successor;
    app.remote_control.resume(&app).await;
    let record = read_record(&dir).unwrap();
    assert_eq!(record.port, app.port);
    assert_eq!(request(&record, &Operation::Invites).await.unwrap(), listed);

    let origin = link.origin().ascii_serialization();
    let host = link.host_str().unwrap();
    let base = format!("http://127.0.0.1:{}", app.remote_control.ingress_port().unwrap());
    // Each paired phone has its own tunnel socket and principal.
    let client = reqwest::Client::builder().no_proxy().pool_max_idle_per_host(0).build().unwrap();
    let browser = |code: &str| {
        client
            .post(format!("{base}/api/remote-control/pair"))
            .header(header::HOST, host)
            .header(header::ORIGIN, &origin)
            .json(&json!({"code": code}))
            .send()
    };
    // Both protocols count against the same bucket, while a correct code still works.
    let bad_server = client
        .post(format!("{base}/api/remote-control/server-pair"))
        .header(header::HOST, host)
        .header("x-codenomad-server-pairing", "1")
        .json(&json!({"code": "A".repeat(32), "hostName": "Fixture"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_server.status(), StatusCode::UNAUTHORIZED);
    for _ in 0..9 {
        assert_eq!(browser("wrong").await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }
    let limited = browser("wrong").await.unwrap();
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.headers().contains_key(header::RETRY_AFTER));

    let (first, second) = tokio::join!(browser(code), browser(code));
    let (first, second) = (first.unwrap(), second.unwrap());
    let (paired, rejected) = if first.status() == StatusCode::OK { (first, second) } else { (second, first) };
    assert_eq!(paired.status(), StatusCode::OK);
    assert_eq!(rejected.status(), StatusCode::TOO_MANY_REQUESTS);
    let cookie = |response: &reqwest::Response| {
        response.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned()
    };
    let ada_cookie = cookie(&paired);
    let device: Value = paired.json().await.unwrap();
    assert_eq!(device["device"]["invitationName"], "Ada");
    let devices = auth::devices::list(State(app.clone())).await;
    let inventory: Value =
        serde_json::from_slice(&axum::body::to_bytes(devices.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(inventory["devices"].as_array().unwrap().len(), 1);
    assert_eq!(inventory["devices"][0]["invitationName"], "Ada");
    let listed = request(&record, &Operation::Invites).await.unwrap();
    assert_eq!(listed[0]["used"], true);
    assert_eq!(listed[0]["useCount"], 1);
    assert!(listed[0]["lastUsedAt"].is_string());

    let revoke = |with_devices| Operation::RevokeInvite { name: "Ada".into(), with_devices };
    let status = |cookie: &str| {
        let response = client
            .get(format!("{base}/api/auth/status"))
            .header(header::HOST, host)
            .header(header::COOKIE, cookie)
            .send();
        async {
            let value: Value = response.await.unwrap().json().await.unwrap();
            value["authenticated"].as_bool().unwrap_or_else(|| panic!("Unexpected auth status: {value}"))
        }
    };
    assert_eq!(request(&record, &revoke(false)).await.unwrap()["revokedDevices"], 0);
    assert_eq!(request(&record, &Operation::Invites).await.unwrap(), json!([]));
    assert!(status(&ada_cookie).await);

    // Reusing a label gives the next invitation a separate device-revocation scope.
    let next = request(&record, &invite).await.unwrap();
    let next_url = reqwest::Url::parse(next["url"].as_str().unwrap()).unwrap();
    let next_device = browser(next_url.fragment().unwrap()).await.unwrap();
    let next_cookie = cookie(&next_device);
    assert!(status(&next_cookie).await);
    assert_eq!(request(&record, &revoke(true)).await.unwrap()["revokedDevices"], 1);
    assert!(!status(&next_cookie).await);
    assert!(status(&ada_cookie).await);
    assert_eq!(request(&record, &Operation::Invites).await.unwrap(), json!([]));

    let unused = request(&record, &invite).await.unwrap();
    let unused_url = reqwest::Url::parse(unused["url"].as_str().unwrap()).unwrap();
    assert_eq!(request(&record, &revoke(false)).await.unwrap()["revokedDevices"], 0);
    assert_eq!(browser(unused_url.fragment().unwrap()).await.unwrap().status(), StatusCode::TOO_MANY_REQUESTS);

    stop.cancel();
    server.await.unwrap().unwrap();
    app.remote_control.shutdown(&app).await;
    app.remote_control.attach_router(Router::new());
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn local_pair_registration_follows_the_tunnel_lease() {
    let dir = crate::shared::test_dir("rc-cli-owner");
    let plain = backend(&dir, 10001);
    let owner = backend(&dir, 10002);
    for (app, pid) in [(&plain, 1), (&owner, 2)] {
        app.remote_control.set_lease(OwnerLease::with_hooks(dir.join("remote-control.owner"), pid, Arc::new(|_| true)));
    }

    plain.remote_control.resume(&plain).await;
    assert!(!dir.join(RECORD).exists());
    owner.remote_control.start_at_launch(&owner).await.unwrap();
    assert_eq!(read_record(&dir).unwrap().port, owner.port);

    assert!(plain.remote_control.start_at_launch(&plain).await.is_err());
    // An explicit Start is still allowed to run without the launch lease.
    plain.remote_control.start(&plain, None).await.unwrap();
    assert!(plain.remote_control.state.lock().unwrap().cli_pairing.is_none());
    assert_eq!(read_record(&dir).unwrap().port, owner.port);
    plain.remote_control.shutdown(&plain).await;
    assert_eq!(read_record(&dir).unwrap().port, owner.port);

    owner.remote_control.stop(&owner).await.unwrap();
    assert!(!dir.join(RECORD).exists());
    let successor = backend(&dir, 10003);
    successor.remote_control.start_at_launch(&successor).await.unwrap();
    assert_eq!(read_record(&dir).unwrap().port, successor.port);
    successor.remote_control.shutdown(&successor).await;
    assert!(!dir.join(RECORD).exists());

    for app in [plain, owner, successor] {
        app.remote_control.attach_router(Router::new());
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn terminal_hint_keeps_the_config_path() {
    assert_eq!(terminal_hint(&Location::resolve("")), "Run `codenomad-rs pair` in a terminal to see a pairing link.");
    let location = Location::resolve("Ada's profile/settings.yml");
    let hint = terminal_hint(&location);
    assert!(hint.starts_with("Run `codenomad-rs pair --config '"));
    #[cfg(windows)]
    assert!(hint.contains("Ada''s profile"));
    #[cfg(not(windows))]
    assert!(hint.contains("Ada'\\''s profile"));
    assert!(hint.ends_with("settings.yml'` in a terminal to see a pairing link."));
}

#[test]
fn pairing_output_never_goes_to_server_logs() {
    const CHILD: &str = "CODENOMAD_TEST_PAIR_OUTPUT";
    const URL: &str = "https://codenomad-test.example/remote-pair#credential-sentinel";
    const EXPIRY: &str = "2026-12-07T10:00:00.000Z";
    if let Some(dir) = std::env::var_os(CHILD) {
        let args = ["serve".into(), "--config".into(), dir.into_string().unwrap(), "--log-level=trace".into()];
        let host::cli::Command::Serve(launch) = host::cli::parse(&args).unwrap() else { panic!("expected serve") };
        host::log_file::init(&launch);
        print_pairing(&serde_json::json!({"url": URL, "expiresAt": EXPIRY}), &Location::resolve("")).unwrap();
        return;
    }
    let dir = crate::shared::test_dir("rc-cli-output");
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .args(["--exact", "remote_control::cli_pair::tests::pairing_output_never_goes_to_server_logs"])
        .env(CHILD, &dir)
        .env_remove("CLI_LOG_DESTINATION")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains(URL) && stdout.contains(EXPIRY) && stdout.contains('█'));
    let log = fs::read_to_string(host::log_file::server_log_file(&dir)).unwrap();
    assert!(log.contains("Starting CodeNomad CLI server"));
    assert!(!log.contains("credential-sentinel") && !log.contains(EXPIRY) && !log.contains('█'));
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn direct_https_pairing_without_tunnel_selects_addresses_and_keeps_tunnel_default() {
    let dir = crate::shared::test_dir("rc-cli-direct");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origins = vec![
        "https://127.0.0.1:9898".to_owned(),
        "https://192.0.2.10:9898".to_owned(),
        "https://10.0.0.5:9898".to_owned(),
        "https://code.example.test:9443".to_owned(),
        "https://code.example.test:8443".to_owned(),
        "https://[fd00::1]:9898".to_owned(),
    ];
    let app = direct_backend(&dir, listener.local_addr().unwrap().port(), origins, false, None);
    let stop = CancellationToken::new();
    let server =
        tokio::spawn(crate::shared::serve_local(listener, routes().with_state(app.clone()), stop.clone(), || {}));

    let record = read_record(&dir).unwrap();
    assert_eq!(record.port, app.port);
    assert!(!record.tunnel);

    let default_direct = request(&record, &Operation::Pair { address: None }).await.unwrap();
    assert!(default_direct["url"].as_str().unwrap().starts_with("https://192.0.2.10:9898/remote-pair#"));
    assert_eq!(default_direct["channel"], "direct");
    assert_eq!(
        default_direct["otherOrigins"],
        serde_json::json!([
            "https://10.0.0.5:9898",
            "https://code.example.test:9443",
            "https://code.example.test:8443",
            "https://[fd00::1]:9898",
        ])
    );
    let (rendered, qr) = format_pairing(&default_direct, &Location::resolve("")).unwrap();
    assert!(qr.is_ok());
    assert!(rendered.starts_with("Direct HTTPS pairing link (expires "));
    assert!(rendered.contains("Other direct HTTPS addresses:"));
    assert!(rendered.contains("\n  codenomad-rs pair --address https://10.0.0.5:9898"));
    assert!(rendered.contains("\n  codenomad-rs pair --address 'https://[fd00::1]:9898'"));

    let (rendered_cfg, _) = format_pairing(&default_direct, &Location::resolve("custom/config.yaml")).unwrap();
    assert!(rendered_cfg.contains("--config '"));
    assert!(rendered_cfg.contains("' --address https://10.0.0.5:9898"));

    for (arg, expected_prefix) in [
        ("https://10.0.0.5:9898", "https://10.0.0.5:9898/remote-pair#"),
        ("https://10.0.0.5:9898/", "https://10.0.0.5:9898/remote-pair#"),
        ("10.0.0.5", "https://10.0.0.5:9898/remote-pair#"),
        ("code.example.test:8443", "https://code.example.test:8443/remote-pair#"),
        ("fd00::1", "https://[fd00::1]:9898/remote-pair#"),
        ("[fd00::1]:9898", "https://[fd00::1]:9898/remote-pair#"),
    ] {
        let reply = request(&record, &Operation::Pair { address: Some(arg.into()) }).await.unwrap();
        assert!(reply["url"].as_str().unwrap().starts_with(expected_prefix), "{arg}: {reply}");
        assert!(reply.get("otherOrigins").is_none());
    }

    let ambiguous = request(&record, &Operation::Pair { address: Some("code.example.test".into()) }).await.unwrap_err();
    assert!(
        ambiguous.contains("Ambiguous")
            && ambiguous.contains("https://code.example.test:9443")
            && ambiguous.contains("https://code.example.test:8443"),
        "{ambiguous}"
    );
    for bad in ["https://192.0.2.99:9898", "http://192.0.2.10:9898", "https://192.0.2.10:9898/path", "192.0.2.10:"] {
        let err = request(&record, &Operation::Pair { address: Some(bad.into()) }).await.unwrap_err();
        assert!(
            err.contains("Unknown direct HTTPS address")
                && err.contains("https://192.0.2.10:9898")
                && err.contains("https://10.0.0.5:9898"),
            "{bad}: {err}"
        );
    }

    // Invitations stay tunnel-only even when direct HTTPS registration is active.
    assert_eq!(request(&record, &Operation::Invites).await.unwrap_err(), NO_TUNNEL);
    assert_eq!(request(&record, &Operation::Invite { name: "Ada".into(), days: 7 }).await.unwrap_err(), NO_TUNNEL);

    // Starting a tunnel keeps the tunnel as the default while --address still forces direct HTTPS.
    app.remote_control.start_at_launch(&app).await.unwrap();
    let tunnel_record = read_record(&dir).unwrap();
    assert!(tunnel_record.tunnel);
    let tunnel_pair = request(&tunnel_record, &Operation::Pair { address: None }).await.unwrap();
    assert!(tunnel_pair["url"].as_str().unwrap().contains(".tunnel.example/remote-pair#"));
    assert!(tunnel_pair.get("channel").is_none());
    let (rendered_tunnel, _) = format_pairing(&tunnel_pair, &Location::resolve("")).unwrap();
    assert!(rendered_tunnel.starts_with("Remote Control pairing link (expires "));

    let forced_direct = request(&tunnel_record, &Operation::Pair { address: Some("10.0.0.5".into()) }).await.unwrap();
    assert!(forced_direct["url"].as_str().unwrap().starts_with("https://10.0.0.5:9898/remote-pair#"));

    // Stopping the tunnel preserves direct HTTPS registration and downgrades it to non-tunnel.
    app.remote_control.stop(&app).await.unwrap();
    let after_stop = read_record(&dir).unwrap();
    assert!(!after_stop.tunnel);
    let direct_again = request(&after_stop, &Operation::Pair { address: None }).await.unwrap();
    assert!(direct_again["url"].as_str().unwrap().starts_with("https://192.0.2.10:9898/remote-pair#"));
    assert_eq!(request(&after_stop, &Operation::Invites).await.unwrap_err(), NO_TUNNEL);

    stop.cancel();
    server.await.unwrap().unwrap();
    app.remote_control.shutdown(&app).await;
    assert!(!dir.join(RECORD).exists());
    app.remote_control.attach_router(Router::new());
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn direct_https_cli_pair_refuses_when_disabled_by_administrator() {
    let dir = crate::shared::test_dir("rc-cli-direct-disabled");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app =
        direct_backend(&dir, listener.local_addr().unwrap().port(), vec!["https://192.0.2.10:9898".into()], true, None);
    let stop = CancellationToken::new();
    let server =
        tokio::spawn(crate::shared::serve_local(listener, routes().with_state(app.clone()), stop.clone(), || {}));

    let record = read_record(&dir).unwrap();
    for op in
        [Operation::Pair { address: None }, Operation::Pair { address: Some("192.0.2.10".into()) }, Operation::Invites]
    {
        assert_eq!(request(&record, &op).await.unwrap_err(), super::super::REMOTE_CONTROL_DISABLED);
    }

    stop.cancel();
    server.await.unwrap().unwrap();
    app.remote_control.shutdown(&app).await;
    assert!(!dir.join(RECORD).exists());
    app.remote_control.attach_router(Router::new());
    drop(app);
    fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn shared_directory_registration_ownership_across_direct_tunnel_and_crash() {
    use std::{collections::HashSet, sync::Mutex};

    let dir = crate::shared::test_dir("rc-cli-shared-ownership");
    let alive = Arc::new(Mutex::new(HashSet::from([10u32, 20, 30, 40, 50, 60])));
    let lease_for = |pid: u32| {
        let alive = alive.clone();
        OwnerLease::with_hooks(
            dir.join("remote-control.owner"),
            pid,
            Arc::new(move |p| alive.lock().unwrap().contains(&p)),
        )
    };
    let direct_origins = || vec!["https://192.0.2.10:9898".to_owned()];

    // First direct backend publishes; a second live direct backend does not steal or delete it.
    let direct_a = direct_backend(&dir, 11001, direct_origins(), false, Some(lease_for(10)));
    assert_eq!((read_record(&dir).unwrap().port, read_record(&dir).unwrap().tunnel), (11001, false));
    let direct_b = direct_backend(&dir, 11002, direct_origins(), false, Some(lease_for(20)));
    assert!(direct_b.remote_control.state.lock().unwrap().cli_pairing.is_none());
    assert_eq!(read_record(&dir).unwrap().port, 11001);
    direct_b.remote_control.shutdown(&direct_b).await;
    assert_eq!(read_record(&dir).unwrap().port, 11001);

    // A tunnel owner takes over from a direct-only backend; the direct backend's shutdown leaves it intact.
    let tunnel_owner = direct_backend(&dir, 11003, vec![], false, Some(lease_for(30)));
    tunnel_owner.remote_control.start_at_launch(&tunnel_owner).await.unwrap();
    assert_eq!((read_record(&dir).unwrap().port, read_record(&dir).unwrap().tunnel), (11003, true));
    direct_a.remote_control.shutdown(&direct_a).await;
    assert_eq!((read_record(&dir).unwrap().port, read_record(&dir).unwrap().tunnel), (11003, true));

    // A new direct-only backend never steals the tunnel owner's registration.
    let direct_c = direct_backend(&dir, 11004, direct_origins(), false, Some(lease_for(40)));
    assert!(direct_c.remote_control.state.lock().unwrap().cli_pairing.is_none());
    assert_eq!(read_record(&dir).unwrap().port, 11003);
    direct_c.remote_control.shutdown(&direct_c).await;
    assert_eq!(read_record(&dir).unwrap().port, 11003);

    tunnel_owner.remote_control.stop(&tunnel_owner).await.unwrap();
    assert!(!dir.join(RECORD).exists());

    // After a crash leaves a stale file behind, a replacement backend replaces it cleanly.
    let crashed = direct_backend(&dir, 11005, direct_origins(), false, Some(lease_for(50)));
    assert_eq!(read_record(&dir).unwrap().port, 11005);
    crashed.remote_control.state.lock().unwrap().cli_pairing.as_mut().unwrap().armed = false;
    alive.lock().unwrap().remove(&50);
    let replacement = direct_backend(&dir, 11006, direct_origins(), false, Some(lease_for(60)));
    assert_eq!((read_record(&dir).unwrap().port, read_record(&dir).unwrap().pid), (11006, 60));
    replacement.remote_control.shutdown(&replacement).await;
    assert!(!dir.join(RECORD).exists());

    for app in [direct_a, direct_b, tunnel_owner, direct_c, crashed, replacement] {
        app.remote_control.attach_router(Router::new());
    }
    let _ = fs::remove_dir_all(dir);
}
