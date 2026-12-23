use super::*;
use crate::backend::Backend;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod admission_and_cancellation;
mod audit_prefs;
mod management;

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
                    .child(login_start_view(
                        &h.status,
                        &prefs,
                        &h.shared,
                        Some(h.wake.clone()),
                        |h: &mut Harness| &mut h.status,
                    ))
                    .child(rune_theme_codenomad::settings::card(logs_action));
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
