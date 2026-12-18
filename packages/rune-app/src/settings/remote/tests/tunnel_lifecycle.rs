use super::*;
use serde_json::json;

#[test]
fn remote_control_shows_progress_and_can_refresh_and_cancel_a_pending_start() {
    platform::block_on(async {
        let starting = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server_starting = starting.clone();
        let stopped = Arc::new(tokio::sync::Notify::new());
        let devices_read = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server_devices_read = devices_read.clone();
        let release_devices = Arc::new(tokio::sync::Notify::new());
        let server_release_devices = release_devices.clone();
        let server = MockServer::start_async(move |method, path, _| {
            let starting = server_starting.clone();
            let stopped = stopped.clone();
            let devices_read = server_devices_read.clone();
            let release_devices = server_release_devices.clone();
            async move {
                use std::sync::atomic::Ordering::SeqCst;
                let (code, body) = match (method.as_str(), path.as_str()) {
                    ("POST", "/api/remote-control/start") => {
                        starting.store(true, SeqCst);
                        stopped.notified().await;
                        (502, json!({"error": "Remote Control was stopped"}))
                    }
                    ("POST", "/api/remote-control/stop") => {
                        assert!(starting.swap(false, SeqCst));
                        stopped.notify_one();
                        (200, json!({"manageable": true, "state": "stopped"}))
                    }
                    ("GET", "/api/remote-control/status") if starting.load(SeqCst) => (
                        200,
                        json!({
                            "manageable": true, "state": "connecting",
                            "enabled": true, "startsOnLaunch": true
                        }),
                    ),
                    ("GET", "/api/remote-control/status") => (
                        200,
                        json!({"manageable": true, "state": "stopped", "startsOnLaunch": true}),
                    ),
                    ("GET", "/api/remote-control/devices") => {
                        if starting.load(SeqCst) {
                            devices_read.store(true, SeqCst);
                            release_devices.notified().await;
                        }
                        (200, json!({"devices": []}))
                    }
                    _ => (404, json!({"error": "not found"})),
                };
                (code, "application/json", body.to_string())
            }
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |h| h.remote.snapshot_verified).await;
        assert!(rt.find("remote-control-stop").is_none());
        click(&mut rt, "remote-control-start");
        assert!(find_text(&rt.accessibility_json(), "Connecting\u{2026}"));
        assert!(rt.find("remote-control-stop").is_some());

        pump(&mut rt, "start admitted", |_| {
            starting.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        click(&mut rt, "remote-control-refresh");
        pump(&mut rt, "refresh while starting", |_| {
            devices_read.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        click(&mut rt, "remote-control-stop");
        pump(&mut rt, "stop while starting", |h| {
            h.remote
                .snapshot
                .as_ref()
                .is_some_and(|(s, _)| !s.enabled && !s.starts_on_launch)
        })
        .await;
        release_devices.notify_one();
        assert!(!find_text(
            &rt.accessibility_json(),
            "Remote Control was stopped"
        ));
        assert!(rt.find("remote-control-stop").is_none());
        let requests = server.log.lock().unwrap();
        assert_eq!(
            requests
                .iter()
                .filter(|(method, path, _)| method == "POST" && path == "/api/remote-control/stop")
                .count(),
            1
        );
    });
}

#[test]
fn remote_control_tunnel_start_previews_stop_and_devices_flow() {
    platform::block_on(async {
        let tunnel_url = "https://codenomad-test.opentunnel.xyz";
        let device_id = "11111111-2222-3333-4444-555555555555";
        let state = Arc::new(Mutex::new((false, false, true)));
        let state_srv = state.clone();
        let server = MockServer::start(move |method, path, body| {
            let mut s = state_srv.lock().unwrap();
            match (method, path) {
                ("GET", "/api/remote-control/status") => (
                    200,
                    "application/json",
                    json!({
                        "manageable": true,
                        "enabled": s.0,
                        "startsOnLaunch": s.0,
                        "previews": s.1,
                        "state": if s.0 { "connected" } else { "stopped" },
                        "pairedDevices": if s.2 { 1 } else { 0 },
                        "remoteUrl": s.0.then_some(tunnel_url),
                    })
                    .to_string(),
                ),
                ("GET", "/api/remote-control/devices") => {
                    let devices = if s.2 {
                        json!([{
                            "id": device_id,
                            "name": "iPhone · Safari",
                            "origin": null,
                            "lastSeenAt": "2026-11-25T10:00:00Z"
                        }])
                    } else {
                        json!([])
                    };
                    (200, "application/json", json!({"devices": devices}).to_string())
                }
                ("POST", "/api/remote-control/start") => {
                    s.0 = true;
                    (
                        200,
                        "application/json",
                        json!({
                            "status": {
                                "manageable": true,
                                "enabled": true,
                                "startsOnLaunch": true,
                                "previews": s.1,
                                "state": "connected",
                                "pairedDevices": 1,
                                "remoteUrl": tunnel_url,
                            },
                            "pairing": {
                                "url": format!("{tunnel_url}/remote-pair#abcdefghijklmnopqrstuv"),
                                "expiresAt": future_expiry(),
                            }
                        })
                        .to_string(),
                    )
                }
                ("PUT", "/api/remote-control/previews") => {
                    let v: Value = serde_json::from_str(body).unwrap();
                    s.1 = v["enabled"].as_bool().unwrap();
                    (
                        200,
                        "application/json",
                        json!({
                            "manageable": true,
                            "enabled": s.0,
                            "startsOnLaunch": s.0,
                            "previews": s.1,
                            "state": if s.0 { "connected" } else { "stopped" },
                            "pairedDevices": 1,
                            "remoteUrl": s.0.then_some(tunnel_url),
                        })
                        .to_string(),
                    )
                }
                ("DELETE", "/api/remote-control") => {
                    s.0 = false;
                    (
                        200,
                        "application/json",
                        json!({
                            "manageable": true,
                            "enabled": false,
                            "startsOnLaunch": false,
                            "previews": s.1,
                            "state": "stopped",
                            "pairedDevices": 1,
                        })
                        .to_string(),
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
                    json!({"authenticated": true, "username": "codenomad", "passwordUserProvided": false})
                        .to_string(),
                ),
                _ => (404, "application/json", json!({"error": "not found"}).to_string()),
            }
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "initial-load", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;

        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Remote Control is off"));
        assert!(find_text(&tree, "iPhone · Safari"));
        // Direct access disclosure stays collapsed when listeningMode == "local".
        assert!(rt.find("remote-listening-mode-switch").is_none());

        click(&mut rt, "remote-control-start");
        pump(&mut rt, "start-tunnel", |h| {
            h.remote.flight.is_none() && h.remote.snapshot.as_ref().is_some_and(|(s, _)| s.enabled)
        })
        .await;
        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Ready for remote connections"));
        assert!(find_text(
            &tree,
            "https://codenomad-test.opentunnel.xyz/remote-pair#"
        ));
        assert!(rt.find("remote-control-new-link").is_some());

        click(&mut rt, "remote-control-previews-switch");
        pump(&mut rt, "enable-previews", |h| {
            h.remote.flight.is_none() && h.remote.snapshot.as_ref().is_some_and(|(s, _)| s.previews)
        })
        .await;

        click(&mut rt, "remote-control-stop");
        pump(&mut rt, "stop-tunnel", |h| {
            h.remote.flight.is_none() && h.remote.snapshot.as_ref().is_some_and(|(s, _)| !s.enabled)
        })
        .await;
        assert!(rt.state.remote.pairing.is_none());
        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Remote Control is off"));
        assert!(find_text(&tree, "iPhone · Safari"));
    });
}

#[test]
fn audit_prefs_remote_status_receipts_accept_configured_https_aliases() {
    platform::block_on(async {
        const ID: &str = "11111111-2222-4333-8444-555555555555";
        let mut failures = Vec::new();
        for count in [1, 300, 600] {
            let origins: Vec<_> = (0..count)
                .map(|n| format!("https://alias-{n:03}.studio.example"))
                .collect();
            let server = MockServer::start(move |method, path, _| {
                let mut status = json!({
                    "manageable":true, "enabled":false, "state":"stopped",
                    "directOrigins":origins, "previews":method == "PUT"
                });
                let body = if path == "/api/remote-control/start" {
                    status["enabled"] = json!(true);
                    status["state"] = json!("connected");
                    status["remoteUrl"] = json!("https://tunnel.test");
                    status["tunnelPairingId"] = json!(ID);
                    json!({"status":status, "pairing":{
                        "id":ID, "expiresAt":future_expiry(),
                        "url":format!("https://tunnel.test/remote-pair#{}", "x".repeat(32))
                    }})
                } else {
                    status
                };
                (200, "application/json", body.to_string())
            })
            .await;
            let backend = Backend::unauthenticated(&server.base).unwrap();
            for (route, result) in [
                ("status", remote::status(&backend).await),
                ("stop", remote::stop(&backend).await),
                ("cancel_start", remote::cancel_start(&backend, ID).await),
                ("set_previews", remote::set_previews(&backend, true).await),
                ("start", remote::start(&backend, ID).await.map(|r| r.status)),
            ] {
                match result {
                    Ok(status) => assert_eq!(status.direct_origins.len(), count),
                    Err(error) => failures.push((count, route, error)),
                }
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    });
}

#[test]
fn audit_prefs_connected_tunnel_detects_autonomous_stop_while_open() {
    platform::block_on(async {
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let failed = stopped.clone();
        let server = MockServer::start(move |_, path, _| {
            let body = match path {
                "/api/remote-control/status"
                    if failed.load(std::sync::atomic::Ordering::Acquire) =>
                {
                    json!({"manageable":true, "enabled":false, "startsOnLaunch":true,
                        "state":"error", "error":"Tunnel disconnected"})
                }
                "/api/remote-control/status" => json!({
                    "manageable":true, "enabled":true, "startsOnLaunch":true,
                    "state":"connected", "remoteUrl":"https://tunnel.test"
                }),
                "/api/remote-control/devices" => json!({"devices":[]}),
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |s| s.remote.snapshot_verified).await;
        assert!(rt.find("remote-control-new-link").is_some());
        stopped.store(true, std::sync::atomic::Ordering::Release);
        // Advance only a recheck the panel actually scheduled.
        if let Some((_, timer)) = &mut rt.state.remote.recheck {
            let (tx, ready) = bounded(1);
            tx.try_send(()).unwrap();
            *timer = ready;
        }
        pump(&mut rt, "idle", |s| s.remote.flight.is_none()).await;
        assert!(
            rt.find("remote-control-start").is_some(),
            "requests: {:?}",
            server.log.lock().unwrap()
        );
        assert!(rt.a11y_json().contains("Tunnel disconnected"));
    });
}
