use super::*;
use rune::{El, Env, Runtime, col};
use rune_theme_codenomad::layout::{self, Layout};
use serde_json::Value;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

mod device_approval;
mod devices_and_policies;
mod direct_access;
mod discord;
mod pairing;
mod reopen_and_recovery;
mod saved_server_bridges;
mod slack;
mod telegram;
mod telegram_threads;
mod tunnel_lifecycle;

struct Harness {
    shared: Rc<RefCell<Preferences>>,
    remote: Remote,
    wake: Waker,
    /// Settings -> Chat, which holds the bridge cards, instead of Remote Access.
    chat: bool,
}

fn harness_view(s: &Harness, cx: &mut rune::Cx<Harness>) -> El {
    localized_view(s, cx, "en")
}

fn localized_view(s: &Harness, cx: &mut rune::Cx<Harness>, locale: &'static str) -> El {
    crate::strings::with_locale(locale, || {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            fn access(s: &mut Harness) -> Option<&mut Remote> {
                Some(&mut s.remote)
            }
            let body = if s.chat {
                let support = crate::settings::opencode::remote::ServersSupport::Unsupported;
                s.remote
                    .bridges_view(&s.shared, support, &mut layers, access, |s| &mut s.remote)
            } else {
                s.remote
                    .view(&s.shared, &mut layers, access, |s| &mut s.remote)
            };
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
            chat: false,
        },
        harness_view,
        (960.0, 2000.0),
        Env::new(false, 1.0),
    )
}

fn chat_runtime(base: &str) -> Runtime<Harness> {
    let mut rt = new_runtime(base);
    rt.update(|s, _| s.chat = true);
    rt
}

fn poll_page(s: &mut Harness) {
    let prefs = s.shared.borrow();
    if s.chat {
        let support = crate::settings::opencode::remote::ServersSupport::Unsupported;
        s.remote.poll_bridges(&prefs, support, &s.wake);
    } else {
        s.remote.poll(&prefs, &s.wake);
    }
}

async fn pump(rt: &mut Runtime<Harness>, label: &str, until: impl Fn(&Harness) -> bool) {
    for _ in 0..100 {
        rt.update(|s, _| poll_page(s));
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

fn find_text(node: &rune::rune_json::Value, needle: &str) -> bool {
    node.to_string().contains(needle)
}

fn count_text(tree: &rune::rune_json::Value, needle: &str) -> usize {
    let here = usize::from(
        tree["name"]
            .as_str()
            .is_some_and(|name| name.contains(needle)),
    );
    here + tree["children"].as_array().map_or(0, |children| {
        children.iter().map(|c| count_text(c, needle)).sum()
    })
}
