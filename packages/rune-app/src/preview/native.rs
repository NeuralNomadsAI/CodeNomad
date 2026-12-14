//! Desktop native child-webview adapter attached to Rune's window handle
//! (Windows WebView2, macOS `WKWebView`, Linux `WebKitGTK`).
use super::{
    bridge::{self, Element},
    native_browser_bridge::Document,
    viewport_picker::Preset,
};
use crate::backend::Backend;
use codenomad_desktop_webview::{
    Bounds, CookieSeed, CreateConfig, EmbeddedWebView, ParentWindow, ResolvedStorage, ViewKind,
    WebViewError, WebViewEvent,
};
use rune::WindowHandle;
use std::{cell::RefCell, rc::Rc};

trait GeometryTarget {
    fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError>;
    fn set_preview_profile(&mut self, mobile: Option<[u32; 2]>, zoom: f64) -> bool;
    fn set_visible(&mut self, visible: bool);
}

impl GeometryTarget for EmbeddedWebView {
    fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError> {
        EmbeddedWebView::set_bounds(self, bounds, scale)
    }

    fn set_preview_profile(&mut self, mobile: Option<[u32; 2]>, zoom: f64) -> bool {
        EmbeddedWebView::set_preview_profile(self, mobile, zoom)
    }

    fn set_visible(&mut self, visible: bool) {
        EmbeddedWebView::set_visible(self, visible)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CachedGeometry {
    Hidden,
    Visible {
        logical_rect: Option<[u32; 4]>,
        scale_bits: u64,
        preset: Preset,
    },
}

#[derive(Default)]
pub(super) struct PlatformHost {
    active_key: Option<(ViewKind, String)>,
    active_restricted: bool,
    failed_key: Option<(ViewKind, String)>,
    view: Option<EmbeddedWebView>,
    unavailable_key: Option<&'static str>,
    profile: Option<(Preset, f64)>,
    last_geometry: Option<CachedGeometry>,
    has_bounds: bool,
    comment_mode: bool,
    comment_read: Option<Rc<RefCell<Option<String>>>>,
    document: Document,
    #[cfg(test)]
    close_count: Option<Rc<std::cell::Cell<usize>>>,
    #[cfg(test)]
    pub(super) history_for_test: Option<serde_json::Value>,
}

fn error_to_i18n_key(err: WebViewError) -> &'static str {
    match err {
        WebViewError::InvalidUrl => "sessionPreview.open.invalidUrl",
        WebViewError::UnsupportedPlatform => "sessionPreview.embeddedUnavailable",
        WebViewError::InvalidWindowHandle
        | WebViewError::InvalidBounds
        | WebViewError::StorageInitFailed
        | WebViewError::RuntimeInitFailed
        | WebViewError::NavigationFailed => "rune.open_error",
    }
}

pub(crate) fn parent_window(window: &WindowHandle) -> Result<ParentWindow, WebViewError> {
    #[cfg(target_os = "windows")]
    {
        rune_theme_codenomad::web_preview::win32_hwnd(window)
            .map(ParentWindow::Win32)
            .map_err(|_| WebViewError::InvalidWindowHandle)
    }
    #[cfg(target_os = "macos")]
    {
        rune_theme_codenomad::web_preview::macos_ns_view(window)
            .map(ParentWindow::AppKit)
            .map_err(|_| WebViewError::InvalidWindowHandle)
    }
    #[cfg(target_os = "linux")]
    {
        use rune_theme_codenomad::web_preview::LinuxWindowHandle;
        match rune_theme_codenomad::web_preview::linux_window_handle(window) {
            Ok(LinuxWindowHandle::X11(xid)) => Ok(ParentWindow::X11(xid)),
            Ok(LinuxWindowHandle::Wayland) => Ok(ParentWindow::Wayland),
            Err(_) => Err(WebViewError::InvalidWindowHandle),
        }
    }
}

fn sidecar_cookie_seeds(backend: &Backend, url: &str) -> Vec<CookieSeed> {
    let cookies = backend.client.cookies_for(url);
    if cookies.is_empty() {
        return Vec::new();
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Vec::new();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let domain = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map(|(host, _)| format!("{host}]"))
            .unwrap_or_else(|| authority.to_owned())
    } else {
        authority
            .split_once(':')
            .map(|(host, _)| host.to_owned())
            .unwrap_or_else(|| authority.to_owned())
    };
    let secure = scheme.eq_ignore_ascii_case("https");
    cookies
        .into_iter()
        .map(|(name, value)| CookieSeed {
            name,
            value,
            domain: domain.clone(),
            path: "/".to_owned(),
            secure,
            http_only: true,
        })
        .collect()
}

pub(crate) fn storage_for_kind(kind: ViewKind) -> Result<ResolvedStorage, WebViewError> {
    if !crate::platform::data_profiles::presence::available() {
        return Err(WebViewError::StorageInitFailed);
    }
    crate::platform::data_profiles::active()
        .map(|profile| profile.storage(kind))
        .map_err(|_| WebViewError::StorageInitFailed)
}

impl PlatformHost {
    /// Keep the renderer, document witness, uploads and callbacks together.
    /// Geometry is relative to the parent and must be applied again even at the same size.
    pub(super) fn transfer_to(
        &mut self,
        window: Option<&WindowHandle>,
    ) -> Result<(), WebViewError> {
        let Some(view) = self.view.as_mut() else {
            return Ok(());
        };
        let window = window.ok_or(WebViewError::InvalidWindowHandle)?;
        let visible = self.document.visible;
        view.set_visible(false);
        if let Err(error) = window
            .with_raw_handle(|parent| view.reparent(parent))
            .unwrap_or(Err(WebViewError::InvalidWindowHandle))
        {
            view.set_visible(visible);
            return Err(error);
        }
        self.document.visible = false;
        self.last_geometry = None;
        self.profile = None;
        Ok(())
    }

    pub(super) fn is_native_active(&self) -> bool {
        self.view.is_some() && self.unavailable_key.is_none()
    }

    pub(super) fn active_key(&self) -> Option<&(ViewKind, String)> {
        self.active_key.as_ref()
    }

    pub(super) fn unavailable_key(&self) -> Option<&'static str> {
        self.unavailable_key
    }

    pub(super) fn document(&self) -> &Document {
        &self.document
    }

    pub(super) fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// Names the site the view's proxied preview stands for.
    pub(super) fn set_site(&mut self, site: Option<bridge::Site>) {
        self.document.site = site;
    }

    pub(super) fn webview(&self) -> Option<&EmbeddedWebView> {
        self.view.as_ref()
    }

    pub(super) fn snapshot(
        &self,
        callback: impl FnOnce(Result<String, WebViewError>) + 'static,
    ) -> Result<(), WebViewError> {
        self.view
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?
            .snapshot(callback)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure(
        &mut self,
        window: Option<&WindowHandle>,
        key: (ViewKind, String),
        url: &str,
        restricted: bool,
        sidecar_auth: Option<(&Backend, &str)>,
        preset: Preset,
        wake: codenomad_client::Wake,
    ) {
        if self.active_key.as_ref() == Some(&key)
            && self.active_restricted == restricted
            && self.view.is_some()
        {
            return;
        }
        if self.failed_key.as_ref() == Some(&key) && self.active_restricted == restricted {
            return;
        }
        self.close();
        let Some(window) = window else {
            self.active_key = Some(key.clone());
            self.active_restricted = restricted;
            self.failed_key = Some(key);
            self.unavailable_key = Some("rune.open_error");
            return;
        };
        let parent = match parent_window(window) {
            Ok(parent) => parent,
            Err(err) => {
                self.active_key = Some(key.clone());
                self.active_restricted = restricted;
                self.failed_key = Some(key);
                self.unavailable_key = Some(error_to_i18n_key(err));
                return;
            }
        };
        let storage = match storage_for_kind(key.0) {
            Ok(storage) => storage,
            Err(err) => {
                self.active_key = Some(key.clone());
                self.active_restricted = restricted;
                self.failed_key = Some(key);
                self.unavailable_key = Some(error_to_i18n_key(err));
                return;
            }
        };
        let (initial_cookies, allowed_path_prefix) = match sidecar_auth {
            Some((backend, prefix)) => {
                (sidecar_cookie_seeds(backend, url), Some(prefix.to_owned()))
            }
            None => (Vec::new(), None),
        };
        let config = CreateConfig {
            parent,
            kind: key.0,
            storage_directory: storage.storage_directory,
            data_store_identifier: storage.data_store_identifier,
            initial_url: url.to_owned(),
            initial_mobile: preset.mobile(),
            restricted,
            initial_cookies,
            allowed_path_prefix,
        };
        match EmbeddedWebView::create(config, wake) {
            Ok(view) => {
                self.document = Document::new();
                self.active_key = Some(key);
                self.active_restricted = restricted;
                self.failed_key = None;
                self.view = Some(view);
                self.unavailable_key = None;
            }
            Err(err) => {
                self.active_key = Some(key.clone());
                self.active_restricted = restricted;
                self.failed_key = Some(key);
                self.view = None;
                self.unavailable_key = Some(error_to_i18n_key(err));
            }
        }
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<(), &'static str> {
        if let Some(view) = &mut self.view {
            view.navigate(url).map_err(error_to_i18n_key)
        } else {
            Ok(())
        }
    }

    pub(super) fn go_back(&mut self) {
        if let Some(view) = &mut self.view {
            view.go_back();
        }
    }

    pub(super) fn go_forward(&mut self) {
        if let Some(view) = &mut self.view {
            view.go_forward();
        }
    }

    pub(super) fn reload(&mut self) {
        if let Some(view) = &mut self.view {
            view.reload();
        }
    }

    pub(super) fn sync_geometry(
        &mut self,
        window: Option<&WindowHandle>,
        logical_rect: Option<[f32; 4]>,
        visible: bool,
        preset: Preset,
    ) {
        let Some(mut view) = self.view.take() else {
            return;
        };
        let scale = if visible {
            window
                .map(rune_theme_codenomad::web_preview::display_scale)
                .unwrap_or(1.0)
        } else {
            1.0
        };
        self.sync_geometry_on(&mut view, logical_rect, scale, visible, preset);
        self.view = Some(view);
    }

    /// CDP layout, hit testing and captures need a nonzero viewport even before Rune measures one.
    pub(super) fn ensure_hidden_bounds(&mut self, preset: Preset) {
        if !self.has_bounds
            && !self.document.geometry_held()
            && let Some(view) = &mut self.view
            && let Some([width, height]) =
                preset.dimensions().or_else(|| Preset::Desktop.dimensions())
        {
            self.has_bounds = view
                .set_bounds(
                    Bounds {
                        x: 0,
                        y: 0,
                        width: width as u32,
                        height: height as u32,
                    },
                    1.0,
                )
                .is_ok();
        }
    }

    fn sync_geometry_on(
        &mut self,
        target: &mut impl GeometryTarget,
        logical_rect: Option<[f32; 4]>,
        scale: f64,
        visible: bool,
        preset: Preset,
    ) -> bool {
        let key = CachedGeometry::Visible {
            logical_rect: logical_rect.map(|rect| rect.map(f32::to_bits)),
            scale_bits: scale.to_bits(),
            preset,
        };
        if visible && self.last_geometry == Some(key) {
            return false;
        }
        // A gesture can start after reparenting but before the destination is
        // measured. Keep its original coordinates until the operation completes.
        if !visible || self.document.geometry_held() {
            self.document.visible = false;
            if self.last_geometry == Some(CachedGeometry::Hidden) {
                return false;
            }
            target.set_visible(false);
            self.last_geometry = Some(CachedGeometry::Hidden);
            return true;
        }
        if let Some((bounds, zoom)) = logical_rect
            .and_then(|rect| Bounds::from_logical(rect, scale))
            .and_then(|bounds| fit_native_viewport(bounds, scale, preset))
        {
            let bounds_ok = target.set_bounds(bounds, scale).is_ok();
            self.has_bounds |= bounds_ok;
            self.document.visible = bounds_ok;
            let profile = (preset, zoom);
            if self.profile != Some(profile) {
                // A failed profile change may already have changed the native zoom.
                self.profile = target
                    .set_preview_profile(preset.mobile(), zoom)
                    .then_some(profile);
            }
            target.set_visible(bounds_ok);
            self.last_geometry = (bounds_ok && self.profile.is_some()).then_some(key);
        } else {
            self.document.visible = false;
            target.set_visible(false);
            self.last_geometry = Some(key);
        }
        true
    }

    pub(super) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        let Some(view) = &mut self.view else {
            return Vec::new();
        };
        let events = view.poll_events();
        for event in &events {
            self.document.observe(event);
            match event {
                WebViewEvent::InitFailed(err) => {
                    self.unavailable_key = Some(error_to_i18n_key(*err))
                }
                WebViewEvent::NavigationStarting(_) => self.comment_read = None,
                _ => {}
            }
        }
        events
    }

    pub(super) fn hide(&mut self) {
        self.set_comment_mode(false);
        self.document.visible = false;
        if let Some(view) = &mut self.view {
            if self.last_geometry == Some(CachedGeometry::Hidden) {
                return;
            }
            view.set_visible(false);
            self.last_geometry = Some(CachedGeometry::Hidden);
        }
    }

    pub(super) fn close(&mut self) {
        #[cfg(test)]
        if let Some(count) = self.close_count.as_ref() {
            count.set(count.get() + 1);
        }
        self.comment_mode = false;
        self.comment_read = None;
        self.profile = None;
        self.last_geometry = None;
        self.has_bounds = false;
        if let Some(mut view) = self.view.take() {
            view.close();
        }
        self.document = Document::default();
        self.active_key = None;
        self.active_restricted = false;
        self.failed_key = None;
        self.unavailable_key = None;
    }

    #[cfg(test)]
    pub(super) fn track_close_for_test(&mut self, count: Rc<std::cell::Cell<usize>>) {
        self.close_count = Some(count);
    }

    pub(super) fn set_comment_mode(&mut self, enabled: bool) {
        if std::mem::replace(&mut self.comment_mode, enabled) && !enabled {
            self.comment_read = None;
            if let Some(view) = &self.view {
                view.stop_preview_comment();
            }
        }
    }

    pub(super) fn poll_comment(&mut self, current: &str, tx: &mut rune::Tx) -> Option<Element> {
        if !self.comment_mode {
            return None;
        }
        let view = self.view.as_ref()?;
        tx.wake_after(std::time::Duration::from_millis(100));
        if let Some(read) = &self.comment_read {
            let result = read.borrow_mut().take()?;
            self.comment_read = None;
            if let Some(target) = parse_selection(current, &result) {
                return Some(target);
            }
        }
        let read = Rc::new(RefCell::new(None));
        let owned = read.clone();
        if view.read_preview_comment(move |result| *owned.borrow_mut() = Some(result)) {
            self.comment_read = Some(read);
        }
        None
    }
}

fn fit_native_viewport(canvas: Bounds, dpi: f64, preset: Preset) -> Option<(Bounds, f64)> {
    let Some([target_w, target_h]) = preset.dimensions() else {
        return Some((canvas, 1.0));
    };
    // GTK rounds its allocation to integer DIPs; WebView2 and AppKit accept physical bounds.
    let unit = if cfg!(target_os = "linux") { dpi } else { 1.0 };
    let pixels = |n: u32| (f64::from(n) * unit).round() as u32;
    let available = [canvas.width, canvas.height].map(|v| (f64::from(v) / unit).floor());
    let max_w = available[0]
        .min((available[1] * target_w / target_h).ceil() + 1.0)
        .min((target_w * dpi / unit).ceil()) as u32;
    for w in (1..=max_w).rev() {
        let ideal_h = f64::from(w) * target_h / target_w;
        for h in [ideal_h.floor() as u32, ideal_h.ceil() as u32] {
            if h == 0 || f64::from(h) > available[1] {
                continue;
            }
            let [width, height] = [pixels(w), pixels(h)];
            let [view_w, view_h] = if cfg!(target_os = "linux") {
                [f64::from(w), f64::from(h)]
            } else {
                [width, height].map(|v| f64::from(v) / dpi)
            };
            let lower = (view_w / (target_w + 1.0)).max(view_h / (target_h + 1.0));
            let upper = (view_w / target_w).min(view_h / target_h).min(1.0);
            if lower < upper {
                let zoom = if view_w == target_w && view_h == target_h {
                    1.0
                } else {
                    (lower + upper) / 2.0
                };
                let x = canvas.x.checked_add(((canvas.width - width) / 2) as i32)?;
                return Some((
                    Bounds {
                        x,
                        y: canvas.y,
                        width,
                        height,
                    },
                    zoom,
                ));
            }
        }
    }
    None
}

#[cfg(test)]
#[test]
fn parking_a_session_preserves_its_native_document_across_selection() {
    let mut s = crate::init();
    s.preview.platform.active_key = Some((ViewKind::WebPreview, "ses_mission".into()));
    let doc = s.preview.platform.document_mut();
    doc.registration = "mission-document".into();
    doc.ready = true;
    doc.url = "https://example.test/filled-form".into();
    doc.revision = 3;
    super::native_browser_views::select(&mut s, ViewKind::WebPreview, "ses_second");
    let parked = super::native_browser_views::platform(&s, "ses_mission")
        .unwrap()
        .document();
    assert_eq!(parked.url, "https://example.test/filled-form");
    assert!(!parked.visible);
    super::native_browser_views::select(&mut s, ViewKind::WebPreview, "ses_mission");
    assert_eq!(
        s.preview.platform.document().registration,
        "mission-document"
    );
    assert_eq!(s.preview.platform.document().revision, 3);
    assert!(s.preview.parked.is_empty());
}

#[cfg(test)]
#[test]
fn native_fixed_viewport_preserves_the_css_breakpoint_at_fractional_zoom() {
    let canvas = Bounds {
        x: 0,
        y: 0,
        width: 1000,
        height: 499,
    };
    for dpi in [1.0, 1.25, 2.0] {
        let (fitted, zoom) = fit_native_viewport(canvas, dpi, Preset::Desktop).unwrap();
        let css = [fitted.width, fitted.height].map(|physical| {
            let logical = f64::from(physical) / dpi;
            let logical = if cfg!(target_os = "linux") {
                logical.round()
            } else {
                logical
            };
            (logical / zoom).floor()
        });
        assert_eq!(css, [1440.0, 900.0]);
        assert!(fitted.width <= canvas.width && fitted.height <= canvas.height);
    }
}

#[cfg(test)]
impl PlatformHost {
    pub(super) fn preview_for_test(session: &str) -> Self {
        let mut host = Self::default();
        host.active_key = Some((ViewKind::WebPreview, session.to_owned()));
        host.document = Document::new();
        host
    }
}

#[cfg(test)]
#[test]
fn desktop_zoom_is_restored_after_a_partially_failed_mobile_profile() {
    struct Target {
        zoom: f64,
    }
    impl GeometryTarget for Target {
        fn set_bounds(&mut self, _: Bounds, _: f64) -> Result<(), WebViewError> {
            Ok(())
        }
        fn set_preview_profile(&mut self, mobile: Option<[u32; 2]>, zoom: f64) -> bool {
            // WebView2 sets the native zoom before requesting mobile emulation.
            self.zoom = if mobile.is_some() { 1.0 } else { zoom };
            mobile.is_none()
        }
        fn set_visible(&mut self, _: bool) {}
    }

    let mut host = PlatformHost::default();
    let mut target = Target { zoom: 1.0 };
    let rect = Some([0.0, 0.0, 720.0, 450.0]);
    host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Desktop);
    let fitted = target.zoom;
    assert!(fitted > 0.0 && fitted < 1.0);
    host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Mobile);
    assert_eq!(target.zoom, 1.0);
    host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Desktop);
    assert_eq!(
        target.zoom, fitted,
        "desktop retained the failed mobile zoom"
    );
}

#[cfg(test)]
#[test]
fn geometry_cache_skips_unchanged_updates_and_applies_resize_preset_scale_and_visibility_changes() {
    #[derive(Default)]
    struct MockTarget {
        bounds_calls: usize,
        profile_calls: usize,
        visible_calls: Vec<bool>,
        profile_ok: bool,
    }
    impl GeometryTarget for MockTarget {
        fn set_bounds(&mut self, _bounds: Bounds, _scale: f64) -> Result<(), WebViewError> {
            self.bounds_calls += 1;
            Ok(())
        }
        fn set_preview_profile(&mut self, _mobile: Option<[u32; 2]>, _zoom: f64) -> bool {
            self.profile_calls += 1;
            self.profile_ok
        }
        fn set_visible(&mut self, visible: bool) {
            self.visible_calls.push(visible);
        }
    }

    let mut host = PlatformHost::default();
    let mut target = MockTarget {
        profile_ok: true,
        ..Default::default()
    };

    let rect = Some([10.0, 20.0, 800.0, 600.0]);
    // First update applies geometry, profile, and visibility.
    assert!(host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Responsive));
    assert_eq!((target.bounds_calls, target.profile_calls), (1, 1));
    assert_eq!(target.visible_calls, vec![true]);
    assert!(host.document.visible);

    // Identical poll is a pure no-op.
    assert!(!host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Responsive));
    assert_eq!((target.bounds_calls, target.profile_calls), (1, 1));
    assert_eq!(target.visible_calls, vec![true]);

    // Resize triggers immediate update without re-applying unchanged profile.
    let resized = Some([10.0, 20.0, 960.0, 600.0]);
    assert!(host.sync_geometry_on(&mut target, resized, 1.0, true, Preset::Responsive));
    assert_eq!((target.bounds_calls, target.profile_calls), (2, 1));
    assert_eq!(target.visible_calls, vec![true, true]);

    // Preset change updates bounds and profile immediately.
    assert!(host.sync_geometry_on(&mut target, resized, 1.0, true, Preset::Desktop));
    assert_eq!((target.bounds_calls, target.profile_calls), (3, 2));

    // Scale change updates bounds immediately without re-applying an unchanged zoom profile.
    assert!(host.sync_geometry_on(&mut target, resized, 2.0, true, Preset::Desktop));
    assert_eq!((target.bounds_calls, target.profile_calls), (4, 2));

    // Hiding applies once and skips repeated hidden polls.
    assert!(host.sync_geometry_on(&mut target, resized, 2.0, false, Preset::Desktop));
    assert!(!host.document.visible);
    assert_eq!(target.visible_calls.last().copied(), Some(false));
    let hidden_count = target.visible_calls.len();
    assert!(!host.sync_geometry_on(&mut target, resized, 2.0, false, Preset::Desktop));
    assert_eq!(target.visible_calls.len(), hidden_count);

    // Showing again with the same rect re-applies immediately.
    assert!(host.sync_geometry_on(&mut target, resized, 2.0, true, Preset::Desktop));
    assert!(host.document.visible);
    assert_eq!(target.bounds_calls, 5);

    // If profile application is deferred (e.g. WebView2 async init), cache stays invalidated until it succeeds.
    target.profile_ok = false;
    assert!(host.sync_geometry_on(&mut target, resized, 2.0, true, Preset::Mobile));
    target.profile_ok = true;
    assert!(host.sync_geometry_on(&mut target, resized, 2.0, true, Preset::Mobile));
    assert!(!host.sync_geometry_on(&mut target, resized, 2.0, true, Preset::Mobile));

    // A gesture acquired before destination layout keeps its measured viewport.
    let gesture = host.document.geometry.clone();
    let previous = target.bounds_calls;
    assert!(host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Mobile));
    assert_eq!(target.bounds_calls, previous);
    assert!(!host.document.visible);
    drop(gesture);
    assert!(host.sync_geometry_on(&mut target, rect, 1.0, true, Preset::Mobile));
    assert_eq!(target.bounds_calls, previous + 1);
    assert!(host.document.visible);
}

#[test]
fn unsupported_platform_uses_dedicated_embedded_preview_message() {
    assert_eq!(
        error_to_i18n_key(WebViewError::UnsupportedPlatform),
        "sessionPreview.embeddedUnavailable"
    );
    assert_eq!(
        error_to_i18n_key(WebViewError::InvalidUrl),
        "sessionPreview.open.invalidUrl"
    );
    assert_eq!(
        error_to_i18n_key(WebViewError::RuntimeInitFailed),
        "rune.open_error"
    );
}

fn parse_selection(current: &str, result: &str) -> Option<Element> {
    if result.len() > 8192 {
        return None;
    }
    let data: serde_json::Value = serde_json::from_str(result).ok()?;
    let location = url::Url::parse(data.get("url")?.as_str()?).ok()?;
    let current = url::Url::parse(current).ok()?;
    if location != current {
        return None;
    }
    let mut target = bridge::element(&data)?;
    target.path = location[url::Position::BeforePath..].to_owned();
    Some(target)
}

pub(super) fn event_init_error_key(err: WebViewError) -> &'static str {
    error_to_i18n_key(err)
}

impl Drop for PlatformHost {
    fn drop(&mut self) {
        self.close();
    }
}
