use super::*;
use crate::settings::host_support::HostSupport;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

fn local_upgrade_body() -> Value {
    json!({
        "state": "ready",
        "serviceState": "ready",
        "currentVersion": "2.3.0",
        "daemonVersion": "2.3.0",
        "latestVersion": "2.4.2",
        "minimumVersion": "2.2.3",
        "recommendedVersion": "2.4.2",
        "updateAvailable": true,
        "canUpgrade": true,
        "binaryPath": "/usr/local/bin/opencode",
        "canRestart": false,
        "canReload": false
    })
}

fn support_from_host(
    host_support: &HostSupport,
    prefs: &crate::settings::Preferences,
) -> ServersSupport {
    if !prefs.multi_backend() {
        ServersSupport::Unsupported
    } else if host_support.servers_usable(prefs) {
        ServersSupport::Usable
    } else if host_support.servers_unsupported(prefs) {
        ServersSupport::Unsupported
    } else {
        ServersSupport::Pending
    }
}

#[test]
fn preserves_selected_remote_across_host_support_reprobe_and_transport_loss() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();
        let meta_replies = Arc::new(Mutex::new(VecDeque::from([
            // 1. Initial HostSupport::poll -> serversUsable: true
            MockReply::json(
                200,
                json!({"serverId": "host-1", "localRequest": true, "serversUsable": true}),
            ),
            // 2. Held re-probe while selected remote stays Compatible
            MockReply::json(
                200,
                json!({"serverId": "host-1", "localRequest": true, "serversUsable": true}),
            ),
            // 3. Reconnect re-probe after transport_lost clears -> serversUsable: true
            MockReply::json(
                200,
                json!({"serverId": "host-1", "localRequest": true, "serversUsable": true}),
            ),
            // 4. Positive serversUsable: false -> resets back to Local
            MockReply::json(
                200,
                json!({"serverId": "host-1", "localRequest": true, "serversUsable": false}),
            ),
        ])));
        let meta_srv = meta_replies.clone();
        let hold_second_meta = Arc::new(AtomicBool::new(true));
        let hold_srv = hold_second_meta.clone();
        let (second_meta_seen_tx, second_meta_seen_rx) = codenomad_client::bounded::<()>(1);
        let (release_meta_tx, release_meta_rx) = codenomad_client::bounded::<()>(1);
        let meta_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let meta_count_srv = meta_count.clone();
        let proof_a = "a".repeat(43);

        let _server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let reqs = reqs_srv.clone();
                let metas = meta_srv.clone();
                let hold = hold_srv.clone();
                let seen_tx = second_meta_seen_tx.clone();
                let release_rx = release_meta_rx.clone();
                let count = meta_count_srv.clone();
                let proof = proof_a.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match (req.method.as_str(), req.path.as_str()) {
                        ("GET", "/api/meta") => {
                            let idx = count.fetch_add(1, Ordering::SeqCst);
                            if idx == 1 && hold.load(Ordering::SeqCst) {
                                let _ = seen_tx.try_send(());
                                let _ = release_rx.recv().await;
                            }
                            metas.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(
                                    200,
                                    json!({"serverId": "host-1", "localRequest": true, "serversUsable": true}),
                                )
                            })
                        }
                        ("GET", "/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.1", false, false))
                        }
                        ("GET", "/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("GET", "/api/backends/a/api/meta") => MockReply::json(
                            200,
                            json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                        )
                        .with_proof(proof),
                        ("GET", "/api/backends/a/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.9", false, false))
                        }
                        ("GET", "/api/backends/a/api/opencode/login-start") => {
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
            json!([{"id": "a", "name": "Buildbox", "baseUrl": "http://buildbox.test"}]),
        );
        let mut host_support = HostSupport::default();
        let mut rt = rune::Runtime::new(
            Harness {
                status: Status::default(),
                logging: logging::Logging::default(),
                shared: Rc::new(RefCell::new(prefs)),
                servers_support: ServersSupport::Pending,
                wake: wake.clone(),
            },
            render_harness,
            (920.0, 900.0),
            rune::Env::new(false, 1.0),
        );

        let pump_host = |rt: &mut rune::Runtime<Harness>, hs: &mut HostSupport| {
            rt.update(|h, _| {
                let mut prefs = h.shared.borrow_mut();
                let _ = hs.poll(&prefs, &h.wake, true);
                h.servers_support = support_from_host(hs, &prefs);
                let _ = h
                    .status
                    .step_with_servers(&mut prefs, h.servers_support, &h.wake);
            });
            rt.frame(0.02);
        };

        // 1. Wait for initial HostSupport::poll to load serversUsable: true and Local status to settle.
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            pump_host(&mut rt, &mut host_support);
            if rt.state.servers_support == ServersSupport::Usable
                && rt.state.status.value.is_some()
                && rt.find("opencode-server-trigger").is_some()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "initial HostSupport load timed out"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // 2. Select Remote server "a" and wait for Compatible + status load.
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            pump_host(&mut rt, &mut host_support);
            if rt.state.status.remote.selected_id() == Some("a")
                && rt.state.status.remote.admission() == Some(Admission::Compatible)
                && rt
                    .state
                    .status
                    .value
                    .as_ref()
                    .and_then(|v| v.current.as_deref())
                    == Some("2.4.9")
            {
                break;
            }
            assert!(Instant::now() < deadline, "remote admission timed out");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // 3. Trigger a HostSupport re-probe (stamp bump while GET /api/meta is held in flight).
        rt.state
            .shared
            .borrow()
            .authority_handle()
            .fetch_add(1, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(4);
        while second_meta_seen_rx.try_recv().is_err() {
            pump_host(&mut rt, &mut host_support);
            assert!(
                Instant::now() < deadline,
                "HostSupport re-probe did not fire"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // HostSupport is now transiently re-probing (servers_usable == false, Pending).
        assert!(!host_support.servers_usable(&rt.state.shared.borrow()));
        assert_eq!(rt.state.servers_support, ServersSupport::Pending);
        assert_eq!(
            rt.state.status.remote.selected_id(),
            Some("a"),
            "passive HostSupport re-probe must not kick user back to Local"
        );
        assert_eq!(
            rt.state.status.remote.admission(),
            Some(Admission::Compatible),
            "healthy remote backend must stay Compatible during passive HostSupport re-probe"
        );
        assert!(
            rt.find("opencode-server-trigger").is_some(),
            "Server selector must stay visible during passive HostSupport re-probe"
        );

        // Release held re-probe and verify it settles cleanly without re-admitting.
        let admits = || {
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| {
                    r.path == "/api/backends/a/api/meta"
                        && r.authority.as_deref() == Some("bootstrap")
                })
                .count()
        };
        let admits_before = admits();
        hold_second_meta.store(false, Ordering::SeqCst);
        let _ = release_meta_tx.try_send(());
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            pump_host(&mut rt, &mut host_support);
            if rt.state.servers_support == ServersSupport::Usable {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "HostSupport re-probe did not complete"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(rt.state.status.remote.selected_id(), Some("a"));
        assert_eq!(
            admits(),
            admits_before,
            "passive HostSupport re-probe must not trigger redundant remote admission"
        );

        // 4. Simulate transient host transport loss -> HostSupport resets, servers_usable is false.
        rt.state.shared.borrow_mut().mark_transport_lost();
        pump_host(&mut rt, &mut host_support);
        assert!(!host_support.servers_usable(&rt.state.shared.borrow()));
        assert_eq!(rt.state.servers_support, ServersSupport::Pending);
        assert_eq!(
            rt.state.status.remote.selected_id(),
            Some("a"),
            "transient host transport loss must keep Remote selected"
        );
        assert_eq!(
            rt.state.status.remote.admission(),
            Some(Admission::Unreachable),
            "transient host transport loss must surface Unreachable for the selected remote"
        );
        assert!(rt.find("opencode-server-trigger").is_some());
        assert!(rt.find("opencode-remote-status").is_some());

        // 5. Host reconnects -> HostSupport re-probes and Remote re-admits cleanly.
        rt.state.shared.borrow_mut().clear_transport_lost_for_test();
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            pump_host(&mut rt, &mut host_support);
            if rt.state.servers_support == ServersSupport::Usable
                && rt.state.status.remote.admission() == Some(Admission::Compatible)
                && rt
                    .state
                    .status
                    .value
                    .as_ref()
                    .and_then(|v| v.current.as_deref())
                    == Some("2.4.9")
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "remote recovery after reconnect timed out"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // 6. Positive serversUsable: false from HostSupport MUST reset back to Local and hide selector.
        rt.state
            .shared
            .borrow()
            .authority_handle()
            .fetch_add(1, Ordering::SeqCst);
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            pump_host(&mut rt, &mut host_support);
            if rt.state.servers_support == ServersSupport::Unsupported && rt.state.status.is_local()
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "positive servers_unsupported did not reset to Local"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.find("opencode-server-trigger").is_none());
    });
}

#[test]
fn switching_to_remote_cancels_inflight_local_install_check_so_returning_never_posts_update() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();
        let (meta_seen_tx, meta_seen_rx) = codenomad_client::bounded::<()>(1);
        let (release_meta_tx, release_meta_rx) = codenomad_client::bounded::<()>(1);
        let proof_a = "a".repeat(43);

        let _server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let reqs = reqs_srv.clone();
                let seen_tx = meta_seen_tx.clone();
                let release_rx = release_meta_rx.clone();
                let proof = proof_a.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match (req.method.as_str(), req.path.as_str()) {
                        ("GET", "/api/meta") => {
                            let _ = seen_tx.try_send(());
                            let _ = release_rx.recv().await;
                            MockReply::json(
                                200,
                                json!({"serverId": "host-1", "localRequest": true}),
                            )
                        }
                        ("GET", "/api/opencode/update") => {
                            MockReply::json(200, local_upgrade_body())
                        }
                        ("POST", "/api/opencode/update") => {
                            MockReply::json(200, json!({"success": true, "version": "2.4.2"}))
                        }
                        ("GET", "/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("GET", "/api/backends/a/api/meta") => MockReply::json(
                            200,
                            json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                        )
                        .with_proof(proof),
                        ("GET", "/api/backends/a/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.9", false, false))
                        }
                        ("GET", "/api/backends/a/api/opencode/login-start") => {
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

        // Wait for Local upgrade offer to load.
        pump_until(&mut rt, |h, _| {
            h.status.value.as_ref().is_some_and(|v| v.can_upgrade)
        })
        .await;
        assert!(rt.find("opencode-install").is_some());

        // Start Local install pre-check (`opencode_offer` -> GET /api/meta).
        click(&mut rt, "opencode-install");
        assert!(rt.state.shared.borrow().opencode_install.busy());
        let deadline = Instant::now() + Duration::from_secs(4);
        while meta_seen_rx.try_recv().is_err() {
            assert!(
                Instant::now() < deadline,
                "local install pre-check did not start"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        // Switch Server selector to Remote server "a" while the Local pre-check is still in flight.
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        assert!(
            !rt.state.shared.borrow().opencode_install.busy(),
            "switching away from Local must cancel in-flight local install pre-check"
        );

        // Release the held /api/meta response and let Remote load cleanly.
        let _ = release_meta_tx.try_send(());
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.4.9")
        })
        .await;

        // Switch back to Local and wait for Local status to reload.
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option0");
        pump_until(&mut rt, |h, _| {
            h.status.is_local()
                && h.status.flight.is_none()
                && h.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.3.0")
        })
        .await;

        // Give any stray task a moment and assert ZERO POST /api/opencode/update happened.
        tokio::time::sleep(Duration::from_millis(50)).await;
        pump_until(&mut rt, |h, _| {
            h.status.is_local() && h.status.flight.is_none()
        })
        .await;
        let post_count = requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.method == "POST" && r.path == "/api/opencode/update")
            .count();
        assert_eq!(
            post_count, 0,
            "cancelled local pre-check must never fire POST /api/opencode/update after returning to Local"
        );
    });
}
