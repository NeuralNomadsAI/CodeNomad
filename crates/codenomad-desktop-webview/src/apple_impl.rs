//! `WKWebView` child view shared by macOS (inside Rune's parent AppKit `NSView`) and iOS
//! (above Rune's view in its `UIWindow`).
//!
//! macOS uses `WKWebsiteDataStore::dataStoreForIdentifier:` (macOS 14+) with Tauri's exact
//! 16-byte SHA-256 store identifier for `browser/shared-v1`, keeping SideCar views isolated
//! under `sidecars/shared-v1`.
mod delegate;
#[cfg(target_os = "macos")]
mod drawing;
#[cfg(target_os = "macos")]
mod file_panel;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "ios")]
mod ios_popup;
mod lifecycle;
mod page;
#[cfg(target_os = "macos")]
mod popup;
mod support;
#[cfg(all(test, target_os = "macos"))]
mod tests;
#[cfg(target_os = "ios")]
mod web_view;

use crate::{
    ViewKind, Wake, WebViewError, WebViewEvent, extract_origin, sidecar_url_allowed,
    site_url_allowed,
};
use delegate::RuneWebViewDelegate;
#[cfg(target_os = "ios")]
pub(crate) use ios::set_dialog_labels;
use objc2::rc::Retained;
#[cfg(target_os = "ios")]
use objc2::runtime::AnyObject as ParentView;
#[cfg(target_os = "macos")]
use objc2_app_kit::NSView as ParentView;
use objc2_core_foundation::CGRect;
use objc2_foundation::NSString;
#[cfg(target_os = "macos")]
use objc2_web_kit::WKWebView;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use support::{ObservedLocation, load_url_on_webview, read_history_flags, webview_url_string};
#[cfg(target_os = "ios")]
use web_view::WKWebView;

struct Inner {
    kind: ViewKind,
    #[cfg(target_os = "macos")]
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
    /// A page is on screen: `WKWebView` paints nothing when a load fails.
    #[cfg(target_os = "ios")]
    shows_page: bool,
    /// What a reload loads again while no page is on screen.
    #[cfg(target_os = "ios")]
    requested_url: String,
    /// The page dialog last shown, to take off screen with the view.
    #[cfg(target_os = "ios")]
    dialog: Option<objc2::rc::Weak<objc2::runtime::AnyObject>>,
    /// Cookies to delete when a SideCar view closes.
    #[cfg(target_os = "ios")]
    seeded_cookies: Vec<Retained<objc2_foundation::NSHTTPCookie>>,
    #[cfg(target_os = "ios")]
    restricted: bool,
    /// The relayed project a popup's bar names by `logical_origin`; a popup keeps the pair it
    /// opened with.
    #[cfg(target_os = "ios")]
    relay_prefix: Option<String>,
    #[cfg(target_os = "ios")]
    logical_origin: Option<String>,
    #[cfg(target_os = "macos")]
    popups: Vec<(PlatformWebView, bool)>,
    /// The file chooser last shown, to dismiss with the view.
    #[cfg(target_os = "macos")]
    file_panel: Option<objc2::rc::Weak<objc2_app_kit::NSOpenPanel>>,
    /// An agent activated the page since the person last did: its file chooser stays shut.
    #[cfg(target_os = "macos")]
    agent_activation: Rc<std::cell::Cell<bool>>,
    /// The sheet in use, plus the latest request from a hidden opener.
    #[cfg(target_os = "ios")]
    sheets: Vec<PlatformWebView>,
    /// The page that opened this popup; empty otherwise.
    #[cfg(target_os = "ios")]
    opener: std::rc::Weak<RefCell<Inner>>,
    wake: Wake,
}

impl Inner {
    fn push_event(&mut self, event: WebViewEvent) {
        crate::queue_event(&mut self.events, event);
        (self.wake)();
    }

    /// Android's rule for downloads and a SideCar's new windows: only an unrestricted view
    /// hands a web address, never a private preview one, to the system browser.
    #[cfg(target_os = "ios")]
    fn open_outside(&mut self, url: &str) {
        if !self.restricted
            && crate::is_allowed_navigation_url(url)
            && !crate::is_private_preview_url(url)
        {
            let event = WebViewEvent::NewWindowRequested(url.to_owned());
            // A popup's events are never read: its downloads leave through its opener.
            match self.opener.upgrade() {
                Some(opener) => {
                    if let Ok(mut opener) = opener.try_borrow_mut() {
                        opener.push_event(event);
                    }
                }
                None => self.push_event(event),
            }
        }
    }

    /// What a popup's bar names for `url`.
    #[cfg(target_os = "ios")]
    fn popup_title(&self, url: Option<&str>) -> String {
        crate::policy::popup_display_origin(
            url.unwrap_or_default(),
            self.relay_prefix.as_deref(),
            self.logical_origin.as_deref(),
        )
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
    #[cfg(target_os = "macos")]
    mobile: Option<[u32; 2]>,
    history:
        RefCell<crate::webkit_history::History<Retained<objc2_web_kit::WKBackForwardListItem>>>,
    observed_location: ObservedLocation,
    inner: Rc<RefCell<Inner>>,
    webview: Option<Retained<WKWebView>>,
    // Strong reference kept alive because `WKWebView`'s delegate properties are weak.
    _delegate: Option<Retained<RuneWebViewDelegate>>,
    #[cfg(target_os = "macos")]
    input_monitor: Option<file_panel::InputMonitor>,
    #[cfg(target_os = "macos")]
    popup_window: Option<Retained<objc2_app_kit::NSWindow>>,
    #[cfg(target_os = "macos")]
    drawing: RefCell<Option<drawing::Panel>>,
    #[cfg(target_os = "ios")]
    drawing: RefCell<Option<(Retained<ParentView>, CGRect)>>,
    parked_parent: RefCell<Option<objc2::rc::Weak<ParentView>>>,
    /// The `UINavigationController` showing a popup.
    #[cfg(target_os = "ios")]
    popup_sheet: Option<Retained<objc2::runtime::AnyObject>>,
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
            webview
                .loadHTMLString_baseURL(&NSString::from_str(html), None)
                .ok_or(WebViewError::NavigationFailed)?;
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
            #[cfg(target_os = "ios")]
            url.clone_into(&mut guard.requested_url);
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

    #[cfg(target_os = "ios")]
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
        // `WKWebView` has nothing to reload until it has committed a page.
        #[cfg(target_os = "ios")]
        {
            let pending = self
                .inner
                .try_borrow()
                .ok()
                .filter(|guard| !guard.shows_page)
                .map(|guard| guard.requested_url.clone());
            if let Some(url) = pending {
                let _ = self.navigate(&url);
                return;
            }
        }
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

    #[cfg(target_os = "macos")]
    pub(crate) fn supports_popups(&self) -> bool {
        self.inner
            .try_borrow()
            .is_ok_and(|g| !g.disposed && g.direct)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn open_popup(&self, url: &str, focus: bool) -> Result<Self, WebViewError> {
        popup::open_agent_popup(self, url, focus)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn take_popups(&self) -> Vec<(Self, bool)> {
        self.inner
            .try_borrow_mut()
            .map(|mut g| std::mem::take(&mut g.popups))
            .unwrap_or_default()
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn popup_closed(&self) -> bool {
        self.inner.try_borrow().map_or(true, |g| g.disposed)
            || self
                .popup_window
                .as_ref()
                .is_some_and(|w| w.contentView().is_none())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn show_popup(&self, activate: bool) {
        if let (Some(window), Some(view)) = (&self.popup_window, &self.webview) {
            self.stop_drawing(view);
            if view.isHidden() {
                window.setContentView(Some(view));
                view.setHidden(false);
            }
            if let Ok(mut state) = self.inner.try_borrow_mut() {
                state.last_visible = Some(true);
            }
            if activate {
                window.makeKeyAndOrderFront(None);
            } else {
                window.orderFront(None);
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn focus_popup(&self) {
        if let Some(window) = &self.popup_window {
            window.deminiaturize(None);
            self.show_popup(true);
        }
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}
