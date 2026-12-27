//! `WKWebView` creation, reparenting, geometry, profile, visibility, and teardown.
#[cfg(target_os = "macos")]
use super::support::appkit_frame_for_bounds;
use super::{
    Inner, PlatformWebView, WKWebView,
    delegate::RuneWebViewDelegate,
    support::{ObservedLocation, build_ns_cookie, load_url_on_webview, select_data_store},
};
use crate::{
    Bounds, CreateConfig, ParentWindow, ViewKind, Wake, WebViewError, WebViewEvent, extract_origin,
};
use block2::RcBlock;
use objc2::{rc::Retained, runtime::ProtocolObject};
#[cfg(target_os = "macos")]
use objc2_app_kit::NSView;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSHTTPCookie, NSString, ns_string};
#[cfg(target_os = "macos")]
use objc2_web_kit::WKWebsiteDataStore;
use objc2_web_kit::{
    WKContentWorld, WKNavigationDelegate, WKUIDelegate, WKUserScript, WKUserScriptInjectionTime,
    WKWebViewConfiguration,
};
#[cfg(target_os = "macos")]
use std::ptr::NonNull;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

/// Android's restricted views have no long-press menu.
#[cfg(target_os = "ios")]
const NO_LONG_PRESS_MENU: &str = "(() => {
    const off = () => document.documentElement?.style?.setProperty('-webkit-touch-callout', 'none')
    off()
    document.addEventListener('DOMContentLoaded', off)
})()";

impl PlatformWebView {
    pub(crate) fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        let mtm = MainThreadMarker::new().ok_or(WebViewError::RuntimeInitFailed)?;
        #[cfg(target_os = "macos")]
        let parent_ptr = {
            let ParentWindow::AppKit(ns_view_ptr) = config.parent else {
                return Err(WebViewError::InvalidWindowHandle);
            };
            NonNull::new(ns_view_ptr as *mut NSView).ok_or(WebViewError::InvalidWindowHandle)?
        };
        #[cfg(target_os = "ios")]
        let ParentWindow::UiKit = config.parent else {
            return Err(WebViewError::InvalidWindowHandle);
        };

        let initial_origin = extract_origin(&config.initial_url);
        let allowed_sidecar_scope = config
            .allowed_path_prefix
            .and_then(|prefix| initial_origin.clone().map(|origin| (origin, prefix)));

        let cookies: Vec<Retained<NSHTTPCookie>> = config
            .initial_cookies
            .iter()
            .filter_map(build_ns_cookie)
            .collect();

        let inner = Rc::new(RefCell::new(Inner {
            kind: config.kind,
            #[cfg(target_os = "macos")]
            direct: config.kind == ViewKind::WebPreview
                && !config.restricted
                && allowed_sidecar_scope.is_none(),
            disposed: false,
            allow_next_offline_load: false,
            allowed_sidecar_scope,
            current_origin: initial_origin,
            navigation: None,
            pending_initial_url: Some(config.initial_url.clone()),
            cookies_pending: cookies.len(),
            last_frame: None,
            last_visible: Some(false),
            events: VecDeque::new(),
            #[cfg(target_os = "macos")]
            popups: Vec::new(),
            #[cfg(target_os = "ios")]
            shows_page: false,
            #[cfg(target_os = "ios")]
            requested_url: config.initial_url.clone(),
            #[cfg(target_os = "ios")]
            dialog: None,
            #[cfg(target_os = "ios")]
            seeded_cookies: (config.kind == ViewKind::SideCar)
                .then(|| cookies.clone())
                .unwrap_or_default(),
            #[cfg(target_os = "ios")]
            restricted: config.restricted,
            #[cfg(target_os = "ios")]
            popup: None,
            #[cfg(target_os = "ios")]
            opener: std::rc::Weak::new(),
            wake,
        }));

        // Remote previews behave like local ones; only offline documents stay locked down.
        let locked = config.restricted && config.kind == ViewKind::OfflineHtml;
        let store = select_data_store(config.kind, config.data_store_identifier, mtm);
        let wk_config = unsafe { WKWebViewConfiguration::new(mtm) };
        unsafe {
            wk_config.setWebsiteDataStore(&store);
            #[cfg(target_os = "ios")]
            if config.restricted {
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    mtm.alloc(),
                    &NSString::from_str(NO_LONG_PRESS_MENU),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                );
                wk_config.userContentController().addUserScript(&script);
            }
            // Ordinary links stay in the view; a popup shares this configuration.
            #[cfg(target_os = "ios")]
            if config.kind == ViewKind::WebPreview {
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    mtm.alloc(),
                    &NSString::from_str(include_str!("../page_js/tab.js")),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                );
                wk_config.userContentController().addUserScript(&script);
            }
            if config.kind == ViewKind::WebPreview {
                // The controller retains the script and its isolated world for this view.
                let world = WKContentWorld::worldWithName(ns_string!("codenomad-browser"), mtm);
                let script =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        mtm.alloc::<WKUserScript>(),
                        &NSString::from_str(crate::webkit_history::SCRIPT),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        false,
                        &world,
                    );
                wk_config.userContentController().addUserScript(&script);
            }
            #[cfg(target_os = "macos")]
            if inner.borrow().direct {
                let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    mtm.alloc(),
                    &NSString::from_str(include_str!("../webkit-popup.js")),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    false,
                );
                wk_config.userContentController().addUserScript(&script);
            }
            let prefs = wk_config.preferences();
            #[allow(deprecated)]
            prefs.setJavaScriptCanOpenWindowsAutomatically(
                // Android opens a window only on a user gesture.
                cfg!(target_os = "macos") && !config.restricted && config.kind == ViewKind::SideCar,
            );
        }

        let [width, height] = config.initial_mobile.unwrap_or([1, 1]).map(f64::from);
        let initial_frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, height));
        let webview = unsafe {
            WKWebView::initWithFrame_configuration(
                mtm.alloc::<WKWebView>(),
                initial_frame,
                &wk_config,
            )
        };

        let delegate = RuneWebViewDelegate::new(Rc::downgrade(&inner), mtm);
        unsafe {
            webview.setHidden(true);
            #[cfg(target_os = "macos")]
            if config.initial_mobile.is_some() {
                webview
                    .setCustomUserAgent(Some(&NSString::from_str(crate::WEBKIT_MOBILE_USER_AGENT)));
            }
            // The swipe stands in for Android's system Back.
            webview.setAllowsBackForwardNavigationGestures(cfg!(target_os = "ios"));
            if locked || (cfg!(target_os = "ios") && config.restricted) {
                webview.setAllowsLinkPreview(false);
            }
            let nav_proto: &ProtocolObject<dyn WKNavigationDelegate> =
                ProtocolObject::from_ref(&*delegate);
            let ui_proto: &ProtocolObject<dyn WKUIDelegate> = ProtocolObject::from_ref(&*delegate);
            webview.setNavigationDelegate(Some(nav_proto));
            webview.setUIDelegate(Some(ui_proto));
            // SAFETY: `parent_ptr` comes from Rune's live `AppKitWindowHandle::ns_view` on main thread.
            #[cfg(target_os = "macos")]
            parent_ptr.as_ref().addSubview(&webview);
        }
        #[cfg(target_os = "ios")]
        if !super::ios::attach(&webview) {
            return Err(WebViewError::InvalidWindowHandle);
        }

        if cookies.is_empty() {
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.pending_initial_url = None;
            }
            load_url_on_webview(&webview, &config.initial_url)?;
        } else {
            let cookie_store = unsafe { store.httpCookieStore() };
            let remaining = Rc::new(Cell::new(cookies.len()));
            for cookie in cookies {
                let rem = Rc::clone(&remaining);
                let weak_inner = Rc::downgrade(&inner);
                let webview_ref = webview.clone();
                let block = RcBlock::new(move || {
                    let left = rem.get().saturating_sub(1);
                    rem.set(left);
                    if left == 0
                        && let Some(inner_rc) = weak_inner.upgrade()
                    {
                        let url_to_load = inner_rc.try_borrow_mut().ok().and_then(|mut guard| {
                            guard.cookies_pending = 0;
                            if guard.disposed {
                                None
                            } else {
                                guard.pending_initial_url.take()
                            }
                        });
                        if let Some(url) = url_to_load {
                            let _ = load_url_on_webview(&webview_ref, &url);
                        }
                    }
                });
                // SAFETY: `cookie_store` and `cookie` are valid main-thread ObjC objects.
                unsafe {
                    cookie_store.setCookie_completionHandler(&cookie, Some(&block));
                }
            }
        }

        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.push_event(WebViewEvent::Ready);
        }

        Ok(Self {
            #[cfg(target_os = "macos")]
            mobile: config.initial_mobile,
            observed_location: ObservedLocation::default(),
            history: RefCell::default(),
            inner,
            webview: Some(webview),
            _delegate: Some(delegate),
            #[cfg(target_os = "macos")]
            popup_window: None,
            #[cfg(target_os = "macos")]
            parked_parent: RefCell::default(),
            #[cfg(target_os = "ios")]
            popup_sheet: None,
        })
    }

    /// Even a hidden WKWebView can take the window's keyboard focus when a page
    /// focuses an input. Keep the document alive outside the window until shown.
    #[cfg(target_os = "macos")]
    pub(super) fn park_for_input(&self, view: &WKWebView) {
        if view.isHidden() && self.popup_window.is_none()
            // SAFETY: the view is retained by its main-thread host.
            && let Some(parent) = unsafe { view.superview() }
        {
            self.parked_parent
                .replace(Some(objc2::rc::Weak::from_retained(&parent)));
            view.removeFromSuperview();
        }
    }

    #[cfg(target_os = "macos")]
    fn attach_parked(&self, view: &WKWebView) {
        if let Some(parent) = self.parked_parent.take().and_then(|p| p.load()) {
            parent.addSubview(view);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn reparent(&mut self, parent: ParentWindow) -> Result<(), WebViewError> {
        let _main = MainThreadMarker::new().ok_or(WebViewError::RuntimeInitFailed)?;
        let ParentWindow::AppKit(address) = parent else {
            return Err(WebViewError::InvalidWindowHandle);
        };
        let parent =
            NonNull::new(address as *mut NSView).ok_or(WebViewError::InvalidWindowHandle)?;
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        self.attach_parked(view);
        // SAFETY: Rune supplies a live content view on the AppKit thread. Keep
        // both the WKWebView and its old superview retained across the move.
        unsafe {
            let old = view.superview().ok_or(WebViewError::InvalidWindowHandle)?;
            let destination = parent.as_ref();
            destination.addSubview(view);
            if !view
                .superview()
                .is_some_and(|v| std::ptr::eq(&*v, destination))
            {
                old.addSubview(view);
                return Err(WebViewError::InvalidWindowHandle);
            }
        }
        self.inner.borrow_mut().last_frame = None;
        Ok(())
    }

    pub(crate) fn set_bounds(&mut self, bounds: Bounds, scale: f64) -> Result<(), WebViewError> {
        let Some(webview) = self.webview.clone() else {
            return Ok(());
        };
        let disposed = self.inner.try_borrow().map(|g| g.disposed).unwrap_or(true);
        if disposed {
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        let frame = {
            // SAFETY: `webview` is a live main-thread `WKWebView`.
            let Some(superview) = (unsafe { webview.superview() })
                .or_else(|| self.parked_parent.borrow().as_ref()?.load())
            else {
                return Ok(());
            };
            let (parent_height, is_flipped) =
                (superview.frame().size.height, superview.isFlipped());
            appkit_frame_for_bounds(bounds, scale, parent_height, is_flipped)
        };
        #[cfg(target_os = "ios")]
        let Some(frame) = super::ios::frame_for_bounds(bounds, scale) else {
            return Ok(());
        };

        let unchanged = self
            .inner
            .try_borrow()
            .map(|g| g.last_frame == Some(frame))
            .unwrap_or(false);
        if unchanged {
            return Ok(());
        }
        webview.setFrame(frame);
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.last_frame = Some(frame);
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn set_preview_profile(&mut self, mobile: Option<[u32; 2]>, zoom: f64) -> bool {
        let Some(view) = &self.webview else {
            return false;
        };
        // WKWebView and its controller are main-thread owned.
        unsafe { view.setPageZoom(zoom) };
        if self.mobile != mobile {
            self.mobile = mobile;
            let ua = mobile.map(|_| NSString::from_str(crate::WEBKIT_MOBILE_USER_AGENT));
            // These operations affect only the owned preview webview.
            unsafe {
                view.setCustomUserAgent(ua.as_deref());
                let _ = view.reload();
            }
        }
        true
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        let Some(webview) = self.webview.clone() else {
            return;
        };
        let should_apply = self
            .inner
            .try_borrow()
            .map(|g| !g.disposed && g.last_visible != Some(visible))
            .unwrap_or(false);
        if !should_apply {
            return;
        }
        #[cfg(target_os = "macos")]
        if visible {
            self.attach_parked(&webview);
            if self.popup_window.is_none() {
                // Rune paints its CPU and Metal canvases at z=1. Use the same
                // level as RuneNativeViewHost each time AppKit attaches the guest.
                webview.setWantsLayer(true);
                // SAFETY: this main-thread view owns the backing CALayer.
                unsafe {
                    let layer: Option<Retained<objc2::runtime::AnyObject>> =
                        objc2::msg_send![&*webview, layer];
                    if let Some(layer) = layer {
                        let _: () = objc2::msg_send![&*layer, setZPosition: 2.0_f64];
                    }
                }
            }
        }
        webview.setHidden(!visible);
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.last_visible = Some(visible);
        }
        #[cfg(target_os = "ios")]
        if !visible {
            self.dismiss_dialog();
        }
    }

    /// The page's dialog sits above the application, not inside the view.
    #[cfg(target_os = "ios")]
    fn dismiss_dialog(&self) {
        let dialog = self
            .inner
            .try_borrow_mut()
            .ok()
            .and_then(|mut guard| guard.dialog.take());
        if let Some(dialog) = dialog.and_then(|dialog| dialog.load()) {
            super::ios::dismiss(&dialog);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn create_offline_html(
        ns_view_addr: usize,
        initial_html: String,
        wake: Wake,
    ) -> Result<Self, WebViewError> {
        let Some(parent_ptr) = NonNull::new(ns_view_addr as *mut NSView) else {
            return Err(WebViewError::InvalidWindowHandle);
        };
        let Some(mtm) = MainThreadMarker::new() else {
            return Err(WebViewError::RuntimeInitFailed);
        };
        let inner = Rc::new(RefCell::new(Inner {
            kind: ViewKind::OfflineHtml,
            direct: false,
            disposed: false,
            allow_next_offline_load: true,
            allowed_sidecar_scope: None,
            current_origin: None,
            navigation: None,
            pending_initial_url: None,
            cookies_pending: 0,
            last_frame: None,
            last_visible: Some(false),
            events: VecDeque::new(),
            popups: Vec::new(),
            wake,
        }));
        let store = unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
        let wk_config = unsafe { WKWebViewConfiguration::new(mtm) };
        unsafe {
            wk_config.setWebsiteDataStore(&store);
            let prefs = wk_config.preferences();
            #[allow(deprecated)]
            prefs.setJavaScriptCanOpenWindowsAutomatically(false);
        }
        let initial_frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1.0, 1.0));
        let webview = unsafe {
            WKWebView::initWithFrame_configuration(
                mtm.alloc::<WKWebView>(),
                initial_frame,
                &wk_config,
            )
        };
        let delegate = RuneWebViewDelegate::new(Rc::downgrade(&inner), mtm);
        unsafe {
            webview.setHidden(true);
            webview.setAllowsBackForwardNavigationGestures(false);
            webview.setAllowsLinkPreview(false);
            let nav_proto: &ProtocolObject<dyn WKNavigationDelegate> =
                ProtocolObject::from_ref(&*delegate);
            let ui_proto: &ProtocolObject<dyn WKUIDelegate> = ProtocolObject::from_ref(&*delegate);
            webview.setNavigationDelegate(Some(nav_proto));
            webview.setUIDelegate(Some(ui_proto));
            parent_ptr.as_ref().addSubview(&webview);
            let _ = webview.loadHTMLString_baseURL(&NSString::from_str(&initial_html), None);
        }
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.push_event(WebViewEvent::Ready);
        }
        Ok(Self {
            mobile: None,
            observed_location: ObservedLocation::default(),
            history: RefCell::default(),
            inner,
            webview: Some(webview),
            _delegate: Some(delegate),
            popup_window: None,
            parked_parent: RefCell::default(),
        })
    }

    pub(crate) fn close(&mut self) {
        #[cfg(target_os = "macos")]
        {
            let popups = self
                .inner
                .try_borrow_mut()
                .map(|mut guard| {
                    guard.disposed = true;
                    guard.pending_initial_url = None;
                    std::mem::take(&mut guard.popups)
                })
                .unwrap_or_default();
            drop(popups);
        }
        #[cfg(target_os = "ios")]
        {
            let (cookies, popup) = self
                .inner
                .try_borrow_mut()
                .map(|mut guard| {
                    guard.disposed = true;
                    guard.pending_initial_url = None;
                    (
                        std::mem::take(&mut guard.seeded_cookies),
                        guard.popup.take(),
                    )
                })
                .unwrap_or_default();
            drop(popup);
            self.dismiss_dialog();
            if !cookies.is_empty()
                && let Some(webview) = &self.webview
            {
                // Android expires the SideCar's seeded cookies with its view.
                // SAFETY: live main-thread view, configuration and cookie store.
                unsafe {
                    let store = webview.configuration().websiteDataStore().httpCookieStore();
                    for cookie in &cookies {
                        store.deleteCookie_completionHandler(cookie, None);
                    }
                }
            }
        }
        if let Some(webview) = &self.webview {
            // SAFETY: detach delegates before closing or removing from superview so no
            // callback fires into dropped state.
            unsafe {
                webview.setNavigationDelegate(None);
                webview.setUIDelegate(None);
                webview.stopLoading();
                webview.setHidden(true);
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(window) = self.popup_window.take() {
            window.setDelegate(None);
            if window.contentView().is_some() {
                window.setContentView(None);
                window.close();
            }
        }
        #[cfg(target_os = "ios")]
        if let Some(sheet) = self.popup_sheet.take() {
            super::ios::dismiss_sheet(&sheet);
        }
        if let Some(webview) = self.webview.take() {
            webview.removeFromSuperview();
        }
        self._delegate = None;
    }
}
