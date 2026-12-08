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
async fn invitation_writes_without_an_authenticated_reply_report_unknown_outcome() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let record = Record { port: listener.local_addr().unwrap().port(), secret: random().unwrap() };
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
        (Operation::Invites, NO_SERVER),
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
    let first = request(record, &Operation::Pair).await.unwrap();
    let next = request(record, &Operation::Pair).await.unwrap();
    assert_ne!(first["url"], next["url"]);
    assert!(next["url"].as_str().unwrap().contains("/remote-pair#"));
    let expires = chrono::DateTime::parse_from_rfc3339(next["expiresAt"].as_str().unwrap()).unwrap();
    assert!((295..=300).contains(&expires.signed_duration_since(chrono::Utc::now()).num_seconds()));

    let wrong = Record { secret: random().unwrap(), ..record.clone() };
    assert_eq!(request(&wrong, &Operation::Pair).await.unwrap_err(), NO_SERVER);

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
    let date = |key| chrono::DateTime::parse_from_rfc3339(listed[0][key].as_str().unwrap()).unwrap();
    assert_eq!((date("expiresAt") - date("createdAt")).num_days(), 7);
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
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = crate::shared::test_dir("rc-cli-owner");
    let plain = backend(&dir, 10001);
    let owner = backend(&dir, 10002);
    let owner_closed = Arc::new(AtomicBool::new(false));
    let owner_closed_hook = owner_closed.clone();
    owner.remote_control.set_opener(Arc::new(move |req| {
        let closed_out = owner_closed_hook.clone();
        Box::pin(async move {
            let (tunnel, closed) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url().to_owned());
            tokio::spawn(async move {
                loop {
                    if closed.load(Ordering::SeqCst) {
                        closed_out.store(true, Ordering::SeqCst);
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    }));
    for (app, pid) in [(&plain, 1), (&owner, 2)] {
        app.remote_control.set_lease(OwnerLease::with_hooks(dir.join("remote-control.owner"), pid, Arc::new(|_| true)));
        app.remote_control.set_lease_poll(Duration::from_millis(20));
    }

    plain.remote_control.resume(&plain).await;
    assert!(!dir.join(RECORD).exists());
    owner.remote_control.start_at_launch(&owner).await.unwrap();
    assert_eq!(read_record(&dir).unwrap().port, owner.port);

    assert!(plain.remote_control.start_at_launch(&plain).await.is_err());
    // Explicit Start takes over the lease and CLI registration; the previous owner stops cleanly.
    plain.remote_control.start(&plain, None).await.unwrap();
    assert!(plain.remote_control.state.lock().unwrap().cli_pairing.is_some());
    assert_eq!(read_record(&dir).unwrap().port, plain.port);
    tokio::time::timeout(Duration::from_secs(2), async {
        while owner.remote_control.is_tunnel_active() || !owner_closed.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("previous owner must stop and close its bridge after lease takeover");
    assert_eq!(owner.remote_control.status(&owner, true)["state"], "stopped");
    assert!(owner.remote_control.status(&owner, true).get("error").is_none());
    assert!(owner.remote_control.state.lock().unwrap().cli_pairing.is_none());
    assert_eq!(read_record(&dir).unwrap().port, plain.port);

    plain.remote_control.stop(&plain).await.unwrap();
    assert!(!dir.join(RECORD).exists());
    let successor = backend(&dir, 10003);
    successor.remote_control.set_lease(OwnerLease::with_hooks(dir.join("remote-control.owner"), 3, Arc::new(|_| true)));
    successor.remote_control.start_at_launch(&successor).await.unwrap();
    assert_eq!(read_record(&dir).unwrap().port, successor.port);
    successor.remote_control.shutdown(&successor).await;
    assert!(!dir.join(RECORD).exists());

    for app in [plain, owner, successor] {
        app.remote_control.attach_router(Router::new());
    }
    let _ = fs::remove_dir_all(dir);
}

#[tokio::test]
async fn explicit_start_takeover_keeps_pair_and_exchange_in_owner_and_stop_invalidates_codes() {
    use serde_json::json;

    let dir = crate::shared::test_dir("rc-cli-takeover-exchange");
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
            app.remote_control.set_lease_poll(Duration::from_millis(20));
            let ingress_router = auth::remote_routes()
                .layer(axum::middleware::from_fn_with_state((app.clone(), None), auth::remote::admit))
                .with_state(app.clone());
            app.remote_control.attach_router(ingress_router);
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

    let (owner_a, stop_a, server_a) = listen(101).await;
    let (owner_b, stop_b, server_b) = listen(202).await;

    owner_a.remote_control.start_at_launch(&owner_a).await.unwrap();
    let old_record_a = read_record(&dir).unwrap();
    assert_eq!(old_record_a.port, owner_a.port);

    // Process B explicitly starts Remote Control and takes over the lease and CLI pair target.
    owner_b.remote_control.start(&owner_b, None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while owner_a.remote_control.is_tunnel_active() || owner_a.remote_control.ingress_port().is_some() {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("losing process must tear down its tunnel and ingress");
    assert_eq!(fs::read_to_string(dir.join("remote-control.owner")).unwrap(), "202");
    assert!(request(&old_record_a, &Operation::Pair).await.is_err());

    // `codenomad-rs pair` and the pairing exchange both stay in the owning process (B).
    let record_b = read_record(&dir).unwrap();
    assert_eq!(record_b.port, owner_b.port);
    let pair_reply = request(&record_b, &Operation::Pair).await.unwrap();
    let link = reqwest::Url::parse(pair_reply["url"].as_str().unwrap()).unwrap();
    let origin = link.origin().ascii_serialization();
    let host_header = link.host_str().unwrap().to_owned();
    let code = link.fragment().unwrap().to_owned();
    let ingress_port_b = owner_b.remote_control.ingress_port().unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let redeem = |port: u16, code: &str| {
        client
            .post(format!("http://127.0.0.1:{port}/api/remote-control/pair"))
            .header(header::HOST, &host_header)
            .header(header::ORIGIN, &origin)
            .json(&json!({"code": code}))
            .send()
    };
    let paired = redeem(ingress_port_b, &code).await.unwrap();
    assert_eq!(paired.status(), StatusCode::OK);
    assert!(paired.headers().get(header::SET_COOKIE).is_some());
    assert_eq!(redeem(ingress_port_b, &code).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    // A code issued before Stop is invalid after Stop (even if started again).
    let before_stop = request(&record_b, &Operation::Pair).await.unwrap();
    let stale_code = reqwest::Url::parse(before_stop["url"].as_str().unwrap()).unwrap().fragment().unwrap().to_owned();
    owner_b.remote_control.stop(&owner_b).await.unwrap();
    assert!(!dir.join(RECORD).exists());
    assert!(!dir.join("remote-control.owner").exists());
    owner_b.remote_control.start(&owner_b, None).await.unwrap();
    let restarted_port = owner_b.remote_control.ingress_port().unwrap();
    assert_eq!(redeem(restarted_port, &stale_code).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    owner_b.remote_control.shutdown(&owner_b).await;
    owner_a.remote_control.shutdown(&owner_a).await;
    stop_b.cancel();
    stop_a.cancel();
    let _ = server_b.await;
    let _ = server_a.await;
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
