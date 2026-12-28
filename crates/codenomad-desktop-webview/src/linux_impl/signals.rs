//! `WebKitGTK` signal handlers for navigation policy, load lifecycle, permissions, dialogs, and downloads.
use super::{Inner, popup};
use crate::{ViewKind, WebViewEvent, download_url_allowed, extract_origin};
use gtk::prelude::*;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};
use webkit2gtk::{
    DeviceInfoPermissionRequest, DownloadExt, FileChooserRequestExt, GeolocationPermissionRequest,
    LoadEvent, NavigationPolicyDecision, NavigationPolicyDecisionExt,
    NotificationPermissionRequest, PermissionRequestExt, PolicyDecisionExt, PolicyDecisionType,
    ResponsePolicyDecision, ResponsePolicyDecisionExt, ScriptDialogType, URIRequestExt,
    URIResponseExt, UserMediaPermissionRequest, UserMediaPermissionRequestExt, WebContext,
    WebContextExt, WebView, WebViewExt,
};

pub(super) fn load_tab_in_place(view: &WebView, inner: &Rc<RefCell<Inner>>, uri: &str) {
    let replace = inner.try_borrow().is_ok_and(|g| {
        !g.disposed && g.kind != ViewKind::OfflineHtml && g.url_allowed_for_view(uri)
    });
    if replace {
        view.load_uri(uri);
    }
}

/// A site can ask for a file after its click handler has returned. GTK routes
/// physical input through `event` before the widget signal; agent steps go directly
/// to the signal. The release of an agent press never supersedes a new user gesture.
fn guard_chooser(view: &WebView, agent: Rc<Cell<bool>>) {
    use gtk::gdk::EventType;
    let input = agent.clone();
    view.connect_event(move |_, event| {
        if matches!(
            event.event_type(),
            EventType::ButtonPress | EventType::TouchBegin | EventType::KeyPress
        ) {
            input.set(false);
        }
        gtk::glib::Propagation::Proceed
    });
    view.connect_run_file_chooser(move |_, request| {
        if !agent.get() {
            return false;
        }
        request.cancel();
        true
    });
}

pub(super) fn connect_signals(
    inner: &Rc<RefCell<Inner>>,
    web_context: &WebContext,
    webview: &WebView,
) {
    if inner.borrow().kind == ViewKind::WebPreview {
        guard_chooser(webview, inner.borrow().agent_activation.clone());
    }
    // Window requests reach `create` after `NewWindowAction` allows them.
    let create_weak: Weak<RefCell<Inner>> = Rc::downgrade(inner);
    webview.connect_create(move |view, action| {
        let inner = create_weak.upgrade()?;
        let uri = action
            .request()
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();
        let state = inner.try_borrow().ok()?;
        if state.disposed
            || state.kind == ViewKind::OfflineHtml
            || (!uri.is_empty() && !state.url_allowed_for_view(&uri))
        {
            return None;
        }
        let site_popups = state.site_popups();
        let origin = state.current_origin.clone();
        drop(state);
        if site_popups {
            return popup::create(view, &inner, origin);
        }
        if !uri.is_empty() {
            view.load_uri(&uri);
        }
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
                let outcome = inner_rc.try_borrow().ok().map(|g| {
                    let allowed = !g.disposed
                        && g.kind != ViewKind::OfflineHtml
                        && (uri.is_empty() || g.url_allowed_for_view(&uri));
                    (allowed, g.site_popups())
                });
                match outcome {
                    Some((true, true)) => decision.use_(),
                    Some((true, false)) => {
                        decision.ignore();
                        load_tab_in_place(view, &inner_rc, &uri);
                    }
                    _ => decision.ignore(),
                }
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
