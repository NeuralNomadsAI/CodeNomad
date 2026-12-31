//! State structs and hardened path normalization for Web Preview and SideCar views.
use crate::backend::Backend;
use codenomad_client::{
    previews::BrowserHistory,
    sidecars::{PrefixMode, SideCar},
};
use rune::edit::TextEdit;

/// A preview page belongs to the tab it was opened in: each tab has its own page of a conversation.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PreviewKey {
    pub(crate) tab: String,
    pub(crate) session: String,
}

impl PreviewKey {
    pub(crate) fn new(tab: impl Into<String>, session: impl Into<String>) -> Self {
        Self {
            tab: tab.into(),
            session: session.into(),
        }
    }

    /// A SideCar belongs to no conversation: its own key stands in for one.
    pub(super) fn sidecar(key: String) -> Self {
        Self::new("", key)
    }
}

#[derive(Clone)]
pub(crate) struct SessionPreview {
    /// The tab has the page: shown, behind the chat or floating. Otherwise only its history is kept.
    pub(crate) open: bool,
    pub(super) source: Option<codenomad_client::http::ServerSource>,
    pub(crate) target_url: String,
    pub(crate) resolved_url: String,
    pub(crate) proxy_token: Option<String>,
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "android",
        target_os = "ios"
    ))]
    pub(super) proxy_site: Option<super::bridge::Site>,
    /// Released instead of the token when a saved server's host issued the preview.
    pub(super) proxy_capability: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) bridge: Option<codenomad_client::previews::Lease>,
    pub(crate) proxy_backend: Option<Backend>,
    pub(crate) proxy_request_id: u64,
    pub(crate) address: TextEdit,
    pub(crate) history: BrowserHistory,
    pub(crate) native_can_back: bool,
    pub(crate) native_can_forward: bool,
    pub(super) native_history_known: bool,
    pub(super) native_restore: Option<BrowserHistory>,
    pub(crate) error: Option<String>,
    pub(crate) loading: bool,
    pub(crate) restricted: bool,
    pub(super) viewport: super::viewport_picker::Preset,
}

impl SessionPreview {
    pub(super) fn matches_source(
        &self,
        source: Option<&codenomad_client::http::ServerSource>,
    ) -> bool {
        match (&self.source, source) {
            (Some(current), Some(next)) => current.same_server(next),
            (None, None) => true,
            _ => false,
        }
    }

    pub(crate) fn new(url: String, restricted: bool) -> Self {
        Self::from_history(BrowserHistory::new(url), restricted)
    }

    pub(super) fn from_history(history: BrowserHistory, restricted: bool) -> Self {
        let url = history
            .current()
            .unwrap_or(codenomad_client::previews::DEFAULT_PREVIEW_URL)
            .to_owned();
        Self {
            open: false,
            source: None,
            address: TextEdit::new(&url),
            history,
            resolved_url: if restricted {
                String::new()
            } else {
                url.clone()
            },
            target_url: url,
            proxy_token: None,
            #[cfg(any(
                target_os = "windows",
                target_os = "macos",
                target_os = "linux",
                target_os = "android",
                target_os = "ios"
            ))]
            proxy_site: None,
            proxy_capability: None,
            #[cfg(not(target_arch = "wasm32"))]
            bridge: None,
            proxy_backend: None,
            proxy_request_id: 0,
            native_can_back: false,
            native_can_forward: false,
            native_history_known: false,
            native_restore: None,
            error: None,
            loading: false,
            restricted,
            viewport: Default::default(),
        }
    }

    pub(crate) fn can_navigate_resolved(&self) -> bool {
        if self.restricted {
            self.proxy_token.is_some() && !self.resolved_url.is_empty()
        } else {
            !self.resolved_url.is_empty()
        }
    }

    /// Keep Back entries live only within the issuing connection and application origin.
    pub(super) fn proxy_url_for(&self, backend: &Backend, target: &str) -> Option<String> {
        use url::{Position::BeforePath, Url};

        let issuer = self.proxy_backend.as_ref()?;
        if issuer.base != backend.base || !issuer.client.same_connection(&backend.client) {
            return None;
        }
        let current = Url::parse(&self.target_url).ok()?;
        let next = Url::parse(target).ok()?;
        if current[..BeforePath] != next[..BeforePath] {
            return None;
        }
        if self.resolved_url == self.target_url {
            #[cfg(any(
                target_os = "android",
                target_os = "ios",
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))]
            return self
                .proxy_site
                .as_ref()
                .filter(|site| site.serves(target))
                .map(|_| target.to_owned());
        }
        let resolved = Url::parse(&self.resolved_url).ok()?;
        let prefix = format!("/previews/{}", self.proxy_token.as_deref()?);
        resolved.path().strip_prefix(&prefix)?.strip_prefix('/')?;
        Some(format!(
            "{}{prefix}{}",
            &resolved[..BeforePath],
            &next[BeforePath..]
        ))
    }

    /// The site a proxied preview's content address stands for.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn site(&self) -> Option<super::bridge::Site> {
        self.proxy_site.clone()
    }

    pub(super) fn record_location(&mut self, url: String) {
        self.set_location(&url);
        self.visit(url);
    }

    /// Shows the page open on the server's computer instead of the one asked for. A preview that
    /// never went anywhere forgets its default address.
    pub(super) fn adopt_host_page(&mut self, url: String) {
        if self.history.len() == 1
            && self.history.current() == Some(codenomad_client::previews::DEFAULT_PREVIEW_URL)
        {
            self.history = BrowserHistory::new(url.clone());
        }
        self.record_location(url);
    }

    fn set_location(&mut self, url: &str) {
        if !self.address.focused
            || (self.address.text == self.target_url && !self.address.is_composing())
        {
            self.address.replace_text(url);
        }
        self.target_url = url.to_owned();
    }

    pub(super) fn record_native_location(&mut self, url: String, previously_could_forward: bool) {
        if self.history.reconcile_native_traversal(
            &url,
            self.native_can_forward,
            previously_could_forward,
        ) {
            self.set_location(&url);
        } else if self.native_history_known && !self.native_can_back {
            self.set_location(&url);
            self.history.replace_current(url);
        } else {
            self.record_location(url);
        }
    }

    pub(super) fn visit(&mut self, url: String) {
        if self.history.current() != Some(url.as_str())
            && let Some(restored) = &mut self.native_restore
        {
            restored.discard_forward();
        }
        self.history.visit(url);
    }

    #[cfg(any(test, target_arch = "wasm32"))]
    pub(super) fn record_frame_location(
        &mut self,
        path: &str,
        key: String,
        action: super::bridge::HistoryAction,
    ) -> Option<bool> {
        use super::bridge::{path_url, proxy_location};
        if !self.can_navigate_resolved() {
            return None;
        }
        let url = path_url(&self.target_url, path)?.to_string();
        self.resolved_url = proxy_location(&self.resolved_url, path)?;
        let changed = self.target_url != url;
        let before = (self.history.can_back(), self.history.can_forward());
        self.history.record_frame(url.clone(), key, action);
        if changed {
            self.set_location(&url);
        }
        Some(changed || before != (self.history.can_back(), self.history.can_forward()))
    }

    pub(crate) fn can_back(&self, native_active: bool) -> bool {
        if native_active && self.native_history_known {
            self.native_can_back
                || self
                    .native_restore
                    .as_ref()
                    .is_some_and(BrowserHistory::can_back)
        } else {
            self.history.can_back()
        }
    }

    pub(crate) fn can_forward(&self, native_active: bool) -> bool {
        if native_active && self.native_history_known {
            self.native_can_forward
                || self
                    .native_restore
                    .as_ref()
                    .is_some_and(BrowserHistory::can_forward)
        } else {
            self.history.can_forward()
        }
    }

    pub(super) fn restore_native_step(&mut self, forward: bool) -> Option<String> {
        let step = if forward {
            BrowserHistory::forward
        } else {
            BrowserHistory::back
        };
        let restored = self.native_restore.as_mut()?;
        let url = step(restored)?.to_owned();
        if step(&mut self.history) != Some(url.as_str()) {
            self.history = restored.clone();
        }
        Some(url)
    }
}

/// Split native notifications belong to one navigation. Only a source arriving
/// first needs a provisional journal until the engine reports its history.
#[derive(Clone)]
pub(super) enum PendingSideCarEvent {
    Source,
    History(BrowserHistory),
}

#[derive(Clone)]
pub(crate) struct SideCarPreview {
    pub(crate) sidecar: SideCar,
    pub(crate) backend: Backend,
    pub(crate) current_url: String,
    pub(crate) path_edit: TextEdit,
    pub(crate) history: BrowserHistory,
    pub(super) pending_event: Option<PendingSideCarEvent>,
    pub(crate) native_can_back: bool,
    pub(crate) native_can_forward: bool,
    pub(crate) error: Option<String>,
    /// A saved server's SideCar: shown as that server's preview content, without the application
    /// privileges a host SideCar has.
    pub(crate) remote: Option<RemoteContent>,
    /// This app runs the server on this computer, so the SideCar's loopback port is reachable here.
    pub(super) own_server: bool,
}

/// The content capability a saved server's SideCar is shown through.
#[derive(Clone, Default)]
pub(crate) struct RemoteContent {
    pub(super) registrations: crate::launcher::remote_sidecars::ListRefresh,
    pub(super) verified: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) bridge: Option<codenomad_client::previews::Lease>,
    /// The content address standing for the SideCar's root, once issued.
    pub(crate) base: Option<String>,
    /// What `previews::delete` takes to release it.
    pub(crate) release: Option<String>,
}

impl SideCarPreview {
    pub(crate) fn isolated(backend: &Backend) -> bool {
        backend.client.relayed() || backend.client.pinned_transport()
    }

    pub(crate) fn new(sidecar: SideCar, backend: Backend, own_server: bool) -> Self {
        let remote = Self::isolated(&backend).then(RemoteContent::default);
        let mut preview = Self {
            sidecar,
            backend,
            path_edit: TextEdit::new("/"),
            history: BrowserHistory::new(String::new()),
            pending_event: None,
            current_url: String::new(),
            native_can_back: false,
            native_can_forward: false,
            error: None,
            remote,
            own_server,
        };
        if preview.remote.is_none() {
            preview.current_url = format!("{}/", preview.base_url_prefix());
            preview.history = BrowserHistory::new(preview.current_url.clone());
        }
        preview
    }

    /// Shown at the tool's own address, so files it loads from the root reach it. The server's own
    /// port stays on the proxy, which refuses it; its HTTPS port speaks only TLS and its tunnel
    /// port rejects a loopback `Host`. Port 80 does too: browsers drop it from the address, which
    /// the view's origin lock compares as text.
    pub(super) fn direct(&self) -> bool {
        self.own_server
            && self.remote.is_none()
            && self.sidecar.prefix_mode == PrefixMode::Strip
            && self.sidecar.insecure
            && self.sidecar.port != 80
            && url::Url::parse(&self.backend.base)
                .is_ok_and(|base| base.port_or_known_default() != Some(self.sidecar.port))
    }

    /// The path the view stays under on its origin. Empty tells `ensure` the SideCar is direct.
    pub(super) fn allowed_path(&self) -> String {
        if self.direct() {
            String::new()
        } else {
            self.sidecar.proxy_base_path()
        }
    }

    /// The address a saved server reaches its own SideCar at, under its own prefix in preserve
    /// mode, as its `/sidecars/<id>/` proxy would.
    pub(crate) fn remote_target(&self) -> String {
        let mut target = self.sidecar.direct_url();
        if self.sidecar.prefix_mode == PrefixMode::Preserve {
            target.push_str(self.sidecar.proxy_base_path().trim_start_matches('/'));
            target.push('/');
        }
        target
    }

    /// Records the issued content capability and shows the SideCar's root through it.
    pub(crate) fn set_remote_content(&mut self, content_url: &str, release: String) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        remote.base = Some(content_url.trim_end_matches('/').to_owned());
        remote.release = Some(release);
        self.current_url = content_url.to_owned();
        self.history = BrowserHistory::new(content_url.to_owned());
        self.path_edit = TextEdit::new("/");
        self.error = None;
    }

    /// The capability to release once this SideCar stops showing.
    pub(crate) fn remote_release(&self) -> Option<&str> {
        self.remote.as_ref()?.release.as_deref()
    }

    pub(crate) fn locked_base_label(&self) -> String {
        let host = format!("{}:{}", self.sidecar.name, self.sidecar.port);
        if self.sidecar.prefix_mode == PrefixMode::Preserve {
            format!("{host}{}", self.sidecar.proxy_base_path())
        } else {
            host
        }
    }

    /// A direct view is locked to its port and has its own store: another endpoint needs a new view.
    pub(crate) fn platform_key(&self) -> String {
        let mut key = format!(
            "{}::{}::{}",
            self.backend.base, self.backend.client_id, self.sidecar.id
        );
        if self.direct() {
            key.push_str(&format!("::{}", self.sidecar.port));
        }
        key
    }

    pub(crate) fn base_url_prefix(&self) -> String {
        if let Some(remote) = &self.remote {
            return remote.base.clone().unwrap_or_default();
        }
        if self.direct() {
            return self.sidecar.direct_url().trim_end_matches('/').to_owned();
        }
        format!(
            "{}{}",
            self.backend.base.trim_end_matches('/'),
            self.sidecar.proxy_base_path()
        )
    }

    /// Normalize a user-entered SideCar relative path so it can never escape `base_url_prefix`.
    ///
    /// Backslashes are treated as `/`, `.` and `..` (including percent-encoded variants) are
    /// resolved segment-by-segment clamped at the SideCar root, and query/fragment are preserved.
    pub(crate) fn resolve_relative_path(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        let (path_and_query, fragment) = match trimmed.split_once('#') {
            Some((before, frag)) => (before, Some(frag)),
            None => (trimmed, None),
        };
        let (raw_path, query) = match path_and_query.split_once('?') {
            Some((before, q)) => (before, Some(q)),
            None => (path_and_query, None),
        };
        let normalized_slashes = if raw_path.contains('\\') {
            std::borrow::Cow::Owned(raw_path.replace('\\', "/"))
        } else {
            std::borrow::Cow::Borrowed(raw_path)
        };
        let mut segments: Vec<&str> = Vec::new();
        for segment in normalized_slashes.split('/') {
            if segment.is_empty() || segment == "." || segment.eq_ignore_ascii_case("%2e") {
                continue;
            }
            if segment == ".."
                || segment.eq_ignore_ascii_case("%2e%2e")
                || segment.eq_ignore_ascii_case(".%2e")
                || segment.eq_ignore_ascii_case("%2e.")
            {
                segments.pop();
                continue;
            }
            segments.push(segment);
        }
        let trailing_slash = normalized_slashes.ends_with('/') && !segments.is_empty();
        let mut out = self.base_url_prefix();
        out.push('/');
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                out.push('/');
            }
            out.push_str(segment);
        }
        if trailing_slash {
            out.push('/');
        }
        if let Some(q) = query {
            out.push('?');
            out.push_str(q);
        }
        if let Some(f) = fragment {
            out.push('#');
            out.push_str(f);
        }
        out
    }

    pub(crate) fn display_path_from_url(&self, url: &str) -> String {
        let prefix = self.base_url_prefix();
        // Some tools redirect their direct address to `localhost`.
        let alias = format!("http://localhost:{}", self.sidecar.port);
        let tail = url
            .strip_prefix(&prefix)
            .or_else(|| url.strip_prefix(&alias).filter(|_| self.direct()));
        let Some(tail) = tail else {
            return "/".to_owned();
        };
        if tail.is_empty() {
            "/".to_owned()
        } else if tail.starts_with('/') {
            tail.to_owned()
        } else if tail.starts_with('?') || tail.starts_with('#') {
            format!("/{tail}")
        } else {
            // Do not match a sibling SideCar whose ID shares the same prefix (e.g. `docs` vs `docs2`).
            "/".to_owned()
        }
    }
}

pub(crate) fn apply_remote_sidecar_change(
    s: &mut crate::State,
    backend: &Backend,
    id: &str,
    saved: Option<&SideCar>,
    tx: &mut rune::Tx,
) {
    crate::launcher::remote_sidecars::apply_change(s, backend, id, saved);
    if s.preview.active_sidecar.as_ref().is_some_and(|active| {
        active.sidecar.id == id
            && crate::launcher::remote_sidecars::same_remote_server(&active.backend, backend)
    }) {
        if let Some(saved) = saved {
            super::saved_remote_sidecar(s, saved, tx);
        } else {
            super::close_sidecar_preview(s, tx);
        }
    }
}
