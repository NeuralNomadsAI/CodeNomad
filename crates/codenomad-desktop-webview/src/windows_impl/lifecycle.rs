//! Async WebView2 environment/controller lifecycle, attachment, teardown, and pending-op replay.
use super::{
    Inner, MAX_OFFLINE_HTML_BYTES, PlatformWebView, RECT, diagnostics, env, handlers, mobile,
};
use crate::{Bounds, CookieSeed, ViewKind, WebViewError, WebViewEvent, extract_origin};
use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    path::Path,
    rc::Rc,
};
use webview2_com::{
    CoTaskMemPWSTR, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler,
    Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
        ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions,
    },
};
use windows::Win32::Foundation::HWND;
use windows_core::{Interface, PCWSTR};

pub(super) fn close_controller(controller: ICoreWebView2Controller) {
    // SAFETY: `controller` is uniquely owned on the STA thread and no RefCell borrow is held.
    let _ = unsafe { controller.SetIsVisible(false) };
    let _ = unsafe { controller.Close() };
}

pub(super) fn take_controller_init_config<C>(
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

pub(super) fn attach_controller<C>(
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

pub(super) fn apply_bounds(inner: &Rc<RefCell<Inner>>, bounds: Bounds, scale: f64) {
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

pub(super) fn apply_visible(inner: &Rc<RefCell<Inner>>, visible: bool) {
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

impl PlatformWebView {
    pub(crate) fn set_hidden_rendering(&self, active: bool) -> Result<(), WebViewError> {
        let bounds = {
            let state = self
                .inner
                .try_borrow()
                .map_err(|_| WebViewError::RuntimeInitFailed)?;
            if state.kind != ViewKind::WebPreview || state.is_disposed() {
                return Ok(());
            }
            state.last_bounds
        };
        // A pending popup has its own unshown HWND, so its client bounds are safe.
        if active && self.popup.is_none() {
            let parked = Bounds {
                x: -(Bounds::MAX_EXTENT as i32),
                y: 0,
                ..bounds.ok_or(WebViewError::InvalidBounds)?
            };
            // SetBounds commits to last_bounds only on success. Never unhide the
            // controller at its old screen position if WebView2 refused the move.
            apply_bounds(&self.inner, parked, 1.0);
            if !self
                .inner
                .try_borrow()
                .is_ok_and(|s| s.last_bounds == Some(parked))
            {
                return Err(WebViewError::InvalidBounds);
            }
        }
        apply_visible(&self.inner, active);
        self.inner
            .try_borrow()
            .is_ok_and(|s| s.last_visible == Some(active))
            .then_some(())
            .ok_or(WebViewError::RuntimeInitFailed)
    }
}

pub(super) fn apply_load_html(inner: &Rc<RefCell<Inner>>, html: &str) -> Result<(), WebViewError> {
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

pub(super) fn apply_navigate(inner: &Rc<RefCell<Inner>>, url: &str) -> Result<(), WebViewError> {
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

pub(super) fn start_environment(
    parent_hwnd: isize,
    storage_directory: &Path,
    inner: Rc<RefCell<Inner>>,
    disposed: Rc<Cell<bool>>,
    initial_mobile: Option<[u32; 2]>,
) -> Result<PlatformWebView, WebViewError> {
    let parent = HWND(parent_hwnd as *mut c_void);
    super::focus::watch(parent);
    let user_data = storage_directory.to_string_lossy().into_owned();
    let user_data_wide = CoTaskMemPWSTR::from(user_data.as_str());
    let env_options: ICoreWebView2EnvironmentOptions = env::build_environment_options().into();
    let (in_private, site_popups) = inner
        .try_borrow()
        .map(|g| (g.kind == ViewKind::OfflineHtml, g.site_popups()))
        .map_err(|_| WebViewError::RuntimeInitFailed)?;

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
            if let Ok(mut guard) = env_inner.try_borrow_mut()
                && !guard.is_disposed()
            {
                guard.environment = Some(env.clone());
            }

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
            let ctrl_handler = if site_popups {
                super::tab::with_links(ctrl_handler)
            } else {
                ctrl_handler
            };

            // SAFETY: `env` is a live WebView2 environment and `parent` is the owning Rune HWND;
            // no RefCell borrow is held across the COM call.
            let created = if in_private
                && let Ok(env10) = env.cast::<ICoreWebView2Environment10>()
                && let Ok(options) = unsafe { env10.CreateCoreWebView2ControllerOptions() }
            {
                let _ = unsafe { options.SetIsInPrivateModeEnabled(true) };
                unsafe {
                    env10.CreateCoreWebView2ControllerWithOptions(parent, &options, &ctrl_handler)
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

    Ok(PlatformWebView {
        popup: None,
        inner,
        disposed,
        mobile,
        comment_world: Rc::default(),
    })
}

pub(super) fn on_controller_created(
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
    env::configure_settings(&webview, kind, restricted);
    env::seed_initial_cookies(&webview, &cookies);
    handlers::install_handlers(inner, &webview);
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
