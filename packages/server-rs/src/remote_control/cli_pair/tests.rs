use super::{
    super::{
        lease::OwnerLease,
        tests::{FakeTunnel, build_test_app_with_port},
        tunnel::TunnelSession,
    },
    *,
};
use std::sync::Arc;

fn backend(dir: &PathBuf, port: u16) -> Shared {
    let app = build_test_app_with_port(dir, port, vec![], false);
    app.remote_control.enable_cli_pairing();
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
    let first = request(record).await.unwrap();
    let next = request(record).await.unwrap();
    assert_ne!(first["url"], next["url"]);
    assert!(next["url"].as_str().unwrap().contains("/remote-pair#"));
    let expires = chrono::DateTime::parse_from_rfc3339(next["expiresAt"].as_str().unwrap()).unwrap();
    assert!((295..=300).contains(&expires.signed_duration_since(chrono::Utc::now()).num_seconds()));

    let wrong = Record { secret: random().unwrap(), ..record.clone() };
    assert_eq!(request(&wrong).await.unwrap_err(), NO_SERVER);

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
    assert_eq!(issue(&app, lan).status(), StatusCode::FORBIDDEN);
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
    assert_eq!(issue(&app, ingress).status(), StatusCode::FORBIDDEN);
    for (header, value) in [("cookie", "__Host-codenomad_device=device"), ("x-codenomad-server-request", "1")] {
        let device = request_with_peer("127.0.0.1:1234").header(header, value).body(body()).unwrap();
        assert_eq!(issue(&app, device).status(), StatusCode::FORBIDDEN);
    }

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
        print_pairing(&serde_json::json!({"url": URL, "expiresAt": EXPIRY})).unwrap();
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
