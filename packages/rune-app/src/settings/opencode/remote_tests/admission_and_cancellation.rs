use super::*;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tokio::net::TcpListener;

#[test]
fn shows_actionable_admission_states_and_recovers_on_retry() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = "b".repeat(43);
        let meta_replies = Arc::new(Mutex::new(VecDeque::from(vec![
            MockReply::json(503, json!({"error": "unreachable"})),
            MockReply::json(401, json!({"error": "auth"})),
        ])));
        let meta_srv = meta_replies.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let replies = meta_srv.clone();
                let proof = proof.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    let reply = match req.path.as_str() {
                        "/api/opencode/update" => MockReply::json(
                            200,
                            json!({"state": "ready", "serviceState": "ready", "currentVersion": "2.4.2"}),
                        ),
                        "/api/opencode/login-start" => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        // Once admitted, A's preference watcher reads the meta route again.
                        "/api/backends/a/api/meta" => {
                            replies.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(
                                    200,
                                    json!({"serverId": "server-a", "apiContract": 1}),
                                )
                                .with_proof(proof)
                            })
                        }
                        "/api/backends/b/api/meta" => {
                            MockReply::json(426, json!({"error": "refused"}))
                        }
                        "/api/backends/a/api/opencode/update" => MockReply::json(
                            200,
                            json!({"state": "ready", "serviceState": "ready", "currentVersion": "2.4.2", "daemonVersion": "2.4.1"}),
                        ),
                        "/api/backends/a/api/opencode/login-start" => {
                            MockReply::json(200, json!({"state": "on"}))
                        }
                        _ => MockReply::json(404, json!({})),
                    };
                    send_http_reply(&mut stream, reply).await;
                });
            }
        });

        let wake: rune::Waker = Arc::new(|| {});
        let backend = Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let prefs = seed_prefs(
            backend,
            true,
            json!([
                {"id": "a", "name": "Buildbox", "baseUrl": "http://buildbox.test"},
                {"id": "b", "name": "Oldbox", "baseUrl": "http://oldbox.test"}
            ]),
        );
        let mut rt = rune::Runtime::new(
            Harness {
                status: Status::default(),
                logging: logging::Logging::default(),
                shared: Rc::new(RefCell::new(prefs)),
                servers_support: ServersSupport::Usable,
                wake,
            },
            render_harness,
            (920.0, 900.0),
            rune::Env::new(false, 1.0),
        );

        pump_until(&mut rt, |h, _| h.status.value.is_some()).await;

        // 1. Unreachable (503) -> shows "Server unavailable" + Retry.
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        pump_until(&mut rt, |h, a11y| {
            h.status.remote.admission() == Some(remote::Admission::Unreachable)
                && a11y.to_string().contains("Server unavailable")
        })
        .await;
        assert!(rt.find("opencode-remote-retry").is_some());

        // 2. Retry -> Unauthorized (401) -> shows "Sign in to CodeNomad again" + Retry.
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, a11y| {
            h.status.remote.admission() == Some(remote::Admission::Unauthorized)
                && a11y.to_string().contains("Sign in to CodeNomad again")
        })
        .await;
        assert!(rt.find("opencode-remote-retry").is_some());

        // 3. Retry -> Compatible (200) -> loads remote OpenCode runtime!
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote_ready()
                && h.status.value.as_ref().and_then(|v| v.running.as_deref()) == Some("2.4.1")
        })
        .await;

        // 4. Switch to incompatible server "Oldbox" (426) -> Refused, NO Retry button!
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option2");
        pump_until(&mut rt, |h, a11y| {
            h.status.remote.admission() == Some(remote::Admission::Refused)
                && a11y.to_string().contains("Server incompatible")
        })
        .await;
        assert!(rt.find("opencode-remote-retry").is_none());
    });
}

#[test]
fn cancels_and_fences_in_flight_remote_reads_on_backend_switch_and_profile_removal() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof_a = "a".repeat(43);
        let proof_a_srv = proof_a.clone();
        let (hold_tx, hold_rx) = bounded::<()>(1);
        let (seen_remote_update_tx, seen_remote_update_rx) = bounded::<()>(1);
        let remote_update_cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancelled_srv = remote_update_cancelled.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let proof = proof_a_srv.clone();
                let hold_rx = hold_rx.clone();
                let seen_tx = seen_remote_update_tx.clone();
                let cancelled = cancelled_srv.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    match req.path.as_str() {
                        "/api/opencode/update" => {
                            send_http_reply(
                                &mut stream,
                                MockReply::json(
                                    200,
                                    json!({"state": "ready", "serviceState": "ready", "currentVersion": "2.4.2", "daemonVersion": "2.4.2"}),
                                ),
                            )
                            .await;
                        }
                        "/api/opencode/login-start" => {
                            send_http_reply(
                                &mut stream,
                                MockReply::json(200, json!({"state": "off"})),
                            )
                            .await;
                        }
                        "/api/backends/a/api/meta" => {
                            send_http_reply(
                                &mut stream,
                                MockReply::json(
                                    200,
                                    json!({"serverId": "server-a", "apiContract": 1}),
                                )
                                .with_proof(proof),
                            )
                            .await;
                        }
                        "/api/backends/a/api/opencode/update" => {
                            let _ = seen_tx.try_send(());
                            let mut byte = [0u8; 1];
                            let outcome = platform::reads::cancellable(&hold_rx, async {
                                let res = stream.read(&mut byte).await;
                                matches!(res, Ok(0) | Err(_))
                            })
                            .await;
                            if outcome == Some(true) {
                                cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
                            } else {
                                send_http_reply(
                                    &mut stream,
                                    MockReply::json(
                                        200,
                                        json!({"state": "ready", "serviceState": "ready", "currentVersion": "9.9.9-stale", "daemonVersion": "9.9.9-stale"}),
                                    ),
                                )
                                .await;
                            }
                        }
                        "/api/backends/a/api/opencode/login-start" => {
                            send_http_reply(
                                &mut stream,
                                MockReply::json(200, json!({"state": "on"})),
                            )
                            .await;
                        }
                        _ => {
                            send_http_reply(&mut stream, MockReply::json(404, json!({}))).await;
                        }
                    }
                });
            }
        });

        let wake: rune::Waker = Arc::new(|| {});
        let backend = Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let prefs = seed_prefs(
            backend,
            true,
            json!([{"id": "a", "name": "Buildbox", "baseUrl": "http://buildbox.test"}]),
        );
        let mut rt = rune::Runtime::new(
            Harness {
                status: Status::default(),
                logging: logging::Logging::default(),
                shared: Rc::new(RefCell::new(prefs)),
                servers_support: ServersSupport::Usable,
                wake,
            },
            render_harness,
            (920.0, 900.0),
            rune::Env::new(false, 1.0),
        );

        pump_until(&mut rt, |h, _| h.status.value.is_some()).await;

        // Switch to remote server A and wait until GET /api/backends/a/api/opencode/update is in flight.
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        let deadline = Instant::now() + Duration::from_secs(4);
        while seen_remote_update_rx.try_recv().is_err() {
            rt.update(|h, _| {
                let mut prefs = h.shared.borrow_mut();
                let _ = h
                    .status
                    .step_with_servers(&mut prefs, h.servers_support, &h.wake);
            });
            rt.frame(0.02);
            assert!(
                Instant::now() < deadline,
                "timed out waiting for remote update GET"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.state.status.flight.is_some());

        // Switch back to Local while the remote GET is still held!
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option0");

        // Wait for the in-flight remote HTTP socket to be cancelled cleanly.
        let cancel_deadline = Instant::now() + Duration::from_secs(3);
        while !remote_update_cancelled.load(std::sync::atomic::Ordering::SeqCst) {
            assert!(
                Instant::now() < cancel_deadline,
                "switching away from remote server must cancel in-flight remote GET"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = hold_tx.try_send(());

        // Local reloads its own status (2.4.2), never polluted by remote's stale 9.9.9-stale.
        pump_until(&mut rt, |h, _| {
            h.status.is_local()
                && h.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.4.2")
        })
        .await;
        assert_eq!(rt.state.status.remote.selected_id(), None);

        // Select remote server A again, then update its destination URL -> must re-admit!
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        assert_eq!(rt.state.status.remote.selected_id(), Some("a"));
        pump_until(&mut rt, |h, _| h.status.remote_ready()).await;
        let prev_gen = rt.state.status.remote.generation();
        rt.update(|h, _| {
            let mut prefs = h.shared.borrow_mut();
            prefs.apply_remote_servers_snapshot(json!({
                "remoteServers": [{"id": "a", "name": "Buildbox", "baseUrl": "https://buildbox2.test"}]
            }));
        });
        pump_until(&mut rt, |h, _| {
            h.status.remote.generation() > prev_gen && h.status.remote_ready()
        })
        .await;

        // Removing the selected server from saved remoteServers must immediately reset to Local!
        rt.update(|h, _| {
            let mut prefs = h.shared.borrow_mut();
            prefs.apply_remote_servers_snapshot(json!({ "remoteServers": [] }));
        });
        pump_until(&mut rt, |h, _| {
            h.status.is_local() && h.status.remote.selected_id().is_none()
        })
        .await;
        assert!(rt.find("opencode-server-trigger").is_none());
    });
}
