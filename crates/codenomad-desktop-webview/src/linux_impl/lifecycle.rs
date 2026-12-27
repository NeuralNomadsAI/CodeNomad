//! Linux X11/GTK host window and `WebKitGTK` lifecycle, geometry, profile, visibility, and teardown.
use super::{
    Inner, PlatformWebView, X11Host, popup, pump_glib_nonblocking, signals::connect_signals,
};
use crate::{
    Bounds, CreateConfig, ParentWindow, ViewKind, Wake, WebViewError, WebViewEvent, extract_origin,
};
use gdkx11::{X11Display, X11Window};
use gtk::{gdk, gio, prelude::*};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    fs,
    os::raw::c_ulong,
    rc::Rc,
};
use webkit2gtk::{
    CookieManagerExt, CookiePersistentStorage, SettingsExt, UserContentInjectedFrames,
    UserContentManagerExt, UserScript, UserScriptInjectionTime, WebContext, WebView, WebViewExt,
    WebsiteDataManager, WebsiteDataManagerExt,
};
use x11_dl::xlib::Xlib;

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

impl PlatformWebView {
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
                settings.set_user_agent(Some(crate::WEBKIT_MOBILE_USER_AGENT));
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
        let direct = config.kind == ViewKind::WebPreview
            && !config.restricted
            && allowed_sidecar_scope.is_none();

        let inner = Rc::new(RefCell::new(Inner {
            kind: config.kind,
            restricted: locked,
            direct,
            disposed: false,
            allow_next_offline_load: false,
            load_failed: false,
            agent_activation: Rc::default(),
            history_flags: (false, false),
            popup_pump: Rc::default(),
            allowed_sidecar_scope,
            current_origin: initial_origin,
            pending_initial_url: Some(config.initial_url.clone()),
            cookies_pending: config.initial_cookies.len(),
            last_bounds: None,
            last_visible: Some(false),
            events: VecDeque::new(),
            popups: Vec::new(),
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
                hidden_input: Cell::new(false),
            }),
            popup_window: None,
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
        self.end_hidden_input();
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
        self.end_hidden_input();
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
                settings.set_user_agent(mobile.map(|_| crate::WEBKIT_MOBILE_USER_AGENT));
                view.reload();
            }
        }
        true
    }

    pub(crate) fn set_hidden_rendering(&self, active: bool) -> Result<(), WebViewError> {
        if !active {
            self.end_hidden_input();
            return Ok(());
        }
        let Some(host) = &self.x11 else { return Ok(()) };
        if !self
            .inner
            .try_borrow()
            .is_ok_and(|s| s.last_visible == Some(false))
        {
            return Ok(());
        }
        let window = &host.gtk_window;
        if host.hidden_input.replace(true) {
            return Ok(());
        }
        // An unmapped GTK view can have a zero viewport and defer scrolling until shown.
        // The entire child stays to the left of the parent's clip, even on a scaled display.
        // SAFETY: this display owns the realized child. X11 positions use physical pixels.
        unsafe {
            (host.xlib.XMoveWindow)(
                host.x11_display.cast(),
                host.child_window,
                -(Bounds::MAX_EXTENT as i32),
                0,
            );
        }
        let focus = window.gets_focus_on_map();
        window.set_focus_on_map(false);
        window.show_all();
        window.set_focus_on_map(focus);
        Ok(())
    }

    fn end_hidden_input(&self) {
        let Some(host) = &self.x11 else { return };
        if !host.hidden_input.take() {
            return;
        }
        host.gtk_window.hide();
        // SAFETY: unmap the GTK-owned child before restoring its physical position.
        unsafe {
            (host.xlib.XUnmapWindow)(host.x11_display.cast(), host.child_window);
            let (x, y) = self
                .inner
                .borrow()
                .last_bounds
                .map_or((0, 0), |(b, _, _)| (b.x, b.y));
            (host.xlib.XMoveWindow)(host.x11_display.cast(), host.child_window, x, y);
            (host.xlib.XFlush)(host.x11_display.cast());
        }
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
            self.end_hidden_input();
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
            direct: false,
            disposed: false,
            allow_next_offline_load: true,
            load_failed: false,
            agent_activation: Rc::default(),
            history_flags: (false, false),
            popup_pump: Rc::default(),
            allowed_sidecar_scope: None,
            current_origin: None,
            pending_initial_url: None,
            cookies_pending: 0,
            last_bounds: None,
            last_visible: Some(false),
            events: VecDeque::new(),
            popups: Vec::new(),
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
                hidden_input: Cell::new(false),
            }),
            popup_window: None,
            _web_context: Some(web_context),
            history: RefCell::default(),
        })
    }

    pub(crate) fn close(&mut self) {
        let popups = self
            .inner
            .try_borrow_mut()
            .map(|mut guard| {
                guard.disposed = true;
                guard.pending_initial_url = None;
                std::mem::take(&mut guard.popups)
            })
            .unwrap_or_default();
        drop(popups);
        if let Some((window, destroyed)) = self.popup_window.take() {
            let webview = self.webview.take();
            if !destroyed.get() {
                if let Some(view) = webview {
                    view.stop_loading();
                    view.hide();
                }
                // SAFETY: `window` is our top-level popup container; destroying it tears down its child webview once.
                unsafe { window.destroy() };
            }
        } else {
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
        }
        self._web_context = None;
        pump_glib_nonblocking(16);
    }
}
