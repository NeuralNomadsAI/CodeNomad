use super::*;
use crate::backend::Backend;
use rune::{Env, Runtime};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Harness {
    shared: Rc<RefCell<Preferences>>,
    remote: Remote,
    wake: Waker,
}

fn harness_view(s: &Harness, cx: &mut rune::Cx<Harness>) -> El {
    localized_view(s, cx, "en")
}

fn localized_view(s: &Harness, cx: &mut rune::Cx<Harness>, locale: &'static str) -> El {
    crate::strings::with_locale(locale, || {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            let body = s.remote.view(
                &s.shared,
                &mut layers,
                |s: &mut Harness| Some(&mut s.remote),
                |s| &mut s.remote,
            );
            col().full_width().child(body).children(layers)
        })
    })
}

fn future_expiry() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 180;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!(
        "{year:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

struct MockServer {
    base: String,
    log: Arc<Mutex<Vec<(String, String, String)>>>,
}

impl MockServer {
    async fn start(
        handler: impl Fn(&str, &str, &str) -> (u16, &'static str, String) + Send + Sync + 'static,
    ) -> Self {
        Self::start_async(move |method, path, body| {
            std::future::ready(handler(&method, &path, &body))
        })
        .await
    }

    async fn start_async<F>(
        handler: impl Fn(String, String, String) -> F + Send + Sync + 'static,
    ) -> Self
    where
        F: std::future::Future<Output = (u16, &'static str, String)> + Send + 'static,
    {
        Self::start_with_headers("", handler).await
    }

    async fn start_with_headers<F>(
        extra_headers: &'static str,
        handler: impl Fn(String, String, String) -> F + Send + Sync + 'static,
    ) -> Self
    where
        F: std::future::Future<Output = (u16, &'static str, String)> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let log_clone = log.clone();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log_clone.clone();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let mut lines = head.lines();
                    let first = lines.next().unwrap_or_default();
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or_default().to_owned();
                    let path = parts.next().unwrap_or_default().to_owned();
                    let body = String::from_utf8_lossy(
                        &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                    )
                    .into_owned();
                    log.lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), body.clone()));
                    let (status, content_type, reply_body) = handler(method, path, body).await;
                    let reason = match status {
                        200 => "OK",
                        204 => "No Content",
                        400 => "Bad Request",
                        403 => "Forbidden",
                        409 => "Conflict",
                        500 => "Internal Server Error",
                        503 => "Service Unavailable",
                        _ => "Error",
                    };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                        reply_body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}/"),
            log,
        }
    }
}

fn new_runtime(base: &str) -> Runtime<Harness> {
    let wake: Waker = Arc::new(|| {});
    let shared = Rc::new(RefCell::new(Preferences::default()));
    {
        let mut prefs = shared.borrow_mut();
        prefs.fixture_locale("en");
        prefs.backend = Some(Backend::unauthenticated(base).unwrap());
        prefs.window_wake = Some(wake.clone());
    }
    Runtime::new(
        Harness {
            shared,
            remote: Remote::default(),
            wake,
        },
        harness_view,
        (960.0, 2000.0),
        Env::new(false, 1.0),
    )
}

async fn pump(rt: &mut Runtime<Harness>, label: &str, until: impl Fn(&Harness) -> bool) {
    for _ in 0..100 {
        rt.update(|s, _| {
            let prefs = s.shared.borrow();
            s.remote.poll(&prefs, &s.wake);
        });
        rt.frame(0.02);
        if until(&rt.state) {
            rt.frame(1.0);
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!(
        "condition '{label}' did not settle in time; error={:?}, snapshot={:?}",
        rt.state.remote.error,
        rt.state
            .remote
            .snapshot
            .as_ref()
            .map(|(s, _)| (s.enabled, s.previews, s.state))
    );
}

fn click<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

#[test]
fn browser_device_approval_can_approve_and_refuse_without_host_authority() {
    platform::block_on(async {
        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_step = step.clone();
        let server = MockServer::start(move |method, path, _| {
            let body = match (method, path) {
                ("GET", "/api/meta") => json!({
                    "serverId":"tunnel-host","apiContract":1,"localRequest":false,
                    "capabilities":["remote-control","device-approval"]
                }),
                ("GET", "/api/remote-control/device-requests") => {
                    let step = server_step.load(std::sync::atomic::Ordering::Acquire);
                    let pending = (step < 2).then(|| json!({
                        "id":format!("request-{step}"),"device":"Android · Chrome","createdAt":"2026-12-07T03:04:05Z"
                    }));
                    json!({"pending":pending,"devices":[]})
                }
                ("POST", "/api/remote-control/device-requests/decision") => {
                    server_step.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    return (204, "application/json", String::new());
                }
                _ => json!({}),
            };
            (200, "application/json", body.to_string())
        }).await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        backend.attest_server().await.unwrap();
        let mut rt = crate::settings::web_tests::inline_runtime((1150.0, 900.0));
        rt.update(|s, _| {
            s.settings.web.browser_host_gate = true;
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.bind(Some(backend.clone()));
            prefs.main_wake = Some(s.wake.clone());
            drop(prefs);
            crate::settings::web::open_remote(s);
        });
        async fn wait_for(rt: &mut Runtime<crate::State>, backend: &Backend, key: &str) {
            for _ in 0..100 {
                rt.update(|s, _| {
                    let mut prefs = s.settings.shared.borrow_mut();
                    prefs.poll();
                    prefs
                        .device_approval
                        .poll(Some(backend), None, true, &s.wake);
                    s.settings.web.poll(&mut prefs, &s.wake, true);
                });
                rt.frame(0.02);
                if rt.find(key).is_some() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("expected {key}");
        }
        wait_for(&mut rt, &backend, "device-approval-code-request-0").await;
        assert!(rt.find("remote-control-start").is_none());
        assert!(rt.find("remote-control-new-link").is_none());
        click(&mut rt, "device-approval-code-request-0");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");
        wait_for(&mut rt, &backend, "device-approval-code-request-1").await;
        click(&mut rt, "device-refuse");
        for _ in 0..100 {
            if step.load(std::sync::atomic::Ordering::Acquire) == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let requests = server.log.lock().unwrap();
        assert!(
            !requests
                .iter()
                .any(|(_, path, _)| path == "/api/remote-control/status")
        );
        let decisions: Vec<Value> = requests
            .iter()
            .filter(|(method, path, _)| {
                method == "POST" && path == "/api/remote-control/device-requests/decision"
            })
            .map(|(_, _, body)| serde_json::from_str(body).unwrap())
            .collect();
        assert_eq!(
            decisions,
            [
                json!({"action":"approve","id":"request-0","code":"H6P3WD"}),
                json!({"action":"refuse","id":"request-1"}),
            ]
        );
    });
}

fn find_text(node: &Value, needle: &str) -> bool {
    node.to_string().contains(needle)
}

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
fn start_does_not_show_a_pairing_link_replaced_during_device_refresh() {
    platform::block_on(async {
        let origin = "https://tunnel.test";
        let old_id = "11111111-2222-4333-8444-555555555555";
        let new_id = "11111111-2222-4333-8444-555555555556";
        let devices_read = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let resume_devices = Arc::new(tokio::sync::Notify::new());
        let held = devices_read.clone();
        let resume = resume_devices.clone();
        let pairing = Arc::new(Mutex::new(None));
        let state = pairing.clone();
        let server = MockServer::start_async(move |method, path, _| {
            let state = state.clone();
            let held = held.clone();
            let resume = resume.clone();
            async move {
                let connected = |id| {
                    json!({"manageable": true, "enabled": true, "state": "connected",
                        "remoteUrl": origin, "tunnelPairingId": id})
                };
                let body = match (method.as_str(), path.as_str()) {
                    ("POST", "/api/remote-control/start") => {
                        *state.lock().unwrap() = Some(old_id);
                        json!({
                            "status": connected(old_id),
                            "pairing": {
                                "url": format!("{origin}/remote-pair#abcdefghijklmnopqrstuv"),
                                "expiresAt": future_expiry(), "id": old_id,
                            }
                        })
                    }
                    ("GET", "/api/remote-control/status") => state.lock().unwrap().map_or_else(
                        || json!({"manageable": true, "state": "stopped"}),
                        connected,
                    ),
                    ("GET", "/api/remote-control/devices") => {
                        if state.lock().unwrap().is_some() {
                            held.store(true, std::sync::atomic::Ordering::SeqCst);
                            resume.notified().await;
                        }
                        json!({"devices": []})
                    }
                    _ => return (404, "application/json", "{}".to_owned()),
                };
                (200, "application/json", body.to_string())
            }
        })
        .await;
        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |h| h.remote.snapshot_verified).await;
        click(&mut rt, "remote-control-start");
        pump(&mut rt, "devices requested", |_| {
            devices_read.load(std::sync::atomic::Ordering::SeqCst)
        })
        .await;
        *pairing.lock().unwrap() = Some(new_id);
        resume_devices.notify_one();
        pump(&mut rt, "new pairing observed", |h| {
            h.remote
                .snapshot
                .as_ref()
                .is_some_and(|(status, _)| status.tunnel_pairing_id.as_deref() == Some(new_id))
        })
        .await;
        assert!(rt.state.remote.pairing.is_none());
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
fn direct_access_listening_mode_password_and_addresses_flow() {
    platform::block_on(async {
        const LAN: &str = "https://192.168.1.42:9899";
        const INTERNAL: &str = "https://172.20.0.1:9899";
        let expiry = future_expiry();
        let authenticated = Arc::new(Mutex::new(true));
        let auth_srv = authenticated.clone();
        let server = MockServer::start(move |method, path, body| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({
                    "manageable": true,
                    "enabled": false,
                    "startsOnLaunch": true,
                    "state": "error",
                    "error": "Relay unreachable",
                    "directOrigins": [INTERNAL, LAN],
                })
                .to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices": []}).to_string())
            }
            ("POST", "/api/remote-control/pairings") => (
                200,
                "application/json",
                json!({
                    "url": format!("{INTERNAL}/remote-pair#abcdefghijklmnopqrstuv&tlsPin={}", "ab".repeat(32)),
                    "expiresAt": expiry,
                })
                .to_string(),
            ),
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({
                    "listeningMode": "all",
                    "listeningLocked": false,
                    "localRequest": true,
                    "host": "0.0.0.0",
                    "localUrl": "http://127.0.0.1:9898",
                    "addresses": [
                        {"ip": "192.168.1.42", "family": "ipv4", "scope": "external", "remoteUrl": LAN},
                        {"ip": "172.20.0.1", "family": "ipv4", "scope": "internal", "remoteUrl": INTERNAL}
                    ]
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => {
                let authed = *auth_srv.lock().unwrap();
                let body = if authed {
                    json!({"authenticated": true, "username": "operator", "passwordUserProvided": false})
                } else {
                    json!({"authenticated": false})
                };
                (200, "application/json", body.to_string())
            }
            ("PATCH", "/api/storage/config/server") => {
                let v: Value = serde_json::from_str(body).unwrap();
                (200, "application/json", v.to_string())
            }
            ("POST", "/api/auth/password") => {
                let v: Value = serde_json::from_str(body).unwrap();
                if v["password"] == "conflict-pass" {
                    (409, "text/plain", "Server password is provided via CLI/env".into())
                } else {
                    // Matches server-rs/src/auth/mod.rs: saving a password revokes the session.
                    *auth_srv.lock().unwrap() = false;
                    (
                        200,
                        "application/json",
                        json!({"ok": true, "username": "operator", "passwordUserProvided": true})
                            .to_string(),
                    )
                }
            }
            _ => (404, "application/json", json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "direct-load", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;

        let tree = rt.accessibility_json();
        // Failed resume with startsOnLaunch keeps Stop available alongside Start.
        assert!(rt.find("remote-control-start").is_some());
        assert!(rt.find("remote-control-stop").is_some());
        assert!(find_text(&tree, "Relay unreachable"));
        // Direct access disclosure auto-opens when listeningMode == "all".
        assert!(rt.find("remote-listening-mode-switch").is_some());
        assert!(find_text(&tree, "http://127.0.0.1:9898"));
        assert!(rt.find("remote-address-qr-http://127.0.0.1:9898").is_none());
        assert!(find_text(&tree, LAN));
        assert!(!find_text(&tree, INTERNAL));
        assert!(find_text(
            &tree,
            &format!("Create HTTPS pairing link · {LAN}")
        ));

        click(&mut rt, "remote-direct-origin-trigger");
        let tree = rt.accessibility_json().to_string();
        assert!(
            tree.find(&format!("\"name\":\"{LAN}\"")).unwrap()
                < tree.find(&format!("\"name\":\"{INTERNAL}\"")).unwrap()
        );
        click(&mut rt, "option1");
        click(&mut rt, "remote-direct-new-link");
        pump(&mut rt, "direct-pairing", |h| h.remote.pairing.is_some()).await;
        assert!(rt.find("remote-control-qr").is_some());
        assert!(
            rt.state
                .remote
                .pairing
                .as_ref()
                .unwrap()
                .pairing
                .url
                .ends_with(&format!("&tlsPin={}", "ab".repeat(32)))
        );
        assert!(server.log.lock().unwrap().iter().any(|(m, p, body)| {
            m == "POST"
                && p == "/api/remote-control/pairings"
                && serde_json::from_str::<Value>(body).unwrap()["origin"] == INTERNAL
        }));

        // Expanding other addresses reveals the secondary interface.
        click(&mut rt, "remote-addresses-toggle-other");
        let lan_qr = format!("remote-address-qr-image-{LAN}");
        let internal_qr = format!("remote-address-qr-image-{INTERNAL}");
        let lan_toggle = format!("remote-address-qr-{LAN}");
        click(&mut rt, &lan_toggle);
        assert!(rt.find(&lan_qr).is_some());
        assert!(rt.find(&internal_qr).is_none());
        assert!(find_text(
            &rt.accessibility_json(),
            &format!("Hide QR · {LAN}")
        ));
        click(&mut rt, &format!("remote-address-qr-{INTERNAL}"));
        click(&mut rt, &lan_toggle);
        assert!(rt.find(&lan_qr).is_none());
        assert!(rt.find(&internal_qr).is_some());

        // Listening mode switch requires confirmation before PATCHing server config.
        click(&mut rt, "remote-listening-mode-switch");
        assert!(rt.find("remote-listening-confirm-apply").is_some());
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "listening-mode-apply", |h| {
            h.remote.direct.restart_notice_shown()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Restart the app to apply the change."
        ));

        // Password form: local validation catches too-short and mismatch before hitting server.
        click(&mut rt, "remote-password-toggle");
        rt.update(|s, _| {
            s.remote.direct.set_password_drafts("short", "short");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        assert!(find_text(
            &rt.accessibility_json(),
            "Password must be at least 8 characters."
        ));

        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("long-enough-1", "different-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        assert!(find_text(
            &rt.accessibility_json(),
            "Passwords do not match."
        ));

        // Server 409 conflict surfaces the plain-text error while keeping the form open.
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("conflict-pass", "conflict-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-conflict", |h| {
            h.remote.direct.password_idle()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Server password is provided via CLI/env"
        ));

        // Valid save closes the form, wipes password drafts, and re-reads /api/auth/status
        // so a revoked session is no longer presented as authenticated.
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("new-valid-pass", "new-valid-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-save", |h| {
            h.remote.direct.password_saved()
        })
        .await;
        assert!(rt.find("remote-password-new").is_none());
        assert!(find_text(
            &rt.accessibility_json(),
            "Authentication status unavailable."
        ));
        assert!(rt.state.remote.direct.password_drafts_empty());
        // Before restart, the listening-mode switch still reflects live /api/meta ("all").
        assert!(find_text(
            &rt.accessibility_json(),
            "https://192.168.1.42:9899"
        ));

        let requests = server.log.lock().unwrap();
        assert!(requests.iter().any(|(m, p, b)| m == "PATCH"
            && p == "/api/storage/config/server"
            && b.contains("\"local\"")));
    });
}

#[test]
fn direct_pairing_discards_a_removed_origin_and_closes_the_menu_on_refresh() {
    platform::block_on(async {
        const LAN: &str = "https://192.168.1.42:9899";
        const SECONDARY: &str = "https://172.20.0.1:9899";
        let expiry = future_expiry();
        let origins = Arc::new(Mutex::new(vec![LAN, SECONDARY]));
        let origin_list = origins.clone();
        let server = MockServer::start(move |method, path, _| {
            let value = match (method, path) {
                ("GET", "/api/remote-control/status") => json!({
                    "manageable": true,
                    "directOrigins": *origin_list.lock().unwrap(),
                }),
                ("GET", "/api/remote-control/devices") => json!({"devices": []}),
                ("GET", "/api/meta") => json!({"localRequest": true}),
                ("GET", "/api/auth/status") => json!({"authenticated": true}),
                ("POST", "/api/remote-control/pairings") => json!({
                    "url": format!("{LAN}/remote-pair#abcdefghijklmnopqrstuv"),
                    "expiresAt": expiry,
                }),
                _ => return (404, "application/json", "{}".into()),
            };
            (200, "application/json", value.to_string())
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "ready", |h| h.remote.snapshot_verified).await;
        click(&mut rt, "remote-direct-origin-trigger");
        click(&mut rt, "option1");
        assert!(find_text(
            &rt.accessibility_json(),
            &format!("Create HTTPS pairing link · {SECONDARY}")
        ));

        // A passive refresh can begin while the menu is open.
        click(&mut rt, "remote-direct-origin-trigger");
        assert!(rt.find("option1").is_some());
        *origins.lock().unwrap() = vec![LAN];
        let refresh = |rt: &mut Runtime<Harness>| {
            rt.update(|h, _| {
                let prefs = h.shared.borrow();
                let backend = prefs.backend.as_ref().unwrap();
                h.remote.start(
                    &prefs,
                    backend,
                    &h.wake,
                    Action::Refresh { explicit: false },
                );
            });
        };
        refresh(&mut rt);
        pump(&mut rt, "secondary origin removed", |h| {
            h.remote.flight.is_none()
        })
        .await;
        assert!(rt.find("remote-direct-origin-content").is_none());
        assert!(find_text(
            &rt.accessibility_json(),
            &format!("Create HTTPS pairing link · {LAN}")
        ));

        *origins.lock().unwrap() = vec![LAN, SECONDARY];
        refresh(&mut rt);
        pump(&mut rt, "secondary origin returned", |h| {
            h.remote.flight.is_none()
        })
        .await;
        assert!(rt.find("remote-direct-origin-content").is_none());
        click(&mut rt, "remote-direct-new-link");
        pump(&mut rt, "paired on the default origin", |h| {
            h.remote.pairing.is_some()
        })
        .await;
        assert!(server.log.lock().unwrap().iter().any(|(m, p, body)| {
            m == "POST"
                && p == "/api/remote-control/pairings"
                && serde_json::from_str::<Value>(body).unwrap()["origin"] == LAN
        }));
    });
}

#[test]
fn administrator_policies_lock_remote_control_and_listening_mode() {
    platform::block_on(async {
        let device_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
        let server = MockServer::start(move |method, path, _| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({
                    "manageable": true,
                    "enabled": false,
                    "disabledByAdministrator": true,
                    "state": "stopped",
                    "pairedDevices": 1,
                })
                .to_string(),
            ),
            ("GET", "/api/remote-control/devices") => (
                200,
                "application/json",
                json!({"devices": [{
                    "id": device_id,
                    "name": "Linux · Firefox",
                    "origin": null,
                    "lastSeenAt": "2026-11-25T10:00:00Z",
                    "revocationPending": true
                }]})
                .to_string(),
            ),
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({
                    "listeningMode": "all",
                    "listeningLocked": true,
                    "localRequest": true,
                    "host": "10.20.30.40",
                    "localUrl": "http://127.0.0.1:9898",
                    "addresses": []
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => (
                200,
                "application/json",
                json!({"authenticated": false}).to_string(),
            ),
            _ => (
                404,
                "application/json",
                json!({"error": "not found"}).to_string(),
            ),
        })
        .await;

        let mut rt = new_runtime(&server.base);
        pump(&mut rt, "admin-policy-load", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;
        let tree = rt.accessibility_json();
        assert!(find_text(&tree, "Disabled by administrator"));
        assert!(rt.find("remote-control-start").is_none());
        assert!(rt.find("remote-control-previews-switch").is_none());
        assert!(find_text(&tree, "Linux · Firefox"));
        assert!(find_text(&tree, "Revocation pending"));
        assert!(find_text(&tree, "Binding to 10.20.30.40"));
        assert!(find_text(&tree, "Authentication status unavailable."));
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
fn direct_access_client_errors_localize_while_server_errors_surface_verbatim() {
    fn fr_view(s: &Harness, cx: &mut rune::Cx<Harness>) -> El {
        localized_view(s, cx, "fr")
    }

    platform::block_on(async {
        let server = MockServer::start(move |method, path, body| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({
                    "manageable": true,
                    "enabled": false,
                    "state": "stopped",
                    "pairedDevices": 0,
                })
                .to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                (200, "application/json", json!({"devices": []}).to_string())
            }
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({
                    "listeningMode": "all",
                    "localRequest": true,
                    "localUrl": "http://127.0.0.1:9898",
                    "addresses": []
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => (
                200,
                "application/json",
                json!({"authenticated": true, "username": "codenomad", "passwordUserProvided": true})
                    .to_string(),
            ),
            ("PATCH", "/api/storage/config/server") => (400, "application/json", String::new()),
            ("POST", "/api/auth/password") => {
                if body.contains("unconfirmed-pass") {
                    (200, "application/json", json!({"ok": false}).to_string())
                } else {
                    (
                        409,
                        "application/json",
                        json!({"error": "Server password is provided via CLI/env"}).to_string(),
                    )
                }
            }
            _ => (
                404,
                "application/json",
                json!({"error": "not found"}).to_string(),
            ),
        })
        .await;

        let wake: Waker = Arc::new(|| {});
        let shared = Rc::new(RefCell::new(Preferences::default()));
        {
            let mut prefs = shared.borrow_mut();
            prefs.fixture_locale("fr");
            prefs.backend = Some(Backend::unauthenticated(&server.base).unwrap());
            prefs.window_wake = Some(wake.clone());
        }
        let mut rt = Runtime::new(
            Harness {
                shared,
                remote: Remote::default(),
                wake,
            },
            fr_view,
            (960.0, 2000.0),
            Env::new(false, 1.0),
        );

        pump(&mut rt, "initial-load-fr", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;

        // Rejected listening-mode PATCH must display localized French error, not English Rust prose.
        click(&mut rt, "remote-listening-mode-switch");
        click(&mut rt, "remote-listening-confirm-apply");
        pump(&mut rt, "listening-mode-rejected", |h| {
            h.remote.direct.mode_idle()
        })
        .await;
        let tree = rt.accessibility_json();
        let expected_fr = crate::strings::with_locale("fr", || t("settings.preferenceSaveFailed"));
        assert_eq!(count_text(&tree, expected_fr), 1);
        assert!(!find_text(&tree, "Listening mode change"));

        // Unconfirmed password response (ok: false) must also display the localized French error
        // independently on the password card.
        click(&mut rt, "remote-password-toggle");
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("unconfirmed-pass", "unconfirmed-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-unconfirmed", |h| {
            h.remote.direct.password_idle()
        })
        .await;
        assert!(
            server
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, b)| m == "POST"
                    && p == "/api/auth/password"
                    && b.contains("unconfirmed-pass"))
        );
        let tree = rt.accessibility_json();
        assert_eq!(count_text(&tree, expected_fr), 2);
        assert!(!find_text(&tree, "Password update was not confirmed"));

        // Explicit server error message still surfaces verbatim.
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("conflict-pass", "conflict-pass");
        });
        rt.frame(0.02);
        click(&mut rt, "remote-password-save");
        pump(&mut rt, "password-server-error", |h| {
            h.remote.direct.password_idle()
        })
        .await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Server password is provided via CLI/env"
        ));
    });
}

#[test]
fn remote_revoke_error_survives_reconciliation_and_stale_profile_submission_is_refused() {
    platform::block_on(async {
        let device_id = "22222222-3333-4444-5555-666666666666";
        let devices_present = Arc::new(Mutex::new(true));
        let devices_srv = devices_present.clone();
        let server_a = MockServer::start(move |method, path, _| {
            match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                "application/json",
                json!({
                    "manageable": true,
                    "enabled": true,
                    "state": "connected",
                    "remoteUrl": "https://codenomad-test.opentunnel.xyz",
                    "pairedDevices": usize::from(*devices_srv.lock().unwrap()),
                })
                .to_string(),
            ),
            ("GET", "/api/remote-control/devices") => {
                let list = if *devices_srv.lock().unwrap() {
                    json!({"devices": [{
                        "id": device_id,
                        "name": "Phone",
                        "origin": null,
                        "lastSeenAt": "2026-11-25T10:00:00Z",
                        "revocationPending": false
                    }]})
                } else {
                    json!({"devices": []})
                };
                (200, "application/json", list.to_string())
            }
            ("DELETE", path) if path == format!("/api/remote-control/devices/{device_id}") => {
                *devices_srv.lock().unwrap() = false;
                (
                    404,
                    "application/json",
                    json!({"error": "Remote device not found"}).to_string(),
                )
            }
            ("GET", "/api/meta") => (
                200,
                "application/json",
                json!({
                    "listeningMode": "all",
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

        let server_b = MockServer::start(move |method, path, _| match (method, path) {
            ("POST", "/api/auth/password") => (
                200,
                "application/json",
                json!({"ok": true, "username": "other", "passwordUserProvided": true}).to_string(),
            ),
            _ => (
                200,
                "application/json",
                json!({"manageable": true, "enabled": true, "state": "stopped"}).to_string(),
            ),
        })
        .await;

        let mut rt = new_runtime(&server_a.base);
        pump(&mut rt, "revoke-load", |h| {
            h.remote.snapshot.is_some() && h.remote.direct.meta_loaded()
        })
        .await;

        // Revoke fails with explicit 404 while follow-up GET returns empty devices: error must stay visible.
        click(&mut rt, &format!("remote-device-revoke-{device_id}"));
        pump(&mut rt, "revoke-reconciled", |h| h.remote.flight.is_none()).await;
        assert!(find_text(
            &rt.accessibility_json(),
            "Remote device not found"
        ));

        // Explicit manual Refresh clears the confirmed error.
        click(&mut rt, "remote-control-refresh");
        pump(&mut rt, "explicit-refresh", |h| h.remote.flight.is_none()).await;
        assert!(!find_text(
            &rt.accessibility_json(),
            "Remote device not found"
        ));

        // Open password form on A, switch Preferences backend to B BEFORE Remote::poll runs,
        // and submit the still-rendered form: profile B must receive zero POST /api/auth/password.
        click(&mut rt, "remote-password-toggle");
        rt.update(|s, _| {
            s.remote
                .direct
                .set_password_drafts("secret-for-a", "secret-for-a");
            s.shared.borrow_mut().backend = Some(Backend::unauthenticated(&server_b.base).unwrap());
        });
        click(&mut rt, "remote-password-save");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !server_b
                .log
                .lock()
                .unwrap()
                .iter()
                .any(|(m, p, _)| m == "POST" && p == "/api/auth/password")
        );
    });
}

fn count_text(tree: &Value, needle: &str) -> usize {
    let here = usize::from(
        tree["name"]
            .as_str()
            .is_some_and(|name| name.contains(needle)),
    );
    here + tree["children"].as_array().map_or(0, |children| {
        children.iter().map(|c| count_text(c, needle)).sum()
    })
}

#[test]
fn pairing_card_renders_scannable_qr_image_in_both_themes() {
    platform::block_on(async {
        let url = "https://codenomad-a1b2c3d4.opentunnel.xyz/remote-pair#abcdefghijklmnopqrstuv";
        let expires = future_expiry();
        let expires_srv = expires.clone();
        let server = MockServer::start(move |method, path, _| match (method, path) {
            ("POST", "/api/remote-control/pairings") => (
                200,
                "application/json",
                json!({ "url": url, "expiresAt": expires_srv }).to_string(),
            ),
            _ => (404, "application/json", json!({}).to_string()),
        })
        .await;
        let backend = Backend::unauthenticated(&server.base).unwrap();
        let pairing = remote::pairing(&backend, None, "https://codenomad-a1b2c3d4.opentunnel.xyz")
            .await
            .unwrap();

        struct QrHarness {
            dark: bool,
            shared: Rc<RefCell<Preferences>>,
            pairing: Pairing,
            copy: pairing_view::Copy,
        }
        for dark in [false, true] {
            let shared = Rc::new(RefCell::new(Preferences::default()));
            shared.borrow_mut().fixture_locale("en");
            let mut rt = Runtime::new(
                QrHarness {
                    dark,
                    shared,
                    pairing: pairing.clone(),
                    copy: pairing_view::Copy::default(),
                },
                |s, cx| {
                    rune_theme_codenomad::settings::render(cx, s.dark, None, |_| {
                        crate::strings::with_locale("en", || {
                            pairing_view::view(
                                &s.pairing,
                                &s.copy,
                                false,
                                &s.shared,
                                |_: &mut QrHarness| None,
                            )
                        })
                    })
                },
                (720.0, 640.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.02);
            let qr_node = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("remote-control-qr"))
                .expect("QR element");
            assert!(
                (qr_node.rect[2] - 180.0).abs() <= 1.0 && (qr_node.rect[3] - 180.0).abs() <= 1.0,
                "unexpected QR size: {:?}",
                qr_node.rect
            );
            let tree = rt.accessibility_json().to_string();
            assert!(tree.contains("\"role\":\"image\""), "dark={dark}: {tree}");
            assert!(
                tree.contains("Remote Control pairing QR code"),
                "dark={dark}"
            );
            assert!(tree.contains(url), "dark={dark}");
        }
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
            disabled_by_administrator: false,
            previews: false,
            remote_url: None,
            error: None,
            paired_devices: 0,
            tunnel_pairing_id: None,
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

#[test]
fn saved_device_approval_requires_a_code_and_dispatches_to_the_saved_profile() {
    platform::block_on(async {
        let target_path = "/api/backends/family/api/remote-control/device-requests";
        let decision_path = format!("{target_path}/decision");
        let pending = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let pending_at_server = pending.clone();
        let server = MockServer::start_with_headers(
            "X-CodeNomad-Backend-Authority: rrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrrr\r\n",
            move |method, path, _| {
                let result = if path == "/api/backends/family/api/meta" {
                    (200, "application/json", json!({
                        "serverId":"family-host","apiContract":1,"capabilities":["device-approval"]
                    }).to_string())
                } else if path == target_path {
                    let pending = pending_at_server.load(std::sync::atomic::Ordering::Acquire).then(|| json!({
                        "id":"req-1","device":"Android · CodeNomad","createdAt":"2026-12-07T03:04:05Z"
                    }));
                    (200, "application/json", json!({"pending":pending,"devices":[]}).to_string())
                } else if method == "POST" && path == decision_path {
                    pending_at_server.store(false, std::sync::atomic::Ordering::Release);
                    (204, "application/json", String::new())
                } else {
                    (404, "application/json", "{}".into())
                };
                std::future::ready(result)
            },
        ).await;
        let mut rt = new_runtime(&server.base);
        let home = rt.state.shared.borrow().backend.clone().unwrap();
        let profile = codenomad_client::settings::servers::RemoteServerProfile {
            id: "family".into(),
            name: "Family".into(),
            base_url: "https://family.opentunnel.xyz".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let backend = codenomad_client::settings::servers::admit_profile(&home, &profile)
            .await
            .unwrap();
        rt.state.shared.borrow_mut().main_wake = Some(rt.state.wake.clone());
        let tick = |rt: &mut Runtime<Harness>| {
            rt.update(|s, _| {
                s.shared.borrow_mut().device_approval.poll(
                    Some(&backend),
                    Some("Family"),
                    true,
                    &s.wake,
                );
            });
            rt.frame(0.02);
        };
        for _ in 0..100 {
            tick(&mut rt);
            if rt.find("device-approval-code-req-1").is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(rt.a11y_json().contains("Family"));
        click(&mut rt, "device-approve");
        assert!(pending.load(std::sync::atomic::Ordering::Acquire));
        click(&mut rt, "device-approval-code-req-1");
        rt.paste("H6P3WD");
        rt.frame(0.02);
        click(&mut rt, "device-approve");
        for _ in 0..100 {
            tick(&mut rt);
            if rt.find("device-approval-code-req-1").is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let requests = server.log.lock().unwrap();
        let decisions: Vec<_> = requests
            .iter()
            .filter(|(method, path, _)| {
                method == "POST" && path.ends_with("/device-requests/decision")
            })
            .collect();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].1, format!("{target_path}/decision"));
        assert_eq!(
            serde_json::from_str::<Value>(&decisions[0].2).unwrap(),
            json!({"action":"approve","id":"req-1","code":"H6P3WD"})
        );
    });
}
