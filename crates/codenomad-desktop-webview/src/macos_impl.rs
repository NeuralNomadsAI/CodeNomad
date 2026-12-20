//! macOS `WKWebView` child-view implementation attached to Rune's parent AppKit `NSView`.
//!
//! Uses `WKWebsiteDataStore::dataStoreForIdentifier:` (macOS 14+) with Tauri's exact 16-byte
//! SHA-256 store identifier for `browser/shared-v1`, keeping SideCar views isolated under
//! `sidecars/shared-v1`.
mod delegate;
mod lifecycle;
mod page;
mod popup;
mod support;
#[cfg(test)]
mod tests;

use crate::{
    ViewKind, Wake, WebViewError, WebViewEvent, extract_origin, sidecar_url_allowed,
    site_url_allowed,
};
use delegate::RuneWebViewDelegate;
use objc2::rc::Retained;
use objc2_core_foundation::CGRect;
use objc2_foundation::NSString;
use objc2_web_kit::WKWebView;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use support::{ObservedLocation, load_url_on_webview, read_history_flags, webview_url_string};

struct Inner {
    kind: ViewKind,
    direct: bool,
    disposed: bool,
    allow_next_offline_load: bool,
    allowed_sidecar_scope: Option<(String, String)>,
    current_origin: Option<String>,
    navigation: Option<usize>,
    pending_initial_url: Option<String>,
    cookies_pending: usize,
    last_frame: Option<CGRect>,
    last_visible: Option<bool>,
    events: VecDeque<WebViewEvent>,
    popups: Vec<PlatformWebView>,
    wake: Wake,
}

impl Inner {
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

pub(crate) struct PlatformWebView {
    mobile: Option<[u32; 2]>,
    history:
        RefCell<crate::webkit_history::History<Retained<objc2_web_kit::WKBackForwardListItem>>>,
    observed_location: ObservedLocation,
    inner: Rc<RefCell<Inner>>,
    webview: Option<Retained<WKWebView>>,
    // Strong reference kept alive because `WKWebView`'s delegate properties are weak.
    _delegate: Option<Retained<RuneWebViewDelegate>>,
    popup_window: Option<Retained<objc2_app_kit::NSWindow>>,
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
        // SAFETY: `webview` is a live main-thread `WKWebView`.
        unsafe {
            let _ = webview.loadHTMLString_baseURL(&NSString::from_str(html), None);
        }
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
        load_url_on_webview(&webview, url)
    }

    pub(crate) fn traverse_history(&self, forward: bool) -> Result<(), WebViewError> {
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        // SAFETY: this live view owns the list and both items on the main thread.
        let list = unsafe { view.backForwardList() };
        let target = self
            .history
            .borrow()
            .destination(
                forward,
                |offset| unsafe { list.itemAtIndex(offset as isize) },
                |a, b| Retained::as_ptr(a) == Retained::as_ptr(b),
            )
            .ok_or(WebViewError::NavigationFailed)?;
        // SAFETY: the retained item comes from this live main-thread WKWebView.
        let _ = unsafe { view.goToBackForwardListItem(&target) };
        Ok(())
    }

    pub(crate) fn go_back(&mut self) {
        if let Some(webview) = self.webview.clone() {
            // SAFETY: live main-thread `WKWebView`; no RefCell borrow held.
            unsafe {
                let _ = webview.goBack();
            }
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let Some(webview) = self.webview.clone() {
            // SAFETY: live main-thread `WKWebView`; no RefCell borrow held.
            unsafe {
                let _ = webview.goForward();
            }
        }
    }

    pub(crate) fn reload(&mut self) {
        if let Some(webview) = self.webview.clone() {
            // SAFETY: live main-thread `WKWebView`; no RefCell borrow held.
            unsafe {
                let _ = webview.reload();
            }
        }
    }

    pub(crate) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        let mut events: Vec<_> = self
            .inner
            .try_borrow_mut()
            .map(|mut g| g.events.drain(..).collect())
            .unwrap_or_default();
        if let Some(view) = &self.webview
            && !unsafe { view.isLoading() }
            && let Some(url) = webview_url_string(view)
        {
            self.observed_location
                .sync(&mut events, url, read_history_flags(view));
        }
        events
    }

    pub(crate) fn supports_popups(&self) -> bool {
        self.inner
            .try_borrow()
            .is_ok_and(|g| !g.disposed && g.direct)
    }

    pub(crate) fn open_popup(&self, url: &str, focus: bool) -> Result<Self, WebViewError> {
        popup::open_agent_popup(self, url, focus)
    }

    pub(crate) fn take_popups(&self) -> Vec<Self> {
        self.inner
            .try_borrow_mut()
            .map(|mut g| std::mem::take(&mut g.popups))
            .unwrap_or_default()
    }

    pub(crate) fn popup_closed(&self) -> bool {
        self.inner.try_borrow().map_or(true, |g| g.disposed)
            || self
                .popup_window
                .as_ref()
                .is_some_and(|w| w.contentView().is_none())
    }

    pub(crate) fn focus_popup(&self) {
        if let Some(window) = &self.popup_window {
            window.deminiaturize(None);
            window.makeKeyAndOrderFront(None);
        }
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}
