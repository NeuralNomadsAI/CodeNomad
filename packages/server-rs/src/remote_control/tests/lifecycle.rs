use std::sync::atomic::AtomicUsize;

use super::super::{
    lease::OwnerLease,
    tunnel::{OpenRequest, TunnelOpener},
};
use super::*;

#[test]
fn owner_lease_acquires_blocks_live_replaces_stale_and_releases_own_only() {
    let dir = crate::shared::test_dir("rc-lease");
    let file = dir.join("remote-control.owner");
    let alive = Arc::new(AtomicBool::new(true));
    let alive_check = alive.clone();
    let lease_a = OwnerLease::with_hooks(file.clone(), 1001, Arc::new(move |_| alive_check.load(Ordering::SeqCst)));
    let alive_check = alive.clone();
    let lease_b = OwnerLease::with_hooks(file.clone(), 2002, Arc::new(move |_| alive_check.load(Ordering::SeqCst)));

    assert!(lease_a.try_acquire());
    assert!(lease_a.try_acquire(), "same PID re-acquires");
    assert!(!lease_b.try_acquire(), "live owner blocks second backend");

    // Releasing by non-owner leaves owner's file intact.
    lease_b.release();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1001");

    // Once owner dies, stale lease is replaced.
    alive.store(false, Ordering::SeqCst);
    assert!(lease_b.try_acquire());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "2002");

    // Corrupt lease file is replaced cleanly.
    std::fs::write(&file, "not-a-pid").unwrap();
    assert!(lease_a.try_acquire());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "1001");

    lease_a.release();
    assert!(!file.exists());

    // Real OS liveness check sees current process as alive.
    let real = OwnerLease::new(&dir);
    assert!(real.try_acquire());
    let contender = OwnerLease::with_hooks(
        file.clone(),
        std::process::id().wrapping_add(1),
        Arc::new(|pid| pid == std::process::id()),
    );
    assert!(!contender.try_acquire());
    real.release();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn owner_lease_concurrent_contenders_select_strictly_one_winner() {
    use std::sync::Barrier;

    let dir = crate::shared::test_dir("rc-lease-race");
    let file = dir.join("remote-control.owner");
    let threads = 8u32;

    // 1. Fresh directory race: all contenders alive.
    let barrier = Arc::new(Barrier::new(threads as usize));
    let mut handles = Vec::new();
    for i in 0..threads {
        let barrier = barrier.clone();
        let file = file.clone();
        handles.push(std::thread::spawn(move || {
            let pid = 10_000 + i;
            let lease = OwnerLease::with_hooks(file, pid, Arc::new(|p| p >= 10_000));
            barrier.wait();
            lease.try_acquire()
        }));
    }
    let winners: usize = handles.into_iter().map(|h| h.join().unwrap()).filter(|&ok| ok).count();
    assert_eq!(winners, 1, "exactly one contender may acquire a fresh lease");

    // 2. Stale lease race: seed a dead PID (999) and race 8 live contenders.
    std::fs::write(&file, "999").unwrap();
    let barrier = Arc::new(Barrier::new(threads as usize));
    let mut handles = Vec::new();
    for i in 0..threads {
        let barrier = barrier.clone();
        let file = file.clone();
        handles.push(std::thread::spawn(move || {
            let pid = 20_000 + i;
            let lease = OwnerLease::with_hooks(file, pid, Arc::new(|p| p >= 20_000));
            barrier.wait();
            lease.try_acquire()
        }));
    }
    let winners: usize = handles.into_iter().map(|h| h.join().unwrap()).filter(|&ok| ok).count();
    assert_eq!(winners, 1, "exactly one contender may replace a stale lease");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn start_pair_over_ingress_previews_and_stop_lifecycle() {
    let dir = crate::shared::test_dir("rc-lifecycle");
    let app = build_test_app(&dir, vec![], false);
    let registry_path = dir.join("remote-control-devices.json");
    assert!(!registry_path.exists(), "fresh host writes nothing before first Remote Control use");

    // Initial status is stopped and previews default to true.
    let initial = auth::devices::status(State(app.clone()), None).await.0;
    assert_eq!(initial["state"], "stopped");
    assert_eq!(initial["enabled"], false);
    assert_eq!(initial["startsOnLaunch"], false);
    assert_eq!(initial["previews"], true);
    assert_eq!(initial["manageable"], true);

    // Issuing a tunnel pairing while stopped returns 409 Conflict.
    let (code, body) = response_json(auth::devices::issue(State(app.clone()), Bytes::new()).await).await;
    assert_eq!(code, Status::CONFLICT);
    assert_eq!(body["error"], "Remote Control is not connected");

    let closed_flag_slot: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
    let observed_target: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let closed_ref = closed_flag_slot.clone();
    let target_ref = observed_target.clone();
    let opener: TunnelOpener = Arc::new(move |req: OpenRequest| {
        let closed_ref = closed_ref.clone();
        let target_ref = target_ref.clone();
        Box::pin(async move {
            *target_ref.lock().unwrap() = Some(req.target.clone());
            let (tunnel, closed_flag) = FakeTunnel::live(&req.route);
            (req.on_origin)(tunnel.url.clone());
            *closed_ref.lock().unwrap() = Some(closed_flag);
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    });
    app.remote_control.set_opener(opener);

    // POST /api/remote-control/start starts ingress + tunnel and issues a pairing link.
    let (status_code, started) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(status_code, Status::OK);
    assert_eq!(started["status"]["enabled"], true);
    assert_eq!(started["status"]["startsOnLaunch"], true);
    assert_eq!(started["status"]["state"], "connected");
    assert_eq!(started["status"]["previews"], true);
    assert!(started["status"]["lastConnectedAt"].as_str().is_some());
    assert!(registry_path.exists(), "route & startsOnLaunch persisted on start");

    let remote_url = started["status"]["remoteUrl"].as_str().unwrap().to_owned();
    let host = remote_url.strip_prefix("https://").unwrap().to_owned();
    let pairing_url = started["pairing"]["url"].as_str().unwrap();
    let pair_code = pairing_url.strip_prefix(&format!("{remote_url}/remote-pair#")).expect(pairing_url);

    let ingress_target = observed_target.lock().unwrap().clone().unwrap();
    let ingress_port = app.remote_control.ingress_port().unwrap();
    assert_eq!(ingress_target, format!("127.0.0.1:{ingress_port}"));

    // Talk to the real loopback ingress as OpenTunnel does after terminating TLS.
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{ingress_target}");

    // Unknown Host header -> 421 Misdirected Request.
    let rogue =
        client.get(format!("{base}/api/auth/status")).header(header::HOST, "evil.invalid").send().await.unwrap();
    assert_eq!(rogue.status(), Status::MISDIRECTED_REQUEST);

    // Pairing page served with no-store, no-referrer, DENY framing.
    let page = client.get(format!("{base}/remote-pair")).header(header::HOST, &host).send().await.unwrap();
    assert_eq!(page.status(), Status::OK);
    assert_eq!(page.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(page.headers()[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(page.headers()[header::X_FRAME_OPTIONS], "DENY");

    // Exchange pairing code over ingress -> Set-Cookie bound to tunnel device.
    let paired = client
        .post(format!("{base}/api/remote-control/pair"))
        .header(header::HOST, &host)
        .header(header::ORIGIN, &remote_url)
        .json(&json!({ "code": pair_code }))
        .send()
        .await
        .unwrap();
    assert_eq!(paired.status(), Status::OK);
    let cookie = paired.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_owned();
    let paired_body: Value = paired.json().await.unwrap();
    let device_id = Uuid::parse_str(paired_body["device"]["id"].as_str().unwrap()).unwrap();

    // Authenticated remote status reports manageable: false and omits directOrigins.
    let remote_status: Value = client
        .get(format!("{base}/api/remote-control/status"))
        .header(header::HOST, &host)
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remote_status["manageable"], false);
    assert_eq!(remote_status["state"], "connected");
    assert_eq!(remote_status["pairedDevices"], 1);
    assert!(remote_status.get("directOrigins").is_none());

    // Host-only control routes are refused with 404 over ingress.
    for (method, path) in [
        (reqwest::Method::POST, "/api/remote-control/start"),
        (reqwest::Method::POST, "/api/remote-control/local-pair"),
        (reqwest::Method::POST, "/api/remote-control/stop"),
        (reqwest::Method::DELETE, "/api/remote-control"),
        (reqwest::Method::GET, "/api/remote-control/devices"),
    ] {
        let resp = client
            .request(method, format!("{base}{path}"))
            .header(header::HOST, &host)
            .header(header::ORIGIN, &remote_url)
            .header(header::COOKIE, &cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), Status::NOT_FOUND, "remote path {path} must be refused");
    }

    // PUT /api/remote-control/previews returns the live connected status (never hardcoded stopped).
    let (pv_code, pv_status) = response_json(
        auth::devices::set_previews(State(app.clone()), Bytes::from_static(br#"{"enabled":false}"#)).await,
    )
    .await;
    assert_eq!(pv_code, Status::OK);
    assert_eq!(pv_status["state"], "connected");
    assert_eq!(pv_status["enabled"], true);
    assert_eq!(pv_status["previews"], false);

    // Self-proxy guard refuses a preview targeting the active ingress port.
    let preview_target = format!("http://127.0.0.1:{ingress_port}/api/auth/status");
    let preview_created = reqwest::Url::parse(&preview_target).unwrap();
    let pinned = crate::previews::test_pinned_client(&app, &preview_created).await;
    assert_eq!(pinned.err(), Some(Status::NOT_FOUND));

    // DELETE /api/remote-control stops tunnel, clears startsOnLaunch, stops ingress and revokes live tunnel auth.
    let (stop_code, stopped) = response_json(stop_route(State(app.clone())).await).await;
    assert_eq!(stop_code, Status::OK);
    assert_eq!(stopped["enabled"], false);
    assert_eq!(stopped["startsOnLaunch"], false);
    assert_eq!(stopped["state"], "stopped");
    assert!(stopped.get("remoteUrl").is_none());
    assert!(closed_flag_slot.lock().unwrap().as_ref().unwrap().load(Ordering::SeqCst));
    assert!(app.remote_control.ingress_port().is_none());
    assert!(
        !app.devices.as_ref().unwrap().lock().unwrap().is_authorized(device_id, app.remote_control.is_tunnel_active())
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn unexpected_tunnel_drop_sets_error_preserves_starts_on_launch_and_resumes_on_next_launch() {
    let dir = crate::shared::test_dir("rc-drop-resume");
    let app = build_test_app(&dir, vec![], false);
    let drop_tx_slot: Arc<Mutex<Option<oneshot::Sender<Option<String>>>>> = Arc::new(Mutex::new(None));
    let drop_ref = drop_tx_slot.clone();
    let opener: TunnelOpener = Arc::new(move |req: OpenRequest| {
        let drop_ref = drop_ref.clone();
        Box::pin(async move {
            let (tunnel, tx, _closed) = FakeTunnel::pair(&req.route);
            (req.on_origin)(tunnel.url.clone());
            *drop_ref.lock().unwrap() = Some(tx);
            Ok(tunnel as Arc<dyn TunnelSession>)
        })
    });
    app.remote_control.set_opener(opener.clone());
    let (code, _) = response_json(start_route(State(app.clone())).await).await;
    assert_eq!(code, Status::OK);
    // Simulate fatal tunnel drop from relay.
    let tx = drop_tx_slot.lock().unwrap().take().unwrap();
    tx.send(Some("bridge attach failed: bad_token".into())).unwrap();

    // The watcher reports the error before closing ingress and releasing the lease.
    let owner = dir.join("remote-control.owner");
    tokio::time::timeout(Duration::from_secs(5), async {
        while auth::devices::status(State(app.clone()), None).await.0["state"] != "error"
            || app.remote_control.ingress_port().is_some()
            || owner.try_exists().unwrap_or_else(|e| {
                assert!(cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied, "lease path check: {e}");
                true
            })
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("tunnel drop must report an error, close ingress and release the lease");
    let after_drop = auth::devices::status(State(app.clone()), None).await.0;
    assert_eq!(after_drop["state"], "error");
    assert_eq!(after_drop["enabled"], false);
    assert_eq!(after_drop["startsOnLaunch"], true, "unexpected drop keeps startsOnLaunch");
    assert_eq!(after_drop["error"], "bridge attach failed: bad_token");
    assert!(app.remote_control.ingress_port().is_none());
    assert!(!owner.try_exists().unwrap(), "lease released on drop");

    // Next backend launch with same data dir resumes automatically when lease is free.
    let app2 = build_test_app(&dir, vec![], false);
    app2.remote_control.set_opener(opener.clone());
    app2.remote_control.resume(&app2).await;
    let resumed = auth::devices::status(State(app2.clone()), None).await.0;
    assert_eq!(resumed["state"], "connected");
    assert_eq!(resumed["enabled"], true);
    assert_eq!(resumed["startsOnLaunch"], true);

    // A third backend seeing another live owner does NOT resume at launch.
    let app3 = build_test_app(&dir, vec![], false);
    let calls3 = Arc::new(AtomicUsize::new(0));
    let calls3_c = calls3.clone();
    app3.remote_control.set_lease(OwnerLease::with_hooks(
        dir.join("remote-control.owner"),
        std::process::id().wrapping_add(99),
        Arc::new(|pid| pid == std::process::id()),
    ));
    app3.remote_control.set_opener(Arc::new(move |req: OpenRequest| {
        calls3_c.fetch_add(1, Ordering::SeqCst);
        let opener = opener.clone();
        opener(req)
    }));
    app3.remote_control.resume(&app3).await;
    assert_eq!(calls3.load(Ordering::SeqCst), 0, "contending backend skips launch resume");
    let refused = app3.remote_control.start_at_launch(&app3).await.unwrap_err();
    assert!(refused.contains("another backend may own it"), "{refused}");
    assert_eq!(calls3.load(Ordering::SeqCst), 0, "explicit CLI launch also respects the lease");
    assert_eq!(auth::devices::status(State(app3.clone()), None).await.0["state"], "stopped");

    // Shutdown preserves startsOnLaunch, releases lease, and blocks late resume/start calls.
    app2.remote_control.shutdown(&app2).await;
    assert!(app2.devices.as_ref().unwrap().lock().unwrap().starts_on_launch());
    assert!(!dir.join("remote-control.owner").exists());
    app2.remote_control.resume(&app2).await;
    assert_eq!(auth::devices::status(State(app2.clone()), None).await.0["state"], "stopped");
    let (after_shutdown_code, _) = response_json(start_route(State(app2.clone())).await).await;
    assert_eq!(after_shutdown_code, Status::BAD_GATEWAY);
    let _ = std::fs::remove_dir_all(&dir);
}
