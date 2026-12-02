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

#[derive(Default)]
pub(super) struct PlatformHost {
    active_key: Option<(ViewKind, String)>,
    active_restricted: bool,
    failed_key: Option<(ViewKind, String)>,
    view: Option<EmbeddedWebView>,
    unavailable_key: Option<&'static str>,
    profile: Option<(Preset, f64)>,
    comment_mode: bool,
    comment_read: Option<Rc<RefCell<Option<String>>>>,
    document: Document,
}

fn error_to_i18n_key(err: WebViewError) -> &'static str {
    match err {
        WebViewError::InvalidUrl => "sessionPreview.open.invalidUrl",
        WebViewError::InvalidWindowHandle
        | WebViewError::InvalidBounds
        | WebViewError::StorageInitFailed
        | WebViewError::UnsupportedPlatform
        | WebViewError::RuntimeInitFailed
        | WebViewError::NavigationFailed => "rune.open_error",
    }
}

fn parent_window(window: &WindowHandle) -> Result<ParentWindow, WebViewError> {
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

fn storage_for_kind(kind: ViewKind) -> Result<ResolvedStorage, WebViewError> {
    if !crate::platform::data_profiles::presence::available() {
        return Err(WebViewError::StorageInitFailed);
    }
    crate::platform::data_profiles::active()
        .map(|profile| profile.storage(kind))
        .map_err(|_| WebViewError::StorageInitFailed)
}

impl PlatformHost {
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
        let Some(view) = &mut self.view else {
            return;
        };
        if !visible {
            self.document.visible = false;
            view.set_visible(false);
            return;
        }
        let scale = window
            .map(rune_theme_codenomad::web_preview::display_scale)
            .unwrap_or(1.0);
        if let Some((bounds, zoom)) = logical_rect
            .and_then(|rect| Bounds::from_logical(rect, scale))
            .and_then(|bounds| fit_native_viewport(bounds, scale, preset))
        {
            self.document.visible = view.set_bounds(bounds, scale).is_ok();
            let profile = (preset, zoom);
            if self.profile != Some(profile) && view.set_preview_profile(preset.mobile(), zoom) {
                self.profile = Some(profile);
            }
            view.set_visible(self.document.visible);
        } else {
            self.document.visible = false;
            view.set_visible(false);
        }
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
            view.set_visible(false);
        }
    }

    pub(super) fn close(&mut self) {
        self.comment_mode = false;
        self.comment_read = None;
        self.profile = None;
        self.document = Document::default();
        if let Some(mut view) = self.view.take() {
            view.close();
        }
        self.active_key = None;
        self.active_restricted = false;
        self.failed_key = None;
        self.unavailable_key = None;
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
