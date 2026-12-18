use super::*;
use crate::backend::Backend;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[derive(Clone, Debug)]
pub(super) struct RecordedRequest {
    pub(super) method: String,
    pub(super) path: String,
    pub(super) authority: Option<String>,
    pub(super) origin: Option<String>,
    pub(super) body: Value,
}

pub(super) struct MockReply {
    pub(super) status: u16,
    pub(super) proof: Option<String>,
    pub(super) body: Value,
}

impl MockReply {
    pub(super) fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            proof: None,
            body,
        }
    }

    pub(super) fn with_proof(mut self, proof: impl Into<String>) -> Self {
        self.proof = Some(proof.into());
        self
    }
}

pub(super) async fn read_http_request(
    stream: &mut tokio::net::TcpStream,
) -> Option<RecordedRequest> {
    let mut raw = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&tmp[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or_default().to_owned();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut content_len = 0usize;
    let mut authority = None;
    let mut origin = None;
    for line in lines {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            content_len = v.parse().unwrap_or(0);
        } else if k.eq_ignore_ascii_case("x-codenomad-backend-authority") {
            authority = Some(v.to_owned());
        } else if k.eq_ignore_ascii_case("origin") {
            origin = Some(v.to_owned());
        }
    }
    while raw.len() < header_end + content_len {
        let n = stream.read(&mut tmp).await.ok()?;
        if n == 0 {
            break;
        }
        raw.extend_from_slice(&tmp[..n]);
    }
    let body = if content_len > 0 {
        serde_json::from_slice(
            &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
        )
        .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Some(RecordedRequest {
        method,
        path,
        authority,
        origin,
        body,
    })
}

pub(super) async fn send_http_reply(stream: &mut tokio::net::TcpStream, reply: MockReply) {
    let reason = match reply.status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        426 => "Upgrade Required",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let text = reply.body.to_string();
    let extra = reply.proof.map_or_else(String::new, |p| {
        format!("X-CodeNomad-Backend-Authority: {p}\r\n")
    });
    let payload = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
        reply.status,
        text.len()
    );
    let _ = stream.write_all(payload.as_bytes()).await;
}

pub(super) struct Harness {
    pub(super) status: Status,
    pub(super) logging: logging::Logging,
    pub(super) shared: Rc<RefCell<Preferences>>,
    pub(super) servers_support: ServersSupport,
    pub(super) wake: rune::Waker,
}

pub(super) fn render_harness(h: &Harness, cx: &mut rune::Cx<Harness>) -> rune::El {
    rune_theme_codenomad::settings::render(cx, false, None, |_| {
        crate::strings::with_locale("en", || {
            let prefs = h.shared.borrow();
            let mut layers = Vec::new();
            let selector = server_selector_view(
                &h.status,
                &prefs,
                h.servers_support,
                &h.shared,
                &mut layers,
                |h: &mut Harness| &mut h.status,
            );
            let mut body = col().full_width().children(selector);
            if h.status.is_local() {
                let logs_action = logs_action_view(
                    &h.status,
                    &prefs,
                    &h.shared,
                    Some(h.wake.clone()),
                    &mut layers,
                    |h: &mut Harness| &mut h.status,
                );
                body = body
                    .child(view(
                        &h.status,
                        &prefs,
                        |h: &mut Harness| {
                            let mut prefs = h.shared.borrow_mut();
                            h.status.start(&mut prefs, Some(h.wake.clone()));
                        },
                        |h: &mut Harness| {
                            let mut prefs = h.shared.borrow_mut();
                            h.status.read(&mut prefs, Some(&h.wake), Some(true));
                        },
                        |h: &mut Harness| &mut h.status,
                    ))
                    .child(executable_view(
                        &h.status,
                        &prefs,
                        &h.shared,
                        Some(h.wake.clone()),
                        |h: &mut Harness| &mut h.status,
                    ))
                    .child(login_start_view(
                        &h.status,
                        &prefs,
                        &h.shared,
                        Some(h.wake.clone()),
                        |h: &mut Harness| &mut h.status,
                    ))
                    .child(h.logging.view(
                        &h.shared,
                        &mut layers,
                        logs_action,
                        |h: &mut Harness| &mut h.logging,
                    ));
            } else if h.status.remote_ready() {
                body = body
                    .child(view(
                        &h.status,
                        &prefs,
                        |h: &mut Harness| {
                            let mut prefs = h.shared.borrow_mut();
                            h.status.start(&mut prefs, Some(h.wake.clone()));
                        },
                        |h: &mut Harness| {
                            let mut prefs = h.shared.borrow_mut();
                            h.status.read(&mut prefs, Some(&h.wake), Some(true));
                        },
                        |h: &mut Harness| &mut h.status,
                    ))
                    .child(login_start_view(
                        &h.status,
                        &prefs,
                        &h.shared,
                        Some(h.wake.clone()),
                        |h: &mut Harness| &mut h.status,
                    ));
            } else {
                body = body.child(remote_status_view(&h.status, &prefs, |h: &mut Harness| {
                    &mut h.status
                }));
            }
            col().full_width().child(body).children(layers)
        })
    })
}

pub(super) fn click(rt: &mut rune::Runtime<Harness>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected key `{key}` in runtime"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

pub(super) fn seed_prefs(
    backend: Backend,
    multi_backend: bool,
    remote_servers: Value,
) -> Preferences {
    let mut prefs = Preferences::default();
    prefs.fixture_config_doc(json!({
        "settings": {
            "locale": "en",
            "multiBackend": multi_backend
        }
    }));
    prefs.fixture_state(json!({
        "remoteServers": remote_servers,
        "opencodeBinaries": []
    }));
    prefs.fixture_server(json!({
        "logLevel": "INFO",
        "opencodeBinary": "opencode2"
    }));
    prefs.backend = Some(backend);
    let _ = prefs.show_opencode();
    prefs
}

pub(super) async fn pump_until(
    rt: &mut rune::Runtime<Harness>,
    mut predicate: impl FnMut(&Harness, &rune::rune_json::Value) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        rt.update(|h, _| {
            let mut prefs = h.shared.borrow_mut();
            let _ = h
                .status
                .step_with_servers(&mut prefs, h.servers_support, &h.wake);
        });
        rt.frame(0.02);
        let a11y = rt.accessibility_json();
        if predicate(&rt.state, &a11y) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting; a11y={a11y}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn runtime_with_status(prefs: Preferences, data: Value) -> rune::Runtime<Harness> {
    let mut status = Status::default();
    status.authority = prefs.backend.as_ref().map(|b| b.client_id.clone());
    status.set_parsed_status(Some(service::parse_status(data).unwrap()), false);
    let mut rt = rune::Runtime::new(
        Harness {
            status,
            logging: logging::Logging::default(),
            shared: Rc::new(RefCell::new(prefs)),
            servers_support: ServersSupport::Unsupported,
            wake: Arc::new(|| {}),
        },
        render_harness,
        (920.0, 1200.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}

#[test]
fn audit_prefs_foreign_install_shows_the_blocking_path() {
    let rt = runtime_with_status(
        Preferences::default(),
        json!({
            "state":"update_required", "currentVersion":"1.15.1", "minimumVersion":"2.4.2",
            "installationSource":"path", "canUpgrade":false,
            "foreignInstallation":{
                "path":"/opt/bin/opencode", "version":"1.15.1", "source":"unknown",
                "blocked":{"reason":"occupied", "path":"/fixture/bin/opencode"}
            }
        }),
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("/fixture/bin/opencode"));
}

#[test]
fn audit_prefs_configured_binary_is_visible_without_recent_history() {
    let mut prefs = Preferences::default();
    prefs.fixture_opencode("en");
    prefs.fixture_server(json!({"opencodeBinary":"/fixture/custom/opencode2"}));
    let rt = runtime_with_status(
        prefs,
        json!({"state":"ready", "binaryPath":"/fixture/custom/opencode2"}),
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("/fixture/custom/opencode2"));
}

#[test]
fn audit_prefs_current_binary_version_supersedes_saved_history() {
    let mut prefs = Preferences::default();
    prefs.fixture_opencode("en");
    prefs.fixture_server(json!({"opencodeBinary":"/alt/opencode2"}));
    prefs.fixture_state(json!({
        "opencodeBinaries":[
            {"path":"/alt/opencode2","version":"2.4.3"},
            {"path":"/other/opencode2","version":"2.4.4"}
        ]
    }));
    let rt = runtime_with_status(
        prefs,
        json!({"state":"ready", "binaryPath":"/alt/opencode2", "currentVersion":"2.5.1"}),
    );
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("v2.5.1") && !tree.contains("2.4.3"));
    assert!(tree.contains("v2.4.4"));
}

#[test]
fn audit_prefs_transport_loss_discards_queued_service_restart() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let backend = Backend::unauthenticated(&base).unwrap();
        let mut rt = runtime_with_status(
            seed_prefs(backend, false, json!([])),
            json!({"state":"ready", "serviceState":"restart_available", "canRestart":true}),
        );
        click(&mut rt, "opencode-restart");
        assert_eq!(rt.state.status.queued_action, Some(ServiceAction::Restart));
        rt.update(|h, _| {
            let mut prefs = h.shared.borrow_mut();
            prefs.mark_transport_lost();
            assert!(prefs.can_retry());
            h.status.step(&mut prefs, &h.wake);
        });
        assert!(rt.state.status.service_flight.is_none());
        assert!(rt.state.status.queued_action.is_none());
    });
}

#[test]
fn audit_prefs_binary_change_fences_restart_until_new_status() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let backend = Backend::unauthenticated(&base).unwrap();
        let mut rt = runtime_with_status(
            seed_prefs(backend, false, json!([])),
            json!({
                "state":"ready", "serviceState":"restart_available", "canRestart":true,
                "currentVersion":"2.5.1", "daemonVersion":"2.4.2", "installationSource":"path"
            }),
        );
        let step = |h: &mut Harness, _: &mut rune::Tx| {
            h.status.step(&mut h.shared.borrow_mut(), &h.wake);
        };
        rt.update(step);
        rt.frame(0.02);
        assert!(rt.find("opencode-restart").is_some());
        rt.state
            .shared
            .borrow_mut()
            .fixture_server(json!({"opencodeBinary":"/alt/opencode2"}));
        rt.update(step);
        rt.frame(0.02);
        if rt.find("opencode-restart").is_some() {
            click(&mut rt, "opencode-restart");
            rt.update(step);
        }
        assert!(
            rt.state.status.service_flight.is_none(),
            "restart used the previous binary's status"
        );
    });
}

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
            (920.0, 1100.0),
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

        // Host-only controls must be hidden on remote!
        assert!(rt.find("opencode-logs-open").is_none());
        assert!(rt.find("opencode-log-level-trigger").is_none());
        assert!(rt.find("opencode-binary-path").is_none());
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

#[test]
fn shows_actionable_admission_states_and_recovers_on_retry() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let proof = "b".repeat(43);
        let meta_replies = Arc::new(Mutex::new(VecDeque::from(vec![
            MockReply::json(503, json!({"error": "unreachable"})),
            MockReply::json(401, json!({"error": "auth"})),
            MockReply::json(200, json!({"serverId": "server-a", "apiContract": 1}))
                .with_proof(proof.clone()),
            MockReply::json(426, json!({"error": "refused"})),
        ])));
        let meta_srv = meta_replies.clone();

        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let replies = meta_srv.clone();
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
                        "/api/backends/a/api/meta" | "/api/backends/b/api/meta" => replies
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or_else(|| MockReply::json(503, json!({}))),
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
