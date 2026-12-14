//! Windows WebView2 child-controller implementation bound to Rune's parent `HWND`.
//!
//! Aligns `CoreWebView2EnvironmentOptions` strictly with Tauri (`wry-0.57.1`) so Tauri and Rune
//! can coexist concurrently on the same `browser/shared-v1` user-data directory without
//! `HRESULT 0x8007139F` (`ERROR_INVALID_STATE`).
mod cdp;
mod comment;
mod diagnostics;
mod mobile;
mod page;
#[cfg(test)]
mod reparent_test;

use crate::{
    Bounds, CookieSeed, CreateConfig, ParentWindow, PendingOps, ViewKind, Wake, WebViewError,
    WebViewEvent, download_url_allowed, extract_origin, sidecar_url_allowed, site_url_allowed,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    fs,
    rc::Rc,
};
use webview2_com::{
    CoTaskMemPWSTR, CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DownloadStartingEventHandler,
    HistoryChangedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_STATE,
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT, COREWEBVIEW2_PERMISSION_STATE_DENY,
        COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT, CreateCoreWebView2EnvironmentWithOptions,
        ICoreWebView2, ICoreWebView2_2, ICoreWebView2_4, ICoreWebView2Controller,
        ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions, ICoreWebView2Settings3,
        ICoreWebView2Settings4,
    },
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, SourceChangedEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::Win32::{
    Foundation::{HWND, RECT},
    Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName, MAX_LOCALE_NAME},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
};
use windows_core::{Interface, PCWSTR, PWSTR};

const LOCALE_ALLOW_NEUTRAL_NAMES: u32 = 0x0800_0000;
const MAX_OFFLINE_HTML_BYTES: usize = 1_500_000;

pub(crate) fn set_window_owner(window: isize, owner: isize) -> Result<(), WebViewError> {
    use windows::Win32::{
        Foundation::{GetLastError, SetLastError, WIN32_ERROR},
        UI::WindowsAndMessaging::{GWLP_HWNDPARENT, IsWindow, SetWindowLongPtrW},
    };
    let (child, parent) = (HWND(window as *mut c_void), HWND(owner as *mut c_void));
    // SAFETY: IsWindow only reads whether each handle names an existing window.
    let live = unsafe { IsWindow(Some(child)).as_bool() && IsWindow(Some(parent)).as_bool() };
    if window == owner || !live {
        return Err(WebViewError::InvalidWindowHandle);
    }
    // SAFETY: both handles name live top-level windows; GWLP_HWNDPARENT on a top-level window
    // sets its owner, which Windows keeps above and minimizes with it. A zero return is an
    // error only when the cleared last error was set.
    unsafe {
        SetLastError(WIN32_ERROR(0));
        if SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner) == 0 && GetLastError() != WIN32_ERROR(0)
        {
            return Err(WebViewError::InvalidWindowHandle);
        }
    }
    Ok(())
}

/// Exact Chromium arguments passed by Tauri's vendored `wry-0.57.1` for `browser/shared-v1` views
/// (default args + default `autoplay = true`). Matching these prevents WebView2 `0x8007139F` when
/// Tauri and Rune share the same `user_data_folder` simultaneously.
pub const TAURI_SHARED_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";

fn system_ui_language() -> String {
    let mut lang = [0u16; MAX_LOCALE_NAME as usize];
    // SAFETY: `GetUserDefaultUILanguage` and `LCIDToLocaleName` are standard Win32 globalization
    // calls writing into our stack buffer of length `MAX_LOCALE_NAME`.
    let written = unsafe {
        let lcid = GetUserDefaultUILanguage();
        LCIDToLocaleName(u32::from(lcid), Some(&mut lang), LOCALE_ALLOW_NEUTRAL_NAMES)
    };
    let slice = if written > 0 {
        &lang[..(written as usize).saturating_sub(1)]
    } else {
        &[]
    };
    String::from_utf16_lossy(slice)
}

fn build_environment_options() -> CoreWebView2EnvironmentOptions {
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: `options` is uniquely owned here before being wrapped in COM interface form.
    unsafe {
        options.set_additional_browser_arguments(TAURI_SHARED_BROWSER_ARGS.to_owned());
        options.set_are_browser_extensions_enabled(false);
        options.set_language(system_ui_language());
        options.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT);
    }
    options
}

struct Inner {
    kind: ViewKind,
    restricted: bool,
    disposed: Rc<Cell<bool>>,
    allow_next_offline_load: bool,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    pending: PendingOps,
    initial_cookies: Vec<CookieSeed>,
    allowed_sidecar_scope: Option<(String, String)>,
    last_bounds: Option<Bounds>,
    last_visible: Option<bool>,
    current_origin: Option<String>,
    navigation: Option<u64>,
    history_pending: bool,
    diagnostics: diagnostics::Buffer,
    events: VecDeque<WebViewEvent>,
    wake: Wake,
}

impl Inner {
    fn is_disposed(&self) -> bool {
        self.disposed.get()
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
        if let Some(controller) = self.controller.take() {
            close_controller(controller);
        }
    }
}

fn close_controller(controller: ICoreWebView2Controller) {
    // SAFETY: `controller` is uniquely owned on the STA thread and no RefCell borrow is held.
    let _ = unsafe { controller.SetIsVisible(false) };
    let _ = unsafe { controller.Close() };
}

fn take_controller_init_config<C>(
    inner: &RefCell<Inner>,
    controller: C,
    close: impl FnOnce(C),
) -> Option<(C, ViewKind, bool, Vec<CookieSeed>, diagnostics::Buffer)> {
    let config = match inner.try_borrow_mut() {
        Ok(mut guard) if !guard.is_disposed() => Some((
            guard.kind,
            guard.restricted,
            std::mem::take(&mut guard.initial_cookies),
            guard.diagnostics.clone(),
        )),
        _ => None,
    };
    if let Some((kind, restricted, cookies, diag_buffer)) = config {
        Some((controller, kind, restricted, cookies, diag_buffer))
    } else {
        close(controller);
        None
    }
}

fn attach_controller<C>(
    inner: &RefCell<Inner>,
    controller: C,
    store: impl FnOnce(&mut Inner, C) -> Option<C>,
    close: impl FnOnce(C),
) -> bool {
    let mut controller = Some(controller);
    let result = match inner.try_borrow_mut() {
        Ok(mut guard) if !guard.is_disposed() => {
            let previous = store(&mut guard, controller.take().unwrap());
            guard.last_visible = Some(false);
            Ok(previous)
        }
        _ => Err(()),
    };
    match result {
        Ok(previous) => {
            if let Some(previous) = previous {
                close(previous);
            }
            true
        }
        Err(()) => {
            if let Some(controller) = controller.take() {
                close(controller);
            }
            false
        }
    }
}

fn apply_bounds(inner: &Rc<RefCell<Inner>>, bounds: Bounds, scale: f64) {
    let controller = {
        let Ok(mut guard) = inner.try_borrow_mut() else {
            return;
        };
        if guard.is_disposed() || guard.last_bounds == Some(bounds) {
            return;
        }
        match guard.controller.clone().filter(|_| guard.webview.is_some()) {
            Some(controller) => controller,
            None => {
                guard.pending.set_bounds(bounds, scale);
                return;
            }
        }
    };
    let rect = RECT {
        left: bounds.x,
        top: bounds.y,
        right: bounds.x.saturating_add(bounds.width as i32),
        bottom: bounds.y.saturating_add(bounds.height as i32),
    };
    // SAFETY: `controller` is a valid STA COM pointer; no RefCell borrow is held across the COM call.
    if unsafe { controller.SetBounds(rect) }.is_ok()
        && let Ok(mut guard) = inner.try_borrow_mut()
    {
        guard.last_bounds = Some(bounds);
    }
}

fn apply_visible(inner: &Rc<RefCell<Inner>>, visible: bool) {
    let controller = {
        let Ok(mut guard) = inner.try_borrow_mut() else {
            return;
        };
        if guard.is_disposed() {
            return;
        }
        if guard.last_visible == Some(visible) && guard.webview.is_some() {
            return;
        }
        match guard.controller.clone().filter(|_| guard.webview.is_some()) {
            Some(controller) => controller,
            None => {
                guard.pending.set_visible(visible);
                return;
            }
        }
    };
    // SAFETY: `controller` is a valid STA COM pointer; no RefCell borrow is held across the COM call.
    if unsafe { controller.SetIsVisible(visible) }.is_ok()
        && let Ok(mut guard) = inner.try_borrow_mut()
    {
        guard.last_visible = Some(visible);
    }
}

fn apply_load_html(inner: &Rc<RefCell<Inner>>, html: &str) -> Result<(), WebViewError> {
    if html.len() > MAX_OFFLINE_HTML_BYTES {
        return Err(WebViewError::NavigationFailed);
    }
    let webview = {
        let Ok(mut guard) = inner.try_borrow_mut() else {
            return Err(WebViewError::NavigationFailed);
        };
        if guard.is_disposed() {
            return Ok(());
        }
        if guard.kind != ViewKind::OfflineHtml {
            return Err(WebViewError::InvalidUrl);
        }
        match guard.webview.clone() {
            Some(webview) => {
                guard.allow_next_offline_load = true;
                webview
            }
            None => {
                guard.pending.queue_html(html.to_owned());
                return Ok(());
            }
        }
    };
    let wide = CoTaskMemPWSTR::from(html);
    // SAFETY: `webview` is a valid STA COM pointer and `wide` outlives `NavigateToString`.
    let res = unsafe { webview.NavigateToString(*wide.as_ref().as_pcwstr()) };
    if res.is_err() {
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.allow_next_offline_load = false;
        }
        return Err(WebViewError::NavigationFailed);
    }
    Ok(())
}

fn apply_navigate(inner: &Rc<RefCell<Inner>>, url: &str) -> Result<(), WebViewError> {
    let webview = {
        let Ok(mut guard) = inner.try_borrow_mut() else {
            return Err(WebViewError::NavigationFailed);
        };
        if guard.is_disposed() {
            return Ok(());
        }
        if !guard.url_allowed_for_view(url) {
            return Err(WebViewError::InvalidUrl);
        }
        guard.current_origin = extract_origin(url);
        match guard.webview.clone() {
            Some(webview) => webview,
            None => {
                guard.pending.queue_navigate(url.to_owned());
                return Ok(());
            }
        }
    };
    let target = CoTaskMemPWSTR::from(url);
    // SAFETY: `webview` is a valid STA COM pointer and `target` outlives the call; no RefCell borrow is held.
    unsafe { webview.Navigate(*target.as_ref().as_pcwstr()) }
        .map_err(|_| WebViewError::NavigationFailed)
}

pub(crate) struct PlatformWebView {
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
            pending,
            initial_cookies: Vec::new(),
            allowed_sidecar_scope: None,
            last_bounds: None,
            last_visible: Some(false),
            current_origin: None,
            navigation: None,
            history_pending: false,
            diagnostics: diagnostics::Buffer::new(),
            events: VecDeque::new(),
            wake,
        }));
        Self::start_environment(parent_hwnd, &storage_directory, inner, disposed, None)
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
            pending,
            initial_cookies: config.initial_cookies,
            allowed_sidecar_scope,
            last_bounds: None,
            last_visible: Some(false),
            current_origin: initial_origin,
            navigation: None,
            history_pending: false,
            diagnostics: diagnostics::Buffer::new(),
            events: VecDeque::new(),
            wake,
        }));
        Self::start_environment(
            parent_hwnd,
            &config.storage_directory,
            inner,
            disposed,
            config.initial_mobile,
        )
    }

    fn start_environment(
        parent_hwnd: isize,
        storage_directory: &std::path::Path,
        inner: Rc<RefCell<Inner>>,
        disposed: Rc<Cell<bool>>,
        initial_mobile: Option<[u32; 2]>,
    ) -> Result<Self, WebViewError> {
        let parent = HWND(parent_hwnd as *mut c_void);
        let user_data = storage_directory.to_string_lossy().into_owned();
        let user_data_wide = CoTaskMemPWSTR::from(user_data.as_str());
        let env_options: ICoreWebView2EnvironmentOptions = build_environment_options().into();
        let in_private = inner
            .try_borrow()
            .is_ok_and(|g| g.kind == ViewKind::OfflineHtml);

        let env_inner = Rc::clone(&inner);
        let env_disposed = Rc::clone(&disposed);
        let mobile: Rc<RefCell<mobile::Mobile>> = Rc::default();
        let env_mobile = mobile.clone();
        let env_handler =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                if env_disposed.get() {
                    return Ok(());
                }
                if hr.is_err() {
                    if let Ok(mut guard) = env_inner.try_borrow_mut() {
                        guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
                    }
                    return Ok(());
                }
                let Some(env) = env else {
                    if let Ok(mut guard) = env_inner.try_borrow_mut() {
                        guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
                    }
                    return Ok(());
                };

                let ctrl_inner = Rc::clone(&env_inner);
                let ctrl_mobile = env_mobile.clone();
                let ctrl_handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                    move |hr, controller| {
                        on_controller_created(
                            &ctrl_inner,
                            hr,
                            controller,
                            &ctrl_mobile,
                            initial_mobile,
                        );
                        Ok(())
                    },
                ));

                // SAFETY: `env` is a live WebView2 environment and `parent` is the owning Rune HWND;
                // no RefCell borrow is held across the COM call.
                let created = if in_private
                    && let Ok(env10) = env.cast::<ICoreWebView2Environment10>()
                    && let Ok(options) = unsafe { env10.CreateCoreWebView2ControllerOptions() }
                {
                    let _ = unsafe { options.SetIsInPrivateModeEnabled(true) };
                    unsafe {
                        env10.CreateCoreWebView2ControllerWithOptions(
                            parent,
                            &options,
                            &ctrl_handler,
                        )
                    }
                } else {
                    unsafe { env.CreateCoreWebView2Controller(parent, &ctrl_handler) }
                };
                if created.is_err()
                    && let Ok(mut guard) = env_inner.try_borrow_mut()
                {
                    guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
                }
                Ok(())
            }));

        // SAFETY: `user_data_wide` and `env_options` stay alive for the duration of the synchronous
        // call, and `env_handler` is a COM-refcounted callback object.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                *user_data_wide.as_ref().as_pcwstr(),
                &env_options,
                &env_handler,
            )
        }
        .map_err(|_| WebViewError::RuntimeInitFailed)?;

        Ok(Self {
            inner,
            disposed,
            mobile,
            comment_world: Rc::default(),
        })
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
            inner.last_bounds = None;
        }
        Ok(())
    }

    pub(crate) fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError> {
        apply_bounds(&self.inner, bounds, scale);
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

    pub(crate) fn set_visible(&mut self, visible: bool) {
        apply_visible(&self.inner, visible);
    }

    pub(crate) fn load_html(&mut self, html: &str) -> Result<(), WebViewError> {
        apply_load_html(&self.inner, html)
    }

    pub(crate) fn navigate(&mut self, url: &str) -> Result<(), WebViewError> {
        apply_navigate(&self.inner, url)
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

    pub(crate) fn close(&mut self) {
        self.disposed.set(true);
        self.stop_preview_comment();
        if let Ok(mut mobile) = self.mobile.try_borrow_mut() {
            mobile.close();
        }
        let controller = {
            let Ok(mut guard) = self.inner.try_borrow_mut() else {
                return;
            };
            guard.webview = None;
            guard.controller.take()
        };
        if let Some(controller) = controller {
            close_controller(controller);
        }
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}

fn permission_state(kind: COREWEBVIEW2_PERMISSION_KIND) -> COREWEBVIEW2_PERMISSION_STATE {
    if matches!(kind.0, 5..=13) {
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT
    } else {
        COREWEBVIEW2_PERMISSION_STATE_DENY
    }
}

/// Remote previews behave like local ones; only CodeNomad's offline documents stay locked down.
fn locked(kind: ViewKind, restricted: bool) -> bool {
    restricted && kind == ViewKind::OfflineHtml
}

fn configure_settings(webview: &ICoreWebView2, kind: ViewKind, restricted: bool) {
    // SAFETY: `webview` is a valid STA COM pointer; all settings calls are standard COM methods.
    let Ok(settings) = (unsafe { webview.Settings() }) else {
        return;
    };
    let locked = locked(kind, restricted);
    let _ = unsafe { settings.SetIsStatusBarEnabled(!locked) };
    let _ = unsafe { settings.SetAreDevToolsEnabled(kind == ViewKind::WebPreview) };
    if locked {
        let _ = unsafe { settings.SetAreDefaultContextMenusEnabled(false) };
        let _ = unsafe { settings.SetAreDefaultScriptDialogsEnabled(false) };
        let _ = unsafe { settings.SetIsBuiltInErrorPageEnabled(false) };
        if let Ok(settings4) = settings.cast::<ICoreWebView2Settings4>() {
            let _ = unsafe { settings4.SetIsPasswordAutosaveEnabled(false) };
            let _ = unsafe { settings4.SetIsGeneralAutofillEnabled(false) };
        }
        if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = unsafe { settings3.SetAreBrowserAcceleratorKeysEnabled(false) };
        }
    }
}

fn seed_initial_cookies(webview: &ICoreWebView2, cookies: &[CookieSeed]) {
    if cookies.is_empty() {
        return;
    }
    let Ok(webview2) = webview.cast::<ICoreWebView2_2>() else {
        return;
    };
    // SAFETY: `webview2` is a valid STA COM pointer.
    let Ok(manager) = (unsafe { webview2.CookieManager() }) else {
        return;
    };
    for seed in cookies {
        let name = CoTaskMemPWSTR::from(seed.name.as_str());
        let value = CoTaskMemPWSTR::from(seed.value.as_str());
        let domain = CoTaskMemPWSTR::from(seed.domain.as_str());
        let path = CoTaskMemPWSTR::from(seed.path.as_str());
        // SAFETY: all wide strings outlive the COM CreateCookie call.
        let Ok(cookie) = (unsafe {
            manager.CreateCookie(
                *name.as_ref().as_pcwstr(),
                *value.as_ref().as_pcwstr(),
                *domain.as_ref().as_pcwstr(),
                *path.as_ref().as_pcwstr(),
            )
        }) else {
            continue;
        };
        let _ = unsafe { cookie.SetIsHttpOnly(seed.http_only) };
        let _ = unsafe { cookie.SetIsSecure(seed.secure) };
        let _ = unsafe { manager.AddOrUpdateCookie(&cookie) };
    }
}

fn on_controller_created(
    inner: &Rc<RefCell<Inner>>,
    hr: windows_core::Result<()>,
    controller: Option<ICoreWebView2Controller>,
    mobile: &Rc<RefCell<mobile::Mobile>>,
    initial_mobile: Option<[u32; 2]>,
) {
    let disposed = inner.try_borrow().map(|g| g.is_disposed()).unwrap_or(true);
    if disposed {
        if let Some(controller) = controller {
            close_controller(controller);
        }
        return;
    }
    if hr.is_err() {
        if let Some(controller) = controller {
            close_controller(controller);
        }
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
        }
        return;
    }
    let Some(controller) = controller else {
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
        }
        return;
    };

    // SAFETY: Always construct hidden until explicit bounds & unoccluded visibility arrive.
    let _ = unsafe { controller.SetIsVisible(false) };

    // SAFETY: `controller` is valid and live on the STA thread.
    let webview = match unsafe { controller.CoreWebView2() } {
        Ok(webview) => webview,
        Err(_) => {
            close_controller(controller);
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
            }
            return;
        }
    };

    let Some((controller, kind, restricted, cookies, diag_buffer)) =
        take_controller_init_config(inner, controller, close_controller)
    else {
        return;
    };
    configure_settings(&webview, kind, restricted);
    seed_initial_cookies(&webview, &cookies);
    install_handlers(inner, &webview);
    if kind == ViewKind::WebPreview {
        diagnostics::install(&webview, &diag_buffer);
    }

    if !attach_controller(
        inner,
        controller,
        |guard, controller| guard.controller.replace(controller),
        close_controller,
    ) {
        return;
    }
    if let Some(size) = initial_mobile {
        let inner = inner.clone();
        let target = webview.clone();
        mobile::Mobile::initialize(mobile, &webview, size, move |ready| {
            if ready {
                finish_start(&inner, target);
            } else {
                let controller = match inner.try_borrow_mut() {
                    Ok(mut guard) if !guard.is_disposed() => {
                        guard.push_event(WebViewEvent::InitFailed(WebViewError::RuntimeInitFailed));
                        None
                    }
                    Ok(mut guard) => {
                        guard.webview = None;
                        guard.controller.take()
                    }
                    Err(_) => None,
                };
                if let Some(controller) = controller {
                    close_controller(controller);
                }
            }
        });
    } else {
        finish_start(inner, webview);
    }
}

fn finish_start(inner: &Rc<RefCell<Inner>>, webview: ICoreWebView2) {
    let (pending_url, pending_html, pending_bounds, pending_visible) = {
        let state = match inner.try_borrow_mut() {
            Ok(mut guard) if !guard.is_disposed() => {
                guard.webview = Some(webview);
                Ok((
                    guard.pending.navigate_url.take(),
                    guard.pending.load_html.take(),
                    guard.pending.bounds.take(),
                    guard.pending.visible,
                ))
            }
            Ok(mut guard) => {
                guard.webview = None;
                Err(guard.controller.take())
            }
            Err(_) => Err(None),
        };
        match state {
            Ok(pending) => pending,
            Err(controller) => {
                if let Some(controller) = controller {
                    close_controller(controller);
                }
                return;
            }
        }
    };

    if let Some((bounds, scale)) = pending_bounds {
        apply_bounds(inner, bounds, scale);
    }
    if pending_visible {
        apply_visible(inner, true);
    }
    if let Some(html) = pending_html {
        let _ = apply_load_html(inner, &html);
    } else if let Some(url) = pending_url {
        let _ = apply_navigate(inner, &url);
    }
    let controller = match inner.try_borrow_mut() {
        Ok(mut guard) if !guard.is_disposed() => {
            guard.push_event(WebViewEvent::Ready);
            None
        }
        Ok(mut guard) => {
            guard.webview = None;
            guard.controller.take()
        }
        Err(_) => None,
    };
    if let Some(controller) = controller {
        close_controller(controller);
    }
}

fn install_handlers(inner: &Rc<RefCell<Inner>>, webview: &ICoreWebView2) {
    let perm_inner = Rc::downgrade(inner);
    let perm_handler = PermissionRequestedEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            let (disposed, restricted) = perm_inner
                .upgrade()
                .and_then(|inner| {
                    inner
                        .try_borrow()
                        .ok()
                        // Remote previews keep refusing every permission request, automatic download
                        // batches included.
                        .map(|g| (g.is_disposed(), g.restricted))
                })
                .unwrap_or((true, true));
            // SAFETY: `args` is provided by WebView2 for the duration of the callback; no borrow held.
            unsafe {
                if disposed || restricted {
                    let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                    return Ok(());
                }
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                args.SetState(permission_state(kind))?;
            }
        }
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: `webview` is live on STA and `perm_handler` is COM-refcounted.
    let _ = unsafe { webview.add_PermissionRequested(&perm_handler, &mut token) };

    let nav_start_inner = Rc::downgrade(inner);
    let nav_start = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            let mut raw = PWSTR::null();
            // SAFETY: `args.Uri` allocates a CoTaskMem PWSTR freed by `take_pwstr`.
            if unsafe { args.Uri(&mut raw) }.is_ok() {
                let uri = take_pwstr(raw);
                let allowed = nav_start_inner.upgrade().is_some_and(|inner| {
                    match inner.try_borrow_mut() {
                        Ok(mut guard) => {
                            if guard.is_disposed() {
                                false
                            } else if guard.kind == ViewKind::OfflineHtml {
                                let is_initial = guard.allow_next_offline_load
                                    && (uri.eq_ignore_ascii_case("about:blank")
                                        || uri.starts_with("data:text/html"));
                                if is_initial {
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
                                let mut navigation = 0;
                                // Redirects share the same native ID as the start.
                                if unsafe { args.NavigationId(&mut navigation) }.is_ok()
                                    && guard.navigation != Some(navigation)
                                {
                                    guard.navigation = Some(navigation);
                                    guard.diagnostics.restart(Some(navigation));
                                    guard.push_event(WebViewEvent::NavigationStarting(uri));
                                }
                                true
                            }
                        }
                        Err(_) => false,
                    }
                });
                if !allowed {
                    // SAFETY: `args` is live for the duration of the callback; no borrow held.
                    let _ = unsafe { args.SetCancel(true) };
                }
            }
        }
        Ok(())
    }));
    let _ = unsafe { webview.add_NavigationStarting(&nav_start, &mut token) };

    let source_inner = Rc::downgrade(inner);
    let source_handler = SourceChangedEventHandler::create(Box::new(move |sender, _| {
        if let Some(sender) = sender {
            let mut raw = PWSTR::null();
            if unsafe { sender.Source(&mut raw) }.is_ok() {
                let uri = take_pwstr(raw);
                let (can_go_back, can_go_forward) = read_history_flags(&sender);
                if let Some(inner) = source_inner.upgrade()
                    && let Ok(mut guard) = inner.try_borrow_mut()
                    && !guard.is_disposed()
                {
                    guard.push_event(WebViewEvent::SourceChanged(uri));
                    guard.push_event(WebViewEvent::HistoryChanged {
                        can_go_back,
                        can_go_forward,
                    });
                }
            }
        }
        Ok(())
    }));
    let _ = unsafe { webview.add_SourceChanged(&source_handler, &mut token) };

    let nav_done_inner = Rc::downgrade(inner);
    let nav_done = NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
        let Some(args) = args else { return Ok(()) };
        let mut navigation = 0;
        if unsafe { args.NavigationId(&mut navigation) }.is_err() {
            return Ok(());
        }
        let mut succeeded = windows_core::BOOL(0);
        let success = unsafe { args.IsSuccess(&mut succeeded) }.is_ok() && succeeded.as_bool();
        let (can_go_back, can_go_forward) = sender
            .map(|s| read_history_flags(&s))
            .unwrap_or((false, false));
        if let Some(inner) = nav_done_inner.upgrade()
            && let Ok(mut guard) = inner.try_borrow_mut()
            && !guard.is_disposed()
            && guard.navigation == Some(navigation)
        {
            guard.push_event(WebViewEvent::NavigationCompleted {
                success,
                can_go_back,
                can_go_forward,
            });
        }
        Ok(())
    }));
    let _ = unsafe { webview.add_NavigationCompleted(&nav_done, &mut token) };

    let history_inner = Rc::downgrade(inner);
    let history_handler = HistoryChangedEventHandler::create(Box::new(move |sender, _| {
        if let Some(sender) = sender {
            let (can_go_back, can_go_forward) = read_history_flags(&sender);
            if let Some(inner) = history_inner.upgrade()
                && let Ok(mut guard) = inner.try_borrow_mut()
                && !guard.is_disposed()
            {
                guard.history_pending = false;
                guard.push_event(WebViewEvent::HistoryChanged {
                    can_go_back,
                    can_go_forward,
                });
            }
        }
        Ok(())
    }));
    let _ = unsafe { webview.add_HistoryChanged(&history_handler, &mut token) };

    let popup_inner = Rc::downgrade(inner);
    let popup_handler = NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
        if let (Some(sender), Some(args)) = (sender, args) {
            unsafe { args.SetHandled(true)? };
            let Some(inner) = popup_inner.upgrade() else {
                return Ok(());
            };
            let mut user_initiated = windows_core::BOOL(0);
            unsafe { args.IsUserInitiated(&mut user_initiated)? };
            if !user_initiated.as_bool() {
                return Ok(());
            }
            let mut raw = PWSTR::null();
            unsafe { args.Uri(&mut raw)? };
            let uri = take_pwstr(raw);
            // Since Edge 98 the chrome flags encode Chromium's popup vs tab decision.
            let mut toolbar = windows_core::BOOL(1);
            unsafe { args.WindowFeatures()?.ShouldDisplayToolbar(&mut toolbar)? };
            let Ok(view) = inner.try_borrow() else {
                return Ok(());
            };
            if view.is_disposed()
                || view.kind == ViewKind::OfflineHtml
                || !view.url_allowed_for_view(&uri)
            {
                return Ok(());
            }
            let popup = !toolbar.as_bool()
                && view.kind == ViewKind::WebPreview
                && !view.restricted
                && view.allowed_sidecar_scope.is_none();
            drop(view);
            if popup {
                // WebView2 creates the related window and returns its WindowProxy to the opener.
                unsafe { args.SetHandled(false)? };
            } else {
                let target = CoTaskMemPWSTR::from(uri.as_str());
                unsafe { sender.Navigate(*target.as_ref().as_pcwstr())? };
            }
        }
        Ok(())
    }));
    let _ = unsafe { webview.add_NewWindowRequested(&popup_handler, &mut token) };

    if let Ok(webview4) = webview.cast::<ICoreWebView2_4>() {
        let dl_inner = Rc::downgrade(inner);
        let dl_handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let (disposed, offline, origin) = dl_inner
                    .upgrade()
                    .and_then(|inner| {
                        inner.try_borrow().ok().map(|g| {
                            (
                                g.is_disposed(),
                                g.kind == ViewKind::OfflineHtml,
                                g.current_origin.clone(),
                            )
                        })
                    })
                    .unwrap_or((true, true, None));
                let allowed = if disposed || offline {
                    false
                } else {
                    let uri = unsafe { args.DownloadOperation() }.ok().and_then(|op| {
                        let mut raw = PWSTR::null();
                        unsafe { op.Uri(&mut raw) }.ok().map(|()| take_pwstr(raw))
                    });
                    uri.as_deref()
                        .is_some_and(|u| download_url_allowed(u, origin.as_deref()))
                };
                if !allowed {
                    let _ = unsafe { args.SetCancel(true) };
                    let _ = unsafe { args.SetHandled(true) };
                }
            }
            Ok(())
        }));
        let _ = unsafe { webview4.add_DownloadStarting(&dl_handler, &mut token) };
    }

    if inner
        .try_borrow()
        .is_ok_and(|g| g.kind == ViewKind::OfflineHtml)
    {
        let msg_inner = Rc::downgrade(inner);
        let msg_handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let mut raw = PWSTR::null();
                // SAFETY: `args` is valid during the callback; `take_pwstr` frees the string.
                if unsafe { args.TryGetWebMessageAsString(&mut raw) }.is_ok() {
                    let message = take_pwstr(raw);
                    if message == "codenomad-preview:leaving"
                        && let Some(inner) = msg_inner.upgrade()
                        && let Ok(mut guard) = inner.try_borrow_mut()
                        && !guard.is_disposed()
                    {
                        guard.push_event(WebViewEvent::NavigationBlocked);
                    }
                }
            }
            Ok(())
        }));
        let _ = unsafe { webview.add_WebMessageReceived(&msg_handler, &mut token) };
    }
}

fn read_history_flags(webview: &ICoreWebView2) -> (bool, bool) {
    let mut back = windows_core::BOOL(0);
    let mut forward = windows_core::BOOL(0);
    // SAFETY: `webview` is a live STA COM pointer.
    let _ = unsafe { webview.CanGoBack(&mut back) };
    let _ = unsafe { webview.CanGoForward(&mut forward) };
    (back.as_bool(), forward.as_bool())
}

#[cfg(test)]
mod tests {
    use super::*;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_SCROLLBAR_STYLE, ICoreWebView2EnvironmentOptions2,
        ICoreWebView2EnvironmentOptions6, ICoreWebView2EnvironmentOptions8,
    };

    #[test]
    fn permission_state_matches_tauri_policy() {
        for kind in -1..=25 {
            assert_eq!(
                permission_state(COREWEBVIEW2_PERMISSION_KIND(kind)),
                if (5..=13).contains(&kind) {
                    COREWEBVIEW2_PERMISSION_STATE_DEFAULT
                } else {
                    COREWEBVIEW2_PERMISSION_STATE_DENY
                }
            );
        }
    }

    #[test]
    fn webview2_environment_options_match_tauri_for_concurrent_shared_v1_coexistence() {
        let opts: ICoreWebView2EnvironmentOptions = build_environment_options().into();
        let mut raw_args = PWSTR::null();
        // SAFETY: `opts` is a locally constructed COM options object.
        unsafe { opts.AdditionalBrowserArguments(&mut raw_args) }.unwrap();
        assert_eq!(take_pwstr(raw_args), TAURI_SHARED_BROWSER_ARGS);

        let mut raw_lang = PWSTR::null();
        unsafe { opts.Language(&mut raw_lang) }.unwrap();
        assert_eq!(take_pwstr(raw_lang), system_ui_language());

        let mut sso = windows_core::BOOL(1);
        unsafe { opts.AllowSingleSignOnUsingOSPrimaryAccount(&mut sso) }.unwrap();
        assert!(!sso.as_bool());

        let opts2: ICoreWebView2EnvironmentOptions2 = opts.cast().unwrap();
        let mut exclusive = windows_core::BOOL(1);
        unsafe { opts2.ExclusiveUserDataFolderAccess(&mut exclusive) }.unwrap();
        assert!(!exclusive.as_bool());

        let opts6: ICoreWebView2EnvironmentOptions6 = opts.cast().unwrap();
        let mut extensions = windows_core::BOOL(1);
        unsafe { opts6.AreBrowserExtensionsEnabled(&mut extensions) }.unwrap();
        assert!(!extensions.as_bool());

        let opts8: ICoreWebView2EnvironmentOptions8 = opts.cast().unwrap();
        let mut scrollbar = COREWEBVIEW2_SCROLLBAR_STYLE(99);
        unsafe { opts8.ScrollBarStyle(&mut scrollbar) }.unwrap();
        assert_eq!(scrollbar, COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT);
    }

    fn test_inner() -> (Rc<RefCell<Inner>>, Rc<Cell<bool>>) {
        let disposed = Rc::new(Cell::new(false));
        let inner = Rc::new(RefCell::new(Inner {
            kind: ViewKind::WebPreview,
            restricted: false,
            disposed: Rc::clone(&disposed),
            allow_next_offline_load: false,
            controller: None,
            webview: None,
            pending: PendingOps::default(),
            initial_cookies: Vec::new(),
            allowed_sidecar_scope: None,
            last_bounds: None,
            last_visible: None,
            current_origin: None,
            navigation: None,
            history_pending: false,
            diagnostics: diagnostics::Buffer::new(),
            events: VecDeque::new(),
            wake: std::sync::Arc::new(|| {}),
        }));
        (inner, disposed)
    }

    #[test]
    fn a_synthetic_location_update_does_not_release_the_pending_cdp_index() {
        let (inner, disposed) = test_inner();
        let host = PlatformWebView {
            inner: inner.clone(),
            disposed,
            mobile: Rc::default(),
            comment_world: Rc::default(),
        };
        inner.borrow_mut().history_pending = true;
        inner.borrow_mut().push_event(WebViewEvent::HistoryChanged {
            can_go_back: true,
            can_go_forward: true,
        });
        let received = Rc::new(Cell::new(false));
        let tick = received.clone();
        host.page_op(
            crate::PageOp::History { capture: false },
            None,
            Box::new(move |result| {
                let position: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
                assert_eq!(position["pending"], true);
                assert!(position["current"].is_null());
                tick.set(true);
            }),
        )
        .unwrap();
        assert!(received.get());
    }

    #[test]
    fn take_controller_init_config_closes_controller_on_borrow_conflict_and_disposed() {
        let (inner, disposed) = test_inner();
        let mut closed = Vec::new();

        // Active borrow causes try_borrow_mut() -> Err(_): must close controller without panicking.
        {
            let _held = inner.borrow();
            let result = take_controller_init_config(&inner, "ctrl_borrowed", |c| closed.push(c));
            assert!(result.is_none());
        }
        assert_eq!(closed, vec!["ctrl_borrowed"]);

        // Happy path returns controller & config without closing.
        let taken = take_controller_init_config(&inner, "ctrl_ok", |c| closed.push(c));
        assert!(matches!(
            taken,
            Some(("ctrl_ok", ViewKind::WebPreview, false, _, _))
        ));
        assert_eq!(closed, vec!["ctrl_borrowed"]);

        // Disposed inner closes controller immediately with no RefCell borrow held.
        disposed.set(true);
        let result = take_controller_init_config(&inner, "ctrl_disposed", |c| {
            assert!(
                inner.try_borrow_mut().is_ok(),
                "close must run after RefMut<Inner> is dropped"
            );
            closed.push(c);
        });
        assert!(result.is_none());
        assert_eq!(closed, vec!["ctrl_borrowed", "ctrl_disposed"]);
    }

    #[test]
    fn attach_controller_closes_controller_on_borrow_conflict_and_disposed() {
        let (inner, disposed) = test_inner();
        let mut stored: Option<&'static str> = None;
        let mut closed = Vec::new();

        // Active mutable borrow causes try_borrow_mut() -> Err(_): must close controller without panicking.
        {
            let _held = inner.borrow_mut();
            let attached = attach_controller(
                &inner,
                "ctrl_borrowed",
                |_guard, c| stored.replace(c),
                |c| closed.push(c),
            );
            assert!(!attached);
        }
        assert_eq!(stored, None);
        assert_eq!(closed, vec!["ctrl_borrowed"]);

        // Happy path attaches controller and sets last_visible = Some(false).
        let attached = attach_controller(
            &inner,
            "ctrl_first",
            |_guard, c| stored.replace(c),
            |c| closed.push(c),
        );
        assert!(attached);
        assert_eq!(stored, Some("ctrl_first"));
        assert_eq!(inner.borrow().last_visible, Some(false));
        assert_eq!(closed, vec!["ctrl_borrowed"]);

        // Replacing an already-attached controller closes the displaced one after dropping RefMut.
        let attached = attach_controller(
            &inner,
            "ctrl_second",
            |_guard, c| stored.replace(c),
            |c| {
                assert!(
                    inner.try_borrow_mut().is_ok(),
                    "displaced close must run after RefMut<Inner> is dropped"
                );
                closed.push(c);
            },
        );
        assert!(attached);
        assert_eq!(stored, Some("ctrl_second"));
        assert_eq!(closed, vec!["ctrl_borrowed", "ctrl_first"]);

        // Disposed inner closes the incoming controller after dropping RefMut without storing it.
        disposed.set(true);
        let attached = attach_controller(
            &inner,
            "ctrl_disposed",
            |_guard, c| stored.replace(c),
            |c| {
                assert!(
                    inner.try_borrow_mut().is_ok(),
                    "disposed close must run after RefMut<Inner> is dropped"
                );
                closed.push(c);
            },
        );
        assert!(!attached);
        assert_eq!(stored, Some("ctrl_second"));
        assert_eq!(closed, vec!["ctrl_borrowed", "ctrl_first", "ctrl_disposed"]);
    }

    #[test]
    fn close_while_inner_borrowed_marks_disposed_without_panicking() {
        let (inner, disposed) = test_inner();
        let mobile = Rc::default();
        let mut view = PlatformWebView {
            inner: Rc::clone(&inner),
            disposed: Rc::clone(&disposed),
            mobile: Rc::clone(&mobile),
            comment_world: Rc::default(),
        };

        // Re-entrant close while inner and mobile are borrowed must not panic and must flip disposed.
        {
            let _inner_guard = inner.borrow_mut();
            let _mobile_guard = mobile.borrow_mut();
            view.close();
        }
        assert!(disposed.get());
        assert!(inner.borrow().is_disposed());

        // Any controller callback finishing after that close must immediately close its controller.
        let mut closed = Vec::new();
        let attached =
            attach_controller(&inner, "ctrl_late", |_guard, _c| None, |c| closed.push(c));
        assert!(!attached);
        assert_eq!(closed, vec!["ctrl_late"]);
    }
}
