use super::*;
use rune::{El, Env, Runtime, col};
use rune_theme_codenomad::layout::{self, Layout};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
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
    crate::strings::with_locale("en", || {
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

async fn start_mock(
    handler: impl Fn(&str, &str, &str) -> (u16, String) + Send + Sync + 'static,
) -> (String, Arc<Mutex<Vec<(String, String, String)>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log = Arc::new(Mutex::new(Vec::new()));
    let log_clone = log.clone();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let log = log_clone.clone();
            let handler = handler.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let Ok(n) = stream.read(&mut buf).await else {
                        return;
                    };
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if header_end.is_none()
                        && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        for line in String::from_utf8_lossy(&raw[..pos]).lines().skip(1) {
                            if let Some((k, v)) = line.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && raw.len() >= end + content_len
                    {
                        break;
                    }
                }
                let Some(end) = header_end else { return };
                let head = String::from_utf8_lossy(&raw[..end]);
                let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
                let method = parts.next().unwrap_or_default().to_owned();
                let path = parts.next().unwrap_or_default().to_owned();
                let body =
                    String::from_utf8_lossy(&raw[end..end + content_len.min(raw.len() - end)])
                        .into_owned();
                log.lock()
                    .unwrap()
                    .push((method.clone(), path.clone(), body.clone()));
                let (status, reply) = handler(&method, &path, &body);
                let reason = if status == 200 { "OK" } else { "Error" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });
    (format!("http://127.0.0.1:{port}/"), log)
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
    panic!("condition '{label}' did not settle in time");
}

fn click(rt: &mut Runtime<Harness>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn has_text(node: &Value, needle: &str) -> bool {
    if node["name"]
        .as_str()
        .is_some_and(|name| name.contains(needle))
        || node["value"]
            .as_str()
            .is_some_and(|val| val.contains(needle))
    {
        return true;
    }
    node["children"]
        .as_array()
        .is_some_and(|items| items.iter().any(|child| has_text(child, needle)))
}

#[test]
fn direct_https_port_validates_confirms_saves_and_clears_back_to_default() {
    platform::block_on(async {
        let saved_config = Arc::new(Mutex::new(json!({"listeningMode": "all"})));
        let cfg = saved_config.clone();
        let (base, log) = start_mock(move |method, path, body| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                json!({"manageable": true, "enabled": false, "state": "stopped"}).to_string(),
            ),
            ("GET", "/api/remote-control/devices") => (200, json!({"devices": []}).to_string()),
            ("GET", "/api/meta") => (
                200,
                json!({
                    "listeningMode": "all",
                    "localRequest": true,
                    "host": "0.0.0.0",
                    "localUrl": "http://127.0.0.1:9899",
                    "remotePort": 9898,
                    "addresses": []
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => (
                200,
                json!({"authenticated": true, "username": "codenomad"}).to_string(),
            ),
            ("GET", "/api/storage/config/server?authoritative=1") => {
                (200, cfg.lock().unwrap().to_string())
            }
            ("PATCH", "/api/storage/config/server") => {
                let patch: Value = serde_json::from_str(body).unwrap();
                let mut doc = cfg.lock().unwrap();
                if let Some(obj) = doc.as_object_mut()
                    && let Some(p) = patch.as_object()
                {
                    for (k, v) in p {
                        if v.is_null() {
                            obj.remove(k);
                        } else {
                            obj.insert(k.clone(), v.clone());
                        }
                    }
                }
                (200, doc.to_string())
            }
            _ => (404, json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut rt = new_runtime(&base);
        pump(&mut rt, "port-load", |h| h.remote.direct.meta_loaded()).await;
        assert!(rt.find("remote-https-port-input").is_some());
        assert!(rt.find("remote-https-port-save").is_some());

        // Typing the default port 9898 over an unset default does not prompt for re-pairing.
        rt.update(|s, _| s.remote.direct.port.input = TextEdit::new("9898"));
        rt.frame(0.02);
        click(&mut rt, "remote-https-port-save");
        assert!(rt.find("remote-port-confirm").is_none());

        // Invalid privileged port shows inline error without issuing PATCH.
        rt.update(|s, _| s.remote.direct.port.input = TextEdit::new("443"));
        rt.frame(0.02);
        click(&mut rt, "remote-https-port-save");
        assert!(has_text(&rt.accessibility_json(), "1024 and 65535"));
        assert!(rt.find("remote-port-confirm").is_none());

        // Valid port opens confirmation mentioning re-pairing, then saves PATCH {"httpsPort": 8443}.
        rt.update(|s, _| s.remote.direct.port.input = TextEdit::new("8443"));
        rt.frame(0.02);
        click(&mut rt, "remote-https-port-save");
        assert!(rt.find("remote-port-confirm").is_some());
        assert!(has_text(&rt.accessibility_json(), "paired again"));
        click(&mut rt, "remote-port-confirm-apply");
        pump(&mut rt, "port-saved", |h| {
            !h.remote.direct.port.in_flight()
                && h.remote
                    .direct
                    .meta
                    .as_ref()
                    .is_some_and(|m| m.saved_https_port == Some(Some(8443)))
        })
        .await;
        assert!(has_text(
            &rt.accessibility_json(),
            "Restart the app to apply the change."
        ));

        // Clearing back to blank sends {"httpsPort": null}.
        rt.update(|s, _| s.remote.direct.port.input = TextEdit::new(""));
        rt.frame(0.02);
        click(&mut rt, "remote-https-port-save");
        click(&mut rt, "remote-port-confirm-apply");
        pump(&mut rt, "port-cleared", |h| {
            !h.remote.direct.port.in_flight()
                && h.remote
                    .direct
                    .meta
                    .as_ref()
                    .is_some_and(|m| m.saved_https_port == Some(None))
        })
        .await;
        let patches: Vec<Value> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == "PATCH" && p == "/api/storage/config/server")
            .map(|(_, _, b)| serde_json::from_str(b).unwrap())
            .collect();
        assert_eq!(
            patches,
            vec![json!({"httpsPort": 8443}), json!({"httpsPort": null})]
        );
    });
}

#[test]
fn direct_https_port_shows_fallback_notice_preserves_reopen_and_respects_lock() {
    platform::block_on(async {
        let config_ok = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let cfg_flag = config_ok.clone();
        let (base, _) = start_mock(move |method, path, _| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                json!({"manageable": true, "enabled": false, "state": "stopped"}).to_string(),
            ),
            ("GET", "/api/remote-control/devices") => (200, json!({"devices": []}).to_string()),
            ("GET", "/api/meta") => (
                200,
                json!({
                    "listeningMode": "all",
                    "localRequest": true,
                    "host": "0.0.0.0",
                    "localUrl": "http://127.0.0.1:9899",
                    "remotePort": 54321,
                    "remotePortFallbackFrom": 8443,
                    "addresses": []
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => (200, json!({"authenticated": false}).to_string()),
            ("GET", "/api/storage/config/server?authoritative=1") => {
                if cfg_flag.load(std::sync::atomic::Ordering::SeqCst) {
                    (
                        200,
                        json!({"listeningMode": "all", "httpsPort": 8443}).to_string(),
                    )
                } else {
                    (500, json!({"error": "unreadable"}).to_string())
                }
            }
            _ => (404, json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut rt = new_runtime(&base);
        pump(&mut rt, "fallback-load", |h| h.remote.direct.meta_loaded()).await;
        let tree = rt.accessibility_json();
        assert!(has_text(&tree, "Port 8443 was unavailable; using 54321."));
        assert!(!has_text(&tree, "Restart the app to apply the change."));
        assert_eq!(rt.state.remote.direct.port.input.text, "8443");

        // Reopen when server config read fails: preserved confirmed port stays displayed.
        config_ok.store(false, std::sync::atomic::Ordering::SeqCst);
        rt.update(|s, _| s.remote.direct.close());
        rt.frame(0.02);
        pump(&mut rt, "reopen-failed-config", |h| {
            h.remote.direct.meta_loaded()
        })
        .await;
        assert_eq!(rt.state.remote.direct.port.input.text, "8443");

        // Locked port: shows info trigger, skips config read when host is also locked, disables Save.
        let (locked_base, locked_log) = start_mock(move |method, path, _| match (method, path) {
            ("GET", "/api/remote-control/status") => (
                200,
                json!({"manageable": true, "enabled": false, "state": "stopped"}).to_string(),
            ),
            ("GET", "/api/remote-control/devices") => (200, json!({"devices": []}).to_string()),
            ("GET", "/api/meta") => (
                200,
                json!({
                    "listeningMode": "all",
                    "listeningLocked": true,
                    "localRequest": true,
                    "host": "10.0.0.5",
                    "localUrl": "http://127.0.0.1:9899",
                    "remotePort": 9443,
                    "remotePortLocked": true,
                    "addresses": []
                })
                .to_string(),
            ),
            ("GET", "/api/auth/status") => (200, json!({"authenticated": false}).to_string()),
            _ => (404, json!({"error": "not found"}).to_string()),
        })
        .await;

        let mut locked_rt = new_runtime(&locked_base);
        pump(&mut locked_rt, "locked-load", |h| {
            h.remote.direct.meta_loaded()
        })
        .await;
        assert!(locked_rt.find("remote-https-port-locked-info").is_some());
        assert_eq!(locked_rt.state.remote.direct.port.input.text, "9443");
        assert!(
            !locked_log
                .lock()
                .unwrap()
                .iter()
                .any(|(_, p, _)| p.starts_with("/api/storage/config/server"))
        );
        click(&mut locked_rt, "remote-https-port-save");
        assert!(locked_rt.find("remote-port-confirm").is_none());
    });
}
