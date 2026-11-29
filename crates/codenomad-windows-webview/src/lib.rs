//! Native child WebView2 host for CodeNomad Rune (Tauri embedded-view technique).
//!
//! Attaches an isolated WebView2 child controller directly to Rune's parent `HWND`,
//! synchronized with measured viewport bounds and automatically hidden under modals,
//! menus, palettes and drawers.
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(target_os = "windows")]
mod windows_impl;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Physical pixel rectangle inside the parent window's client area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Bounds {
    pub const MAX_EXTENT: u32 = 16_384;

    pub fn validate(self) -> Result<(), &'static str> {
        if self.width == 0
            || self.height == 0
            || self.width > Self::MAX_EXTENT
            || self.height > Self::MAX_EXTENT
        {
            return Err("Invalid browser target bounds");
        }
        Ok(())
    }

    /// Convert logical Rune layout bounds `[x, y, w, h]` and display scale into physical pixels.
    pub fn from_logical(rect: [f32; 4], scale: f64) -> Option<Self> {
        if !scale.is_finite() || scale <= 0.0 || rect.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let x = (f64::from(rect[0]) * scale).round();
        let y = (f64::from(rect[1]) * scale).round();
        let right = (f64::from(rect[0] + rect[2]) * scale).round();
        let bottom = (f64::from(rect[1] + rect[3]) * scale).round();
        let width = (right - x).max(0.0);
        let height = (bottom - y).max(0.0);
        if width < 1.0 || height < 1.0 {
            return None;
        }
        let bounds = Self {
            x: x as i32,
            y: y as i32,
            width: width as u32,
            height: height as u32,
        };
        bounds.validate().ok()?;
        Some(bounds)
    }
}

/// Profile + config scoped storage identity matching Tauri's `embedded_view::StorageIdentity`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageIdentity {
    profile: String,
    config: String,
}

impl StorageIdentity {
    pub fn new(profile: impl Into<String>, config: impl Into<String>) -> Self {
        Self {
            profile: profile.into(),
            config: config.into(),
        }
    }

    pub fn identifier(&self, domain: &str) -> [u8; 16] {
        let mut hash = Sha256::new();
        for part in [domain, self.profile.as_str(), self.config.as_str()] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        hash.finalize()[..16]
            .try_into()
            .expect("16-byte store identifier")
    }

    pub fn hex_id(&self, domain: &str) -> String {
        let bytes = self.identifier(domain);
        let mut out = String::with_capacity(32);
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for byte in bytes {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    pub fn storage_dir(&self, root: &Path, kind: ViewKind) -> PathBuf {
        root.join("webview2")
            .join(kind.folder_name())
            .join(self.hex_id(kind.domain()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    WebPreview,
    SideCar,
}

impl ViewKind {
    pub const fn domain(self) -> &'static str {
        match self {
            Self::WebPreview => "browser/shared-v1",
            Self::SideCar => "sidecars/shared-v1",
        }
    }

    pub const fn folder_name(self) -> &'static str {
        match self {
            Self::WebPreview => "browser",
            Self::SideCar => "sidecars",
        }
    }
}

/// Strict credential-free HTTP(S) check for user/host-initiated navigations.
pub fn is_allowed_navigation_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 || trimmed.contains(char::is_control) {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    !authority.is_empty() && !authority.contains('@')
}

/// Typed WebView error codes so UI callers map errors cleanly to localized i18n copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewError {
    InvalidWindowHandle,
    InvalidUrl,
    InvalidBounds,
    StorageInitFailed,
    UnsupportedPlatform,
    RuntimeInitFailed,
    NavigationFailed,
}

impl std::fmt::Display for WebViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self {
            Self::InvalidWindowHandle => "invalid_window_handle",
            Self::InvalidUrl => "invalid_url",
            Self::InvalidBounds => "invalid_bounds",
            Self::StorageInitFailed => "storage_init_failed",
            Self::UnsupportedPlatform => "unsupported_platform",
            Self::RuntimeInitFailed => "runtime_init_failed",
            Self::NavigationFailed => "navigation_failed",
        };
        f.write_str(label)
    }
}

impl std::error::Error for WebViewError {}

/// Session cookie injected into the child WebView2 profile before its initial navigation
/// (used for authenticated SideCar proxy views against the owning CodeNomad server).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieSeed {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
}

/// Site-initiated navigation policy matching Tauri's `embedded_view::site_url_allowed`.
pub fn site_url_allowed(raw: &str, origin: Option<&str>) -> bool {
    if is_allowed_navigation_url(raw) || raw == "about:blank" {
        return true;
    }
    if let Some(inner) = raw.strip_prefix("blob:")
        && is_allowed_navigation_url(inner)
        && let Some(expected) = origin
    {
        return extract_origin(inner).as_deref() == Some(expected);
    }
    false
}

/// Download URL policy matching Tauri's `embedded_view/browser.rs::download`:
/// restricted views never download; unrestricted views allow credential-free HTTP(S),
/// same-origin `blob:`, and `data:` URLs only.
pub fn download_url_allowed(raw: &str, restricted: bool, origin: Option<&str>) -> bool {
    if restricted {
        return false;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_control) {
        return false;
    }
    if is_allowed_navigation_url(trimmed) {
        return true;
    }
    if trimmed.len() >= 5 && trimmed[..5].eq_ignore_ascii_case("data:") {
        return true;
    }
    if let Some(inner) = trimmed
        .strip_prefix("blob:")
        .or_else(|| trimmed.strip_prefix("BLOB:"))
        && is_allowed_navigation_url(inner)
        && let Some(expected) = origin
    {
        return extract_origin(inner).as_deref() == Some(expected);
    }
    false
}

/// True when `raw` points to a capability-bearing `/previews/` route that must never escape to the
/// system browser via `NewWindowRequested`.
pub fn is_private_preview_url(raw: &str) -> bool {
    let Some((_, rest)) = raw.trim().split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let path = &rest[authority_end..];
    path == "/previews" || path.starts_with("/previews/")
}

/// SideCar navigation guard: keeps top-level navigations locked to the owning server origin and
/// exact `/sidecars/<id>` prefix boundary.
pub fn sidecar_url_allowed(raw: &str, allowed_origin: &str, allowed_prefix: &str) -> bool {
    if raw == "about:blank" {
        return true;
    }
    if !is_allowed_navigation_url(raw) {
        return false;
    }
    if extract_origin(raw).as_deref() != Some(allowed_origin) {
        return false;
    }
    let Some((_, rest)) = raw.split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let after_authority = &rest[authority_end..];
    let path_end = after_authority
        .find(['?', '#'])
        .unwrap_or(after_authority.len());
    let path = &after_authority[..path_end];
    if path.contains('\\') {
        return false;
    }
    let mut depth: usize = 0;
    let mut normalized = Vec::new();
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        let lower = segment.to_ascii_lowercase();
        if segment == "." || lower == "%2e" {
            continue;
        }
        if segment == ".." || lower == "%2e%2e" || lower == ".%2e" || lower == "%2e." {
            if depth == 0 {
                return false;
            }
            normalized.pop();
            depth -= 1;
            continue;
        }
        normalized.push(segment);
        depth += 1;
    }
    let clean_path = format!("/{}", normalized.join("/"));
    let prefix = allowed_prefix.trim_end_matches('/');
    clean_path == prefix
        || clean_path
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with('/'))
}

pub fn extract_origin(raw: &str) -> Option<String> {
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebViewEvent {
    Ready,
    InitFailed(WebViewError),
    NavigationStarting(String),
    SourceChanged(String),
    NavigationCompleted {
        success: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    HistoryChanged {
        can_go_back: bool,
        can_go_forward: bool,
    },
    NewWindowRequested(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateConfig {
    pub parent_hwnd: isize,
    pub kind: ViewKind,
    pub user_data_folder: PathBuf,
    pub initial_url: String,
    pub restricted: bool,
    pub initial_cookies: Vec<CookieSeed>,
    pub allowed_path_prefix: Option<String>,
}

/// Queued commands while WebView2 environment/controller initializes asynchronously.
#[cfg(any(target_os = "windows", test))]
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct PendingOps {
    pub navigate_url: Option<String>,
    pub bounds: Option<Bounds>,
    pub visible: bool,
}

#[cfg(any(target_os = "windows", test))]
impl PendingOps {
    pub fn queue_navigate(&mut self, url: String) {
        self.navigate_url = Some(url);
    }

    pub fn set_bounds(&mut self, bounds: Bounds) {
        self.bounds = Some(bounds);
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }
}

pub struct EmbeddedWebView {
    #[cfg(target_os = "windows")]
    inner: windows_impl::PlatformWebView,
    #[cfg(not(target_os = "windows"))]
    _marker: std::marker::PhantomData<ViewKind>,
}

impl EmbeddedWebView {
    pub fn is_supported_platform() -> bool {
        cfg!(target_os = "windows")
    }

    pub fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        if config.parent_hwnd == 0 {
            return Err(WebViewError::InvalidWindowHandle);
        }
        if !is_allowed_navigation_url(&config.initial_url) {
            return Err(WebViewError::InvalidUrl);
        }
        if let Some(prefix) = config.allowed_path_prefix.as_deref() {
            let Some(origin) = extract_origin(&config.initial_url) else {
                return Err(WebViewError::InvalidUrl);
            };
            if !sidecar_url_allowed(&config.initial_url, &origin, prefix) {
                return Err(WebViewError::InvalidUrl);
            }
        }
        #[cfg(target_os = "windows")]
        {
            Ok(Self {
                inner: windows_impl::PlatformWebView::create(config, wake)?,
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = wake;
            Err(WebViewError::UnsupportedPlatform)
        }
    }

    pub fn set_bounds(&mut self, bounds: Bounds) -> Result<(), WebViewError> {
        bounds.validate().map_err(|_| WebViewError::InvalidBounds)?;
        #[cfg(target_os = "windows")]
        {
            self.inner.set_bounds(bounds)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = bounds;
            Ok(())
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        #[cfg(target_os = "windows")]
        self.inner.set_visible(visible);
        #[cfg(not(target_os = "windows"))]
        let _ = visible;
    }

    pub fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        if !is_allowed_navigation_url(url) {
            return Err(WebViewError::InvalidUrl);
        }
        #[cfg(target_os = "windows")]
        {
            self.inner.navigate(url)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = url;
            Ok(())
        }
    }

    pub fn go_back(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.go_back();
    }

    pub fn go_forward(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.go_forward();
    }

    pub fn reload(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.reload();
    }

    pub fn poll_events(&mut self) -> Vec<WebViewEvent> {
        #[cfg(target_os = "windows")]
        {
            self.inner.poll_events()
        }
        #[cfg(not(target_os = "windows"))]
        {
            Vec::new()
        }
    }

    pub fn close(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_validation_and_dpi_scaling_stay_safe() {
        assert_eq!(
            Bounds::from_logical([10.0, 20.0, 400.0, 300.0], 1.5),
            Some(Bounds {
                x: 15,
                y: 30,
                width: 600,
                height: 450,
            })
        );
        assert_eq!(Bounds::from_logical([0.0, 0.0, 0.0, 100.0], 1.0), None);
        assert_eq!(Bounds::from_logical([0.0, 0.0, 100.0, 100.0], 0.0), None);
        assert_eq!(
            Bounds::from_logical([f32::NAN, 0.0, 100.0, 100.0], 1.0),
            None
        );
        assert!(
            Bounds {
                x: 0,
                y: 0,
                width: Bounds::MAX_EXTENT + 1,
                height: 100
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn storage_identity_isolates_profiles_configs_and_view_kinds() {
        let a = StorageIdentity::new("default", "/cfg/a/config.yaml");
        let b = StorageIdentity::new("dev", "/cfg/a/config.yaml");
        let c = StorageIdentity::new("default", "/cfg/b/config.yaml");
        assert_ne!(
            a.identifier(ViewKind::WebPreview.domain()),
            b.identifier(ViewKind::WebPreview.domain())
        );
        assert_ne!(
            a.identifier(ViewKind::WebPreview.domain()),
            c.identifier(ViewKind::WebPreview.domain())
        );
        assert_ne!(
            a.storage_dir(Path::new("/data"), ViewKind::WebPreview),
            a.storage_dir(Path::new("/data"), ViewKind::SideCar)
        );
    }

    #[test]
    fn navigation_policy_blocks_credentials_and_unsafe_schemes() {
        assert!(is_allowed_navigation_url("http://localhost:3000/app"));
        assert!(is_allowed_navigation_url("https://staging.example.com/"));
        assert!(!is_allowed_navigation_url("file:///C:/Windows/win.ini"));
        assert!(!is_allowed_navigation_url("javascript:alert(1)"));
        assert!(!is_allowed_navigation_url("https://user:pass@example.com/"));

        assert!(site_url_allowed("about:blank", None));
        assert!(site_url_allowed(
            "blob:https://example.com/abc",
            Some("https://example.com")
        ));
        assert!(!site_url_allowed("blob:https://example.com/abc", None));
        assert!(!site_url_allowed(
            "blob:https://evil.example/abc",
            Some("https://example.com")
        ));

        assert!(sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs/guide?tab=1#top",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs2/guide",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs/../../api/sidecars",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://127.0.0.1:9898/sidecars/docs/%2e%2e/%2e%2e/api/sidecars",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));
        assert!(!sidecar_url_allowed(
            "http://evil.example/sidecars/docs/",
            "http://127.0.0.1:9898",
            "/sidecars/docs"
        ));

        // Download policy matches Tauri: restricted views always deny; unrestricted allows http(s)/data/same-origin blob.
        assert!(!download_url_allowed(
            "https://example.com/file.zip",
            true,
            Some("https://example.com")
        ));
        assert!(download_url_allowed(
            "https://example.com/file.zip",
            false,
            Some("https://example.com")
        ));
        assert!(download_url_allowed(
            "data:text/plain;base64,SGVsbG8=",
            false,
            None
        ));
        assert!(download_url_allowed(
            "blob:https://example.com/123",
            false,
            Some("https://example.com")
        ));
        assert!(!download_url_allowed(
            "blob:https://evil.example/123",
            false,
            Some("https://example.com")
        ));
        assert!(!download_url_allowed("file:///C:/secret.txt", false, None));
        assert!(is_private_preview_url(
            "https://host.example/previews/tok-123/index.html"
        ));
        assert!(!is_private_preview_url("https://host.example/app"));
    }

    #[test]
    fn pending_ops_retain_latest_navigation_bounds_and_visibility() {
        let mut ops = PendingOps::default();
        assert!(!ops.visible);
        ops.queue_navigate("http://localhost:3000/first".into());
        ops.queue_navigate("http://localhost:3000/second".into());
        ops.set_bounds(Bounds {
            x: 10,
            y: 20,
            width: 800,
            height: 600,
        });
        ops.set_visible(true);
        assert_eq!(
            ops.navigate_url.as_deref(),
            Some("http://localhost:3000/second")
        );
        assert!(ops.visible);
        assert_eq!(ops.bounds.unwrap().width, 800);
    }

    #[test]
    fn zero_hwnd_fails_closed_without_creating_window() {
        let wake: Wake = Arc::new(|| {});
        let result = EmbeddedWebView::create(
            CreateConfig {
                parent_hwnd: 0,
                kind: ViewKind::WebPreview,
                user_data_folder: PathBuf::from("."),
                initial_url: "http://localhost:3000/".into(),
                restricted: false,
                initial_cookies: Vec::new(),
                allowed_path_prefix: None,
            },
            wake,
        );
        assert_eq!(result.err(), Some(WebViewError::InvalidWindowHandle));
    }
}
