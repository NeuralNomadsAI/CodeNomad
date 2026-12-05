use super::{
    ServersSupport, Status, logging, platform,
    remote::Admission,
    remote_tests::{
        Harness, MockReply, RecordedRequest, click, pump_until, read_http_request, render_harness,
        seed_prefs, send_http_reply,
    },
};
use crate::{backend::Backend, settings::host_support::HostSupport};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::net::TcpListener;

fn remote_status_body(version: &str, can_upgrade: bool, can_restart: bool) -> Value {
    json!({
        "state": "ready",
        "serviceState": if can_restart { "restart_available" } else { "ready" },
        "currentVersion": version,
        "daemonVersion": if can_restart { "2.4.0" } else { version },
        "latestVersion": if can_upgrade { "2.5.0" } else { version },
        "minimumVersion": "2.2.3",
        "recommendedVersion": "2.4.2",
        "updateAvailable": can_upgrade,
        "canUpgrade": can_upgrade,
        "binaryPath": "/opt/remote/opencode",
        "canRestart": can_restart,
        "canReload": false
    })
}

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
        let admits_before = requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.path == "/api/backends/a/api/meta")
            .count();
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
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.path == "/api/backends/a/api/meta")
                .count(),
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

        // Start Local install pre-check (`local_opencode_offer` -> GET /api/meta).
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

#[test]
fn post_admission_401_403_and_426_transition_remote_state_and_retry_rebootstraps_fresh_proof() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();

        let proofs = [
            "a".repeat(43),
            "b".repeat(43),
            "c".repeat(43),
            "d".repeat(43),
            "e".repeat(43),
        ];
        let bootstrap_proofs = Arc::new(Mutex::new(VecDeque::from(proofs.clone())));
        let bootstrap_srv = bootstrap_proofs.clone();

        let recheck_replies = Arc::new(Mutex::new(VecDeque::from([
            // Sub-case A: explicit Check returns 401 Unauthorized
            MockReply::json(401, json!({"error": "unauthorized"})),
            // Sub-case E: explicit Check returns 426 Upgrade Required
            MockReply::json(426, json!({"error": "upgrade_required"})),
        ])));
        let recheck_srv = recheck_replies.clone();

        let service_replies = Arc::new(Mutex::new(VecDeque::from([
            // Sub-case B: Restart returns 403 Forbidden (stale relay proof)
            MockReply::json(403, json!({"error": "invalid_relay_proof"})),
        ])));
        let service_srv = service_replies.clone();

        let login_post_replies = Arc::new(Mutex::new(VecDeque::from([
            // Sub-case C: Login-start toggle returns 401 Unauthorized
            MockReply::json(401, json!({"error": "unauthorized"})),
        ])));
        let login_post_srv = login_post_replies.clone();

        let install_post_replies = Arc::new(Mutex::new(VecDeque::from([
            // Sub-case D: Install POST returns 403 Forbidden
            MockReply::json(403, json!({"error": "invalid_relay_proof"})),
        ])));
        let install_post_srv = install_post_replies.clone();

        let _server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let reqs = reqs_srv.clone();
                let bootstraps = bootstrap_srv.clone();
                let rechecks = recheck_srv.clone();
                let services = service_srv.clone();
                let login_posts = login_post_srv.clone();
                let install_posts = install_post_srv.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match (req.method.as_str(), req.path.as_str()) {
                        ("GET", "/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.1", false, false))
                        }
                        ("GET", "/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("GET", "/api/backends/a/api/meta") => {
                            let is_bootstrap = req.authority.as_deref() == Some("bootstrap");
                            let base = MockReply::json(
                                200,
                                json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                            );
                            if is_bootstrap {
                                let next_proof = bootstraps
                                    .lock()
                                    .unwrap()
                                    .pop_front()
                                    .expect("unexpected extra bootstrap");
                                base.with_proof(next_proof)
                            } else {
                                // `attest_server()` inside `opencode_offer` uses the pinned proof.
                                base
                            }
                        }
                        ("GET", "/api/backends/a/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.2", true, true))
                        }
                        ("GET", "/api/backends/a/api/opencode/update?recheck=1") => {
                            rechecks.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(200, remote_status_body("2.4.2", true, true))
                            })
                        }
                        ("POST", "/api/backends/a/api/opencode/service") => {
                            services.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(200, remote_status_body("2.4.2", true, true))
                            })
                        }
                        ("GET", "/api/backends/a/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("POST", "/api/backends/a/api/opencode/login-start") => login_posts
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| MockReply::json(200, json!({"state": "on"}))),
                        ("POST", "/api/backends/a/api/opencode/update") => install_posts
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| {
                                MockReply::json(200, json!({"success": true, "version": "2.5.0"}))
                            }),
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

        pump_until(&mut rt, |h, _| h.status.value.is_some()).await;
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.value.is_some()
                && h.status.login_start.has_status_off()
        })
        .await;

        // Sub-case A: post-admission 401 on explicit status Check -> Unauthorized -> Retry re-bootstraps proof_2.
        click(&mut rt, "opencode-check");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unauthorized) && h.status.value.is_none()
        })
        .await;
        assert!(rt.find("opencode-remote-retry").is_some());
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.value.is_some()
                && h.status.login_start.has_status_off()
        })
        .await;
        assert!(
            requests.lock().unwrap().iter().any(|r| {
                r.path == "/api/backends/a/api/opencode/update"
                    && r.authority.as_deref() == Some(proofs[1].as_str())
            }),
            "Retry after 401 must re-bootstrap and use the fresh proof"
        );

        // Sub-case B: post-admission 403 on service Restart -> Unreachable -> Retry re-bootstraps proof_3.
        click(&mut rt, "opencode-restart");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unreachable) && h.status.value.is_none()
        })
        .await;
        assert!(rt.find("opencode-remote-retry").is_some());
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.value.is_some()
                && h.status.login_start.has_status_off()
        })
        .await;
        assert!(
            requests.lock().unwrap().iter().any(|r| {
                r.path == "/api/backends/a/api/opencode/update"
                    && r.authority.as_deref() == Some(proofs[2].as_str())
            }),
            "Retry after 403 must re-bootstrap and use the fresh proof"
        );

        // Sub-case C: post-admission 401 on login-start toggle -> Unauthorized -> Retry re-bootstraps proof_4.
        click(&mut rt, "opencode-login-start-switch");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unauthorized) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.value.is_some()
                && h.status.login_start.has_status_off()
        })
        .await;
        assert!(
            requests.lock().unwrap().iter().any(|r| {
                r.path == "/api/backends/a/api/opencode/update"
                    && r.authority.as_deref() == Some(proofs[3].as_str())
            }),
            "Retry after login-start 401 must re-bootstrap and use the fresh proof"
        );

        // Sub-case D: post-admission 403 on install POST -> Unreachable -> Retry re-bootstraps proof_5.
        click(&mut rt, "opencode-install");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unreachable) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.value.is_some()
                && h.status.login_start.has_status_off()
        })
        .await;
        assert!(
            requests.lock().unwrap().iter().any(|r| {
                r.path == "/api/backends/a/api/opencode/update"
                    && r.authority.as_deref() == Some(proofs[4].as_str())
            }),
            "Retry after install 403 must re-bootstrap and use the fresh proof"
        );

        // Sub-case E: post-admission 426 on explicit status Check -> Refused (no Retry button).
        click(&mut rt, "opencode-check");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Refused) && h.status.value.is_none()
        })
        .await;
        assert!(
            rt.find("opencode-remote-retry").is_none(),
            "Refused remote backend must not offer Retry"
        );
    });
}

#[test]
fn post_admission_502_relay_unreachable_recovers_while_opencode_502_stays_compatible() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();

        let proofs = [
            "a".repeat(43),
            "b".repeat(43),
            "c".repeat(43),
            "d".repeat(43),
            "e".repeat(43),
        ];
        let bootstrap_proofs = Arc::new(Mutex::new(VecDeque::from(proofs.clone())));
        let bootstrap_srv = bootstrap_proofs.clone();

        // Non-bootstrap /api/backends/a/api/meta replies (used by opencode_offer -> attest_server):
        // 1st succeeds (for OpenCode-level 502 install), 2nd returns relay 502 unreachable, 3rd succeeds.
        let attest_replies = Arc::new(Mutex::new(VecDeque::from([
            MockReply::json(
                200,
                json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
            ),
            MockReply::json(502, json!({"error": "unreachable"})),
            MockReply::json(
                200,
                json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
            ),
        ])));
        let attest_srv = attest_replies.clone();

        let service_replies = Arc::new(Mutex::new(VecDeque::from([
            // OpenCode-level 502 must stay Compatible and show action error
            MockReply::json(502, json!({"error": "service_activation_failed"})),
            // Real host relay proof-revocation 502 must transition to Unreachable
            MockReply::json(502, json!({"error": "unreachable"})),
        ])));
        let service_srv = service_replies.clone();

        let install_replies = Arc::new(Mutex::new(VecDeque::from([
            // OpenCode-level 502 upgrade_failed must stay Compatible
            MockReply::json(502, json!({"success": false, "error": "upgrade_failed"})),
            // Real host relay 502 unreachable must transition to Unreachable
            MockReply::json(502, json!({"error": "unreachable"})),
        ])));
        let install_srv = install_replies.clone();

        let recheck_replies = Arc::new(Mutex::new(VecDeque::from([
            // Follow-up opencode_status(&backend, true) after OpenCode-level 502 upgrade_failed
            MockReply::json(200, remote_status_body("2.4.2", true, true)),
            // Explicit Check in Step 3 -> real host relay 502 unreachable
            MockReply::json(502, json!({"error": "unreachable"})),
        ])));
        let recheck_srv = recheck_replies.clone();

        let _server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let reqs = reqs_srv.clone();
                let bootstraps = bootstrap_srv.clone();
                let attests = attest_srv.clone();
                let services = service_srv.clone();
                let installs = install_srv.clone();
                let rechecks = recheck_srv.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match (req.method.as_str(), req.path.as_str()) {
                        ("GET", "/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.1", false, false))
                        }
                        ("GET", "/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("GET", "/api/backends/a/api/meta") => {
                            if req.authority.as_deref() == Some("bootstrap") {
                                let p = bootstraps.lock().unwrap().pop_front().unwrap();
                                MockReply::json(
                                    200,
                                    json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                                )
                                .with_proof(p)
                            } else {
                                attests.lock().unwrap().pop_front().unwrap_or_else(|| {
                                    MockReply::json(
                                        200,
                                        json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                                    )
                                })
                            }
                        }
                        ("GET", "/api/backends/a/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.2", true, true))
                        }
                        ("GET", "/api/backends/a/api/opencode/update?recheck=1") => {
                            rechecks.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(200, remote_status_body("2.4.2", true, true))
                            })
                        }
                        ("POST", "/api/backends/a/api/opencode/service") => {
                            services.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(200, remote_status_body("2.4.2", true, true))
                            })
                        }
                        ("POST", "/api/backends/a/api/opencode/update") => {
                            installs.lock().unwrap().pop_front().unwrap_or_else(|| {
                                MockReply::json(200, json!({"success": true, "version": "2.5.0"}))
                            })
                        }
                        ("GET", "/api/backends/a/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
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

        pump_until(&mut rt, |h, _| h.status.value.is_some()).await;
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.extras.is_some()
        })
        .await;

        // 1. OpenCode-level 502 service_activation_failed keeps Admission::Compatible.
        click(&mut rt, "opencode-restart");
        pump_until(&mut rt, |h, _| {
            h.status.action_error && h.status.service_flight.is_none() && h.status.flight.is_none()
        })
        .await;
        assert_eq!(
            rt.state.status.remote.admission(),
            Some(Admission::Compatible)
        );

        // 2. OpenCode-level 502 upgrade_failed keeps Admission::Compatible.
        click(&mut rt, "opencode-install");
        pump_until(&mut rt, |h, _| {
            let prefs = h.shared.borrow();
            let active = h.status.active_backend(&prefs);
            h.status.remote.install().error(active).is_some()
                && !h.status.remote.install().busy()
                && h.status.flight.is_none()
                && h.status.extras.is_some()
        })
        .await;
        assert_eq!(
            rt.state.status.remote.admission(),
            Some(Admission::Compatible)
        );

        // 3. Real relay 502 unreachable on status Check -> Unreachable -> Retry bootstraps proof_2.
        click(&mut rt, "opencode-check");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unreachable) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.extras.is_some()
        })
        .await;
        assert!(requests.lock().unwrap().iter().any(|r| {
            r.path == "/api/backends/a/api/opencode/update"
                && r.authority.as_deref() == Some(proofs[1].as_str())
        }));

        // 4. Real relay 502 unreachable during opencode_offer/attest_server -> Unreachable -> Retry proof_3.
        click(&mut rt, "opencode-install");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unreachable) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.extras.is_some()
        })
        .await;
        assert!(requests.lock().unwrap().iter().any(|r| {
            r.path == "/api/backends/a/api/opencode/update"
                && r.authority.as_deref() == Some(proofs[2].as_str())
        }));

        // 5. Real relay 502 unreachable on service Restart -> Unreachable -> Retry proof_4.
        click(&mut rt, "opencode-restart");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unreachable) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.extras.is_some()
        })
        .await;
        assert!(requests.lock().unwrap().iter().any(|r| {
            r.path == "/api/backends/a/api/opencode/update"
                && r.authority.as_deref() == Some(proofs[3].as_str())
        }));

        // 6. Real relay 502 unreachable on install POST -> Unreachable -> Retry proof_5.
        click(&mut rt, "opencode-install");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unreachable) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.flight.is_none()
                && h.status.extras.is_some()
        })
        .await;
        assert!(requests.lock().unwrap().iter().any(|r| {
            r.path == "/api/backends/a/api/opencode/update"
                && r.authority.as_deref() == Some(proofs[4].as_str())
        }));
    });
}

#[test]
fn login_start_401_human_required_preserves_remote_admission_while_401_auth_revokes_it() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();

        let proofs = ["a".repeat(43), "b".repeat(43)];
        let bootstrap_proofs = Arc::new(Mutex::new(VecDeque::from(proofs.clone())));
        let bootstrap_srv = bootstrap_proofs.clone();

        let login_post_replies = Arc::new(Mutex::new(VecDeque::from([
            // 1. Local opencode-login-start.ts human-session error must stay Compatible
            MockReply::json(401, json!({"error": "login-start-human-required"})),
            // 2. Remote auth failure must transition to Admission::Unauthorized
            MockReply::json(401, json!({"error": "auth"})),
        ])));
        let login_post_srv = login_post_replies.clone();

        let _server = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let reqs = reqs_srv.clone();
                let bootstraps = bootstrap_srv.clone();
                let login_posts = login_post_srv.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match (req.method.as_str(), req.path.as_str()) {
                        ("GET", "/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.1", false, false))
                        }
                        ("GET", "/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("GET", "/api/backends/a/api/meta") => {
                            let p = bootstraps.lock().unwrap().pop_front().unwrap();
                            MockReply::json(
                                200,
                                json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                            )
                            .with_proof(p)
                        }
                        ("GET", "/api/backends/a/api/opencode/update") => {
                            MockReply::json(200, remote_status_body("2.4.2", false, false))
                        }
                        ("GET", "/api/backends/a/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("POST", "/api/backends/a/api/opencode/login-start") => login_posts
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| MockReply::json(200, json!({"state": "on"}))),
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

        pump_until(&mut rt, |h, _| h.status.value.is_some()).await;
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.login_start.has_status_off()
        })
        .await;

        // 1. 401 {"error":"login-start-human-required"} keeps Compatible and surfaces card error.
        click(&mut rt, "opencode-login-start-switch");
        pump_until(&mut rt, |h, _| {
            h.status.login_start.has_status_off()
                && h.status.remote.admission() == Some(Admission::Compatible)
                && requests
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| {
                        r.method == "GET" && r.path == "/api/backends/a/api/opencode/login-start"
                    })
                    .count()
                    >= 2
        })
        .await;
        assert!(
            rt.find("opencode-login-start-error").is_some(),
            "login-start-human-required must surface local login-start error without tearing down admission"
        );
        assert_eq!(
            rt.state.status.remote.admission(),
            Some(Admission::Compatible)
        );
        assert_eq!(
            requests
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.path == "/api/backends/a/api/meta")
                .count(),
            1
        );

        // 2. 401 {"error":"auth"} transitions to Admission::Unauthorized, and Retry re-bootstraps.
        click(&mut rt, "opencode-login-start-switch");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Unauthorized) && h.status.value.is_none()
        })
        .await;
        click(&mut rt, "opencode-remote-retry");
        pump_until(&mut rt, |h, _| {
            h.status.remote.admission() == Some(Admission::Compatible)
                && h.status.login_start.has_status_off()
        })
        .await;
        assert!(requests.lock().unwrap().iter().any(|r| {
            r.path == "/api/backends/a/api/opencode/update"
                && r.authority.as_deref() == Some(proofs[1].as_str())
        }));
    });
}
