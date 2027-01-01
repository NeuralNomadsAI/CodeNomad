use super::*;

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
            (920.0, 1400.0),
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
                            let meta = MockReply::json(
                                200,
                                json!({"serverId": "remote-a", "apiContract": 1, "capabilities": []}),
                            );
                            if req.authority.as_deref() == Some("bootstrap") {
                                meta.with_proof(bootstraps.lock().unwrap().pop_front().unwrap())
                            } else {
                                meta
                            }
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
            (920.0, 1400.0),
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
                .filter(|r| {
                    r.path == "/api/backends/a/api/meta"
                        && r.authority.as_deref() == Some("bootstrap")
                })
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
