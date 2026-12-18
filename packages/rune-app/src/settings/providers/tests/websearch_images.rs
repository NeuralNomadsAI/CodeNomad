use super::super::*;
use crate::backend::Backend;
use rune::{Env, Runtime};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

mod disclosures_and_degradation;
mod image_settings;
mod native_outages;
mod websearch_flows;
mod write_barriers;

struct Harness {
    catalog: Catalog,
    target: Option<Target>,
    available: bool,
    wake: rune::Waker,
}

fn harness_view(s: &Harness, cx: &mut rune::Cx<Harness>) -> El {
    crate::strings::with_locale("en", || {
        rune_theme_codenomad::layout::render(cx, |_| {
            let mut layers = Vec::new();
            let content = content(
                &s.catalog,
                s.available,
                &mut layers,
                |s: &mut Harness| &mut s.catalog,
                Some(|_| true),
            );
            let mut root = col().full_width().child(content);
            for layer in layers {
                root = root.child(layer);
            }
            root
        })
    })
}

struct MockServer {
    base: String,
    log: Arc<Mutex<Vec<(String, String, String)>>>,
    location_headers: Arc<Mutex<Vec<(String, String, Option<String>)>>>,
}

impl MockServer {
    async fn start(
        handler: impl Fn(&str, &str, &str) -> (u16, &'static str, String) + Send + Sync + 'static,
    ) -> Self {
        let handler = Arc::new(handler);
        Self::start_async(move |method, path, body| {
            let handler = handler.clone();
            async move { handler(&method, &path, &body) }
        })
        .await
    }

    async fn start_async<F, Fut>(handler: F) -> Self
    where
        F: Fn(String, String, String) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = (u16, &'static str, String)> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let location_headers = Arc::new(Mutex::new(Vec::new()));
        let log_clone = log.clone();
        let headers_clone = location_headers.clone();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let log = log_clone.clone();
                let headers = headers_clone.clone();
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
                    let location_header = head.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("x-codenomad-location")
                            .then(|| value.trim().to_owned())
                    });
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default();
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
                    headers
                        .lock()
                        .unwrap()
                        .push((method.clone(), path.clone(), location_header));
                    let (status, content_type, reply_body) = handler(method, path, body).await;
                    let reason = match status {
                        200 => "OK",
                        204 => "No Content",
                        400 => "Bad Request",
                        404 => "Not Found",
                        501 => "Not Implemented",
                        503 => "Service Unavailable",
                        _ => "Error",
                    };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                        reply_body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Self {
            base: format!("http://127.0.0.1:{port}/"),
            log,
            location_headers,
        }
    }
}

fn new_runtime(base: &str) -> Runtime<Harness> {
    let wake: rune::Waker = Arc::new(|| {});
    let backend = Backend::unauthenticated(base).unwrap();
    let target = Target {
        backend,
        workspace: "ws1".into(),
        session: None,
        owned_tab: false,
        revision: 0,
        mission_catalog: 0,
        location_epoch: 0,
        observed: None,
        observed_location_revision: 0,
        observed_upstream_healthy: true,
        authority: 0,
        native_authority: 0,
        online: true,
        native_online: true,
        stats: [0; 2],
        stats_status: None,
        integrations: 0,
        integrations_session: 0,
    };
    Runtime::new(
        Harness {
            catalog: Catalog::default(),
            target: Some(target),
            available: true,
            wake,
        },
        harness_view,
        (960.0, 2200.0),
        Env::new(false, 1.0),
    )
}

async fn pump(rt: &mut Runtime<Harness>, label: &str, until: impl Fn(&Harness) -> bool) {
    for _ in 0..120 {
        rt.update(|s, tx| {
            let target = s.available.then_some(s.target.as_ref()).flatten();
            s.catalog
                .poll(target, 0.0, Some(&s.wake), tx, true, |s: &mut Harness| {
                    &mut s.catalog
                });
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

async fn wait_websearch_idle(rt: &mut Runtime<Harness>, label: &str) {
    pump(rt, label, |h| h.catalog.websearch.borrow().is_idle()).await;
}

fn click_at(rt: &mut Runtime<Harness>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    rt.frame(1.0);
}

fn click(rt: &mut Runtime<Harness>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    click_at(rt, x, y);
}

fn click_disclosure(rt: &mut Runtime<Harness>, index: usize) {
    let [x, y, w, h] = rt
        .elements()
        .into_iter()
        .filter(|e| e.key.as_deref() == Some("trigger"))
        .nth(index)
        .unwrap_or_else(|| panic!("missing disclosure trigger index {index}"))
        .rect;
    click_at(rt, x + w * 0.5, y + h * 0.5);
}

fn open_and_step_down(rt: &mut Runtime<Harness>, trigger: &str, first: &str, second: &str) {
    click(rt, trigger);
    rt.update(|_, tx| {
        assert_eq!(tx.focused(), Some(first));
        assert!(!tx.focus_visible());
    });
    rt.key(rune::Key::Down.into());
    rt.frame(0.02);
    rt.update(|_, tx| {
        assert_eq!(tx.focused(), Some(first));
        assert!(tx.focus_visible());
    });
    rt.key(rune::Key::Down.into());
    rt.frame(0.02);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some(second)));
}

fn find_text(node: &rune::rune_json::Value, needle: &str) -> bool {
    node.to_string().contains(needle)
}
