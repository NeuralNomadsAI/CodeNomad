//! Web preview client API (`/api/previews`), URL validation, and navigation history journal.
use crate::{
    backend::{Backend, read_json},
    history::Result,
};
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
mod pinned;
#[cfg(not(target_arch = "wasm32"))]
pub use pinned::Lease;

pub const DEFAULT_PREVIEW_URL: &str = "http://localhost:3000";
const MAX_URL_LEN: usize = 2_048;
const MAX_HISTORY_ENTRIES: usize = 64;

#[derive(Clone, Debug)]
pub struct PreviewSession {
    /// Names the content path: `/previews/<token>/…`.
    pub token: String,
    pub session_id: String,
    pub target_url: String,
    pub proxy_url: String,
    pub created_at: String,
    /// The relay capability issued for a saved server's preview.
    pub capability: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub bridge: Option<Lease>,
}

impl PreviewSession {
    /// What `delete` takes to release this preview.
    pub fn release_key(&self) -> &str {
        self.capability.as_deref().unwrap_or(&self.token)
    }

    pub fn resolved_proxy_url(&self, backend_base: &str) -> String {
        if self.proxy_url.starts_with("http://") || self.proxy_url.starts_with("https://") {
            return self.proxy_url.clone();
        }
        let base = backend_base.trim_end_matches('/');
        if self.proxy_url.starts_with('/') {
            format!("{base}{}", self.proxy_url)
        } else {
            format!("{base}/{}", self.proxy_url)
        }
    }
}

fn is_ipv4_loopback(host: &str) -> bool {
    let mut parts = host.split('.');
    let mut count = 0usize;
    let Some(first) = parts.next() else {
        return false;
    };
    if first != "127" {
        return false;
    }
    count += 1;
    for part in parts {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if part.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn is_loopback_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "localhost"
        || lower == "0.0.0.0"
        || lower == "[::1]"
        || lower == "::1"
        || is_ipv4_loopback(&lower)
}

fn has_explicit_scheme(raw: &str) -> bool {
    let Some(colon) = raw.find(':') else {
        return false;
    };
    let scheme = &raw[..colon];
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        && raw[colon + 1..].starts_with("//")
}

fn has_any_scheme_prefix(raw: &str) -> bool {
    let Some(colon) = raw.find(':') else {
        return false;
    };
    let scheme = &raw[..colon];
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
    {
        return false;
    }
    // Distinguish `localhost:3000` (port after host) from `javascript:alert(1)` / `file:///x`.
    let after = &raw[colon + 1..];
    let port_end = after.find(['/', '?', '#']).unwrap_or(after.len());
    let maybe_port = &after[..port_end];
    !(after.starts_with(|c: char| c.is_ascii_digit())
        && !maybe_port.is_empty()
        && maybe_port.bytes().all(|b| b.is_ascii_digit()))
}

/// Normalize a user-entered preview URL matching `normalizeBrowserPreviewUrl` and `server-rs::previews::target`.
pub fn normalize_url(raw: &str) -> std::result::Result<String, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_URL_LEN {
        return Err("sessionPreview.open.invalidUrl");
    }
    let lower = trimmed.to_ascii_lowercase();
    let explicit_http = lower.starts_with("http://") || lower.starts_with("https://");
    if !explicit_http && (has_explicit_scheme(trimmed) || has_any_scheme_prefix(trimmed)) {
        return Err("sessionPreview.open.invalidUrl");
    }
    let candidate = if explicit_http {
        trimmed.to_owned()
    } else {
        let probe = reqwest::Url::parse(&format!("http://{trimmed}"))
            .map_err(|_| "sessionPreview.open.invalidUrl")?;
        let loopback = probe.host_str().is_some_and(is_loopback_host);
        format!("{}://{trimmed}", if loopback { "http" } else { "https" })
    };
    let parsed = reqwest::Url::parse(&candidate).map_err(|_| "sessionPreview.open.invalidUrl")?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("sessionPreview.open.invalidUrl");
    }
    if parsed.host_str().is_none() || !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("sessionPreview.open.invalidUrl");
    }
    Ok(parsed.to_string())
}

pub fn is_allowed_url(raw: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(raw) else {
        return false;
    };
    matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
        && parsed.username().is_empty()
        && parsed.password().is_none()
}

/// Typed error for preview proxy operations so callers map cleanly to i18n keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewError {
    PinnedTransport,
    InvalidUrl,
    RequestFailed(Option<u16>),
    InvalidResponse,
}

impl PreviewError {
    pub fn i18n_key(&self) -> &'static str {
        match self {
            Self::PinnedTransport => "sessionPreview.pinnedUnavailable",
            Self::InvalidUrl => "sessionPreview.open.invalidUrl",
            Self::RequestFailed(_) | Self::InvalidResponse => "rune.connect_error",
        }
    }
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PinnedTransport => f.write_str("preview unavailable on a pinned TLS connection"),
            Self::InvalidUrl => f.write_str("invalid preview URL"),
            Self::RequestFailed(Some(code)) => write!(f, "preview request failed ({code})"),
            Self::RequestFailed(None) => f.write_str("preview request failed"),
            Self::InvalidResponse => f.write_str("invalid preview response"),
        }
    }
}

impl std::error::Error for PreviewError {}

pub async fn create(
    backend: &Backend,
    session_id: &str,
    url: &str,
) -> std::result::Result<PreviewSession, PreviewError> {
    let normalized = normalize_url(url).map_err(|_| PreviewError::InvalidUrl)?;
    let response = backend
        .client
        .post(format!("{}{}", backend.base, route(backend)))
        .json(&json!({
            "sessionId": session_id.trim(),
            "url": normalized,
        }))
        .send()
        .await
        .map_err(|_| PreviewError::RequestFailed(None))?;
    let status = response.status();
    if !status.is_success() {
        return Err(PreviewError::RequestFailed(Some(status.as_u16())));
    }
    let value = read_json(response)
        .await
        .map_err(|_| PreviewError::InvalidResponse)?;
    let token = value["token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(PreviewError::InvalidResponse)?;
    let target_url = value["targetUrl"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(PreviewError::InvalidResponse)?;
    let proxy_url = value["proxyUrl"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(PreviewError::InvalidResponse)?;
    let (token, proxy_url, capability) = if backend.client.relayed() {
        let (token, content, capability) =
            relay_content(&backend.base, &value, token).ok_or(PreviewError::InvalidResponse)?;
        (token, content, Some(capability))
    } else {
        (token.to_owned(), proxy_url.to_owned(), None)
    };
    #[cfg(not(target_arch = "wasm32"))]
    let (proxy_url, bridge) = if let Some(pin) = backend.client.tls_pin() {
        match pinned::start(&backend.base, pin, &token, &proxy_url).await {
            Some((url, lease)) => (url, Some(lease)),
            None => {
                let _ = delete(backend, capability.as_deref().unwrap_or(&token)).await;
                return Err(PreviewError::PinnedTransport);
            }
        }
    } else {
        (proxy_url, None)
    };
    Ok(PreviewSession {
        #[cfg(not(target_arch = "wasm32"))]
        bridge,
        token,
        session_id: value["sessionId"].as_str().unwrap_or(session_id).to_owned(),
        target_url: target_url.to_owned(),
        proxy_url,
        created_at: value["createdAt"].as_str().unwrap_or_default().to_owned(),
        capability,
    })
}

/// A saved server's previews go through the local host's capability route, which serves the
/// remote content itself; any other backend proxies its own previews.
fn route(backend: &Backend) -> &'static str {
    if backend.client.relayed() {
        "preview-capabilities"
    } else {
        "api/previews"
    }
}

/// The path token, absolute content URL and capability of a relayed preview. The host serves
/// it from an isolated loopback origin that keeps the remote token in its path, or, to a remote
/// client, from a path of its own named after the capability.
fn relay_content(
    base: &str,
    value: &serde_json::Value,
    token: &str,
) -> Option<(String, String, String)> {
    let capability = value["capability"].as_str().filter(|s| !s.is_empty())?;
    let content = value["contentUrl"].as_str().filter(|s| !s.is_empty())?;
    let within = |path: &str, token: &str| {
        path.strip_prefix("/previews/")
            .and_then(|rest| rest.strip_prefix(token))
            .is_some_and(|rest| rest.starts_with('/'))
    };
    if content.starts_with('/') {
        let host = &base[..base.rfind("api/backends/")?];
        return within(content, capability).then(|| {
            (
                capability.to_owned(),
                format!("{}{content}", host.trim_end_matches('/')),
                capability.to_owned(),
            )
        });
    }
    let url = reqwest::Url::parse(content).ok()?;
    (url.scheme() == "http" && within(url.path(), token))
        .then(|| (token.to_owned(), content.to_owned(), capability.to_owned()))
}

/// Releases a preview by its `PreviewSession::release_key`.
pub async fn delete(backend: &Backend, key: &str) -> Result<()> {
    let encoded = crate::sidecars::encode_component(key);
    let response = backend
        .client
        .delete(format!("{}{}/{encoded}", backend.base, route(backend)))
        .send()
        .await?;
    if !response.status().is_success() && response.status() != reqwest::StatusCode::NOT_FOUND {
        return Err(PreviewError::RequestFailed(Some(response.status().as_u16())).into());
    }
    Ok(())
}

/// Bounded linear navigation journal matching `packages/ui/src/lib/browser-history.ts`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrowserHistory {
    entries: Vec<(String, Option<String>)>,
    index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameHistoryAction {
    Load,
    SameLengthLoad,
    Visit,
    Replace,
    Traverse,
}

impl BrowserHistory {
    pub fn new(initial: impl Into<String>) -> Self {
        Self {
            entries: vec![(initial.into(), None)],
            index: 0,
        }
    }

    pub fn current(&self) -> Option<&str> {
        self.entries.get(self.index).map(|(url, _)| url.as_str())
    }

    pub fn urls(&self) -> Vec<String> {
        self.entries.iter().map(|(url, _)| url.clone()).collect()
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn from_urls(urls: Vec<String>, index: usize) -> Option<Self> {
        if urls.is_empty() {
            return None;
        }
        let target = index.min(urls.len() - 1);
        let mut kept = Vec::new();
        let mut mapped = 0;
        for (i, url) in urls.into_iter().enumerate() {
            if url.len() > MAX_URL_LEN || !is_allowed_url(&url) {
                continue;
            }
            if i <= target {
                mapped = kept.len();
            }
            kept.push(url);
        }
        if kept.is_empty() {
            return None;
        }
        if kept.len() > MAX_HISTORY_ENTRIES {
            let max_start = kept.len() - MAX_HISTORY_ENTRIES;
            let start = mapped
                .saturating_sub(MAX_HISTORY_ENTRIES / 2)
                .min(max_start);
            kept.drain(..start);
            kept.truncate(MAX_HISTORY_ENTRIES);
            mapped -= start;
        }
        Some(Self {
            entries: kept.into_iter().map(|url| (url, None)).collect(),
            index: mapped,
        })
    }

    pub fn can_back(&self) -> bool {
        self.index > 0 && !self.entries.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.entries.is_empty() && self.index + 1 < self.entries.len()
    }

    pub fn visit(&mut self, url: impl Into<String>) {
        let url = url.into();
        if self.current() == Some(url.as_str()) {
            return;
        }
        self.push((url, None));
    }

    fn push(&mut self, entry: (String, Option<String>)) {
        self.discard_forward();
        self.entries.push(entry);
        if self.entries.len() > MAX_HISTORY_ENTRIES {
            self.entries.remove(0);
        }
        self.index = self.entries.len() - 1;
    }

    pub fn discard_forward(&mut self) {
        self.entries.truncate(self.index + 1);
    }

    pub fn replace_current(&mut self, url: String) {
        if let Some((current, _)) = self.entries.get_mut(self.index) {
            *current = url;
        } else {
            self.visit(url);
        }
    }

    pub fn record_frame(&mut self, url: String, key: String, action: FrameHistoryAction) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|(_, id)| id.as_ref() == Some(&key))
        {
            self.index = index;
            self.entries[index].0 = url;
            return;
        }
        let entry = (url, Some(key));
        if let Some(current) = self.entries.get_mut(self.index)
            && (action == FrameHistoryAction::Replace
                || action == FrameHistoryAction::SameLengthLoad
                || (action == FrameHistoryAction::Load && current.1.is_none())
                || (current.0 == entry.0 && current.1.is_none()))
        {
            *current = entry;
        } else {
            self.push(entry);
        }
    }

    pub fn await_frame(&mut self) {
        if let Some(current) = self.entries.get_mut(self.index) {
            current.1 = None;
        }
    }

    pub fn frame_step(&self, forward: bool) -> Option<&str> {
        let index = if forward {
            self.index.checked_add(1)?
        } else {
            self.index.checked_sub(1)?
        };
        self.entries.get(index)?.1.as_deref()
    }

    pub fn reconcile_native_traversal(
        &mut self,
        url: &str,
        can_forward: bool,
        previously_could_forward: bool,
    ) -> bool {
        if self.current() == Some(url) {
            return true;
        }
        if can_forward
            && let Some(index) = self.entries[..self.index]
                .iter()
                .rposition(|(existing, _)| existing == url)
        {
            self.index = index;
            return true;
        }
        // A real Forward step can exhaust the native history only at the journal's last entry.
        let next_is_last = self.index + 2 == self.entries.len();
        if (can_forward || (previously_could_forward && next_is_last))
            && self
                .entries
                .get(self.index + 1)
                .is_some_and(|(next, _)| next == url)
        {
            self.index += 1;
            return true;
        }
        false
    }

    pub fn back(&mut self) -> Option<&str> {
        if !self.can_back() {
            return None;
        }
        self.index -= 1;
        self.current()
    }

    pub fn forward(&mut self) -> Option<&str> {
        if !self.can_forward() {
            return None;
        }
        self.index += 1;
        self.current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_normalization_rejects_credentials_and_non_http_schemes() {
        assert_eq!(
            normalize_url("localhost:3000/app?q=1").unwrap(),
            "http://localhost:3000/app?q=1"
        );
        assert_eq!(
            normalize_url("127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080/"
        );
        assert_eq!(
            normalize_url("staging.example.com/demo").unwrap(),
            "https://staging.example.com/demo"
        );
        assert_eq!(
            normalize_url("http://example.com").unwrap(),
            "http://example.com/"
        );
        for invalid in [
            "",
            "   ",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "data:text/html,<h1>x</h1>",
            "ftp://example.com",
            "https://user:pass@example.com/",
            "http://user@localhost:3000/",
        ] {
            assert!(
                normalize_url(invalid).is_err(),
                "must reject invalid url: {invalid}"
            );
        }
    }

    #[test]
    fn visiting_the_next_url_as_a_new_branch_discards_later_pages() {
        let mut history = BrowserHistory::new("a");
        history.visit("b");
        history.visit("c");
        assert_eq!(history.back(), Some("b"));
        assert_eq!(history.back(), Some("a"));

        let mut traversal = history.clone();
        assert!(traversal.reconcile_native_traversal("b", true, true));
        assert_eq!(traversal.forward(), Some("c"));

        // The guest followed a new link to B, so the browser has no forward entry.
        if !history.reconcile_native_traversal("b", false, true) {
            history.visit("b");
        }
        assert_eq!(history.current(), Some("b"));
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn history_journal_navigates_and_truncates_forward_branch() {
        let mut history = BrowserHistory::new("http://localhost:3000/");
        assert!(!history.can_back());
        assert!(!history.can_forward());

        history.visit("http://localhost:3000/a");
        history.visit("http://localhost:3000/b");
        assert!(history.can_back());
        assert!(!history.can_forward());
        assert_eq!(history.back(), Some("http://localhost:3000/a"));
        assert!(history.can_forward());
        assert_eq!(history.forward(), Some("http://localhost:3000/b"));
        assert_eq!(history.back(), Some("http://localhost:3000/a"));

        history.visit("http://localhost:3000/c");
        assert!(!history.can_forward());
        assert_eq!(history.current(), Some("http://localhost:3000/c"));
    }

    #[test]
    fn from_urls_filters_invalid_entries_and_bounds_window_around_index() {
        assert!(BrowserHistory::from_urls(Vec::new(), 0).is_none());
        assert!(
            BrowserHistory::from_urls(
                vec!["javascript:alert(1)".into(), "file:///etc/passwd".into()],
                0
            )
            .is_none()
        );

        let restored = BrowserHistory::from_urls(
            vec![
                "http://localhost:3000/a".into(),
                "javascript:alert(1)".into(),
                "http://localhost:3000/b".into(),
                "https://user:pass@example.com/secret".into(),
                "https://example.com/c".into(),
            ],
            2,
        )
        .unwrap();
        assert_eq!(
            restored.urls(),
            vec![
                "http://localhost:3000/a",
                "http://localhost:3000/b",
                "https://example.com/c",
            ]
        );
        assert_eq!(restored.index(), 1);
        assert_eq!(restored.current(), Some("http://localhost:3000/b"));
        assert!(restored.can_back());
        assert!(restored.can_forward());

        let many: Vec<String> = (0..100)
            .map(|i| format!("http://localhost:3000/page/{i}"))
            .collect();
        for target in [0, 50, 99] {
            let bounded = BrowserHistory::from_urls(many.clone(), target).unwrap();
            assert_eq!(bounded.len(), MAX_HISTORY_ENTRIES);
            assert_eq!(
                bounded.current(),
                Some(format!("http://localhost:3000/page/{target}").as_str())
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn create_and_delete_preview_round_trip() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut s1, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = s1.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(req.starts_with("POST /api/previews "));
                let body = r#"{"token":"tok-1","sessionId":"ses-1","targetUrl":"http://localhost:3000/","proxyUrl":"/previews/tok-1/","createdAt":"t"}"#;
                s1.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();

                let (mut s2, _) = listener.accept().await.unwrap();
                let n = s2.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(req.starts_with("DELETE /api/previews/tok-1 "));
                s2.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            });

            let backend =
                Backend::unauthenticated(&format!("http://127.0.0.1:{}/", addr.port())).unwrap();
            let created = create(&backend, "ses-1", "localhost:3000").await.unwrap();
            assert_eq!(created.token, "tok-1");
            assert_eq!(
                created.resolved_proxy_url(&backend.base),
                format!("http://127.0.0.1:{}/previews/tok-1/", addr.port())
            );
            delete(&backend, created.release_key()).await.unwrap();
            server.await.unwrap();
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_saved_server_preview_is_issued_and_released_as_a_host_capability() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let addr = listener.local_addr().unwrap();
            let content = "http://cap-1.preview.localhost:4999/previews/tok-1/";
            let server = tokio::spawn(async move {
                let (mut s1, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = s1.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                assert!(req.starts_with("post /api/backends/a/preview-capabilities "));
                assert!(req.contains(&format!(
                    "x-codenomad-backend-authority: {}",
                    "a".repeat(43)
                )));
                let body = format!(
                    r#"{{"token":"tok-1","sessionId":"ses-1","targetUrl":"http://localhost:3000/","proxyUrl":"/previews/tok-1/","createdAt":"t","capability":"cap-1","contentUrl":"{content}"}}"#
                );
                s1.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();

                let (mut s2, _) = listener.accept().await.unwrap();
                let n = s2.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(req.starts_with("DELETE /api/backends/a/preview-capabilities/cap-1 "));
                s2.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            });

            let host =
                Backend::unauthenticated(&format!("http://127.0.0.1:{}/", addr.port())).unwrap();
            let base = format!("{}api/backends/a/", host.base);
            let proof = reqwest::header::HeaderValue::from_str(&"a".repeat(43)).unwrap();
            let backend = Backend {
                client: host.client.for_relay(base.clone(), proof, None),
                base,
                ..host
            };
            let created = create(&backend, "ses-1", "localhost:3000").await.unwrap();
            // The remote token still names the content path; the capability releases it.
            assert_eq!(created.token, "tok-1");
            assert_eq!(created.resolved_proxy_url(&backend.base), content);
            assert_eq!(created.release_key(), "cap-1");
            delete(&backend, created.release_key()).await.unwrap();
            server.await.unwrap();
        });
    }

    #[test]
    fn a_relayed_content_url_must_stay_inside_its_own_preview() {
        let base = "https://host.test/api/backends/a/";
        let answer = |content: &str| json!({"capability": "cap-1", "contentUrl": content});
        // A remote client receives a path on the host, named after the capability.
        assert_eq!(
            relay_content(base, &answer("/previews/cap-1/app"), "tok-1"),
            Some((
                "cap-1".into(),
                "https://host.test/previews/cap-1/app".into(),
                "cap-1".into()
            ))
        );
        for foreign in [
            "/previews/tok-1/",
            "/previews/cap-10/",
            "/api/auth/status",
            "http://cap-1.preview.localhost:4999/previews/other/",
            "https://cap-1.preview.localhost:4999/previews/tok-1/",
            "",
        ] {
            assert_eq!(
                relay_content(base, &answer(foreign), "tok-1"),
                None,
                "{foreign}"
            );
        }
    }
}
