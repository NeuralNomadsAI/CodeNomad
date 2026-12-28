//! Windows WebView2 child-controller implementation bound to Rune's parent `HWND`.
//!
//! Aligns `CoreWebView2EnvironmentOptions` strictly with Tauri (`wry-0.57.1`) so Tauri and Rune
//! can coexist concurrently on the same `browser/shared-v1` user-data directory without
//! `HRESULT 0x8007139F` (`ERROR_INVALID_STATE`).
mod cdp;
mod comment;
mod diagnostics;
mod env;
mod focus;
mod handlers;
mod lifecycle;
mod mobile;
mod page;
mod popup;
#[cfg(test)]
mod reparent_test;
mod tab;
#[cfg(test)]
mod tests;

pub use env::TAURI_SHARED_BROWSER_ARGS;
pub(crate) use env::set_window_owner;

use crate::{
    Bounds, CookieSeed, CreateConfig, ParentWindow, PendingOps, ViewKind, Wake, WebViewError,
    WebViewEvent, extract_origin, sidecar_url_allowed, site_url_allowed,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    fs,
    rc::Rc,
};
use webview2_com::{
    CoTaskMemPWSTR,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_2, ICoreWebView2Controller, ICoreWebView2Environment,
    },
    take_pwstr,
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
};
use windows_core::{Interface, PCWSTR, PWSTR};

const MAX_OFFLINE_HTML_BYTES: usize = 1_500_000;

struct Inner {
    kind: ViewKind,
    restricted: bool,
    disposed: Rc<Cell<bool>>,
    allow_next_offline_load: bool,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    environment: Option<ICoreWebView2Environment>,
    owner_hwnd: isize,
    pending: PendingOps,
    initial_cookies: Vec<CookieSeed>,
    allowed_sidecar_scope: Option<(String, String)>,
    last_bounds: Option<Bounds>,
    // SetIsVisible also runs for offscreen drawing. Only the host shows the page.
    on_screen: bool,
    last_visible: Option<bool>,
    current_origin: Option<String>,
    navigation: Option<u64>,
    history_pending: bool,
    diagnostics: diagnostics::Buffer,
    events: VecDeque<WebViewEvent>,
    popups: Vec<(PlatformWebView, bool)>,
    wake: Wake,
}

impl Inner {
    fn is_disposed(&self) -> bool {
        self.disposed.get()
    }

    fn site_popups(&self) -> bool {
        self.kind == ViewKind::WebPreview && self.allowed_sidecar_scope.is_none()
    }

    fn push_event(&mut self, event: WebViewEvent) {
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

impl Drop for Inner {
    fn drop(&mut self) {
        self.disposed.set(true);
        self.webview = None;
        self.environment = None;
        self.popups.clear();
        if let Some(controller) = self.controller.take() {
            lifecycle::close_controller(controller);
        }
    }
}

pub(crate) struct PlatformWebView {
    popup: Option<Rc<popup::Window>>,
    inner: Rc<RefCell<Inner>>,
    disposed: Rc<Cell<bool>>,
    mobile: Rc<RefCell<mobile::Mobile>>,
    comment_world: Rc<RefCell<comment::World>>,
}

impl PlatformWebView {
    pub(crate) fn page_op(
        &self,
        op: crate::PageOp,
        _expected_document: Option<&str>,
        callback: crate::SnapshotCallback,
    ) -> Result<(), WebViewError> {
        let view = {
            let state = self
                .inner
                .try_borrow()
                .map_err(|_| WebViewError::RuntimeInitFailed)?;
            // CDP targets the retained guest even while its controller is hidden.
            if state.is_disposed() || state.kind != ViewKind::WebPreview {
                return Err(WebViewError::RuntimeInitFailed);
            }
            // Chromium can report the pending index even for a cancelled traverse.
            // Only WebView2's own HistoryChanged releases the post-command CDP read.
            if matches!(op, crate::PageOp::History { capture: false }) && state.history_pending {
                drop(state);
                callback(Ok(r#"{"pending":true}"#.into()));
                return Ok(());
            }
            state
                .webview
                .clone()
                .ok_or(WebViewError::RuntimeInitFailed)?
        };
        page::execute(view, op, callback)
    }

    pub(crate) fn read_diagnostics(&self, after: u64) -> Result<String, WebViewError> {
        let buffer = {
            let state = self
                .inner
                .try_borrow()
                .map_err(|_| WebViewError::RuntimeInitFailed)?;
            if state.is_disposed() || state.kind != ViewKind::WebPreview || state.webview.is_none()
            {
                return Err(WebViewError::RuntimeInitFailed);
            }
            state.diagnostics.clone()
        };
        Ok(buffer.read(after).to_string())
    }

    pub(crate) fn restart_diagnostics(&self) {
        if let Ok(state) = self.inner.try_borrow() {
            state.diagnostics.restart(None);
        }
    }

    pub(crate) fn title(&self) -> Option<String> {
        let view = self.inner.try_borrow().ok()?.webview.clone()?;
        let mut raw = PWSTR::null();
        // SAFETY: `view` is a live STA COM pointer and `take_pwstr` frees the CoTaskMem string.
        unsafe { view.DocumentTitle(&mut raw) }
            .ok()
            .map(|()| take_pwstr(raw))
    }

    pub(crate) fn snapshot(&self, callback: crate::SnapshotCallback) -> Result<(), WebViewError> {
        let view = {
            let state = self
                .inner
                .try_borrow()
                .map_err(|_| WebViewError::RuntimeInitFailed)?;
            if state.is_disposed() || state.kind != ViewKind::WebPreview {
                return Err(WebViewError::RuntimeInitFailed);
            }
            state
                .webview
                .clone()
                .ok_or(WebViewError::RuntimeInitFailed)?
        };
        let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |result, tree| {
                callback(
                    result
                        .map(|()| tree)
                        .map_err(|_| WebViewError::RuntimeInitFailed),
                );
                Ok(())
            },
        ));
        let method = CoTaskMemPWSTR::from("Accessibility.getFullAXTree");
        let params = CoTaskMemPWSTR::from("{}");
        // SAFETY: this fixed read is dispatched on the owning STA, without holding the view borrow.
        unsafe {
            view.CallDevToolsProtocolMethod(
                *method.as_ref().as_pcwstr(),
                *params.as_ref().as_pcwstr(),
                &handler,
            )
        }
        .map_err(|_| WebViewError::RuntimeInitFailed)
    }

    pub(crate) fn create_offline_html(
        parent_hwnd: isize,
        storage_directory: std::path::PathBuf,
        initial_html: String,
        wake: Wake,
    ) -> Result<Self, WebViewError> {
        if parent_hwnd == 0 {
            return Err(WebViewError::InvalidWindowHandle);
        }
        if initial_html.len() > MAX_OFFLINE_HTML_BYTES {
            return Err(WebViewError::NavigationFailed);
        }
        // SAFETY: STA COM initialization on the UI thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if fs::create_dir_all(&storage_directory).is_err() {
            return Err(WebViewError::StorageInitFailed);
        }
        let mut pending = PendingOps::default();
        pending.queue_html(initial_html);
        let disposed = Rc::new(Cell::new(false));
        let inner = Rc::new(RefCell::new(Inner {
            kind: ViewKind::OfflineHtml,
            restricted: true,
            disposed: Rc::clone(&disposed),
            allow_next_offline_load: false,
            controller: None,
            webview: None,
            environment: None,
            owner_hwnd: parent_hwnd,
            pending,
            initial_cookies: Vec::new(),
            allowed_sidecar_scope: None,
            last_bounds: None,
            on_screen: false,
            last_visible: Some(false),
            current_origin: None,
            navigation: None,
            history_pending: false,
            diagnostics: diagnostics::Buffer::new(),
            events: VecDeque::new(),
            popups: Vec::new(),
            wake,
        }));
        lifecycle::start_environment(parent_hwnd, &storage_directory, inner, disposed, None)
    }

    pub(crate) fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        let ParentWindow::Win32(parent_hwnd) = config.parent else {
            return Err(WebViewError::InvalidWindowHandle);
        };
        if parent_hwnd == 0 {
            return Err(WebViewError::InvalidWindowHandle);
        }

        // SAFETY: STA COM initialization on the UI thread (winit initializes OLE; S_FALSE /
        // RPC_E_CHANGED_MODE are expected and harmless).
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

        if fs::create_dir_all(&config.storage_directory).is_err() {
            return Err(WebViewError::StorageInitFailed);
        }

        let initial_origin = extract_origin(&config.initial_url);
        let allowed_sidecar_scope = config
            .allowed_path_prefix
            .and_then(|prefix| initial_origin.clone().map(|origin| (origin, prefix)));

        let mut pending = PendingOps::default();
        pending.queue_navigate(config.initial_url.clone());

        let disposed = Rc::new(Cell::new(false));
        let inner = Rc::new(RefCell::new(Inner {
            kind: config.kind,
            restricted: config.restricted,
            disposed: Rc::clone(&disposed),
            allow_next_offline_load: false,
            controller: None,
            webview: None,
            environment: None,
            owner_hwnd: parent_hwnd,
            pending,
            initial_cookies: config.initial_cookies,
            allowed_sidecar_scope,
            last_bounds: None,
            on_screen: false,
            last_visible: Some(false),
            current_origin: initial_origin,
            navigation: None,
            history_pending: false,
            diagnostics: diagnostics::Buffer::new(),
            events: VecDeque::new(),
            popups: Vec::new(),
            wake,
        }));
        lifecycle::start_environment(
            parent_hwnd,
            &config.storage_directory,
            inner,
            disposed,
            config.initial_mobile,
        )
    }

    pub(crate) fn reparent(&mut self, parent: ParentWindow) -> Result<(), WebViewError> {
        let ParentWindow::Win32(handle) = parent else {
            return Err(WebViewError::InvalidWindowHandle);
        };
        let hwnd = HWND(handle as *mut c_void);
        // SAFETY: IsWindow only queries the supplied handle.
        if !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)) }.as_bool() {
            return Err(WebViewError::InvalidWindowHandle);
        }
        let controller = self
            .inner
            .try_borrow()
            .ok()
            .filter(|inner| !inner.is_disposed())
            .and_then(|inner| inner.controller.clone())
            .ok_or(WebViewError::RuntimeInitFailed)?;
        // SAFETY: both windows and the controller belong to this STA. No borrow
        // crosses a COM call. Only the parent change commits the transfer.
        unsafe {
            controller
                .SetParentWindow(hwnd)
                .map_err(|_| WebViewError::InvalidWindowHandle)?;
            let _ = controller.NotifyParentWindowPositionChanged();
        }
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.owner_hwnd = handle;
            // A floating preview can return to a background tab. It still needs
            // its last viewport until the new parent has a layout for it.
            if let Some(bounds) = inner.last_bounds.take() {
                drop(inner);
                lifecycle::apply_bounds(&self.inner, bounds, 1.0);
            }
        }
        focus::watch(hwnd);
        Ok(())
    }

    pub(crate) fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError> {
        lifecycle::apply_bounds(&self.inner, bounds, scale);
        Ok(())
    }

    pub(crate) fn set_preview_profile(&mut self, size: Option<[u32; 2]>, zoom: f64) -> bool {
        let (Some(controller), Some(view)) = ({
            let Ok(inner) = self.inner.try_borrow() else {
                return false;
            };
            (inner.controller.clone(), inner.webview.clone())
        }) else {
            return false;
        };
        // The controller is used on its owning STA, without borrowing state during COM.
        let native_zoom = if size.is_some() { 1.0 } else { zoom };
        if unsafe { controller.SetZoomFactor(native_zoom) }.is_err() {
            return false;
        }
        mobile::Mobile::request(
            &self.mobile,
            &view,
            size.map(|size| mobile::Profile { size, scale: zoom }),
        )
    }

    pub(crate) fn read_preview_comment(
        &self,
        script: &'static str,
        done: impl FnOnce(String) + 'static,
    ) -> bool {
        let Some(view) = self
            .inner
            .try_borrow()
            .ok()
            .and_then(|inner| inner.webview.clone())
        else {
            return false;
        };
        comment::read(&self.comment_world, &view, script, done)
    }

    pub(crate) fn stop_preview_comment(&self) {
        let view = self
            .inner
            .try_borrow()
            .ok()
            .and_then(|inner| inner.webview.clone());
        if let Some(view) = view {
            comment::stop(&self.comment_world, &view);
        }
    }

    pub(crate) fn set_visible(&self, visible: bool) {
        if let Ok(mut state) = self.inner.try_borrow_mut() {
            state.on_screen = visible;
        }
        lifecycle::apply_visible(&self.inner, visible);
    }

    pub(crate) fn load_html(&mut self, html: &str) -> Result<(), WebViewError> {
        lifecycle::apply_load_html(&self.inner, html)
    }

    pub(crate) fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        lifecycle::apply_navigate(&self.inner, url)
    }

    pub(crate) fn traverse_history(&self, forward: bool) -> Result<(), WebViewError> {
        let view = {
            let mut state = self
                .inner
                .try_borrow_mut()
                .map_err(|_| WebViewError::RuntimeInitFailed)?;
            if state.is_disposed() || state.kind != ViewKind::WebPreview {
                return Err(WebViewError::RuntimeInitFailed);
            }
            let view = state
                .webview
                .clone()
                .ok_or(WebViewError::RuntimeInitFailed)?;
            state.history_pending = true;
            view
        };
        // SAFETY: live STA pointer, no state borrow crosses this COM call.
        unsafe {
            if forward {
                view.GoForward()
            } else {
                view.GoBack()
            }
        }
        .map_err(|_| WebViewError::NavigationFailed)
    }

    pub(crate) fn go_back(&mut self) {
        let webview = self.inner.try_borrow().ok().and_then(|g| g.webview.clone());
        if let Some(webview) = webview {
            // SAFETY: `webview` is a valid STA COM pointer; no RefCell borrow is held.
            let _ = unsafe { webview.GoBack() };
        }
    }

    pub(crate) fn go_forward(&mut self) {
        let webview = self.inner.try_borrow().ok().and_then(|g| g.webview.clone());
        if let Some(webview) = webview {
            // SAFETY: `webview` is a valid STA COM pointer; no RefCell borrow is held.
            let _ = unsafe { webview.GoForward() };
        }
    }

    pub(crate) fn reload(&mut self) {
        let webview = self.inner.try_borrow().ok().and_then(|g| g.webview.clone());
        if let Some(webview) = webview {
            // SAFETY: `webview` is a valid STA COM pointer; no RefCell borrow is held.
            let _ = unsafe { webview.Reload() };
        }
    }

    pub(crate) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        self.inner
            .try_borrow_mut()
            .map(|mut g| g.events.drain(..).collect())
            .unwrap_or_default()
    }

    pub(crate) fn supports_popups(&self) -> bool {
        self.inner
            .try_borrow()
            .is_ok_and(|g| !g.is_disposed() && g.site_popups())
    }

    pub(crate) fn open_popup(&self, url: &str, focus: bool) -> Result<Self, WebViewError> {
        popup::open(&self.inner, url, focus)
    }

    pub(crate) fn take_popups(&self) -> Vec<(Self, bool)> {
        self.inner
            .try_borrow_mut()
            .map(|mut g| std::mem::take(&mut g.popups))
            .unwrap_or_default()
    }

    pub(crate) fn popup_closed(&self) -> bool {
        self.disposed.get() || self.popup.as_ref().is_some_and(|w| w.is_closed())
    }

    pub(crate) fn show_popup(&self, activate: bool) {
        if let Some(window) = &self.popup {
            self.set_visible(true);
            window.show(activate);
        }
    }

    pub(crate) fn focus_popup(&self) {
        if let Some(window) = &self.popup {
            self.set_visible(true);
            window.focus();
        }
    }

    pub(crate) fn close(&mut self) {
        self.disposed.set(true);
        self.stop_preview_comment();
        if let Ok(mut mobile) = self.mobile.try_borrow_mut() {
            mobile.close();
        }
        let (controller, popups) = {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                if let Some(window) = self.popup.take() {
                    window.close();
                }
                return;
            };
            guard.webview = None;
            guard.environment = None;
            (guard.controller.take(), std::mem::take(&mut guard.popups))
        };
        drop(popups);
        if let Some(controller) = controller {
            lifecycle::close_controller(controller);
        }
        if let Some(window) = self.popup.take() {
            window.close();
        }
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}
