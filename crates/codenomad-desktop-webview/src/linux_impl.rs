//! Linux `WebKitGTK` child-view implementation attached to Rune's X11 window.
//!
//! Shares Tauri's `browser/shared-v1` `WebKitWebsiteDataManager` directory and text cookie jar
//! (`<storage_directory>/cookies`, `CookiePersistentStorage::Text`). When Rune runs on Wayland,
//! `create()` returns `Err(WebViewError::UnsupportedPlatform)` cleanly without initializing GTK-X11
//! or panicking.
mod dialog;
mod lifecycle;
mod page;
mod popup;
mod signals;
#[cfg(test)]
mod tests;

use crate::{
    Bounds, ViewKind, Wake, WebViewError, WebViewEvent, extract_origin, sidecar_url_allowed,
    site_url_allowed,
};
use gtk::glib;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    os::raw::c_ulong,
    rc::Rc,
};
use webkit2gtk::{BackForwardListExt, WebContext, WebView, WebViewExt};
use x11_dl::xlib::Xlib;

struct Inner {
    kind: ViewKind,
    restricted: bool,
    disposed: bool,
    allow_next_offline_load: bool,
    load_failed: bool,
    agent_activation: Rc<Cell<bool>>,
    history_flags: (bool, bool),
    popup_pump: Rc<popup::Pump>,
    allowed_sidecar_scope: Option<(String, String)>,
    current_origin: Option<String>,
    relay_prefix: Option<String>,
    logical_origin: Option<String>,
    pending_initial_url: Option<String>,
    cookies_pending: usize,
    last_bounds: Option<(Bounds, i32, i32)>,
    last_visible: Option<bool>,
    events: VecDeque<WebViewEvent>,
    popups: Vec<(PlatformWebView, bool)>,
    wake: Wake,
}

impl Inner {
    fn site_popups(&self) -> bool {
        self.kind == ViewKind::WebPreview && self.allowed_sidecar_scope.is_none()
    }

    fn popup_title(&self, url: Option<&str>) -> String {
        crate::policy::popup_display_origin(
            url.unwrap_or_default(),
            self.relay_prefix.as_deref(),
            self.logical_origin.as_deref(),
        )
    }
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
    hidden_input: Cell<bool>,
    dialog_clip: Cell<Option<(Bounds, [i32; 3])>>,
}

pub(crate) struct PlatformWebView {
    mobile: Option<[u32; 2]>,
    history: RefCell<crate::webkit_history::History<webkit2gtk::BackForwardListItem>>,
    inner: Rc<RefCell<Inner>>,
    webview: Option<WebView>,
    x11: Option<X11Host>,
    popup_window: Option<popup::Window>,
    _web_context: Option<WebContext>,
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

    pub(crate) fn needs_background_pump(&self) -> bool {
        let Ok(state) = self.inner.try_borrow() else {
            return true;
        };
        !state.disposed
            && (state.popup_pump.active()
                || self
                    .x11
                    .as_ref()
                    .is_some_and(|host| host.hidden_input.get()))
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

    pub(crate) fn set_popup_site_origin(
        &mut self,
        relay_prefix: Option<&str>,
        logical_origin: Option<&str>,
    ) {
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.relay_prefix = relay_prefix.map(str::to_owned);
            guard.logical_origin = logical_origin.map(str::to_owned);
        }
    }

    pub(crate) fn supports_popups(&self) -> bool {
        self.inner
            .try_borrow()
            .is_ok_and(|g| !g.disposed && g.site_popups())
    }

    pub(crate) fn open_popup(&self, url: &str, focus: bool) -> Result<Self, WebViewError> {
        popup::open_agent_popup(self, url, focus)
    }

    pub(crate) fn take_popups(&self) -> Vec<(Self, bool)> {
        self.inner
            .try_borrow_mut()
            .map(|mut g| std::mem::take(&mut g.popups))
            .unwrap_or_default()
    }

    pub(crate) fn popup_closed(&self) -> bool {
        self.inner.try_borrow().map_or(true, |g| g.disposed)
    }

    pub(crate) fn show_popup(&self, activate: bool) {
        if let (Some(popup), Some(view)) = (&self.popup_window, &self.webview) {
            if let Ok(mut state) = self.inner.try_borrow_mut() {
                state.last_visible = Some(true);
            }
            popup.show(view, activate);
        }
    }

    pub(crate) fn focus_popup(&self) {
        self.show_popup(true);
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}
