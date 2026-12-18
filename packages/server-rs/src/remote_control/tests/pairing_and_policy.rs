use std::sync::atomic::AtomicUsize;

use super::super::tunnel::OpenRequest;
use super::*;

#[tokio::test]
async fn administrator_disable_blocks_start_pairings_and_resume_while_keeping_revocation() {
    let dir = crate::shared::test_dir("rc-admin-disabled");
    // Seed a registry with startsOnLaunch=true and one existing paired device.
    let device_id = Uuid::new_v4();
    let now = crate::now();
    let doc = json!({
        "version": 1,
        "route": "codenomad-abcdef012345",
        "enabled": true,
        "devices": [{
            "id": device_id,
            "name": "Existing Phone",
            "tokenHash": "a".repeat(64),
            "createdAt": now,
            "lastSeenAt": now,
        }]
    });
    std::fs::write(dir.join("remote-control-devices.json"), serde_json::to_string_pretty(&doc).unwrap()).unwrap();

    let app = build_test_app(&dir, vec![], true);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_c = calls.clone();
    app.remote_control.set_opener(Arc::new(move |req| {
        calls_c.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            let (t, _tx, _c) = FakeTunnel::pair(&req.route);
            Ok(t as Arc<dyn TunnelSession>)
        })
    }));

    // Resume does nothing when disabled by administrator.
    app.remote_control.resume(&app).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let st = auth::devices::status(State(app.clone()), None).await.0;
    assert_eq!(st["disabledByAdministrator"], true);
    assert_eq!(st["startsOnLaunch"], false);
    assert_eq!(st["pairedDevices"], 1);

    // Start and pairings are refused with 403 remote_control_disabled.
    let (start_code, start_body) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(start_code, Status::FORBIDDEN);
    assert_eq!(start_body["code"], "remote_control_disabled");

    let (pair_code, pair_body) = response_json(auth::devices::issue(State(app.clone()), Bytes::new()).await).await;
    assert_eq!(pair_code, Status::FORBIDDEN);
    assert_eq!(pair_body["code"], "remote_control_disabled");

    // Existing devices stay listed and revocable.
    let (list_code, list_body) = response_json(auth::devices::list(State(app.clone())).await).await;
    assert_eq!(list_code, Status::OK);
    assert_eq!(list_body["devices"].as_array().unwrap().len(), 1);

    let revoke_resp = auth::devices::revoke(State(app.clone()), RoutePath(device_id.to_string())).await;
    assert_eq!(revoke_resp.status(), Status::NO_CONTENT);
    assert_eq!(auth::devices::status(State(app.clone()), None).await.0["pairedDevices"], 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn direct_https_pairing_remains_independent_of_tunnel_stop() {
    let dir = crate::shared::test_dir("rc-direct-indep");
    let direct = "https://192.168.1.50:9898".to_owned();
    let app = build_test_app(&dir, vec![direct.clone()], false);

    // Direct HTTPS pairing works even when tunnel is stopped.
    let (code, direct_pair) = response_json(
        auth::devices::issue(State(app.clone()), Bytes::from(format!(r#"{{"origin":"{direct}"}}"#))).await,
    )
    .await;
    assert_eq!(code, Status::OK);
    let direct_code =
        direct_pair["url"].as_str().unwrap().strip_prefix(&format!("{direct}/remote-pair#")).unwrap().to_owned();

    // Stopping the tunnel must NOT cancel the pending direct-HTTPS pairing code.
    let _ = stop_route(State(app.clone())).await;

    // Exchange the direct code on its verified direct channel succeeds.
    let channel = auth::tls::Channel {
        origin: direct.clone(),
        origins: Arc::from([direct.clone()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/api/remote-control/pair")
        .body(axum::body::Body::from(format!(r#"{{"code":"{direct_code}"}}"#)))
        .unwrap();
    let exchanged = auth::devices::exchange(State(app.clone()), axum::Extension(channel), req).await;
    assert_eq!(exchanged.status(), Status::OK);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn revocation_failure_recovery_validation_errors_and_pairing_parity() {
    let dir = crate::shared::test_dir("rc-parity-revoke");
    let direct = "https://192.168.1.77:9898".to_owned();
    let app = build_test_app(&dir, vec![direct.clone()], false);

    // 1. Validation JSON 400 checks.
    let (bad_origin_code, bad_origin) =
        response_json(auth::devices::issue(State(app.clone()), Bytes::from_static(br#"{"origin":""}"#)).await).await;
    assert_eq!(bad_origin_code, Status::BAD_REQUEST);
    assert!(bad_origin["error"].is_string());

    let (bad_uuid_code, bad_uuid) =
        response_json(auth::devices::revoke(State(app.clone()), RoutePath("not-a-uuid".into())).await).await;
    assert_eq!(bad_uuid_code, Status::BAD_REQUEST);
    assert!(bad_uuid["error"].is_string());

    let (bad_pv_code, bad_pv) =
        response_json(auth::devices::set_previews(State(app.clone()), Bytes::from_static(b"{not-json")).await).await;
    assert_eq!(bad_pv_code, Status::BAD_REQUEST);
    assert!(bad_pv["error"].is_string());

    // 2. Pair two devices over direct HTTPS (one browser, one server-pair!).
    let direct_channel = auth::tls::Channel {
        origin: direct.clone(),
        origins: Arc::from([direct.clone()]),
        ingress: false,
        socket: CancellationToken::new(),
        principal: Arc::new(Mutex::new(None)),
    };
    let remote_stack = auth::routes()
        .merge(auth::remote_routes())
        .layer(from_fn_with_state((app.clone(), None), auth::remote::admit))
        .layer(axum::Extension(direct_channel))
        .with_state(app.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let direct_server = tokio::spawn(async move {
        let _ = axum::serve(listener, remote_stack).await;
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{addr}");

    // server-pair 403 refusal on direct HTTPS includes Cache-Control: no-store.
    let bad_sp = client
        .post(format!("{base}/api/remote-control/server-pair"))
        .header(header::HOST, "192.168.1.77:9898")
        .header(header::CONTENT_TYPE, "application/json")
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sp.status(), Status::FORBIDDEN);
    assert_eq!(bad_sp.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-store"));

    // Valid server-pair over direct HTTPS succeeds.
    let (_, sp_issue) = response_json(
        auth::devices::issue(State(app.clone()), Bytes::from(format!(r#"{{"origin":"{direct}"}}"#))).await,
    )
    .await;
    let sp_code = sp_issue["url"].as_str().unwrap().strip_prefix(&format!("{direct}/remote-pair#")).unwrap();
    let sp_ok = client
        .post(format!("{base}/api/remote-control/server-pair"))
        .header(header::HOST, "192.168.1.77:9898")
        .header("x-codenomad-server-pairing", "1")
        .header(header::CONTENT_TYPE, "application/json")
        .json(&json!({ "code": sp_code, "hostName": "peer-host" }))
        .send()
        .await
        .unwrap();
    assert_eq!(sp_ok.status(), Status::OK);
    let sp_body: Value = sp_ok.json().await.unwrap();
    let dev_a_id = sp_body["device"]["id"].as_str().unwrap().to_owned();
    let dev_a_cred = sp_body["credential"].as_str().unwrap().to_owned();

    // Direct HTTPS server-device credential must actually authenticate subsequent server requests.
    let sp_auth: Value = client
        .get(format!("{base}/api/auth/status"))
        .header(header::HOST, "192.168.1.77:9898")
        .header("x-codenomad-server-request", "1")
        .header(header::COOKIE, format!("{}={dev_a_cred}", auth::devices::COOKIE))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sp_auth["authenticated"], true, "direct HTTPS server-pair credential must authenticate");

    // Pair second browser device on direct HTTPS.
    let (_, b_issue) = response_json(
        auth::devices::issue(State(app.clone()), Bytes::from(format!(r#"{{"origin":"{direct}"}}"#))).await,
    )
    .await;
    let b_code = b_issue["url"].as_str().unwrap().strip_prefix(&format!("{direct}/remote-pair#")).unwrap();
    let b_ok = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, "192.168.1.77:9898")
        .header(header::ORIGIN, &direct)
        .json(&json!({ "code": b_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(b_ok.status(), Status::OK);
    let b_cookie = b_ok.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let b_token = b_cookie.split_once('=').unwrap().1.to_owned();

    // Authenticate device B once so its principal token sits in `devices.tokens`.
    assert!(app.devices.as_ref().unwrap().lock().unwrap().authenticate(&b_token, Some(&direct), false).is_some());

    // 3. Force revocation persistence failure by replacing remote-control-devices.json with a directory.
    let reg = dir.join("remote-control-devices.json");
    let backup = std::fs::read(&reg).unwrap();
    std::fs::remove_file(&reg).unwrap();
    std::fs::create_dir(&reg).unwrap();

    let (fail_code, _) =
        response_json(auth::devices::revoke(State(app.clone()), RoutePath(dev_a_id.clone())).await).await;
    assert_eq!(fail_code, Status::SERVICE_UNAVAILABLE);
    let (_, listed) = response_json(auth::devices::list(State(app.clone())).await).await;
    assert!(
        listed["devices"].as_array().unwrap().iter().any(|d| d["id"] == dev_a_id && d["revocationPending"] == true),
        "failed revocation must appear with revocationPending: true"
    );

    // Restore writable path and retry revocation; device B must authenticate with a fresh live token!
    std::fs::remove_dir(&reg).unwrap();
    std::fs::write(&reg, backup).unwrap();
    // Open a second backend BEFORE revocation so it holds a stale device snapshot in memory.
    let stale_backend = build_test_app(&dir, vec![direct.clone()], false);
    let retry = auth::devices::revoke(State(app.clone()), RoutePath(dev_a_id.clone())).await;
    assert_eq!(retry.status(), Status::NO_CONTENT);
    // Second backend calling stop() must merge disk state and never resurrect revoked device A!
    let _ = stop_route(State(stale_backend)).await;
    let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&reg).unwrap()).unwrap();
    assert!(
        on_disk["devices"].as_array().unwrap().iter().all(|d| d["id"] != dev_a_id),
        "second backend stop() must not resurrect a device revoked on disk"
    );
    let (_, after_retry) = response_json(auth::devices::list(State(app.clone())).await).await;
    assert_eq!(after_retry["devices"].as_array().unwrap().len(), 1);
    let (_, b_principal) = app
        .devices
        .as_ref()
        .unwrap()
        .lock()
        .unwrap()
        .authenticate(&b_token, Some(&direct), false)
        .expect("surviving device must authenticate after revocation recovery");
    assert!(!b_principal.is_cancelled(), "surviving device must receive a fresh non-cancelled principal token");

    // 4. Native pair without Origin works on tunnel ingress, browser metadata without Origin is 403,
    // and malformed JSON returns 400!
    app.remote_control.set_opener(Arc::new(|req: OpenRequest| {
        Box::pin(async move {
            let (tunnel, _) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url.clone());
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    }));
    let (sc, started) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(sc, Status::OK);
    let remote_url = started["status"]["remoteUrl"].as_str().unwrap();
    let host = remote_url.strip_prefix("https://").unwrap();
    let pair_code =
        started["pairing"]["url"].as_str().unwrap().strip_prefix(&format!("{remote_url}/remote-pair#")).unwrap();
    let ingress_port = app.remote_control.ingress_port().unwrap();
    let browser_no_origin = client
        .post(format!("http://127.0.0.1:{ingress_port}/api/remote-control/pair"))
        .header(header::HOST, host)
        .header("sec-fetch-site", "cross-site")
        .json(&json!({ "code": pair_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(browser_no_origin.status(), Status::FORBIDDEN, "browser metadata without Origin must be 403");
    let bad_json_pair = client
        .post(format!("http://127.0.0.1:{ingress_port}/api/remote-control/pair"))
        .header(header::HOST, host)
        .header(header::CONTENT_TYPE, "application/json")
        .body("{not-json")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_json_pair.status(), Status::BAD_REQUEST, "malformed JSON on /pair must be 400");
    let native_pair = client
        .post(format!("http://127.0.0.1:{ingress_port}/api/remote-control/pair"))
        .header(header::HOST, host)
        .json(&json!({ "code": pair_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(native_pair.status(), Status::OK, "native tunnel pair without Origin must succeed");

    // 5. Local listener refuses /api/remote-control/pair and /remote-pair with 404.
    let local_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local_addr = local_listener.local_addr().unwrap();
    let local_app = build_test_app_with_port(&dir, local_addr.port(), vec![direct.clone()], false);
    let local_stack = auth::routes()
        .merge(auth::local_routes())
        .layer(from_fn_with_state(local_app.clone(), auth::admit))
        .with_state(local_app);
    let local_server = tokio::spawn(async move {
        let _ = axum::serve(local_listener, local_stack).await;
    });
    for (method, path) in [
        (reqwest::Method::POST, "/api/remote-control/pair"),
        (reqwest::Method::GET, "/remote-pair"),
        (reqwest::Method::POST, "/api/remote-control/server-pair"),
    ] {
        let resp = client.request(method, format!("http://{local_addr}{path}")).send().await.unwrap();
        assert_eq!(resp.status(), Status::NOT_FOUND, "local {path} must return 404");
    }

    app.remote_control.shutdown(&app).await;
    direct_server.abort();
    local_server.abort();
    let _ = std::fs::remove_dir_all(&dir);
}
