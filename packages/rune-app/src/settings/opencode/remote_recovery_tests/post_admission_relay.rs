use super::*;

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
