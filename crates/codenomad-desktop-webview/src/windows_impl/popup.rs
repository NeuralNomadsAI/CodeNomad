//! Win32 floating host windows for WebView2 site popups and agent-opened child views.
use super::{Inner, PlatformWebView, lifecycle, mobile};
use crate::{Bounds, PendingOps, ViewKind, Wake, WebViewError, extract_origin};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ffi::c_void,
    rc::{Rc, Weak},
    sync::OnceLock,
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, DocumentTitleChangedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2Environment, ICoreWebView2NewWindowRequestedEventArgs,
    },
    WindowCloseRequestedEventHandler, take_pwstr,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOTOWNER, GWLP_USERDATA,
        GetAncestor, GetClientRect, GetWindowLongPtrW, IsIconic, IsWindow, RegisterClassW,
        SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WM_CLOSE, WM_DESTROY,
        WM_MOVE, WM_NCDESTROY, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    },
};
use windows_core::{PCWSTR, PWSTR};

const MAX_QUEUED_POPUPS: usize = 8;
const POPUP_CLASS_NAME: &str = "CodeNomadWebViewPopup";
const DEFAULT_SITE_SIZE: (i32, i32) = (600, 800);
const DEFAULT_AGENT_SIZE: (i32, i32) = (960, 720);

static CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

pub(super) struct Window {
    hwnd: Cell<isize>,
    closed: Cell<bool>,
    inner: Weak<RefCell<Inner>>,
    disposed: Rc<Cell<bool>>,
    wake: Wake,
}

impl Window {
    fn create(
        owner_hwnd: isize,
        width: i32,
        height: i32,
        position: Option<(i32, i32)>,
        focus: bool,
        inner: &Rc<RefCell<Inner>>,
        disposed: Rc<Cell<bool>>,
        wake: Wake,
    ) -> Result<Rc<Self>, WebViewError> {
        ensure_class_registered()?;
        let class_wide = wide_null(POPUP_CLASS_NAME);
        let title_wide = wide_null("CodeNomad");
        // SAFETY: `GetModuleHandleW(None)` returns the current executable's HMODULE.
        let hinstance = unsafe { GetModuleHandleW(None) }.ok().map(Into::into);
        let owner = root_owner_hwnd(owner_hwnd);
        let (x, y) = position.unwrap_or((CW_USEDEFAULT, CW_USEDEFAULT));
        // SAFETY: class is registered on this STA thread; wide strings live across the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_wide.as_ptr()),
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                x,
                y,
                width,
                height,
                owner,
                None,
                hinstance,
                None,
            )
        }
        .map_err(|_| WebViewError::RuntimeInitFailed)?;

        let window = Rc::new(Self {
            hwnd: Cell::new(hwnd.0 as isize),
            closed: Cell::new(false),
            inner: Rc::downgrade(inner),
            disposed,
            wake,
        });
        let raw = Weak::into_raw(Rc::downgrade(&window));
        // SAFETY: `hwnd` is our freshly created Win32 window; `WM_NCDESTROY` reclaims `raw`.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize);
            let _ = ShowWindow(
                hwnd,
                if focus {
                    SW_SHOWNORMAL
                } else {
                    SW_SHOWNOACTIVATE
                },
            );
        }
        Ok(window)
    }

    fn hwnd(&self) -> Option<HWND> {
        let raw = self.hwnd.get();
        if raw == 0 || self.closed.get() {
            return None;
        }
        let hwnd = HWND(raw as *mut c_void);
        // SAFETY: `IsWindow` only validates the handle.
        unsafe { IsWindow(Some(hwnd)) }.as_bool().then_some(hwnd)
    }

    fn client_bounds(&self) -> Bounds {
        let Some(hwnd) = self.hwnd() else {
            return Bounds {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            };
        };
        let mut rect = RECT::default();
        // SAFETY: `hwnd` is live and `rect` is valid writable stack storage.
        let _ = unsafe { GetClientRect(hwnd, &mut rect) };
        Bounds {
            x: 0,
            y: 0,
            width: (rect.right - rect.left).max(1) as u32,
            height: (rect.bottom - rect.top).max(1) as u32,
        }
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.get() || self.hwnd().is_none()
    }

    pub(super) fn set_title(&self, title: &str) {
        let Some(hwnd) = self.hwnd() else { return };
        let wide = wide_null(title);
        // SAFETY: `hwnd` is live and `wide` is NUL-terminated for the duration of the call.
        let _ = unsafe { SetWindowTextW(hwnd, PCWSTR(wide.as_ptr())) };
    }

    pub(super) fn focus(&self) {
        let Some(hwnd) = self.hwnd() else { return };
        // SAFETY: `hwnd` is our live top-level popup window on the UI thread.
        unsafe {
            let cmd = if IsIconic(hwnd).as_bool() {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(hwnd, cmd);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub(super) fn close(&self) {
        self.closed.set(true);
        let raw = self.hwnd.replace(0);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: `IsWindow` guards against double-destruction if WM_DESTROY already ran.
            if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                let _ = unsafe { DestroyWindow(hwnd) };
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.close();
    }
}

pub(super) fn root_owner_hwnd(parent_hwnd: isize) -> Option<HWND> {
    if parent_hwnd == 0 {
        return None;
    }
    let hwnd = HWND(parent_hwnd as *mut c_void);
    // SAFETY: `IsWindow` and `GetAncestor` only query existing HWND metadata.
    if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
    if !root.0.is_null() && unsafe { IsWindow(Some(root)) }.as_bool() {
        Some(root)
    } else {
        Some(hwnd)
    }
}

fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn ensure_class_registered() -> Result<(), WebViewError> {
    let ok = *CLASS_REGISTERED.get_or_init(|| {
        let class_wide = wide_null(POPUP_CLASS_NAME);
        // SAFETY: `GetModuleHandleW(None)` returns the process instance handle.
        let hinstance = unsafe { GetModuleHandleW(None) }
            .ok()
            .map(Into::into)
            .unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance,
            lpszClassName: PCWSTR(class_wide.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `wc` points to a valid NUL-terminated class name and `wndproc` function.
        unsafe { RegisterClassW(&wc) != 0 }
    });
    if ok {
        Ok(())
    } else {
        Err(WebViewError::RuntimeInitFailed)
    }
}

fn window_from_userdata(ptr: *const Window) -> Option<Rc<Window>> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` comes from `Weak::into_raw` stored in `GWLP_USERDATA` and is reclaimed only in `WM_NCDESTROY`.
    let weak = unsafe { Weak::from_raw(ptr) };
    let window = weak.upgrade();
    let _ = Weak::into_raw(weak);
    window
}

/// SAFETY: Standard Win32 window procedure invoked on the UI STA thread for `POPUP_CLASS_NAME`.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Window;
    match msg {
        WM_MOVE => {
            if let Some(window) = window_from_userdata(ptr)
                && let Some(controller) = window
                    .inner
                    .upgrade()
                    .and_then(|inner| inner.try_borrow().ok().and_then(|g| g.controller.clone()))
            {
                // SAFETY: `controller` is a live STA COM pointer and no RefCell borrow is held.
                let _ = unsafe { controller.NotifyParentWindowPositionChanged() };
            }
            LRESULT(0)
        }
        WM_SIZE => {
            if let Some(window) = window_from_userdata(ptr) {
                let bounds = window.client_bounds();
                if let Some(inner) = window.inner.upgrade() {
                    lifecycle::apply_bounds(&inner, bounds, 1.0);
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(window) = window_from_userdata(ptr) {
                window.closed.set(true);
                window.hwnd.set(0);
                window.disposed.set(true);
                let (controller, nested) = window
                    .inner
                    .upgrade()
                    .and_then(|inner| {
                        inner.try_borrow_mut().ok().map(|mut guard| {
                            guard.webview = None;
                            guard.environment = None;
                            (guard.controller.take(), std::mem::take(&mut guard.popups))
                        })
                    })
                    .unwrap_or((None, Vec::new()));
                drop(nested);
                if let Some(controller) = controller {
                    lifecycle::close_controller(controller);
                }
                (window.wake)();
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if !ptr.is_null() {
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                drop(unsafe { Weak::from_raw(ptr) });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn install_popup_hooks(webview: &ICoreWebView2, window: &Rc<Window>) {
    let mut token = 0;
    let close_win = Rc::downgrade(window);
    let close_handler = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
        if let Some(window) = close_win.upgrade() {
            window.close();
        }
        Ok(())
    }));
    // SAFETY: `webview` is live on the UI STA thread and `close_handler` is COM-refcounted.
    let _ = unsafe { webview.add_WindowCloseRequested(&close_handler, &mut token) };

    let title_win = Rc::downgrade(window);
    let title_handler = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
        if let (Some(sender), Some(window)) = (sender, title_win.upgrade()) {
            let mut raw = PWSTR::null();
            if unsafe { sender.DocumentTitle(&mut raw) }.is_ok() {
                let title = take_pwstr(raw);
                if !title.is_empty() {
                    window.set_title(&title);
                }
            }
        }
        Ok(())
    }));
    // SAFETY: `webview` is live on the UI STA thread and `title_handler` is COM-refcounted.
    let _ = unsafe { webview.add_DocumentTitleChanged(&title_handler, &mut token) };
}

fn new_popup_inner(
    environment: ICoreWebView2Environment,
    owner_hwnd: isize,
    origin: Option<String>,
    restricted: bool,
    pending: PendingOps,
    disposed: Rc<Cell<bool>>,
    wake: Wake,
) -> Rc<RefCell<Inner>> {
    Rc::new(RefCell::new(Inner {
        kind: ViewKind::WebPreview,
        restricted,
        disposed,
        allow_next_offline_load: false,
        controller: None,
        webview: None,
        environment: Some(environment),
        owner_hwnd,
        pending,
        initial_cookies: Vec::new(),
        allowed_sidecar_scope: None,
        last_bounds: None,
        last_visible: Some(false),
        current_origin: origin,
        navigation: None,
        history_pending: false,
        diagnostics: super::diagnostics::Buffer::new(),
        events: VecDeque::new(),
        popups: Vec::new(),
        wake,
    }))
}

/// Site-initiated popup from `NewWindowRequested`: preserves `window.opener`, `postMessage`,
/// and `window.closed` via WebView2 deferral + `SetNewWindow` inside a host-owned window.
pub(super) fn requested(
    parent_inner: &Rc<RefCell<Inner>>,
    args: ICoreWebView2NewWindowRequestedEventArgs,
) {
    let Some((env, owner_hwnd, wake, origin, restricted)) =
        parent_inner.try_borrow().ok().and_then(|g| {
            if g.is_disposed() || !g.site_popups() || g.popups.len() >= MAX_QUEUED_POPUPS {
                return None;
            }
            let env = g.environment.clone()?;
            Some((
                env,
                g.owner_hwnd,
                g.wake.clone(),
                g.current_origin.clone(),
                g.restricted,
            ))
        })
    else {
        return;
    };

    let Ok(deferral) = (unsafe { args.GetDeferral() }) else {
        return;
    };

    let (width, height, position) = unsafe { args.WindowFeatures() }
        .ok()
        .map(|features| {
            let mut has_size = windows_core::BOOL(0);
            let _ = unsafe { features.HasSize(&mut has_size) };
            let (mut w, mut h) = (0u32, 0u32);
            let (width, height) = if has_size.as_bool()
                && unsafe { features.Width(&mut w) }.is_ok()
                && unsafe { features.Height(&mut h) }.is_ok()
            {
                (w.clamp(240, 1600) as i32, h.clamp(160, 1200) as i32)
            } else {
                DEFAULT_SITE_SIZE
            };
            let mut has_pos = windows_core::BOOL(0);
            let _ = unsafe { features.HasPosition(&mut has_pos) };
            let (mut left, mut top) = (0u32, 0u32);
            let pos = if has_pos.as_bool()
                && unsafe { features.Left(&mut left) }.is_ok()
                && unsafe { features.Top(&mut top) }.is_ok()
            {
                Some((left as i32, top as i32))
            } else {
                None
            };
            (width, height, pos)
        })
        .unwrap_or((DEFAULT_SITE_SIZE.0, DEFAULT_SITE_SIZE.1, None));

    let child_disposed = Rc::new(Cell::new(false));
    let child_inner = new_popup_inner(
        env.clone(),
        owner_hwnd,
        origin,
        restricted,
        PendingOps::default(),
        Rc::clone(&child_disposed),
        wake.clone(),
    );
    let Ok(window) = Window::create(
        owner_hwnd,
        width,
        height,
        position,
        true,
        &child_inner,
        Rc::clone(&child_disposed),
        wake.clone(),
    ) else {
        let _ = unsafe { deferral.Complete() };
        return;
    };
    let Some(popup_hwnd) = window.hwnd() else {
        window.close();
        let _ = unsafe { deferral.Complete() };
        return;
    };
    if let Ok(mut guard) = child_inner.try_borrow_mut() {
        guard.pending.set_bounds(window.client_bounds(), 1.0);
        guard.pending.set_visible(true);
    }

    let parent_weak = Rc::downgrade(parent_inner);
    let child_mobile: Rc<RefCell<mobile::Mobile>> = Rc::default();
    let cb_inner = Rc::clone(&child_inner);
    let cb_disposed = Rc::clone(&child_disposed);
    let cb_mobile = Rc::clone(&child_mobile);
    let cb_window = Rc::clone(&window);
    let cb_deferral = deferral.clone();
    let cb_args = args.clone();
    let handler =
        CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, controller| {
            let Some(parent) = parent_weak.upgrade() else {
                cb_window.close();
                if let Some(controller) = controller {
                    lifecycle::close_controller(controller);
                }
                let _ = unsafe { cb_deferral.Complete() };
                return Ok(());
            };
            let parent_live = parent
                .try_borrow()
                .is_ok_and(|g| !g.is_disposed() && g.popups.len() < MAX_QUEUED_POPUPS);
            if !parent_live || cb_window.is_closed() {
                cb_window.close();
                if let Some(controller) = controller {
                    lifecycle::close_controller(controller);
                }
                let _ = unsafe { cb_deferral.Complete() };
                return Ok(());
            }
            lifecycle::on_controller_created(&cb_inner, hr, controller, &cb_mobile, None);
            let child_webview = cb_inner.try_borrow().ok().and_then(|g| g.webview.clone());
            let Some(child_webview) = child_webview else {
                cb_window.close();
                let _ = unsafe { cb_deferral.Complete() };
                return Ok(());
            };
            install_popup_hooks(&child_webview, &cb_window);
            // SAFETY: `cb_args`, `child_webview`, and `cb_deferral` are live STA COM pointers.
            if unsafe { cb_args.SetNewWindow(&child_webview) }.is_err() {
                cb_window.close();
                let _ = unsafe { cb_deferral.Complete() };
                return Ok(());
            }
            let _ = unsafe { cb_args.SetHandled(true) };
            let _ = unsafe { cb_deferral.Complete() };

            let mut pending = Some(PlatformWebView {
                popup: Some(cb_window),
                inner: cb_inner,
                disposed: cb_disposed,
                mobile: cb_mobile,
                comment_world: Rc::default(),
            });
            let wake_parent = parent.try_borrow_mut().ok().and_then(|mut g| {
                if !g.is_disposed() && g.popups.len() < MAX_QUEUED_POPUPS {
                    if let Some(view) = pending.take() {
                        g.popups.push(view);
                        return Some(g.wake.clone());
                    }
                }
                None
            });
            drop(pending);
            if let Some(wake) = wake_parent {
                wake();
            }
            Ok(())
        }));

    let handler = super::tab::with_links(handler);
    // SAFETY: `env` and `popup_hwnd` are live on the UI STA thread; no RefCell borrow held.
    if unsafe { env.CreateCoreWebView2Controller(popup_hwnd, &handler) }.is_err() {
        window.close();
        let _ = unsafe { deferral.Complete() };
    }
}

/// Agent-initiated independent floating child window (no `window.opener` link).
pub(super) fn open(
    parent_inner: &Rc<RefCell<Inner>>,
    url: &str,
    focus: bool,
) -> Result<PlatformWebView, WebViewError> {
    let (env, owner_hwnd, wake) = parent_inner
        .try_borrow()
        .ok()
        .and_then(|g| {
            if g.is_disposed() || g.restricted || !g.site_popups() {
                return None;
            }
            let env = g.environment.clone()?;
            Some((env, g.owner_hwnd, g.wake.clone()))
        })
        .ok_or(WebViewError::RuntimeInitFailed)?;

    let mut pending = PendingOps::default();
    pending.queue_navigate(url.to_owned());
    let child_disposed = Rc::new(Cell::new(false));
    let child_inner = new_popup_inner(
        env.clone(),
        owner_hwnd,
        extract_origin(url),
        false,
        pending,
        Rc::clone(&child_disposed),
        wake.clone(),
    );
    let window = Window::create(
        owner_hwnd,
        DEFAULT_AGENT_SIZE.0,
        DEFAULT_AGENT_SIZE.1,
        None,
        focus,
        &child_inner,
        Rc::clone(&child_disposed),
        wake,
    )?;
    let Some(popup_hwnd) = window.hwnd() else {
        window.close();
        return Err(WebViewError::RuntimeInitFailed);
    };
    if let Ok(mut guard) = child_inner.try_borrow_mut() {
        guard.pending.set_bounds(window.client_bounds(), 1.0);
        guard.pending.set_visible(true);
    }

    let child_mobile: Rc<RefCell<mobile::Mobile>> = Rc::default();
    let cb_inner = Rc::clone(&child_inner);
    let cb_mobile = Rc::clone(&child_mobile);
    let cb_window = Rc::clone(&window);
    let handler =
        CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, controller| {
            if cb_window.is_closed() {
                if let Some(controller) = controller {
                    lifecycle::close_controller(controller);
                }
                return Ok(());
            }
            lifecycle::on_controller_created(&cb_inner, hr, controller, &cb_mobile, None);
            if let Some(child_webview) = cb_inner.try_borrow().ok().and_then(|g| g.webview.clone())
            {
                install_popup_hooks(&child_webview, &cb_window);
            }
            Ok(())
        }));
    let handler = super::tab::with_links(handler);
    // SAFETY: `env` and `popup_hwnd` are live on the UI STA thread; no RefCell borrow held.
    if unsafe { env.CreateCoreWebView2Controller(popup_hwnd, &handler) }.is_err() {
        window.close();
        return Err(WebViewError::RuntimeInitFailed);
    }

    Ok(PlatformWebView {
        popup: Some(window),
        inner: child_inner,
        disposed: child_disposed,
        mobile: child_mobile,
        comment_world: Rc::default(),
    })
}
