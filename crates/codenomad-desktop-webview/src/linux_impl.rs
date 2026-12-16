//! Linux `WebKitGTK` child-view implementation attached to Rune's X11 window.
//!
//! Shares Tauri's `browser/shared-v1` `WebKitWebsiteDataManager` directory and text cookie jar
//! (`<storage_directory>/cookies`, `CookiePersistentStorage::Text`). When Rune runs on Wayland,
//! `create()` returns `Err(WebViewError::UnsupportedPlatform)` cleanly without initializing GTK-X11
//! or panicking.
use crate::{
    Bounds, CreateConfig, ParentWindow, ViewKind, Wake, WebViewError, WebViewEvent,
    download_url_allowed, extract_origin, sidecar_url_allowed, site_url_allowed,
};
use gdkx11::{X11Display, X11Window};
use gtk::{gdk, gio, glib, prelude::*};
use javascriptcore::ValueExt;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    fs,
    os::raw::c_ulong,
    rc::{Rc, Weak},
};
use webkit2gtk::{
    CookieManagerExt, CookiePersistentStorage, DeviceInfoPermissionRequest, DownloadExt,
    GeolocationPermissionRequest, LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt,
    NotificationPermissionRequest, PermissionRequestExt, PolicyDecisionExt, PolicyDecisionType,
    ResponsePolicyDecision, ResponsePolicyDecisionExt, ScriptDialogType, SettingsExt,
    URIRequestExt, URIResponseExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt,
    WebContext, WebContextExt, WebView, WebViewExt, WebsiteDataManager, WebsiteDataManagerExt,
};
use x11_dl::xlib::Xlib;

struct Inner {
    kind: ViewKind,
    restricted: bool,
    disposed: bool,
    allow_next_offline_load: bool,
    load_failed: bool,
    history_flags: (bool, bool),
    popup_pump: Rc<popup::Pump>,
    allowed_sidecar_scope: Option<(String, String)>,
    current_origin: Option<String>,
    pending_initial_url: Option<String>,
    cookies_pending: usize,
    last_bounds: Option<(Bounds, i32, i32)>,
    last_visible: Option<bool>,
    events: VecDeque<WebViewEvent>,
    wake: Wake,
}

impl Inner {
    fn push_event(&mut self, event: WebViewEvent) {
        if let WebViewEvent::HistoryChanged {
            can_go_back,
            can_go_forward,
        }
        | WebViewEvent::NavigationCompleted {
            can_go_back,
            can_go_forward,
            ..
        } = event
        {
            self.history_flags = (can_go_back, can_go_forward);
        }
        crate::queue_event(&mut self.events, event);
        (self.wake)();
    }

    fn url_allowed_for_view(&self, uri: &str) -> bool {
        if let Some((origin, prefix)) = &self.allowed_sidecar_scope {
            sidecar_url_allowed(uri, origin, prefix)
        } else {
            site_url_allowed(uri, self.current_origin.as_deref())
        }
    }
}

struct X11Host {
    xlib: Xlib,
    x11_display: *mut c_void,
    child_window: c_ulong,
    gtk_window: gtk::Window,
}

pub(crate) struct PlatformWebView {
    mobile: Option<[u32; 2]>,
    history: RefCell<crate::webkit_history::History<webkit2gtk::BackForwardListItem>>,
    inner: Rc<RefCell<Inner>>,
    webview: Option<WebView>,
    x11: Option<X11Host>,
    _web_context: Option<WebContext>,
}

fn ensure_gtk_x11() -> Result<X11Display, WebViewError> {
    if !gtk::is_initialized() {
        // Force GDK to connect to X11 so foreign X11 windows from winit work even under XWayland.
        gdk::set_allowed_backends("x11");
        gtk::init().map_err(|_| WebViewError::RuntimeInitFailed)?;
    }
    let display = gdk::Display::default().ok_or(WebViewError::RuntimeInitFailed)?;
    display
        .downcast::<X11Display>()
        .map_err(|_| WebViewError::UnsupportedPlatform)
}

fn pump_glib_nonblocking(max_iterations: usize) {
    let ctx = glib::MainContext::default();
    for _ in 0..max_iterations {
        if !ctx.iteration(false) {
            break;
        }
    }
}

impl PlatformWebView {
    pub(crate) fn page_op(
        &self,
        op: crate::PageOp,
        expected_document: Option<&str>,
        callback: crate::SnapshotCallback,
    ) -> Result<(), WebViewError> {
        let state = self
            .inner
            .try_borrow()
            .map_err(|_| WebViewError::RuntimeInitFailed)?;
        if state.disposed || state.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        let (script, callback) = if let crate::PageOp::History { capture } = op {
            use webkit2gtk::{BackForwardListExt, BackForwardListItemExt};
            let list = view
                .back_forward_list()
                .ok_or(WebViewError::NavigationFailed)?;
            let items = [-1, 0, 1].map(|offset| list.nth_item(offset));
            let snapshot =
                self.history
                    .borrow_mut()
                    .snapshot(capture, items, PartialEq::eq, |item| {
                        item.uri().map(|uri| uri.to_string())
                    });
            crate::webkit_history::with_witness(snapshot, callback)
        } else {
            (
                crate::page::webkit_script(&op, expected_document)?,
                callback,
            )
        };
        view.run_javascript_in_world(
            &script,
            "codenomad-browser",
            None::<&gio::Cancellable>,
            move |value| {
                let text = value
                    .ok()
                    .and_then(|value| value.js_value())
                    .map(|value| value.to_str().to_string());
                callback(text.ok_or(WebViewError::RuntimeInitFailed));
            },
        );
        Ok(())
    }

    pub(crate) fn read_diagnostics(&self, _after: u64) -> Result<String, WebViewError> {
        Err(WebViewError::UnsupportedPlatform)
    }

    pub(crate) fn restart_diagnostics(&self) {}

    pub(crate) fn title(&self) -> Option<String> {
        self.webview.as_ref()?.title().map(|s| s.to_string())
    }

    pub(crate) fn snapshot(&self, callback: crate::SnapshotCallback) -> Result<(), WebViewError> {
        let state = self
            .inner
            .try_borrow()
            .map_err(|_| WebViewError::RuntimeInitFailed)?;
        if state.disposed || state.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        view.run_javascript_in_world(
            crate::SNAPSHOT_PROGRAM,
            "codenomad-browser",
            None::<&gio::Cancellable>,
            move |value| {
                let text = value
                    .ok()
                    .and_then(|value| value.js_value())
                    .map(|value| value.to_str().to_string());
                callback(text.ok_or(WebViewError::RuntimeInitFailed));
            },
        );
        Ok(())
    }

    pub(crate) fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        let parent_xid = match config.parent {
            ParentWindow::Wayland => return Err(WebViewError::UnsupportedPlatform),
            ParentWindow::X11(xid) if xid != 0 => xid as c_ulong,
            _ => return Err(WebViewError::InvalidWindowHandle),
        };

        let x11_gdk_display = ensure_gtk_x11()?;
        let xlib = Xlib::open().map_err(|_| WebViewError::RuntimeInitFailed)?;
        let raw_gdk_display = x11_gdk_display.as_ptr();
        // SAFETY: `raw_gdk_display` is a live `GdkX11Display` owned by GTK's default display.
        let x11_display = unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(raw_gdk_display) };
        if x11_display.is_null() {
            return Err(WebViewError::RuntimeInitFailed);
        }

        if fs::create_dir_all(&config.storage_directory).is_err() {
            return Err(WebViewError::StorageInitFailed);
        }

        // Realize a borderless GTK window with its own GdkX11Window (keeping GTK's frame clock
        // and widget-window registration intact) and reparent it directly into Rune's X11 window
        // before mapping, so no WM frame or flicker ever appears.
        let gtk_window = gtk::Window::new(gtk::WindowType::Toplevel);
        gtk_window.set_decorated(false);
        gtk_window.set_skip_taskbar_hint(true);
        gtk_window.set_skip_pager_hint(true);
        gtk_window.set_default_size(1, 1);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        gtk_window.add(&vbox);
        gtk_window.realize();

        let Some(gdk_window) = gtk_window.window() else {
            unsafe { gtk_window.destroy() };
            return Err(WebViewError::RuntimeInitFailed);
        };
        let Ok(x11_gdk_window) = gdk_window.downcast::<X11Window>() else {
            unsafe { gtk_window.destroy() };
            return Err(WebViewError::UnsupportedPlatform);
        };
        let child_window = x11_gdk_window.xid() as c_ulong;
        if child_window == 0 {
            unsafe { gtk_window.destroy() };
            return Err(WebViewError::RuntimeInitFailed);
        }
        // SAFETY: `x11_display`, `child_window`, and `parent_xid` are live X11 handles on the
        // same display; reparenting while unmapped embeds the GTK window inside Rune's surface.
        unsafe {
            (xlib.XReparentWindow)(x11_display as *mut _, child_window, parent_xid, 0, 0);
            (xlib.XSync)(x11_display as *mut _, 0);
        }

        // Configure `WebKitWebsiteDataManager` matching Tauri/wry (`browser/shared-v1` + `cookies`).
        let data_dir_str = config.storage_directory.to_string_lossy();
        let data_manager = WebsiteDataManager::builder()
            .base_cache_directory(&*data_dir_str)
            .base_data_directory(&*data_dir_str)
            .build();
        if let Some(cookie_manager) = data_manager.cookie_manager() {
            let cookie_path = config.storage_directory.join("cookies");
            cookie_manager.set_persistent_storage(
                &cookie_path.to_string_lossy(),
                CookiePersistentStorage::Text,
            );
        }
        let web_context = WebContext::builder()
            .website_data_manager(&data_manager)
            .build();

        let webview = WebView::with_context(&web_context);
        if config.kind == ViewKind::WebPreview {
            use webkit2gtk::{
                UserContentInjectedFrames, UserContentManagerExt, UserScript,
                UserScriptInjectionTime,
            };
            let manager = webview
                .user_content_manager()
                .ok_or(WebViewError::RuntimeInitFailed)?;
            manager.add_script(&UserScript::for_world(
                crate::webkit_history::SCRIPT,
                UserContentInjectedFrames::AllFrames,
                UserScriptInjectionTime::Start,
                "codenomad-browser",
                &[],
                &[],
            ));
            if !config.restricted && config.allowed_path_prefix.is_none() {
                popup::install_feature_fallback(&webview, &manager);
            }
        }
        // Remote previews behave like local ones; only offline documents stay locked down.
        let locked = config.restricted && config.kind == ViewKind::OfflineHtml;
        if let Some(settings) = WebViewExt::settings(&webview) {
            settings.set_enable_developer_extras(config.kind == ViewKind::WebPreview);
            settings.set_javascript_can_open_windows_automatically(
                !config.restricted && config.kind == ViewKind::SideCar,
            );
            if config.initial_mobile.is_some() {
                settings.set_user_agent(Some(super::WEBKIT_MOBILE_USER_AGENT));
            }
        }
        if locked {
            webview.set_has_tooltip(false);
        }
        if let Some([width, height]) = config.initial_mobile {
            webview.set_size_request(width as i32, height as i32);
            gtk_window.resize(width as i32, height as i32);
        }
        vbox.pack_start(&webview, true, true, 0);

        // Realize child widgets while keeping the host window unmapped until explicit bounds and
        // unoccluded visibility arrive.
        vbox.show_all();
        gtk_window.hide();

        let initial_origin = extract_origin(&config.initial_url);
        let allowed_sidecar_scope = config
            .allowed_path_prefix
            .and_then(|prefix| initial_origin.clone().map(|origin| (origin, prefix)));

        let inner = Rc::new(RefCell::new(Inner {
            kind: config.kind,
            restricted: locked,
            disposed: false,
            allow_next_offline_load: false,
            load_failed: false,
            history_flags: (false, false),
            popup_pump: Rc::default(),
            allowed_sidecar_scope,
            current_origin: initial_origin,
            pending_initial_url: Some(config.initial_url.clone()),
            cookies_pending: config.initial_cookies.len(),
            last_bounds: None,
            last_visible: Some(false),
            events: VecDeque::new(),
            wake,
        }));

        connect_signals(&inner, &web_context, &webview, !config.restricted);

        if config.initial_cookies.is_empty() {
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.pending_initial_url = None;
            }
            webview.load_uri(&config.initial_url);
        } else if let Some(cookie_manager) = data_manager.cookie_manager() {
            let remaining = Rc::new(Cell::new(config.initial_cookies.len()));
            for seed in &config.initial_cookies {
                let mut cookie =
                    soup::Cookie::new(&seed.name, &seed.value, &seed.domain, &seed.path, -1);
                cookie.set_http_only(seed.http_only);
                cookie.set_secure(seed.secure);
                let rem = Rc::clone(&remaining);
                let weak_inner = Rc::downgrade(&inner);
                let weak_view = webview.downgrade();
                cookie_manager.add_cookie(&mut cookie, None::<&gio::Cancellable>, move |_| {
                    let left = rem.get().saturating_sub(1);
                    rem.set(left);
                    if left == 0
                        && let Some(inner_rc) = weak_inner.upgrade()
                        && let Some(view) = weak_view.upgrade()
                    {
                        let url_to_load = inner_rc.try_borrow_mut().ok().and_then(|mut guard| {
                            guard.cookies_pending = 0;
                            if guard.disposed {
                                None
                            } else {
                                guard.pending_initial_url.take()
                            }
                        });
                        if let Some(url) = url_to_load {
                            view.load_uri(&url);
                        }
                    }
                });
            }
        } else {
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.cookies_pending = 0;
                guard.pending_initial_url = None;
            }
            webview.load_uri(&config.initial_url);
        }

        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.push_event(WebViewEvent::Ready);
        }

        pump_glib_nonblocking(16);

        Ok(Self {
            mobile: config.initial_mobile,
            inner,
            webview: Some(webview),
            x11: Some(X11Host {
                xlib,
                x11_display: x11_display as *mut c_void,
                child_window,
                gtk_window,
            }),
            _web_context: Some(web_context),
            history: RefCell::default(),
        })
    }

    pub(crate) fn reparent(&mut self, parent: ParentWindow) -> Result<(), WebViewError> {
        let parent = match parent {
            ParentWindow::X11(id) if id != 0 => id as c_ulong,
            ParentWindow::Wayland => return Err(WebViewError::UnsupportedPlatform),
            _ => return Err(WebViewError::InvalidWindowHandle),
        };
        let host = self.x11.as_ref().ok_or(WebViewError::RuntimeInitFailed)?;
        let display = ensure_gtk_x11()?;
        // Move the entire GTK container, keeping WebKit's widget tree intact.
        // X errors are asynchronous: wait for the server before committing ownership.
        display.error_trap_push();
        // SAFETY: the GTK-owned XID and its display live until close on this thread.
        unsafe {
            (host.xlib.XReparentWindow)(host.x11_display.cast(), host.child_window, parent, 0, 0);
        }
        if display.error_trap_pop() != 0 {
            return Err(WebViewError::InvalidWindowHandle);
        }
        self.inner.borrow_mut().last_bounds = None;
        Ok(())
    }

    pub(crate) fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError> {
        let (Some(x11), Some(webview)) = (&self.x11, &self.webview) else {
            return Ok(());
        };
        let logical_w = ((f64::from(bounds.width)) / scale).round().max(1.0) as i32;
        let logical_h = ((f64::from(bounds.height)) / scale).round().max(1.0) as i32;
        let key = (bounds, logical_w, logical_h);
        let unchanged = self
            .inner
            .try_borrow()
            .map(|g| g.disposed || g.last_bounds == Some(key))
            .unwrap_or(true);
        if unchanged {
            return Ok(());
        }
        // SAFETY: `x11_display` and `child_window` are owned by `self.x11` and live until `close()`.
        unsafe {
            (x11.xlib.XMoveResizeWindow)(
                x11.x11_display as *mut _,
                x11.child_window,
                bounds.x,
                bounds.y,
                bounds.width.max(1),
                bounds.height.max(1),
            );
            (x11.xlib.XFlush)(x11.x11_display as *mut _);
        }
        x11.gtk_window.resize(logical_w, logical_h);
        webview.set_size_request(logical_w, logical_h);
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.last_bounds = Some(key);
        }
        Ok(())
    }

    pub(crate) fn set_preview_profile(&mut self, mobile: Option<[u32; 2]>, zoom: f64) -> bool {
        let Some(view) = &self.webview else {
            return false;
        };
        view.set_zoom_level(zoom);
        if self.mobile != mobile {
            self.mobile = mobile;
            if let Some(settings) = WebViewExt::settings(view) {
                settings.set_user_agent(mobile.map(|_| super::WEBKIT_MOBILE_USER_AGENT));
                view.reload();
            }
        }
        true
    }

    pub(crate) fn preview_script(&self, script: &str, done: impl FnOnce(String) + 'static) -> bool {
        let Some(view) = &self.webview else {
            return false;
        };
        view.run_javascript_in_world(
            script,
            "codenomad-preview-comment",
            None::<&webkit2gtk::gio::Cancellable>,
            move |result| {
                done(
                    result
                        .ok()
                        .and_then(|value| value.js_value())
                        .map(|value| value.to_string())
                        .unwrap_or_default(),
                )
            },
        );
        true
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        let (Some(x11), Some(webview)) = (&self.x11, &self.webview) else {
            return;
        };
        let should_apply = self
            .inner
            .try_borrow()
            .map(|g| !g.disposed && g.last_visible != Some(visible))
            .unwrap_or(false);
        if !should_apply {
            return;
        }
        if visible {
            // SAFETY: `x11_display` and `child_window` are live until `close()`.
            unsafe {
                (x11.xlib.XMapWindow)(x11.x11_display as *mut _, x11.child_window);
                (x11.xlib.XFlush)(x11.x11_display as *mut _);
            }
            x11.gtk_window.show_all();
            webview.show_all();
        } else {
            webview.hide();
            x11.gtk_window.hide();
            unsafe {
                (x11.xlib.XUnmapWindow)(x11.x11_display as *mut _, x11.child_window);
                (x11.xlib.XFlush)(x11.x11_display as *mut _);
            }
        }
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.last_visible = Some(visible);
        }
    }

    pub(crate) fn create_offline_html(
        parent_xid: u64,
        initial_html: String,
        wake: Wake,
    ) -> Result<Self, WebViewError> {
        let parent_xid = parent_xid as c_ulong;
        if parent_xid == 0 {
            return Err(WebViewError::InvalidWindowHandle);
        }
        let x11_gdk_display = ensure_gtk_x11()?;
        let xlib = Xlib::open().map_err(|_| WebViewError::RuntimeInitFailed)?;
        let raw_gdk_display = x11_gdk_display.as_ptr();
        // SAFETY: `raw_gdk_display` is a live `GdkX11Display` owned by GTK's default display.
        let x11_display = unsafe { gdkx11::ffi::gdk_x11_display_get_xdisplay(raw_gdk_display) };
        if x11_display.is_null() {
            return Err(WebViewError::RuntimeInitFailed);
        }

        let gtk_window = gtk::Window::new(gtk::WindowType::Toplevel);
        gtk_window.set_decorated(false);
        gtk_window.set_skip_taskbar_hint(true);
        gtk_window.set_skip_pager_hint(true);
        gtk_window.set_default_size(1, 1);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        gtk_window.add(&vbox);
        gtk_window.realize();

        let Some(gdk_window) = gtk_window.window() else {
            unsafe { gtk_window.destroy() };
            return Err(WebViewError::RuntimeInitFailed);
        };
        let Ok(x11_gdk_window) = gdk_window.downcast::<X11Window>() else {
            unsafe { gtk_window.destroy() };
            return Err(WebViewError::UnsupportedPlatform);
        };
        let child_window = x11_gdk_window.xid() as c_ulong;
        if child_window == 0 {
            unsafe { gtk_window.destroy() };
            return Err(WebViewError::RuntimeInitFailed);
        }
        unsafe {
            (xlib.XReparentWindow)(x11_display as *mut _, child_window, parent_xid, 0, 0);
            (xlib.XSync)(x11_display as *mut _, 0);
        }

        let data_manager = WebsiteDataManager::new_ephemeral();
        let web_context = WebContext::builder()
            .website_data_manager(&data_manager)
            .build();
        let webview = WebView::with_context(&web_context);
        if let Some(settings) = WebViewExt::settings(&webview) {
            settings.set_enable_developer_extras(false);
            settings.set_javascript_can_open_windows_automatically(false);
        }
        webview.set_has_tooltip(false);
        vbox.pack_start(&webview, true, true, 0);
        vbox.show_all();
        gtk_window.hide();

        let inner = Rc::new(RefCell::new(Inner {
            kind: ViewKind::OfflineHtml,
            restricted: true,
            disposed: false,
            allow_next_offline_load: true,
            load_failed: false,
            history_flags: (false, false),
            popup_pump: Rc::default(),
            allowed_sidecar_scope: None,
            current_origin: None,
            pending_initial_url: None,
            cookies_pending: 0,
            last_bounds: None,
            last_visible: Some(false),
            events: VecDeque::new(),
            wake,
        }));
        connect_signals(&inner, &web_context, &webview, false);
        webview.load_html(&initial_html, None);
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.push_event(WebViewEvent::Ready);
        }
        pump_glib_nonblocking(16);

        Ok(Self {
            mobile: None,
            inner,
            webview: Some(webview),
            x11: Some(X11Host {
                xlib,
                x11_display: x11_display as *mut c_void,
                child_window,
                gtk_window,
            }),
            _web_context: Some(web_context),
            history: RefCell::default(),
        })
    }

    pub(crate) fn load_html(&mut self, html: &str) -> Result<(), WebViewError> {
        let Some(webview) = self.webview.clone() else {
            return Ok(());
        };
        {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                return Err(WebViewError::NavigationFailed);
            };
            if guard.disposed {
                return Ok(());
            }
            if guard.kind != ViewKind::OfflineHtml {
                return Err(WebViewError::InvalidUrl);
            }
            guard.allow_next_offline_load = true;
        }
        webview.load_html(html, None);
        Ok(())
    }

    pub(crate) fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        let Some(webview) = self.webview.clone() else {
            return Ok(());
        };
        let should_defer = {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                return Err(WebViewError::NavigationFailed);
            };
            if guard.disposed {
                return Ok(());
            }
            if !guard.url_allowed_for_view(url) {
                return Err(WebViewError::InvalidUrl);
            }
            guard.current_origin = extract_origin(url);
            if guard.cookies_pending > 0 {
                guard.pending_initial_url = Some(url.to_owned());
                true
            } else {
                false
            }
        };
        if should_defer {
            return Ok(());
        }
        webview.load_uri(url);
        Ok(())
    }

    pub(crate) fn traverse_history(&self, forward: bool) -> Result<(), WebViewError> {
        use webkit2gtk::BackForwardListExt;
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        let list = view
            .back_forward_list()
            .ok_or(WebViewError::NavigationFailed)?;
        let target = self
            .history
            .borrow()
            .destination(forward, |offset| list.nth_item(offset), PartialEq::eq)
            .ok_or(WebViewError::NavigationFailed)?;
        view.go_to_back_forward_list_item(&target);
        Ok(())
    }

    pub(crate) fn go_back(&mut self) {
        if let Some(webview) = &self.webview {
            webview.go_back();
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let Some(webview) = &self.webview {
            webview.go_forward();
        }
    }

    pub(crate) fn reload(&mut self) {
        if let Some(webview) = &self.webview {
            webview.reload();
        }
    }

    pub(crate) fn needs_popup_pump(&self) -> bool {
        let state = self.inner.borrow();
        !state.disposed && state.popup_pump.active()
    }

    pub(crate) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        pump_glib_nonblocking(64);
        // A same-URL pushState or traversal can change the bounds without notify::uri.
        if let Some(view) = &self.webview {
            let flags = (view.can_go_back(), view.can_go_forward());
            if let Ok(mut state) = self.inner.try_borrow_mut()
                && !state.disposed
                && state.history_flags != flags
            {
                state.push_event(WebViewEvent::HistoryChanged {
                    can_go_back: flags.0,
                    can_go_forward: flags.1,
                });
            }
        }
        self.inner
            .try_borrow_mut()
            .map(|mut g| g.events.drain(..).collect())
            .unwrap_or_default()
    }

    pub(crate) fn close(&mut self) {
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.disposed = true;
            guard.pending_initial_url = None;
        }
        if let Some(webview) = self.webview.take() {
            webview.stop_loading();
            webview.hide();
            // SAFETY: `webview` is uniquely owned here and removed before container teardown.
            unsafe { webview.destroy() };
        }
        if let Some(x11) = self.x11.take() {
            // Destroy GTK window cleanly; GTK owns and destroys its backing X11 window.
            unsafe { x11.gtk_window.destroy() };
            unsafe {
                (x11.xlib.XFlush)(x11.x11_display as *mut _);
            }
        }
        self._web_context = None;
        pump_glib_nonblocking(16);
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}

mod popup;

fn load_tab_in_place(view: &WebView, inner: &Rc<RefCell<Inner>>, uri: &str) {
    let replace = inner.try_borrow().is_ok_and(|g| {
        !g.disposed && g.kind != ViewKind::OfflineHtml && g.url_allowed_for_view(uri)
    });
    if replace {
        view.load_uri(uri);
    }
}

fn connect_signals(
    inner: &Rc<RefCell<Inner>>,
    web_context: &WebContext,
    webview: &WebView,
    direct: bool,
) {
    // `window.open` reaches `create` instead of a `NewWindowAction` policy decision.
    let create_weak: Weak<RefCell<Inner>> = Rc::downgrade(inner);
    webview.connect_create(move |view, action| {
        let inner = create_weak.upgrade()?;
        let uri = action.request()?.uri()?.to_string();
        let state = inner.try_borrow().ok()?;
        if state.disposed
            || state.kind == ViewKind::OfflineHtml
            || !state.url_allowed_for_view(&uri)
        {
            return None;
        }
        let related =
            direct && state.kind == ViewKind::WebPreview && state.allowed_sidecar_scope.is_none();
        let origin = state.current_origin.clone();
        drop(state);
        if related {
            return popup::create(view, &inner, uri, origin);
        }
        view.load_uri(&uri);
        None
    });

    // 1. Policy decisions (top-level navigation, popups, downloads).
    let policy_weak: Weak<RefCell<Inner>> = Rc::downgrade(inner);
    webview.connect_decide_policy(move |view, decision, decision_type| {
        let Some(inner_rc) = policy_weak.upgrade() else {
            decision.ignore();
            return true;
        };
        match decision_type {
            PolicyDecisionType::NavigationAction => {
                let uri = decision
                    .downcast_ref::<NavigationPolicyDecision>()
                    .and_then(|d| d.navigation_action())
                    .and_then(|a| a.request())
                    .and_then(|r| r.uri())
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                let allowed = match inner_rc.try_borrow_mut() {
                    Ok(mut guard) => {
                        if guard.disposed {
                            false
                        } else if guard.kind == ViewKind::OfflineHtml {
                            if uri.eq_ignore_ascii_case("about:srcdoc") {
                                true
                            } else if guard.allow_next_offline_load
                                && uri.eq_ignore_ascii_case("about:blank")
                            {
                                guard.allow_next_offline_load = false;
                                true
                            } else {
                                guard.push_event(WebViewEvent::NavigationBlocked);
                                false
                            }
                        } else if !guard.url_allowed_for_view(&uri) {
                            false
                        } else {
                            if let Some(origin) = extract_origin(&uri) {
                                guard.current_origin = Some(origin);
                            }
                            true
                        }
                    }
                    Err(_) => false,
                };
                if allowed {
                    decision.use_();
                } else {
                    decision.ignore();
                }
                true
            }
            PolicyDecisionType::NewWindowAction => {
                let uri = decision
                    .downcast_ref::<NavigationPolicyDecision>()
                    .and_then(|d| d.navigation_action())
                    .and_then(|a| a.request())
                    .and_then(|r| r.uri())
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                decision.ignore();
                load_tab_in_place(view, &inner_rc, &uri);
                true
            }
            PolicyDecisionType::Response => {
                if let Some(resp) = decision.downcast_ref::<ResponsePolicyDecision>()
                    && !resp.is_mime_type_supported()
                {
                    let uri = resp
                        .response()
                        .and_then(|r| r.uri())
                        .map(|u| u.to_string())
                        .unwrap_or_default();
                    let allowed = inner_rc
                        .try_borrow()
                        .map(|g| {
                            !g.disposed
                                && g.kind != ViewKind::OfflineHtml
                                && download_url_allowed(&uri, g.current_origin.as_deref())
                        })
                        .unwrap_or(false);
                    if !allowed {
                        decision.ignore();
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    });

    // 2. Load lifecycle & history flags.
    let load_weak = Rc::downgrade(inner);
    webview.connect_load_changed(move |view, event| {
        let Some(inner_rc) = load_weak.upgrade() else {
            return;
        };
        let uri = view.uri().map(|u| u.to_string()).filter(|s| !s.is_empty());
        let can_go_back = view.can_go_back();
        let can_go_forward = view.can_go_forward();
        if let Ok(mut guard) = inner_rc.try_borrow_mut()
            && !guard.disposed
        {
            match event {
                LoadEvent::Started => {
                    guard.load_failed = false;
                    guard.push_event(WebViewEvent::NavigationStarting(uri.unwrap_or_default()));
                }
                LoadEvent::Committed => {
                    if let Some(uri) = uri {
                        guard.push_event(WebViewEvent::SourceChanged(uri));
                    }
                    guard.push_event(WebViewEvent::HistoryChanged {
                        can_go_back,
                        can_go_forward,
                    });
                }
                LoadEvent::Finished => {
                    if let Some(uri) = uri {
                        guard.push_event(WebViewEvent::SourceChanged(uri));
                    }
                    let success = !guard.load_failed;
                    guard.push_event(WebViewEvent::NavigationCompleted {
                        success,
                        can_go_back,
                        can_go_forward,
                    });
                }
                _ => {}
            }
        }
    });

    let location = Rc::downgrade(inner);
    webview.connect_uri_notify(move |view| {
        // Full navigations already publish their committed URL in load_changed.
        if view.is_loading() {
            return;
        }
        let Some(inner) = location.upgrade() else {
            return;
        };
        let Some(uri) = view.uri().filter(|uri| !uri.is_empty()) else {
            return;
        };
        let (can_go_back, can_go_forward) = (view.can_go_back(), view.can_go_forward());
        if let Ok(mut state) = inner.try_borrow_mut()
            && !state.disposed
        {
            state.push_event(WebViewEvent::SourceChanged(uri.to_string()));
            state.push_event(WebViewEvent::HistoryChanged {
                can_go_back,
                can_go_forward,
            });
        }
    });

    let fail_weak = Rc::downgrade(inner);
    webview.connect_load_failed(move |view, _event, _uri, _err| {
        let Some(inner_rc) = fail_weak.upgrade() else {
            return false;
        };
        let can_go_back = view.can_go_back();
        let can_go_forward = view.can_go_forward();
        if let Ok(mut guard) = inner_rc.try_borrow_mut()
            && !guard.disposed
        {
            guard.load_failed = true;
            guard.push_event(WebViewEvent::NavigationCompleted {
                success: false,
                can_go_back,
                can_go_forward,
            });
        }
        false
    });

    // 3. Permissions: fail closed on restricted views and sensitive/unclassified capabilities.
    let perm_weak = Rc::downgrade(inner);
    webview.connect_permission_request(move |_view, request| {
        let restricted_or_disposed = perm_weak
            .upgrade()
            .and_then(|rc| rc.try_borrow().ok().map(|g| g.disposed || g.restricted))
            .unwrap_or(true);
        if restricted_or_disposed
            || request.is::<GeolocationPermissionRequest>()
            || request.is::<NotificationPermissionRequest>()
            || request.is::<DeviceInfoPermissionRequest>()
            || request
                .downcast_ref::<UserMediaPermissionRequest>()
                .is_some_and(|m| m.is_for_audio_device() || m.is_for_video_device())
        {
            request.deny();
            return true;
        }
        request.deny();
        true
    });

    // 4. Restricted-view context menu & script dialog privacy.
    let menu_weak = Rc::downgrade(inner);
    webview.connect_context_menu(move |_, _, _, _| {
        menu_weak
            .upgrade()
            .and_then(|rc| rc.try_borrow().ok().map(|g| g.disposed || g.restricted))
            .unwrap_or(true)
    });

    let dialog_weak = Rc::downgrade(inner);
    webview.connect_script_dialog(move |_, dialog| {
        let restricted = dialog_weak
            .upgrade()
            .and_then(|rc| rc.try_borrow().ok().map(|g| g.disposed || g.restricted))
            .unwrap_or(true);
        if !restricted {
            return false;
        }
        if matches!(
            dialog.dialog_type(),
            ScriptDialogType::Confirm | ScriptDialogType::BeforeUnloadConfirm
        ) {
            dialog.confirm_set_confirmed(false);
        }
        dialog.close();
        true
    });

    // 5. Context-wide download guard scoped strictly to this WebView.
    let dl_weak = Rc::downgrade(inner);
    let weak_view = webview.downgrade();
    let download_handler = web_context.connect_download_started(move |_ctx, download| {
        let Some(view) = weak_view.upgrade() else {
            return;
        };
        if download.web_view().as_ref() != Some(&view) {
            return;
        }
        download.set_allow_overwrite(false);
        let uri = download
            .request()
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();
        let allowed = dl_weak
            .upgrade()
            .and_then(|rc| {
                rc.try_borrow()
                    .ok()
                    .map(|g| !g.disposed && download_url_allowed(&uri, g.current_origin.as_deref()))
            })
            .unwrap_or(false);
        if !allowed {
            download.cancel();
        }
    });
    // Related views share the opener's context, which outlives each popup.
    let handler = Cell::new(Some(download_handler));
    webview.connect_destroy(move |view| {
        if let (Some(ctx), Some(id)) = (view.context(), handler.take()) {
            ctx.disconnect(id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::Arc};

    #[test]
    fn wayland_parent_returns_unsupported_platform_cleanly() {
        let config = CreateConfig {
            parent: ParentWindow::Wayland,
            kind: ViewKind::WebPreview,
            storage_directory: PathBuf::from("/tmp/codenomad-wayland-test"),
            data_store_identifier: [0u8; 16],
            initial_url: "https://example.com".to_owned(),
            initial_mobile: None,
            restricted: false,
            initial_cookies: Vec::new(),
            allowed_path_prefix: None,
        };
        let err = match PlatformWebView::create(config, Arc::new(|| {})) {
            Ok(_) => panic!("expected UnsupportedPlatform on Wayland parent"),
            Err(err) => err,
        };
        assert_eq!(err, WebViewError::UnsupportedPlatform);
    }
}
