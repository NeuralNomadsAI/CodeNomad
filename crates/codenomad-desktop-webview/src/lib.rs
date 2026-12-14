//! Native child WebView host for CodeNomad Rune on Windows (WebView2), macOS (`WKWebView`)
//! and Linux (`WebKitGTK`), aligned with Tauri's `browser/shared-v1` storage layout.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub mod page;
pub mod policy;
pub mod storage;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use page::{KeyboardEvent, MAX_SCRIPT_UNITS, PageArg, PageOp, PointerEvent, WheelEvent};

#[cfg(target_os = "android")]
mod android_impl;
#[cfg(target_os = "android")]
mod android_install_impl;
#[cfg(target_os = "linux")]
mod linux_impl;
#[cfg(target_os = "macos")]
mod macos_impl;
#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    all(test, target_os = "windows")
))]
mod webkit_history;
#[cfg(target_os = "windows")]
mod windows_impl;

#[cfg(target_os = "android")]
pub use android_impl::android_density;

/// JNI helpers shared with the app's other Android bridges.
#[cfg(target_os = "android")]
pub mod android_jni {
    pub use crate::android_impl::{
        LocalRef, jni_clear_exception, jni_method, new_jstring, read_jstring, with_jni_env,
    };
    pub use jni_sys;
}

#[cfg(target_os = "ios")]
mod ios_backup_impl;

/// Files kept out of iOS device backups.
#[cfg(target_os = "ios")]
pub mod ios_backup {
    pub use crate::ios_backup_impl::exclude;
}

/// In-place update of the Android app through the Kotlin `ApkInstaller`.
#[cfg(target_os = "android")]
pub mod android_install {
    pub use crate::android_install_impl::{OnFailed, install, ready, staging_root};
}

pub use policy::{
    download_destination, download_url_allowed, extract_origin, is_allowed_navigation_url,
    is_private_preview_url, sidecar_url_allowed, site_url_allowed,
};
pub use storage::{
    DEFAULT_PROFILE_KEY, DEFAULT_PROFILE_NAME, ProfileScope, ResolvedStorage, StorageIdentity,
    TAURI_STABLE_IDENTIFIER, legacy_channel_key, normalize_config_identity,
    normalize_config_identity_for_platform, parse_profile_name, profile_choice_key, profile_scope,
    resolve_explicit_profile_key, resolve_storage, resolve_storage_for_platform,
};

#[cfg(target_os = "windows")]
pub use windows_impl::TAURI_SHARED_BROWSER_ARGS;

use std::{path::PathBuf, sync::Arc};

#[cfg(any(target_os = "linux", target_os = "macos"))]
const WEBKIT_MOBILE_USER_AGENT: &str =
    "Mozilla/5.0 (Mobile) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile Safari/605.1.15";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const STOP_PREVIEW_COMMENT: &str = "window.__codenomadPreviewComment?.(false) ?? ''";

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

/// Platform parent window reference extracted from Rune's `WindowHandle`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParentWindow {
    /// Win32 parent `HWND` handle.
    Win32(isize),
    /// macOS AppKit parent `NSView` pointer (`AppKitWindowHandle::ns_view`).
    AppKit(usize),
    /// Linux X11 parent `Window` XID (`XlibWindowHandle::window` / `XcbWindowHandle::window`).
    X11(u64),
    /// Linux Wayland surface (not directly embeddable via GTK3/WebKitGTK).
    Wayland,
    /// Android Activity host attached via `WebViewHost`.
    Android,
}

/// Makes a top-level window owned by another, like the preview's pop-ups: it stays above its
/// owner and minimizes with it. Linux uses the window spec's `transient_for`; macOS keeps an
/// independent window.
pub fn set_window_owner(window: ParentWindow, owner: ParentWindow) -> Result<(), WebViewError> {
    match (window, owner) {
        #[cfg(target_os = "windows")]
        (ParentWindow::Win32(window), ParentWindow::Win32(owner)) => {
            windows_impl::set_window_owner(window, owner)
        }
        _ => Err(WebViewError::UnsupportedPlatform),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewKind {
    WebPreview,
    SideCar,
    OfflineHtml,
}

impl ViewKind {
    pub const fn domain(self) -> &'static str {
        match self {
            Self::WebPreview => "browser/shared-v1",
            Self::SideCar => "sidecars/shared-v1",
            Self::OfflineHtml => "offline-html",
        }
    }

    pub const fn folder_name(self) -> &'static str {
        match self {
            Self::WebPreview => "browser",
            Self::SideCar => "sidecars",
            Self::OfflineHtml => "offline-html",
        }
    }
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

/// Session cookie injected into the child WebView store before its initial navigation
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

#[derive(Clone, Debug)]
pub struct CreateConfig {
    pub parent: ParentWindow,
    pub kind: ViewKind,
    /// File-backed storage directory (Windows WebView2 `user_data_folder` / Linux WebKitGTK data dir).
    pub storage_directory: PathBuf,
    /// 16-byte persistent `WKWebsiteDataStore` identifier for macOS 14+.
    pub data_store_identifier: [u8; 16],
    pub initial_url: String,
    /// Apply a mobile profile before loading the first page.
    pub initial_mobile: Option<[u32; 2]>,
    pub restricted: bool,
    pub initial_cookies: Vec<CookieSeed>,
    /// Optional SideCar path prefix boundary (e.g. `"/sidecars/docs"`). When set, top-level
    /// navigations are restricted to the initial URL's origin and this exact path prefix.
    pub allowed_path_prefix: Option<String>,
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
    NavigationBlocked,
}

/// Preserve initialization, document invalidation, completion, URL and history
/// independently: a burst of one kind must not erase the last of another.
#[cfg(any(test, target_os = "windows", target_os = "linux", target_os = "macos"))]
fn queue_event(events: &mut std::collections::VecDeque<WebViewEvent>, event: WebViewEvent) {
    if events.len() >= 128 {
        use std::mem::discriminant;
        let stale = events.iter().enumerate().position(|(i, queued)| {
            // Two starts tell the bridge that another navigation superseded its request,
            // even when both loaded the same URL.
            let is_start = matches!(queued, WebViewEvent::NavigationStarting(_));
            matches!(
                queued,
                WebViewEvent::NavigationBlocked | WebViewEvent::NewWindowRequested(_)
            ) || events
                .range(i + 1..)
                .chain([&event])
                .filter(|newer| discriminant(queued) == discriminant(*newer))
                .nth(usize::from(is_start))
                .is_some()
        });
        events.remove(stale.expect("more events than event kinds"));
    }
    events.push_back(event);
}

#[test]
fn history_burst_preserves_evidence_of_a_superseded_navigation() {
    use WebViewEvent::*;
    let mut events = std::collections::VecDeque::new();
    for path in ["a", "b"] {
        queue_event(
            &mut events,
            NavigationStarting(format!("https://example.test/{path}")),
        );
    }
    queue_event(
        &mut events,
        NavigationCompleted {
            success: true,
            can_go_back: true,
            can_go_forward: false,
        },
    );
    for _ in 0..256 {
        queue_event(
            &mut events,
            HistoryChanged {
                can_go_back: true,
                can_go_forward: false,
            },
        );
    }
    assert!(events.len() <= 128);
    assert_eq!(
        events[0],
        NavigationStarting("https://example.test/a".into())
    );
    assert_eq!(
        events[1],
        NavigationStarting("https://example.test/b".into())
    );
    assert!(matches!(
        events[2],
        NavigationCompleted { success: true, .. }
    ));
}

#[test]
fn navigation_survives_a_burst_before_poll() {
    use WebViewEvent::*;
    let mut events = std::collections::VecDeque::new();
    let start = NavigationStarting("https://example.test/".into());
    let completed = NavigationCompleted {
        success: true,
        can_go_back: false,
        can_go_forward: false,
    };
    let history = HistoryChanged {
        can_go_back: true,
        can_go_forward: false,
    };
    for event in [Ready, start.clone(), completed.clone(), history.clone()] {
        queue_event(&mut events, event);
    }
    for i in 0..256 {
        queue_event(
            &mut events,
            SourceChanged(format!("https://example.test/{i}")),
        );
    }
    for _ in 0..256 {
        queue_event(&mut events, history.clone());
    }
    assert!(events.len() <= 128);
    assert_eq!(events[0], Ready);
    assert_eq!(events[1], start);
    assert_eq!(events[2], completed);
    assert_eq!(events[3], SourceChanged("https://example.test/255".into()));
    assert_eq!(events.back(), Some(&history));
}

#[test]
fn startup_survives_a_burst_of_history_events() {
    let mut events = std::collections::VecDeque::new();
    queue_event(&mut events, WebViewEvent::Ready);
    for i in 0..256 {
        queue_event(
            &mut events,
            WebViewEvent::SourceChanged(format!("https://example.test/{i}")),
        );
    }
    assert_eq!(events.len(), 128);
    assert!(matches!(events.front(), Some(WebViewEvent::Ready)));
    assert!(
        matches!(events.back(), Some(WebViewEvent::SourceChanged(url)) if url.ends_with("/255"))
    );
}

/// Latest-wins queue of operations issued before async controller/cookie initialization completes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PendingOps {
    pub navigate_url: Option<String>,
    pub load_html: Option<String>,
    pub bounds: Option<(Bounds, f64)>,
    pub visible: bool,
}

impl PendingOps {
    pub fn queue_navigate(&mut self, url: String) {
        self.load_html = None;
        self.navigate_url = Some(url);
    }

    pub fn queue_html(&mut self, html: String) {
        self.navigate_url = None;
        self.load_html = Some(html);
    }

    pub fn set_bounds(&mut self, bounds: Bounds, scale: f64) {
        self.bounds = Some((bounds, scale));
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }
}

/// Platform-native child WebView handle. Always created hidden until explicit bounds &
/// unoccluded visibility are provided.
pub struct EmbeddedWebView {
    #[cfg(target_os = "windows")]
    inner: windows_impl::PlatformWebView,
    #[cfg(target_os = "macos")]
    inner: macos_impl::PlatformWebView,
    #[cfg(target_os = "linux")]
    inner: linux_impl::PlatformWebView,
    #[cfg(target_os = "android")]
    inner: android_impl::PlatformWebView,
}

#[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
type SnapshotCallback = Box<dyn FnOnce(Result<String, WebViewError>)>;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) const WEBKIT_READ_PROGRAM: &str =
    include_str!("../../../packages/opencode-plugins/src/automation/page/webkit/read.generated.js");

#[cfg(any(target_os = "linux", target_os = "macos"))]
const SNAPSHOT_PROGRAM: &str = concat!(
    "(() => { const request = '{\"op\":\"tree\"}';",
    include_str!("../../../packages/opencode-plugins/src/automation/page/webkit/read.generated.js"),
    "})()"
);

impl EmbeddedWebView {
    /// Read the native guest's accessibility tree. The host chooses the fixed reader.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn snapshot(
        &self,
        callback: impl FnOnce(Result<String, WebViewError>) + 'static,
    ) -> Result<(), WebViewError> {
        self.inner.snapshot(Box::new(callback))
    }

    /// Execute one validated closed semantic page operation against the native WebPreview.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn page_op(
        &self,
        op: PageOp,
        expected_document: Option<&str>,
        callback: impl FnOnce(Result<String, WebViewError>) + 'static,
    ) -> Result<(), WebViewError> {
        self.inner
            .page_op(op, expected_document, Box::new(callback))
    }

    /// Agent traversal of the neighbour captured by `PageOp::History`.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn traverse_history(&self, forward: bool) -> Result<(), WebViewError> {
        self.inner.traverse_history(forward)
    }

    /// Read buffered raw CDP diagnostic events after sequence `after` (Windows WebView2 only).
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn read_diagnostics(&self, after: u64) -> Result<String, WebViewError> {
        self.inner.read_diagnostics(after)
    }

    /// Start a fresh diagnostic epoch on explicit tab open so old-page events do not leak.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn restart_diagnostics(&self) {
        self.inner.restart_diagnostics();
    }

    /// Read the current document title synchronously when available.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn title(&self) -> Option<String> {
        self.inner
            .title()
            .map(|title| title.chars().take(2_048).collect())
    }

    pub fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        if !is_allowed_navigation_url(&config.initial_url) {
            return Err(WebViewError::InvalidUrl);
        }
        if let Some(prefix) = &config.allowed_path_prefix {
            let Some(origin) = extract_origin(&config.initial_url) else {
                return Err(WebViewError::InvalidUrl);
            };
            if !sidecar_url_allowed(&config.initial_url, &origin, prefix) {
                return Err(WebViewError::InvalidUrl);
            }
        }
        #[cfg(target_os = "windows")]
        {
            match config.parent {
                ParentWindow::Win32(hwnd) if hwnd != 0 => Ok(Self {
                    inner: windows_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "macos")]
        {
            match config.parent {
                ParentWindow::AppKit(ns_view) if ns_view != 0 => Ok(Self {
                    inner: macos_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "linux")]
        {
            match config.parent {
                ParentWindow::Wayland => Err(WebViewError::UnsupportedPlatform),
                ParentWindow::X11(xid) if xid != 0 => Ok(Self {
                    inner: linux_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "android")]
        {
            match config.parent {
                ParentWindow::Android => Ok(Self {
                    inner: android_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        )))]
        {
            let _ = wake;
            Err(WebViewError::UnsupportedPlatform)
        }
    }

    /// Move the existing child to another live Rune window on the same UI thread.
    /// The caller hides the child during the move and supplies fresh bounds before showing it.
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub fn reparent(
        &mut self,
        window: raw_window_handle::WindowHandle<'_>,
    ) -> Result<(), WebViewError> {
        use raw_window_handle::RawWindowHandle;
        // Consume the handle during the borrow, in particular the AppKit NSView.
        let parent = match window.as_raw() {
            RawWindowHandle::Win32(w) => ParentWindow::Win32(w.hwnd.get()),
            RawWindowHandle::AppKit(w) => ParentWindow::AppKit(w.ns_view.as_ptr() as usize),
            RawWindowHandle::Xlib(w) => ParentWindow::X11(w.window as u64),
            RawWindowHandle::Xcb(w) => ParentWindow::X11(w.window.get().into()),
            RawWindowHandle::Wayland(_) => ParentWindow::Wayland,
            _ => return Err(WebViewError::InvalidWindowHandle),
        };
        self.inner.reparent(parent)
    }

    pub fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError> {
        bounds.validate().map_err(|_| WebViewError::InvalidBounds)?;
        if !scale.is_finite() || scale <= 0.0 {
            return Err(WebViewError::InvalidBounds);
        }
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        {
            self.inner.set_bounds(bounds, scale)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        )))]
        {
            let _ = (bounds, scale);
            Ok(())
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        self.inner.set_visible(visible);
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        )))]
        let _ = visible;
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub fn set_preview_profile(&mut self, mobile: Option<[u32; 2]>, zoom: f64) -> bool {
        zoom.is_finite() && zoom > 0.0 && self.inner.set_preview_profile(mobile, zoom)
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub fn read_preview_comment(&self, done: impl FnOnce(String) + 'static) -> bool {
        #[cfg(target_os = "windows")]
        return self
            .inner
            .read_preview_comment(include_str!("comment.js"), done);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.inner.preview_script(include_str!("comment.js"), done)
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub fn stop_preview_comment(&self) {
        #[cfg(target_os = "windows")]
        self.inner.stop_preview_comment();
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        self.inner.preview_script(STOP_PREVIEW_COMMENT, |_| {});
    }

    pub fn create_offline_html(
        parent: ParentWindow,
        storage_directory: PathBuf,
        initial_html: String,
        wake: Wake,
    ) -> Result<Self, WebViewError> {
        #[cfg(target_os = "windows")]
        {
            match parent {
                ParentWindow::Win32(hwnd) if hwnd != 0 => Ok(Self {
                    inner: windows_impl::PlatformWebView::create_offline_html(
                        hwnd,
                        storage_directory,
                        initial_html,
                        wake,
                    )?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = storage_directory;
            match parent {
                ParentWindow::AppKit(ns_view) if ns_view != 0 => Ok(Self {
                    inner: macos_impl::PlatformWebView::create_offline_html(
                        ns_view,
                        initial_html,
                        wake,
                    )?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "linux")]
        {
            let _ = storage_directory;
            match parent {
                ParentWindow::Wayland => Err(WebViewError::UnsupportedPlatform),
                ParentWindow::X11(xid) if xid != 0 => Ok(Self {
                    inner: linux_impl::PlatformWebView::create_offline_html(
                        xid,
                        initial_html,
                        wake,
                    )?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "android")]
        {
            let _ = (parent, storage_directory, initial_html, wake);
            Err(WebViewError::UnsupportedPlatform)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        )))]
        {
            let _ = (parent, storage_directory, initial_html, wake);
            Err(WebViewError::UnsupportedPlatform)
        }
    }

    pub fn load_html(&mut self, html: &str) -> Result<(), WebViewError> {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            self.inner.load_html(html)
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            let _ = html;
            Err(WebViewError::UnsupportedPlatform)
        }
    }

    pub fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        if !is_allowed_navigation_url(url) {
            return Err(WebViewError::InvalidUrl);
        }
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        {
            self.inner.navigate(url)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        )))]
        {
            let _ = url;
            Ok(())
        }
    }

    pub fn go_back(&mut self) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        self.inner.go_back();
    }

    pub fn go_forward(&mut self) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        self.inner.go_forward();
    }

    pub fn reload(&mut self) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        self.inner.reload();
    }

    /// Keep polling GLib for related GTK windows and their final replies, even with a hidden opener.
    #[cfg(target_os = "linux")]
    pub fn needs_popup_pump(&self) -> bool {
        self.inner.needs_popup_pump()
    }

    pub fn poll_events(&mut self) -> Vec<WebViewEvent> {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
        {
            self.inner.poll_events()
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        )))]
        {
            Vec::new()
        }
    }

    pub fn close(&mut self) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android"
        ))]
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
    fn pending_ops_retain_latest_navigation_bounds_and_visibility() {
        let mut ops = PendingOps::default();
        assert!(!ops.visible);
        ops.queue_navigate("http://localhost:3000/first".into());
        ops.queue_navigate("http://localhost:3000/second".into());
        ops.set_bounds(
            Bounds {
                x: 10,
                y: 20,
                width: 800,
                height: 600,
            },
            2.0,
        );
        ops.set_visible(true);
        assert_eq!(
            ops.navigate_url.as_deref(),
            Some("http://localhost:3000/second")
        );
        assert!(ops.visible);
        assert_eq!(ops.bounds.unwrap().0.width, 800);
        assert_eq!(ops.bounds.unwrap().1, 2.0);
    }

    #[test]
    fn invalid_parent_handle_fails_closed_without_creating_view() {
        let wake: Wake = Arc::new(|| {});
        let parent = if cfg!(target_os = "windows") {
            ParentWindow::Win32(0)
        } else if cfg!(target_os = "macos") {
            ParentWindow::AppKit(0)
        } else {
            ParentWindow::X11(0)
        };
        let result = EmbeddedWebView::create(
            CreateConfig {
                parent,
                kind: ViewKind::WebPreview,
                storage_directory: PathBuf::from("."),
                data_store_identifier: [0u8; 16],
                initial_url: "http://localhost:3000/".into(),
                initial_mobile: None,
                restricted: false,
                initial_cookies: Vec::new(),
                allowed_path_prefix: None,
            },
            wake,
        );
        assert_eq!(result.err(), Some(WebViewError::InvalidWindowHandle));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_parent_fails_cleanly_as_unsupported_without_panicking() {
        let wake: Wake = Arc::new(|| {});
        let result = EmbeddedWebView::create(
            CreateConfig {
                parent: ParentWindow::Wayland,
                kind: ViewKind::WebPreview,
                storage_directory: PathBuf::from("."),
                data_store_identifier: [0u8; 16],
                initial_url: "http://localhost:3000/".into(),
                initial_mobile: None,
                restricted: false,
                initial_cookies: Vec::new(),
                allowed_path_prefix: None,
            },
            wake,
        );
        assert_eq!(result.err(), Some(WebViewError::UnsupportedPlatform));
    }
}
