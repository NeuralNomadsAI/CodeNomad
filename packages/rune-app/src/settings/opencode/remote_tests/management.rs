use super::*;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;

#[test]
fn hides_server_selector_when_disabled_or_no_remotes_and_never_probes_unselected_remotes() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let reqs = reqs_srv.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match req.path.as_str() {
                        "/api/opencode/update" => MockReply::json(
                            200,
                            json!({
                                "state": "ready",
                                "serviceState": "ready",
                                "currentVersion": "2.4.2",
                                "daemonVersion": "2.4.2",
                                "minimumVersion": "2.4.2",
                                "recommendedVersion": "2.4.2",
                                "canRestart": true,
                                "canReload": true
                            }),
                        ),
                        "/api/opencode/login-start" => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        _ => MockReply::json(404, json!({"error": "not_found"})),
                    };
                    send_http_reply(&mut stream, reply).await;
                });
            }
        });

        let wake: rune::Waker = Arc::new(|| {});

        // Case 1: no saved remote servers -> no Server selector.
        let backend = Backend::connect(&format!("http://{addr}"), "")
            .await
            .unwrap();
        let prefs = seed_prefs(backend, true, json!([]));
        let mut rt = rune::Runtime::new(
            Harness {
                status: Status::default(),
                logging: logging::Logging::default(),
                shared: Rc::new(RefCell::new(prefs)),
                servers_support: ServersSupport::Usable,
                wake: wake.clone(),
            },
            render_harness,
            (920.0, 900.0),
            rune::Env::new(false, 1.0),
        );
        pump_until(&mut rt, |h, _| h.status.value.is_some() && !h.status.failed).await;
        assert!(rt.find("opencode-server-trigger").is_none());
        assert!(rt.find("opencode-logs-open").is_some());

        // Case 2: saved remote servers exist, but servers_usable is false -> no Server selector.
        rt.update(|h, _| {
            let mut prefs = h.shared.borrow_mut();
            prefs.apply_remote_servers_snapshot(json!({
                "remoteServers": [{
                    "id": "a",
                    "name": "Buildbox",
                    "baseUrl": "http://buildbox.test",
                    "skipTlsVerify": false
                }]
            }));
            h.servers_support = ServersSupport::Unsupported;
        });
        rt.frame(0.02);
        assert!(rt.find("opencode-server-trigger").is_none());

        // Case 3: servers_usable is true -> Server selector appears, host-only controls stay
        // visible, and NO requests are sent to /api/backends/a!
        rt.update(|h, _| h.servers_support = ServersSupport::Usable);
        rt.frame(0.02);
        assert!(rt.find("opencode-server-trigger").is_some());
        assert!(rt.find("opencode-logs-open").is_some());
        assert!(rt.find("opencode-log-level-trigger").is_some());
        assert!(
            !requests
                .lock()
                .unwrap()
                .iter()
                .any(|r| r.path.starts_with("/api/backends/")),
            "observing saved servers must never probe them"
        );
    });
}

#[test]
fn manages_remote_opencode_runtime_service_update_legacy_and_login_start_on_selection() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<RecordedRequest>::new()));
        let reqs_srv = requests.clone();
        let proof = "r".repeat(43);
        let proof_srv = proof.clone();

        #[derive(Default)]
        struct ServerState {
            remote_daemon: String,
            remote_service_state: String,
            remote_login_start: String,
            remote_legacy: bool,
        }
        let srv_state = Arc::new(Mutex::new(ServerState {
            remote_daemon: "2.4.1".into(),
            remote_service_state: "restart_available".into(),
            remote_login_start: "on".into(),
            remote_legacy: true,
        }));
        let srv_state_ref = srv_state.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let reqs = reqs_srv.clone();
                let proof = proof_srv.clone();
                let state = srv_state_ref.clone();
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    reqs.lock().unwrap().push(req.clone());
                    let reply = match (req.method.as_str(), req.path.as_str()) {
                        ("GET", "/api/opencode/update") => MockReply::json(
                            200,
                            json!({
                                "state": "ready",
                                "serviceState": "ready",
                                "currentVersion": "2.4.2",
                                "daemonVersion": "2.4.2",
                                "minimumVersion": "2.4.2",
                                "recommendedVersion": "2.4.2",
                                "canRestart": true,
                                "canReload": true
                            }),
                        ),
                        ("GET", "/api/opencode/login-start") => {
                            MockReply::json(200, json!({"state": "off"}))
                        }
                        ("GET", "/api/backends/a/api/meta") => {
                            let ok_auth = req.authority.as_deref() == Some("bootstrap")
                                || req.authority.as_deref() == Some(proof.as_str());
                            assert!(ok_auth, "missing relay authority on remote meta");
                            assert!(
                                req.origin
                                    .as_deref()
                                    .is_some_and(|o| o.starts_with("http://127.0.0.1:")),
                                "missing loopback Origin on remote meta: {:?}",
                                req.origin
                            );
                            MockReply::json(
                                200,
                                json!({
                                    "serverId": "server-a",
                                    "apiContract": 1,
                                    "capabilities": ["opencode-admin"]
                                }),
                            )
                            .with_proof(proof)
                        }
                        ("GET", "/api/backends/a/api/opencode/update")
                        | ("GET", "/api/backends/a/api/opencode/update?recheck=1") => {
                            assert_eq!(req.authority.as_deref(), Some(proof.as_str()));
                            let st = state.lock().unwrap();
                            if st.remote_legacy {
                                MockReply::json(
                                    200,
                                    json!({
                                        "state": "ready",
                                        "serviceState": st.remote_service_state,
                                        "currentVersion": "1.15.1",
                                        "daemonVersion": st.remote_daemon,
                                        "minimumVersion": "2.4.2",
                                        "recommendedVersion": "2.4.2",
                                        "latestVersion": "2.4.2",
                                        "updateAvailable": true,
                                        "canUpgrade": true,
                                        "canRestart": true,
                                        "canReload": true,
                                        "binaryPath": "/usr/local/bin/opencode",
                                        "legacyReplacement": {
                                            "path": "/usr/local/bin/opencode",
                                            "version": "1.15.1"
                                        }
                                    }),
                                )
                            } else {
                                MockReply::json(
                                    200,
                                    json!({
                                        "state": "ready",
                                        "serviceState": st.remote_service_state,
                                        "currentVersion": "2.4.2",
                                        "daemonVersion": st.remote_daemon,
                                        "minimumVersion": "2.4.2",
                                        "recommendedVersion": "2.4.2",
                                        "updateAvailable": false,
                                        "canUpgrade": false,
                                        "canRestart": true,
                                        "canReload": true,
                                        "binaryPath": "/usr/local/bin/opencode"
                                    }),
                                )
                            }
                        }
                        ("POST", "/api/backends/a/api/opencode/update") => {
                            assert_eq!(req.authority.as_deref(), Some(proof.as_str()));
                            assert_eq!(
                                req.body,
                                json!({"replaceLegacy":{"path":"/usr/local/bin/opencode","version":"1.15.1"}})
                            );
                            state.lock().unwrap().remote_legacy = false;
                            MockReply::json(200, json!({"success": true, "version": "2.4.2"}))
                        }
                        ("POST", "/api/backends/a/api/opencode/service") => {
                            assert_eq!(req.authority.as_deref(), Some(proof.as_str()));
                            if req.body["restart"] == true {
                                let mut st = state.lock().unwrap();
                                st.remote_daemon = "2.4.2".into();
                                st.remote_service_state = "ready".into();
                            }
                            let st = state.lock().unwrap();
                            MockReply::json(
                                200,
                                json!({
                                    "state": "ready",
                                    "serviceState": st.remote_service_state,
                                    "currentVersion": "2.4.2",
                                    "daemonVersion": st.remote_daemon,
                                    "minimumVersion": "2.4.2",
                                    "recommendedVersion": "2.4.2",
                                    "canRestart": true,
                                    "canReload": true
                                }),
                            )
                        }
                        ("GET", "/api/backends/a/api/opencode/logs") => {
                            assert_eq!(req.authority.as_deref(), Some(proof.as_str()));
                            MockReply::json(
                                200,
                                json!({"path": "/logs/opencode.log", "text": "remote log line\n", "truncated": false}),
                            )
                        }
                        ("GET", "/api/backends/a/api/opencode/login-start") => {
                            assert_eq!(req.authority.as_deref(), Some(proof.as_str()));
                            let st = state.lock().unwrap();
                            MockReply::json(200, json!({"state": st.remote_login_start}))
                        }
                        ("POST", "/api/backends/a/api/opencode/login-start") => {
                            assert_eq!(req.authority.as_deref(), Some(proof.as_str()));
                            let next = if req.body["enabled"] == true {
                                "on"
                            } else {
                                "off"
                            };
                            state.lock().unwrap().remote_login_start = next.into();
                            MockReply::json(200, json!({"state": next}))
                        }
                        _ => MockReply::json(404, json!({"error": "not_found"})),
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
            json!([{
                "id": "a",
                "name": "Buildbox",
                "baseUrl": "http://buildbox.test",
                "skipTlsVerify": false
            }]),
        );
        let mut rt = rune::Runtime::new(
            Harness {
                status: Status::default(),
                logging: logging::Logging::default(),
                shared: Rc::new(RefCell::new(prefs)),
                servers_support: ServersSupport::Usable,
                wake: wake.clone(),
            },
            render_harness,
            (920.0, 1600.0),
            rune::Env::new(false, 1.0),
        );

        // Wait for local status to load.
        pump_until(&mut rt, |h, _| {
            h.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.4.2")
        })
        .await;
        assert!(rt.find("opencode-logs-open").is_some());
        assert!(rt.find("opencode-log-level-trigger").is_some());

        // Select remote server "Buildbox" (option1).
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option1");

        // Wait for remote admission, status, and login-start to load.
        pump_until(&mut rt, |h, a11y| {
            !h.status.is_local()
                && h.status.remote_ready()
                && h.status.value.as_ref().and_then(|v| v.running.as_deref()) == Some("2.4.1")
                && a11y.to_string().contains("2.4.1")
        })
        .await;

        // The log level and the executable are the saved server's own.
        assert!(rt.find("opencode-log-level-trigger").is_some());
        assert!(rt.find("opencode-binary-other").is_some());
        // Remote updates must NEVER trigger local desktop update announcement!
        assert!(rt.state.shared.borrow().announced_update.is_none());

        let before_actions = requests.lock().unwrap().len();

        // 1. Explicit Check on remote.
        click(&mut rt, "opencode-check");
        pump_until(&mut rt, |h, _| h.status.feedback == Some(Feedback::Checked)).await;

        // 2. Legacy replacement install flow on remote (without localRequest=true!).
        click(&mut rt, "opencode-install");
        assert!(rt.find("opencode-legacy-confirm").is_some());
        click(&mut rt, "opencode-legacy-confirm-proceed");
        pump_until(&mut rt, |h, _| {
            !h.status.remote.install().busy()
                && h.status.flight.is_none()
                && h.status.extras.is_some()
                && h.status.value.as_ref().and_then(|v| v.current.as_deref()) == Some("2.4.2")
        })
        .await;
        assert!(!rt.state.shared.borrow().opencode_install.busy());

        // 3. Restart shared service on remote.
        click(&mut rt, "opencode-restart");
        pump_until(&mut rt, |h, _| {
            h.status.service_flight.is_none()
                && h.status.value.as_ref().and_then(|v| v.running.as_deref()) == Some("2.4.2")
        })
        .await;

        // 4. Toggle Launch at startup on remote (on -> off).
        pump_until(&mut rt, |h, _| h.status.login_start.has_status_on()).await;
        click(&mut rt, "opencode-login-start-switch");
        pump_until(&mut rt, |h, _| h.status.login_start.has_status_off()).await;

        // 5. Read the remote server's own logs.
        click(&mut rt, "opencode-logs-open");
        pump_until(&mut rt, |_, a11y| {
            a11y.to_string().contains("remote log line")
        })
        .await;
        rt.update(|h, _| {
            h.status.dismiss_logs();
        });
        rt.frame(0.02);

        let after_actions: Vec<_> = requests.lock().unwrap()[before_actions..].to_vec();
        assert!(after_actions.iter().any(|r| {
            r.method == "GET" && r.path == "/api/backends/a/api/opencode/update?recheck=1"
        }));
        assert!(
            after_actions
                .iter()
                .any(|r| { r.method == "POST" && r.path == "/api/backends/a/api/opencode/update" })
        );
        assert!(after_actions.iter().any(|r| {
            r.method == "POST"
                && r.path == "/api/backends/a/api/opencode/service"
                && r.body["restart"] == true
        }));
        assert!(after_actions.iter().any(|r| {
            r.method == "POST"
                && r.path == "/api/backends/a/api/opencode/login-start"
                && r.body["enabled"] == false
        }));
        assert!(
            !after_actions
                .iter()
                .any(|r| r.path.starts_with("/api/opencode/")),
            "remote actions must never touch local /api/opencode/*"
        );

        // Switching back to Local ("This computer", option0) restores host-only controls cleanly.
        click(&mut rt, "opencode-server-trigger");
        click(&mut rt, "option0");
        pump_until(&mut rt, |h, _| {
            h.status.is_local() && h.status.value.is_some()
        })
        .await;
        assert!(rt.find("opencode-logs-open").is_some());
        assert!(rt.find("opencode-log-level-trigger").is_some());
    });
}
