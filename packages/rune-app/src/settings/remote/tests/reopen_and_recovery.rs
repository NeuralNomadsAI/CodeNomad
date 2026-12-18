use super::*;
use serde_json::json;

#[test]
fn audit_prefs_reopening_remote_reconciles_a_late_preview_save() {
    platform::block_on(async {
        let release = Arc::new(tokio::sync::Notify::new());
        let held = release.clone();
        let saved = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server = MockServer::start_async(move |method, path, _| {
            let held = held.clone();
            let saved = saved.clone();
            async move {
                if method == "PUT" && path == "/api/remote-control/previews" {
                    held.notified().await;
                    saved.store(true, std::sync::atomic::Ordering::Release);
                }
                let body = match path.as_str() {
                    "/api/remote-control/status" | "/api/remote-control/previews" => json!({
                        "manageable":true, "previews":saved.load(std::sync::atomic::Ordering::Acquire)
                    }),
                    "/api/remote-control/devices" => json!({"devices":[]}),
                    _ => json!({}),
                };
                (200, "application/json", body.to_string())
            }
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |s| s.remote.snapshot_verified).await;
        click(&mut rt, "remote-control-previews-switch");
        pump(&mut rt, "save started", |_| {
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, _, _)| m == "PUT")
        })
        .await;
        rt.update(|s, _| s.remote.close());
        pump(&mut rt, "reopened", |s| s.remote.snapshot_verified).await;
        release.notify_one();
        pump(&mut rt, "preview save visible after reopening", |s| {
            s.remote
                .snapshot
                .as_ref()
                .is_some_and(|(status, _)| status.previews)
        })
        .await;
    });
}

#[test]
fn partial_stop_and_devices_failure_keep_status_recheck_and_stop_available() {
    platform::block_on(async {
        // (enabled, starts_on_launch, state, devices_ok)
        let state = Arc::new(Mutex::new((true, true, "connecting", false)));
        let state_srv = state.clone();
        let server = MockServer::start(move |method, path, _| {
            let mut s = state_srv.lock().unwrap();
            match (method, path) {
                ("GET", "/api/remote-control/status") => (
                    200,
                    "application/json",
                    json!({
                        "manageable": true,
                        "enabled": s.0,
                        "startsOnLaunch": s.1,
                        "state": s.2,
                        "pairedDevices": 0,
                        "directOrigins": ["https://192.168.1.42:9899", "https://10.0.0.9:9899"],
                    })
                    .to_string(),
                ),
                ("GET", "/api/remote-control/devices") => {
                    if s.3 {
                        (200, "application/json", json!({"devices": []}).to_string())
                    } else {
                        (
                            500,
                            "application/json",
                            json!({"error": "Device registry unavailable"}).to_string(),
                        )
                    }
                }
                ("DELETE", "/api/remote-control") => {
                    // Partial stop: tunnel stopped, but startsOnLaunch could not be cleared.
                    s.0 = false;
                    s.1 = true;
                    s.2 = "error";
                    s.3 = true;
                    (
                        503,
                        "application/json",
                        json!({"error": "Failed to clear launch persistence"}).to_string(),
                    )
                }
                ("GET", "/api/meta") => (
                    200,
                    "application/json",
                    json!({
                        "listeningMode": "local",
                        "localRequest": true,
                        "localUrl": "http://127.0.0.1:9898",
                        "addresses": []
                    })
                    .to_string(),
                ),
                ("GET", "/api/auth/status") => (
                    200,
                    "application/json",
                    json!({"authenticated": true, "username": "operator", "passwordUserProvided": true})
                        .to_string(),
                ),
                _ => (
                    404,
                    "application/json",
                    json!({"error": "not found"}).to_string(),
                ),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "devices-error-with-connecting-status", |h| {
            h.remote.flight.is_none() && h.remote.snapshot.is_some()
        })
        .await;

        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Connecting"));
        assert!(find_text(&tree, "Device registry unavailable"));
        assert!(rt.state.remote.recheck.is_some());
        assert!(find_text(
            &tree,
            "Create HTTPS pairing link · https://192.168.1.42:9899"
        ));
        assert_eq!(count_text(&tree, "Create HTTPS pairing link"), 1);

        // Partial Stop returns 503 and keeps the failed launch-setting write retryable.
        click(&mut rt, "remote-control-stop");
        pump(&mut rt, "partial-stop-refresh", |h| {
            h.remote.flight.is_none()
                && h.remote
                    .snapshot
                    .as_ref()
                    .is_some_and(|(s, _)| !s.enabled && s.starts_on_launch)
        })
        .await;
        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Failed to clear launch persistence"));
        assert!(rt.find("remote-control-stop").is_some());
        assert!(rt.find("remote-control-start").is_some());
    });
}

#[test]
fn connecting_poll_backs_off_on_errors_and_resets_on_verified_ok() {
    assert_eq!(connecting_poll_delay(0), Duration::from_secs(3));
    assert_eq!(connecting_poll_delay(1), Duration::from_secs(6));
    assert_eq!(connecting_poll_delay(2), Duration::from_secs(12));
    assert_eq!(connecting_poll_delay(3), Duration::from_secs(24));
    assert_eq!(connecting_poll_delay(4), Duration::from_secs(48));
    assert_eq!(connecting_poll_delay(9), Duration::from_secs(48));

    platform::block_on(async {
        let server = MockServer::start(|_, path, _| {
            if path == "/api/meta" {
                (
                    200,
                    "OK",
                    json!({"serverId": "srv-backoff", "apiContract": 1}).to_string(),
                )
            } else {
                (500, "Internal Server Error", "{}".into())
            }
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        backend.attest_server().await.unwrap();
        let mut prefs = Preferences::default();
        prefs.backend = Some(backend.clone());
        let wake: Waker = Arc::new(|| {});

        let mut remote = Remote::default();
        remote.owner = Some(backend.client_id.clone());
        remote.owner_server = backend.client.server_identity().map(str::to_owned);
        remote.owner_drop_gen = Some(backend.client.drop_generation());
        remote.owner_stream_drop_epoch = Some(backend.client.stream_drop_epoch());
        remote.owner_auth_gen = prefs
            .authority_handle()
            .load(std::sync::atomic::Ordering::SeqCst);
        let connecting_status = Status {
            enabled: true,
            starts_on_launch: true,
            state: TunnelState::Connecting,
            manageable: true,
            tunnel_manageable: None,
            disabled_by_administrator: false,
            previews: false,
            remote_url: None,
            error: None,
            paired_devices: 0,
            tunnel_pairing_id: None,
            direct_pairing_id: None,
            server_id: Some("srv-backoff".into()),
            direct_origins: Vec::new(),
        };
        remote.snapshot = Some((connecting_status.clone(), Some(Vec::new())));
        let stamp = Remote::current_stamp(&prefs, &backend);
        for expected in 1..=5 {
            let (tx, rx) = bounded(1);
            tx.try_send(Reply::Snapshot(Err(remote::Error::Transport), None))
                .unwrap();
            remote.flight = Some((stamp.clone(), None, rx));
            assert!(remote.poll(&prefs, &wake));
            assert_eq!(remote.consecutive_poll_errors, expected);
            assert!(remote.recheck.is_some());
            remote.recheck = None;
        }

        // Verified Ok resets consecutive_poll_errors back to 0.
        let (tx, rx) = bounded(1);
        tx.try_send(Reply::Snapshot(
            Ok(SnapshotRead {
                status: connecting_status,
                devices: Some(Vec::new()),
                devices_error: None,
                verified: true,
            }),
            None,
        ))
        .unwrap();
        remote.flight = Some((stamp, None, rx));
        assert!(remote.poll(&prefs, &wake));
        assert_eq!(remote.consecutive_poll_errors, 0);
        assert!(remote.recheck.is_some());
        remote.close();
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_reopened_remote_cancels_the_original_start() {
    platform::block_on(check_reopened_start(false));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_reopened_remote_does_not_cancel_under_changed_authority() {
    platform::block_on(check_reopened_start(true));
}

#[cfg(not(target_arch = "wasm32"))]
async fn check_reopened_start(change_authority: bool) {
    use crate::files::test_http::Http;

    fn start_id(header: &str) -> &str {
        header
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("x-codenomad-remote-start")
                    .then_some(value.trim())
            })
            .filter(|id| !id.is_empty())
            .expect("missing Start UUID")
    }

    let http = Http::new().await;
    let mut rt = new_runtime(&http.backend.base);
    let (send, writes) = bounded(2);
    let server = tokio::spawn(async move {
        let mut connecting = false;
        loop {
            let request = http.accept().await;
            if !request.header.starts_with("GET ") {
                connecting = request
                    .header
                    .starts_with("POST /api/remote-control/start ");
                if send.send(request).await.is_err() {
                    return;
                }
                continue;
            }
            let body = match request.header.split_whitespace().nth(1) {
                Some("/api/meta") => json!({"apiContract":1,"serverId":"home"}),
                Some("/api/remote-control/status") => json!({
                    "manageable":true, "enabled":connecting,
                    "state":if connecting { "connecting" } else { "stopped" }
                }),
                Some("/api/remote-control/devices") => json!({"devices":[]}),
                _ => json!({}),
            };
            let _ = request.try_reply(200, body).await;
        }
    });
    let backend = rt.state.shared.borrow().backend.clone().unwrap();
    backend.attest_server().await.unwrap();
    pump(&mut rt, "ready", |s| s.remote.snapshot_verified).await;
    click(&mut rt, "remote-control-start");
    pump(&mut rt, "start admitted", |_| !writes.is_empty()).await;
    let start = writes.try_recv().unwrap();
    assert!(start.header.starts_with("POST /api/remote-control/start "));
    rt.update(|s, _| s.remote.close());
    if change_authority {
        rt.state
            .shared
            .borrow()
            .authority_handle()
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    pump(&mut rt, "reopened", |s| s.remote.snapshot_verified).await;
    assert!(rt.a11y_json().contains("Connecting"));
    click(&mut rt, "remote-control-stop");
    if change_authority {
        pump(&mut rt, "stale cancellation blocked", |s| {
            s.remote.flight.is_none()
        })
        .await;
        assert!(writes.is_empty());
    } else {
        pump(&mut rt, "cancel while Start is pending", |_| {
            !writes.is_empty()
        })
        .await;
        let stop = writes.try_recv().unwrap();
        assert!(stop.header.starts_with("POST /api/remote-control/stop "));
        assert_eq!(start_id(&stop.header), start_id(&start.header));
        stop.reply(200, json!({"manageable":true, "state":"stopped"}))
            .await;
        pump(&mut rt, "stopped", |s| {
            s.remote
                .snapshot
                .as_ref()
                .is_some_and(|(status, _)| !status.enabled)
        })
        .await;
        assert!(rt.find("remote-control-start").is_some());
    }
    server.abort();
}
