//! Non-blocking GitHub repository stargazers count for the Home launcher link row.
use codenomad_client::{Receiver, TryRecvError, bounded};

#[cfg(not(test))]
const REPO_API_URL: &str = "https://api.github.com/repos/NeuralNomadsAI/CodeNomad";
#[cfg(all(target_arch = "wasm32", not(test)))]
const STORAGE_KEY: &str = "codenomad:github:stars";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
static CACHED_STARS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

pub(crate) struct GithubStars {
    count: Option<u64>,
    flight: Option<Receiver<Option<u64>>>,
    persist_cache: bool,
}

impl GithubStars {
    pub(crate) fn idle() -> Self {
        Self {
            count: None,
            flight: None,
            persist_cache: false,
        }
    }

    pub(crate) fn start(wake: rune::Waker) -> Self {
        #[cfg(test)]
        {
            let _ = wake;
            Self::idle()
        }
        #[cfg(not(test))]
        {
            #[cfg(feature = "test-support")]
            if let Some(raw) = crate::platform::setting("RUNE_GITHUB_STARS_URL") {
                let url = raw.trim();
                if url.is_empty() {
                    return Self::idle();
                }
                return Self::spawn_fetch(None, url.to_owned(), false, wake);
            }
            let cached = read_cached_count();
            Self::spawn_fetch(cached, REPO_API_URL.to_owned(), true, wake)
        }
    }

    #[cfg(any(not(test), not(target_arch = "wasm32")))]
    fn spawn_fetch(
        initial: Option<u64>,
        url: String,
        persist_cache: bool,
        wake: rune::Waker,
    ) -> Self {
        let (out, rx) = bounded(1);
        crate::platform::spawn(async move {
            let result = fetch_count(&url).await;
            if out.send(result).await.is_ok() {
                wake();
            }
        });
        Self {
            count: initial,
            flight: Some(rx),
            persist_cache,
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn start_from_url(url: String, wake: rune::Waker) -> Self {
        Self::spawn_fetch(None, url, false, wake)
    }

    pub(crate) fn count(&self) -> Option<u64> {
        self.count
    }

    pub(crate) fn poll(&mut self) -> bool {
        let Some(rx) = &self.flight else {
            return false;
        };
        match rx.try_recv() {
            Ok(received) => {
                self.flight = None;
                if let Some(next) = received {
                    #[cfg(not(test))]
                    if self.persist_cache {
                        store_cached_count(next);
                    }
                    #[cfg(test)]
                    let _ = self.persist_cache;
                    if self.count != Some(next) {
                        self.count = Some(next);
                        return true;
                    }
                }
                false
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Closed) => {
                self.flight = None;
                false
            }
        }
    }
}

pub(crate) fn parse_stargazers_count(bytes: &[u8]) -> Option<u64> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let raw = value.get("stargazers_count")?;
    let count = if let Some(n) = raw.as_u64() {
        n
    } else {
        let f = raw.as_f64()?;
        if !f.is_finite() || f < 0.0 || f >= u64::MAX as f64 {
            return None;
        }
        f.floor() as u64
    };
    (count < u64::MAX).then_some(count)
}

/// Mirrors `formatCompactCount` in `packages/ui/src/lib/formatters.ts`.
pub(crate) fn format_compact_count(locale: &str, value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 10_000 {
        let label = format!("{:.1}", value as f64 / 1_000.0);
        format!("{}K", label.strip_suffix(".0").unwrap_or(&label))
    } else {
        rune_theme_codenomad::usage::numbers::exact(locale, value)
    }
}

pub(crate) fn format_tooltip(locale: &str, label: &str, count: Option<u64>) -> String {
    match count {
        Some(n) => format!(
            "{label}: {}",
            rune_theme_codenomad::usage::numbers::exact(locale, n)
        ),
        None => label.to_owned(),
    }
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn read_cached_count() -> Option<u64> {
    let value = CACHED_STARS.load(std::sync::atomic::Ordering::Relaxed);
    (value != u64::MAX).then_some(value)
}

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
fn store_cached_count(count: u64) {
    if count < u64::MAX {
        CACHED_STARS.store(count, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(all(target_arch = "wasm32", not(test)))]
fn read_cached_count() -> Option<u64> {
    let storage = web_sys::window()?.local_storage().ok()??;
    let raw = storage.get_item(STORAGE_KEY).ok()??;
    let value = raw.trim().parse::<u64>().ok()?;
    (value < u64::MAX).then_some(value)
}

#[cfg(all(target_arch = "wasm32", not(test)))]
fn store_cached_count(count: u64) {
    if count == u64::MAX {
        return;
    }
    if let Some(storage) =
        web_sys::window().and_then(|window| window.local_storage().ok().flatten())
    {
        let _ = storage.set_item(STORAGE_KEY, &count.to_string());
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn fetch_count(url: &str) -> Option<u64> {
    let client = reqwest::Client::builder()
        .timeout(FETCH_TIMEOUT)
        .redirect(reqwest::redirect::Policy::limited(3))
        .user_agent("CodeNomad")
        .build()
        .ok()?;
    let mut response = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    parse_stargazers_count(&body)
}

#[cfg(all(target_arch = "wasm32", not(test)))]
async fn fetch_count(url: &str) -> Option<u64> {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window()?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    let headers = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &headers,
        &JsValue::from_str("Accept"),
        &JsValue::from_str("application/vnd.github+json"),
    );
    init.set_headers(&headers);
    let request = web_sys::Request::new_with_str_and_init(url, &init).ok()?;
    let response = JsFuture::from(window.fetch_with_request(&request))
        .await
        .ok()?;
    let ok = js_sys::Reflect::get(&response, &JsValue::from_str("ok"))
        .ok()
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    if !ok {
        return None;
    }
    let text_fn = js_sys::Reflect::get(&response, &JsValue::from_str("text"))
        .ok()?
        .dyn_into::<js_sys::Function>()
        .ok()?;
    let promise = text_fn
        .call0(&response)
        .ok()?
        .dyn_into::<js_sys::Promise>()
        .ok()?;
    let body = JsFuture::from(promise).await.ok()?.as_string()?;
    if body.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    parse_stargazers_count(body.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_compact_counts_and_tooltips() {
        assert_eq!(format_compact_count("fr", 2_683), "2\u{202f}683");
        assert_eq!(format_compact_count("en", 2_683), "2,683");
        assert_eq!(format_compact_count("en", 9_999), "9,999");
        assert_eq!(format_compact_count("en", 10_000), "10K");
        assert_eq!(format_compact_count("en", 12_500), "12.5K");
        assert_eq!(format_compact_count("en", 1_200_000), "1.2M");
        assert_eq!(format_compact_count("en", 2_000_000_000), "2.0B");

        assert_eq!(
            format_tooltip("fr", "Étoiles GitHub", Some(2_683)),
            "Étoiles GitHub: 2\u{202f}683"
        );
        assert_eq!(
            format_tooltip("fr", "Étoiles GitHub", None),
            "Étoiles GitHub"
        );
    }

    #[test]
    fn parses_valid_and_rejects_invalid_stargazer_payloads() {
        assert_eq!(
            parse_stargazers_count(br#"{"stargazers_count": 2683}"#),
            Some(2_683)
        );
        assert_eq!(
            parse_stargazers_count(br#"{"stargazers_count": 0}"#),
            Some(0)
        );
        assert_eq!(
            parse_stargazers_count(br#"{"stargazers_count": 42.9}"#),
            Some(42)
        );
        assert_eq!(parse_stargazers_count(br#"{"stargazers_count": -5}"#), None);
        assert_eq!(
            parse_stargazers_count(br#"{"stargazers_count": "2683"}"#),
            None
        );
        assert_eq!(parse_stargazers_count(br#"{}"#), None);
        assert_eq!(parse_stargazers_count(b"not json"), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn_single_response(status_line: &'static str, body: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("mock addr");
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = stream.read(&mut req);
                let header = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/repos/NeuralNomadsAI/CodeNomad")
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fetches_stargazers_count_from_mock_endpoint_and_wakes() {
        let url = spawn_single_response("200 OK", br#"{"stargazers_count":2683}"#.to_vec());
        let woke = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = woke.clone();
        let mut stars = GithubStars::start_from_url(
            url,
            std::sync::Arc::new(move || {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }),
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while stars.flight.is_some() && std::time::Instant::now() < deadline {
            if stars.poll() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(stars.count(), Some(2_683));
        assert!(stars.flight.is_none());
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn ignores_http_error_and_oversized_body_silently() {
        let error_url = spawn_single_response("503 Service Unavailable", b"unavailable".to_vec());
        let mut err_stars = GithubStars::start_from_url(error_url, std::sync::Arc::new(|| {}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while err_stars.flight.is_some() && std::time::Instant::now() < deadline {
            err_stars.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(err_stars.count(), None);
        assert!(err_stars.flight.is_none());

        let huge_url = spawn_single_response("200 OK", vec![b' '; MAX_RESPONSE_BYTES + 128]);
        let mut huge_stars = GithubStars::start_from_url(huge_url, std::sync::Arc::new(|| {}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while huge_stars.flight.is_some() && std::time::Instant::now() < deadline {
            huge_stars.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(huge_stars.count(), None);
        assert!(huge_stars.flight.is_none());
    }
}
