//! WebView2 COM event handler registration and permission/history helpers.
use super::Inner;
use crate::{ViewKind, WebViewEvent, download_url_allowed, extract_origin};
use std::{cell::RefCell, rc::Rc};
use webview2_com::{
    CoTaskMemPWSTR, DownloadStartingEventHandler, HistoryChangedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_KIND, COREWEBVIEW2_PERMISSION_STATE,
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT, COREWEBVIEW2_PERMISSION_STATE_DENY, ICoreWebView2,
        ICoreWebView2_4,
    },
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, PermissionRequestedEventHandler, SourceChangedEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows_core::{Interface, PWSTR};

pub(super) fn permission_state(
    kind: COREWEBVIEW2_PERMISSION_KIND,
) -> COREWEBVIEW2_PERMISSION_STATE {
    if matches!(kind.0, 5..=13) {
        COREWEBVIEW2_PERMISSION_STATE_DEFAULT
    } else {
        COREWEBVIEW2_PERMISSION_STATE_DENY
    }
}

pub(super) fn install_handlers(inner: &Rc<RefCell<Inner>>, webview: &ICoreWebView2) {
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
