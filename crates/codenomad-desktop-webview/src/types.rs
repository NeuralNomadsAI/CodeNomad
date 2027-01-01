//! Public types, configuration, errors, events, and pending operation state for embedded WebViews.
use std::{path::PathBuf, sync::Arc};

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
    /// iOS window holding Rune's view, found through `UIApplication`.
    UiKit,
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
    /// 16-byte persistent `WKWebsiteDataStore` identifier for macOS 14+ and iOS 17+.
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
    /// The renderer discarded a displayed document that only the reader can supply.
    OfflineHtmlLost,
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
