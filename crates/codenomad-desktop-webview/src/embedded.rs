//! Cross-platform `EmbeddedWebView` facade and window ownership dispatch.
use crate::{
    Bounds, CreateConfig, ParentWindow, Wake, WebViewError, WebViewEvent,
    policy::{extract_origin, is_allowed_navigation_url, sidecar_url_allowed},
};
use std::path::PathBuf;

/// Makes a top-level window owned by another, like the preview's pop-ups: it stays above its
/// owner and minimizes with it. Linux uses the window spec's `transient_for`; macOS keeps an
/// independent window.
pub fn set_window_owner(window: ParentWindow, owner: ParentWindow) -> Result<(), WebViewError> {
    match (window, owner) {
        #[cfg(target_os = "windows")]
        (ParentWindow::Win32(window), ParentWindow::Win32(owner)) => {
            crate::windows_impl::set_window_owner(window, owner)
        }
        _ => Err(WebViewError::UnsupportedPlatform),
    }
}

/// Platform-native child WebView handle. Always created hidden until explicit bounds &
/// unoccluded visibility are provided.
pub struct EmbeddedWebView {
    #[cfg(target_os = "windows")]
    inner: crate::windows_impl::PlatformWebView,
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    inner: crate::apple_impl::PlatformWebView,
    #[cfg(target_os = "linux")]
    inner: crate::linux_impl::PlatformWebView,
    #[cfg(target_os = "android")]
    inner: crate::android_impl::PlatformWebView,
}

impl EmbeddedWebView {
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn supports_popups(&self) -> bool {
        self.inner.supports_popups()
    }

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn open_popup(&self, url: &str, focus: bool) -> Result<Self, WebViewError> {
        if !is_allowed_navigation_url(url) {
            return Err(WebViewError::InvalidUrl);
        }
        self.inner
            .open_popup(url, focus)
            .map(|inner| Self { inner })
    }

    /// Each child carries its opener's on-screen visibility at the native
    /// request. The person may already have returned when the host drains it.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn take_popups(&self) -> Vec<(Self, bool)> {
        self.inner
            .take_popups()
            .into_iter()
            .map(|(inner, visible)| (Self { inner }, visible))
            .collect()
    }

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn popup_closed(&self) -> bool {
        self.inner.popup_closed()
    }

    /// Present a site-created window once its opener is on screen.
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn show_popup(&self, activate: bool) -> bool {
        if self.popup_closed() {
            return false;
        }
        self.inner.show_popup(activate);
        true
    }

    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    pub fn focus_popup(&self) -> bool {
        if self.popup_closed() {
            return false;
        }
        self.inner.focus_popup();
        true
    }

    /// A popup's bar names `logical_origin` for the pages the relay serves under `relay_prefix`.
    /// A popup keeps the pair it opened with.
    #[cfg(any(
        target_os = "android",
        target_os = "ios",
        target_os = "macos",
        target_os = "linux"
    ))]
    pub fn set_popup_site_origin(
        &mut self,
        relay_prefix: Option<&str>,
        logical_origin: Option<&str>,
    ) {
        self.inner
            .set_popup_site_origin(relay_prefix, logical_origin);
    }

    /// Read the native guest's accessibility tree. The host chooses the fixed reader.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    pub fn snapshot(
        &self,
        callback: impl FnOnce(Result<String, WebViewError>) + 'static,
    ) -> Result<(), WebViewError> {
        self.inner.snapshot(Box::new(callback))
    }

    /// Execute one validated closed semantic page operation against the native WebPreview.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    pub fn page_op(
        &self,
        op: crate::PageOp,
        expected_document: Option<&str>,
        callback: impl FnOnce(Result<String, WebViewError>) + 'static,
    ) -> Result<(), WebViewError> {
        self.inner
            .page_op(op, expected_document, Box::new(callback))
    }

    /// Adjacent entries, including ones Android's toolbar skips after a scripted click.
    #[cfg(target_os = "android")]
    pub fn history_neighbours(&self) -> Option<(bool, bool)> {
        let [back, _, forward] = self.inner.history_entries().ok()?;
        Some((back.is_some(), forward.is_some()))
    }

    /// Agent traversal of the neighbour captured by `PageOp::History`.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    pub fn traverse_history(&self, forward: bool) -> Result<(), WebViewError> {
        self.inner.traverse_history(forward)
    }

    /// Read buffered raw CDP diagnostic events after sequence `after` (Windows WebView2 only).
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    pub fn read_diagnostics(&self, after: u64) -> Result<String, WebViewError> {
        self.inner.read_diagnostics(after)
    }

    /// Start a fresh diagnostic epoch on explicit tab open so old-page events do not leak.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
    pub fn restart_diagnostics(&self) {
        self.inner.restart_diagnostics();
    }

    /// Read the current document title synchronously when available.
    #[cfg(any(
        target_os = "windows",
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))]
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
                    inner: crate::windows_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "macos")]
        {
            match config.parent {
                ParentWindow::AppKit(ns_view) if ns_view != 0 => Ok(Self {
                    inner: crate::apple_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "ios")]
        {
            match config.parent {
                ParentWindow::UiKit => Ok(Self {
                    inner: crate::apple_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "linux")]
        {
            match config.parent {
                ParentWindow::Wayland => Err(WebViewError::UnsupportedPlatform),
                ParentWindow::X11(xid) if xid != 0 => Ok(Self {
                    inner: crate::linux_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(target_os = "android")]
        {
            match config.parent {
                ParentWindow::Android => Ok(Self {
                    inner: crate::android_impl::PlatformWebView::create(config, wake)?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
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
            target_os = "android",
            target_os = "ios"
        ))]
        {
            self.inner.set_bounds(bounds, scale)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        )))]
        {
            let _ = (bounds, scale);
            Ok(())
        }
    }

    /// Run the hidden guest's frame clock without showing it or taking focus.
    #[cfg(any(
        target_os = "linux",
        target_os = "windows",
        target_os = "android",
        target_os = "ios",
        target_os = "macos"
    ))]
    pub fn set_hidden_rendering(&self, active: bool) -> Result<(), WebViewError> {
        self.inner.set_hidden_rendering(active)
    }

    /// Leave the screen during a visual command without pausing the page.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    pub fn hide_for_rendering(&mut self) {
        #[cfg(target_os = "android")]
        self.inner.set_presentation(false, true);
        #[cfg(target_os = "ios")]
        {
            self.set_visible(false);
            let _ = self.set_hidden_rendering(true);
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        ))]
        self.inner.set_visible(visible);
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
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
        self.inner
            .preview_script(crate::STOP_PREVIEW_COMMENT, |_| {});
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
                    inner: crate::windows_impl::PlatformWebView::create_offline_html(
                        hwnd,
                        storage_directory,
                        initial_html,
                        wake,
                    )?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "android"))]
        {
            let config = CreateConfig {
                parent,
                kind: crate::ViewKind::OfflineHtml,
                storage_directory,
                data_store_identifier: [0; 16],
                initial_url: String::new(),
                initial_mobile: None,
                restricted: true,
                initial_cookies: Vec::new(),
                allowed_path_prefix: None,
            };
            #[cfg(target_os = "android")]
            let inner = crate::android_impl::PlatformWebView::create(config, wake)?;
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            let inner = crate::apple_impl::PlatformWebView::create(config, wake)?;
            let mut view = Self { inner };
            view.load_html(&initial_html)?;
            Ok(view)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = storage_directory;
            match parent {
                ParentWindow::Wayland => Err(WebViewError::UnsupportedPlatform),
                ParentWindow::X11(xid) if xid != 0 => Ok(Self {
                    inner: crate::linux_impl::PlatformWebView::create_offline_html(
                        xid,
                        initial_html,
                        wake,
                    )?,
                }),
                _ => Err(WebViewError::InvalidWindowHandle),
            }
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        )))]
        {
            let _ = (parent, storage_directory, initial_html, wake);
            Err(WebViewError::UnsupportedPlatform)
        }
    }

    pub fn load_html(&mut self, html: &str) -> Result<(), WebViewError> {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        ))]
        {
            self.inner.load_html(html)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        )))]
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
            target_os = "android",
            target_os = "ios"
        ))]
        {
            self.inner.navigate(url)
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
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
            target_os = "android",
            target_os = "ios"
        ))]
        self.inner.go_back();
    }

    pub fn go_forward(&mut self) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        ))]
        self.inner.go_forward();
    }

    pub fn reload(&mut self) {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        ))]
        self.inner.reload();
    }

    /// WebKitGTK waits for a reply in the view before it can finish a page operation.
    #[cfg(target_os = "linux")]
    pub fn has_script_dialog(&self) -> bool {
        self.inner.has_script_dialog()
    }

    #[cfg(target_os = "linux")]
    pub fn place_script_dialog(&self, pane: Option<Bounds>) {
        self.inner.place_script_dialog(pane);
    }

    /// Keep polling GLib for related windows and input in a hidden preview.
    #[cfg(target_os = "linux")]
    pub fn needs_background_pump(&self) -> bool {
        self.inner.needs_background_pump()
    }

    pub fn poll_events(&mut self) -> Vec<WebViewEvent> {
        #[cfg(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
        ))]
        {
            self.inner.poll_events()
        }
        #[cfg(not(any(
            target_os = "windows",
            target_os = "macos",
            target_os = "linux",
            target_os = "android",
            target_os = "ios"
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
            target_os = "android",
            target_os = "ios"
        ))]
        self.inner.close();
    }
}
