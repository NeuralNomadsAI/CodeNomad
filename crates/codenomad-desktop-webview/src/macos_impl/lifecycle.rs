//! macOS `WKWebView` creation, reparenting, geometry, profile, visibility, and teardown.
use super::{
    Inner, PlatformWebView,
    delegate::RuneWebViewDelegate,
    support::{
        ObservedLocation, appkit_frame_for_bounds, build_ns_cookie, load_url_on_webview,
        select_data_store,
    },
};
use crate::{
    Bounds, CreateConfig, ParentWindow, ViewKind, Wake, WebViewError, WebViewEvent, extract_origin,
};
use block2::RcBlock;
use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::NSView;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSHTTPCookie, NSString, ns_string};
use objc2_web_kit::{
    WKContentWorld, WKNavigationDelegate, WKUIDelegate, WKUserScript, WKUserScriptInjectionTime,
    WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ptr::NonNull,
    rc::Rc,
};

impl PlatformWebView {
    pub(crate) fn create(config: CreateConfig, wake: Wake) -> Result<Self, WebViewError> {
        let mtm = MainThreadMarker::new().ok_or(WebViewError::RuntimeInitFailed)?;
        let ParentWindow::AppKit(ns_view_ptr) = config.parent else {
            return Err(WebViewError::InvalidWindowHandle);
        };
        let parent_ptr =
            NonNull::new(ns_view_ptr as *mut NSView).ok_or(WebViewError::InvalidWindowHandle)?;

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
            popups: Vec::new(),
            wake,
        }));

        // Remote previews behave like local ones; only offline documents stay locked down.
        let locked = config.restricted && config.kind == ViewKind::OfflineHtml;
        let store = select_data_store(config.kind, config.data_store_identifier, mtm);
        let wk_config = unsafe { WKWebViewConfiguration::new(mtm) };
        unsafe {
            wk_config.setWebsiteDataStore(&store);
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
                let controller = wk_config.userContentController();
                controller.addUserScript(&script);
                if inner.borrow().direct {
                    let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                        mtm.alloc(),
                        &NSString::from_str(include_str!("../webkit-popup.js")),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        false,
                    );
                    controller.addUserScript(&script);
                }
            }
            let prefs = wk_config.preferences();
            #[allow(deprecated)]
            prefs.setJavaScriptCanOpenWindowsAutomatically(
                !config.restricted && config.kind == ViewKind::SideCar,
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
            if config.initial_mobile.is_some() {
                webview
                    .setCustomUserAgent(Some(&NSString::from_str(crate::WEBKIT_MOBILE_USER_AGENT)));
            }
            webview.setAllowsBackForwardNavigationGestures(false);
            if locked {
                webview.setAllowsLinkPreview(false);
            }
            let nav_proto: &ProtocolObject<dyn WKNavigationDelegate> =
                ProtocolObject::from_ref(&*delegate);
            let ui_proto: &ProtocolObject<dyn WKUIDelegate> = ProtocolObject::from_ref(&*delegate);
            webview.setNavigationDelegate(Some(nav_proto));
            webview.setUIDelegate(Some(ui_proto));
            // SAFETY: `parent_ptr` comes from Rune's live `AppKitWindowHandle::ns_view` on main thread.
            parent_ptr.as_ref().addSubview(&webview);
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
            mobile: config.initial_mobile,
            observed_location: ObservedLocation::default(),
            history: RefCell::default(),
            inner,
            webview: Some(webview),
            _delegate: Some(delegate),
            popup_window: None,
        })
    }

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
        // SAFETY: `webview` is a live main-thread `WKWebView`.
        let Some(superview) = (unsafe { webview.superview() }) else {
            return Ok(());
        };
        let (parent_height, is_flipped) = (superview.frame().size.height, superview.isFlipped());
        let frame = appkit_frame_for_bounds(bounds, scale, parent_height, is_flipped);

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
        webview.setHidden(!visible);
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.last_visible = Some(visible);
        }
    }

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
        })
    }

    pub(crate) fn close(&mut self) {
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
        if let Some(window) = self.popup_window.take() {
            window.setDelegate(None);
            if window.contentView().is_some() {
                window.setContentView(None);
                window.close();
            }
        }
        if let Some(webview) = self.webview.take() {
            // SAFETY: delegates are detached above; removing an already-detached view is a no-op.
            unsafe {
                webview.removeFromSuperview();
            }
        }
        self._delegate = None;
    }
}
