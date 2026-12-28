//! A preview page's sign-in window on iOS: a full-screen sheet over the application, holding the
//! view `WebKit` asked for, so `window.opener` and `postMessage` work.
use super::{
    Inner, PlatformWebView, WKWebView, delegate::RuneWebViewDelegate, support::ObservedLocation,
};
use crate::{ViewKind, is_allowed_navigation_url};
use objc2::{DefinedClass, Message, rc::Retained, runtime::ProtocolObject};
use objc2_foundation::MainThreadMarker;
use objc2_web_kit::{WKNavigationAction, WKWebViewConfiguration, WKWindowFeatures};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

/// WebKit needs the real child immediately for the request, reply and window.close().
/// Only presentation waits for the tab that owns it.
pub(super) fn show_pending(inner: &RefCell<Inner>) {
    let sheet = inner.try_borrow().ok().and_then(|state| {
        if state.disposed || state.sheets.len() != 1 {
            return None;
        }
        state.sheets.first()?.popup_sheet.clone()
    });
    if let Some(sheet) = sheet {
        super::ios::present_popup(&sheet);
    }
}

impl RuneWebViewDelegate {
    /// A `SideCar`'s new window goes to the system browser, as on Android.
    pub(super) fn handle_new_window(
        &self,
        web_view: &WKWebView,
        configuration: &WKWebViewConfiguration,
        action: &WKNavigationAction,
        _features: &WKWindowFeatures,
    ) -> Option<Retained<WKWebView>> {
        let inner = self.ivars().inner.upgrade()?;
        // SAFETY: a live navigation action on the main thread.
        let request = unsafe { action.request() };
        // `window.open("")` carries no address yet.
        let uri = request
            .URL()
            .and_then(|url| url.absoluteString())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let (restricted, origin, relay_prefix, logical_origin, wake) = {
            let mut state = inner.try_borrow_mut().ok()?;
            if state.disposed || state.kind == ViewKind::OfflineHtml {
                return None;
            }
            if state.kind == ViewKind::SideCar {
                state.open_outside(&uri);
                return None;
            }
            if !uri.is_empty() && !state.url_allowed_for_view(&uri) {
                return None;
            }
            (
                state.restricted,
                state.current_origin.clone(),
                state.relay_prefix.clone(),
                state.logical_origin.clone(),
                state.wake.clone(),
            )
        };
        // A window asked by the popup loads in it instead of stacking another.
        if self.ivars().is_popup {
            if is_allowed_navigation_url(&uri) {
                // SAFETY: live main-thread view and request.
                let _ = unsafe { web_view.loadRequest(&request) };
            }
            return None;
        }

        let mtm = MainThreadMarker::new()?;
        let state = Rc::new(RefCell::new(Inner {
            kind: ViewKind::WebPreview,
            disposed: false,
            allow_next_offline_load: false,
            allowed_sidecar_scope: None,
            current_origin: origin,
            navigation: None,
            pending_initial_url: None,
            cookies_pending: 0,
            last_frame: None,
            last_visible: Some(true),
            events: VecDeque::new(),
            shows_page: false,
            requested_url: uri,
            dialog: None,
            seeded_cookies: Vec::new(),
            restricted,
            relay_prefix,
            logical_origin,
            sheets: Vec::new(),
            opener: Rc::downgrade(&inner),
            wake,
        }));
        let delegate = Self::with_role(Rc::downgrade(&state), mtm, true);
        // WebKit binds `window.opener` only to a new view with its configuration, and loads the
        // address itself, with a form's POST.
        // SAFETY: live main-thread objects; the view keeps its delegates weakly.
        let child = unsafe {
            let child = WKWebView::initWithFrame_configuration(
                mtm.alloc::<WKWebView>(),
                super::ios::window_bounds()?,
                configuration,
            );
            child.setAllowsBackForwardNavigationGestures(true);
            if restricted {
                child.setAllowsLinkPreview(false);
            }
            child.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            child.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            child
        };
        let (visible, first) = {
            let owner = inner.try_borrow().ok()?;
            (
                owner.last_visible == Some(true),
                owner.sheets.first().and_then(|p| p.popup_sheet.clone()),
            )
        };
        let shown = first.filter(|sheet| super::ios::presented(sheet));
        let reuse = visible && shown.as_deref().is_some_and(super::ios::can_replace);
        let keep = !reuse && shown.is_some();
        let sheet = super::ios::popup_sheet(&child, &delegate, shown.filter(|_| reuse))?;
        let popup = PlatformWebView {
            history: RefCell::default(),
            observed_location: ObservedLocation::default(),
            inner: state,
            webview: Some(child.clone()),
            _delegate: Some(delegate),
            drawing: RefCell::default(),
            parked_parent: RefCell::default(),
            popup_sheet: Some(sheet.clone()),
        };
        // A hidden request can replace another pending request, never the
        // sheet the person is using. Drop old views outside the owner borrow.
        let mut retired = {
            let mut owner = inner.try_borrow_mut().ok()?;
            let split = usize::from(keep && !owner.sheets.is_empty());
            let retired = owner.sheets.split_off(split);
            owner.sheets.push(popup);
            retired
        };
        if let Some(old) = retired.first_mut()
            && old
                .popup_sheet
                .as_deref()
                .is_some_and(|s| std::ptr::eq(s, &*sheet))
        {
            old.popup_sheet = None;
        }
        drop(retired);
        if visible {
            super::ios::present_popup(&sheet);
        }
        Some(child)
    }

    /// Closes the popup this delegate serves, for `window.close()` and the sheet's button.
    pub(super) fn close_popup(&self) {
        // The popup owns this delegate: keep it until the callback has returned.
        let _ = Retained::autorelease_ptr(self.retain());
        let Some(child) = self.ivars().inner.upgrade() else {
            return;
        };
        let popup = child
            .try_borrow()
            .ok()
            .map(|state| state.opener.clone())
            .and_then(|opener| opener.upgrade())
            .and_then(|opener| {
                let mut owner = opener.try_borrow_mut().ok()?;
                let i = owner
                    .sheets
                    .iter()
                    .position(|p| Rc::ptr_eq(&p.inner, &child))?;
                Some(owner.sheets.remove(i))
            });
        drop(popup);
    }
}
