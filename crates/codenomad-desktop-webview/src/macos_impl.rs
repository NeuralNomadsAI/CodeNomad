//! macOS `WKWebView` child-view implementation attached to Rune's parent AppKit `NSView`.
//!
//! Uses `WKWebsiteDataStore::dataStoreForIdentifier:` (macOS 14+) with Tauri's exact 16-byte
//! SHA-256 store identifier for `browser/shared-v1`, keeping SideCar views isolated under
//! `sidecars/shared-v1`.
use crate::{
    Bounds, CookieSeed, CreateConfig, ParentWindow, ViewKind, Wake, WebViewError, WebViewEvent,
    download_destination, download_url_allowed, extract_origin, sidecar_url_allowed,
    site_url_allowed,
};
use block2::{Block, RcBlock};
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, NSObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{NSBackingStoreType, NSView, NSWindow, NSWindowDelegate, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{
    MainThreadMarker, NSError, NSHTTPCookie, NSHTTPCookieDomain, NSHTTPCookieName,
    NSHTTPCookiePath, NSHTTPCookiePropertyKey, NSHTTPCookieSecure, NSHTTPCookieValue,
    NSHTTPURLResponse, NSMutableDictionary, NSObjectProtocol, NSString, NSURL, NSURLRequest,
    NSURLResponse, NSUUID, ns_string,
};
use objc2_web_kit::{
    WKContentWorld, WKDownload, WKDownloadDelegate, WKNavigation, WKNavigationAction,
    WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKUIDelegate, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore, WKWindowFeatures,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ptr::NonNull,
    rc::{Rc, Weak},
};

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

struct DelegateIvars {
    inner: Weak<RefCell<Inner>>,
    popups: RefCell<Vec<Popup>>,
    is_popup: bool,
}

struct Popup {
    window: Retained<NSWindow>,
    _delegate: Retained<RuneWebViewDelegate>,
    _state: Rc<RefCell<Inner>>,
}

impl Drop for Popup {
    fn drop(&mut self) {
        self.window.setDelegate(None);
        if self.window.contentView().is_some() {
            self.window.close();
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    struct RuneWebViewDelegate;

    unsafe impl NSObjectProtocol for RuneWebViewDelegate {}

    unsafe impl WKNavigationDelegate for RuneWebViewDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_navigation_action(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            decision_handler: &Block<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let Some(inner_rc) = self.ivars().inner.upgrade() else {
                decision_handler.call((WKNavigationActionPolicy::Cancel,));
                return;
            };
            let uri = unsafe { action.request().URL() }
                .and_then(|u| u.absoluteString())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let target_frame = unsafe { action.targetFrame() };

            // Only the UI delegate receives the window features that distinguish a popup.
            if target_frame.is_none() {
                let allowed = inner_rc.try_borrow().is_ok_and(|g| {
                    !g.disposed && g.kind != ViewKind::OfflineHtml && g.url_allowed_for_view(&uri)
                });
                decision_handler.call((if allowed {
                    WKNavigationActionPolicy::Allow
                } else {
                    WKNavigationActionPolicy::Cancel
                },));
                return;
            }

            // Subframes: keep schemes bounded without overriding top-level origin state.
            let is_main = target_frame.is_some_and(|frame| unsafe { frame.isMainFrame() });
            if !is_main {
                let allowed = inner_rc
                    .try_borrow()
                    .map(|g| {
                        if g.disposed {
                            false
                        } else if g.kind == ViewKind::OfflineHtml {
                            uri.eq_ignore_ascii_case("about:blank")
                                || uri.eq_ignore_ascii_case("about:srcdoc")
                        } else {
                            site_url_allowed(&uri, g.current_origin.as_deref())
                                || crate::policy::is_data_url(&uri)
                        }
                    })
                    .unwrap_or(false);
                decision_handler.call((if allowed {
                    WKNavigationActionPolicy::Allow
                } else {
                    WKNavigationActionPolicy::Cancel
                },));
                return;
            }

            // Main-frame navigation or download check.
            let should_download = unsafe {
                let responds: Bool =
                    msg_send![action, respondsToSelector: sel!(shouldPerformDownload)];
                responds.as_bool() && action.shouldPerformDownload()
            };
            let policy = match inner_rc.try_borrow_mut() {
                Ok(mut guard) => {
                    if guard.disposed {
                        WKNavigationActionPolicy::Cancel
                    } else if guard.kind == ViewKind::OfflineHtml {
                        if !should_download
                            && guard.allow_next_offline_load
                            && uri.eq_ignore_ascii_case("about:blank")
                        {
                            guard.allow_next_offline_load = false;
                            WKNavigationActionPolicy::Allow
                        } else {
                            if !should_download {
                                guard.push_event(WebViewEvent::NavigationBlocked);
                            }
                            WKNavigationActionPolicy::Cancel
                        }
                    } else if should_download {
                        if download_url_allowed(&uri, guard.current_origin.as_deref()) {
                            WKNavigationActionPolicy::Download
                        } else {
                            WKNavigationActionPolicy::Cancel
                        }
                    } else if !guard.url_allowed_for_view(&uri) {
                        WKNavigationActionPolicy::Cancel
                    } else {
                        if let Some(origin) = extract_origin(&uri) {
                            guard.current_origin = Some(origin);
                        }
                        WKNavigationActionPolicy::Allow
                    }
                }
                Err(_) => WKNavigationActionPolicy::Cancel,
            };
            decision_handler.call((policy,));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_navigation_response(
            &self,
            _web_view: &WKWebView,
            response: &WKNavigationResponse,
            decision_handler: &Block<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            let Some(inner_rc) = self.ivars().inner.upgrade() else {
                decision_handler.call((WKNavigationResponsePolicy::Cancel,));
                return;
            };
            let can_show = unsafe { response.canShowMIMEType() };
            // `Content-Disposition: attachment` downloads even a type the view could show.
            let attachment = unsafe { response.response() }
                .downcast::<NSHTTPURLResponse>()
                .ok()
                .and_then(|r| r.valueForHTTPHeaderField(ns_string!("Content-Disposition")))
                .is_some_and(|v| {
                    v.to_string()
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("attachment")
                });
            let policy = if can_show && !attachment {
                WKNavigationResponsePolicy::Allow
            } else {
                let uri = unsafe { response.response().URL() }
                    .and_then(|u| u.absoluteString())
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let allowed = inner_rc
                    .try_borrow()
                    .map(|g| {
                        !g.disposed
                            && g.kind != ViewKind::OfflineHtml
                            && download_url_allowed(&uri, g.current_origin.as_deref())
                    })
                    .unwrap_or(false);
                if allowed {
                    WKNavigationResponsePolicy::Download
                } else {
                    WKNavigationResponsePolicy::Cancel
                }
            };
            decision_handler.call((policy,));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn action_became_download(
            &self,
            _web_view: &WKWebView,
            _action: &WKNavigationAction,
            download: &WKDownload,
        ) {
            // SAFETY: the delegate lives as long as the view, which owns the download.
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn response_became_download(
            &self,
            _web_view: &WKWebView,
            _response: &WKNavigationResponse,
            download: &WKDownload,
        ) {
            // SAFETY: as above.
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn did_start_navigation(&self, web_view: &WKWebView, navigation: Option<&WKNavigation>) {
            if let Some(inner) = self.ivars().inner.upgrade()
                && let Ok(mut guard) = inner.try_borrow_mut()
                && !guard.disposed
            {
                guard.navigation =
                    navigation.map(|navigation| std::ptr::from_ref(navigation) as usize);
                guard.push_event(WebViewEvent::NavigationStarting(
                    webview_url_string(web_view).unwrap_or_default(),
                ));
            }
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn did_commit_navigation(&self, web_view: &WKWebView, navigation: Option<&WKNavigation>) {
            let Some(inner_rc) = self.ivars().inner.upgrade() else {
                return;
            };
            let url = webview_url_string(web_view);
            if self.ivars().is_popup
                && let Some(window) = web_view.window()
            {
                window.setTitle(&NSString::from_str(
                    &url.as_deref().and_then(extract_origin).unwrap_or_default(),
                ));
            }
            let (can_go_back, can_go_forward) = read_history_flags(web_view);
            if let Ok(mut guard) = inner_rc.try_borrow_mut()
                && !guard.disposed
                && guard.navigation
                    == navigation.map(|navigation| std::ptr::from_ref(navigation) as usize)
            {
                if let Some(url) = url {
                    guard.push_event(WebViewEvent::SourceChanged(url));
                }
                guard.push_event(WebViewEvent::HistoryChanged {
                    can_go_back,
                    can_go_forward,
                });
            }
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish_navigation(&self, web_view: &WKWebView, navigation: Option<&WKNavigation>) {
            let Some(inner_rc) = self.ivars().inner.upgrade() else {
                return;
            };
            let url = webview_url_string(web_view);
            let (can_go_back, can_go_forward) = read_history_flags(web_view);
            if let Ok(mut guard) = inner_rc.try_borrow_mut()
                && !guard.disposed
                && guard.navigation
                    == navigation.map(|navigation| std::ptr::from_ref(navigation) as usize)
            {
                if let Some(url) = url {
                    guard.push_event(WebViewEvent::SourceChanged(url));
                }
                guard.push_event(WebViewEvent::NavigationCompleted {
                    success: true,
                    can_go_back,
                    can_go_forward,
                });
            }
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail_navigation(
            &self,
            web_view: &WKWebView,
            navigation: Option<&WKNavigation>,
            _error: &NSError,
        ) {
            self.emit_load_failed(web_view, navigation);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional_navigation(
            &self,
            web_view: &WKWebView,
            navigation: Option<&WKNavigation>,
            _error: &NSError,
        ) {
            self.emit_load_failed(web_view, navigation);
        }
    }

    unsafe impl WKDownloadDelegate for RuneWebViewDelegate {
        /// Saves into the user's Downloads folder under a safe, unique name, never overwriting
        /// and never opening the file; without a home folder the download is cancelled.
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn decide_download_destination(
            &self,
            _download: &WKDownload,
            _response: &NSURLResponse,
            suggested: &NSString,
            completion: &Block<dyn Fn(*mut NSURL)>,
        ) {
            let destination = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .filter(|home| home.is_absolute())
                .map(|home| home.join("Downloads"))
                .filter(|dir| std::fs::create_dir_all(dir).is_ok())
                .and_then(|dir| download_destination(&dir, &suggested.to_string()));
            match destination {
                Some(path) => {
                    let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
                    completion.call((Retained::as_ptr(&url).cast_mut(),));
                }
                None => completion.call((std::ptr::null_mut(),)),
            }
        }
    }

    unsafe impl NSWindowDelegate for RuneWebViewDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &objc2_foundation::NSNotification) {
            if let Some(window) = notification
                .object()
                .and_then(|o| o.downcast::<NSWindow>().ok())
            {
                if let Some(inner) = self.ivars().inner.upgrade()
                    && let Ok(mut state) = inner.try_borrow_mut()
                {
                    state.disposed = true;
                }
                // Close descendants now, before the opener prunes this window on a later open.
                drop(self.ivars().popups.take());
                window.setContentView(None);
            }
        }
    }

    unsafe impl WKUIDelegate for RuneWebViewDelegate {
        #[unsafe(method(webViewDidClose:))]
        fn web_view_did_close(&self, web_view: &WKWebView) {
            if self.ivars().is_popup
                && let Some(window) = web_view.window()
            {
                window.close();
            }
        }

        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn create_web_view_for_action(
            &self,
            web_view: &WKWebView,
            configuration: &WKWebViewConfiguration,
            action: &WKNavigationAction,
            features: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            // `method_id` converts only the final expression to the Objective-C return type.
            self.handle_new_window(web_view, configuration, action, features)
        }
    }
);

impl RuneWebViewDelegate {
    fn handle_new_window(
        &self,
        web_view: &WKWebView,
        configuration: &WKWebViewConfiguration,
        action: &WKNavigationAction,
        features: &WKWindowFeatures,
    ) -> Option<Retained<WKWebView>> {
        let inner = self.ivars().inner.upgrade()?;
        let uri = unsafe { action.request().URL() }?
            .absoluteString()?
            .to_string();
        let state = inner.try_borrow().ok()?;
        if state.disposed
            || state.kind == ViewKind::OfflineHtml
            || !state.url_allowed_for_view(&uri)
        {
            return None;
        }
        let direct = state.direct;
        let origin = state.current_origin.clone();
        drop(state);
        let (width, height) = unsafe { (features.width(), features.height()) };
        let popup = unsafe { features.toolbarsVisibility() }
            .map_or(width.is_some() || height.is_some(), |v| !v.boolValue());
        if !direct || !popup {
            let _ = load_url_on_webview(web_view, &uri);
            return None;
        }
        let size = CGSize::new(
            width.map_or(600.0, |w| w.doubleValue().clamp(240.0, 1600.0)),
            height.map_or(800.0, |h| h.doubleValue().clamp(160.0, 1200.0)),
        );
        self.open_popup(configuration, size, origin)
    }

    fn new(inner: Weak<RefCell<Inner>>, mtm: MainThreadMarker) -> Retained<Self> {
        Self::with_role(inner, mtm, false)
    }

    fn with_role(
        inner: Weak<RefCell<Inner>>,
        mtm: MainThreadMarker,
        is_popup: bool,
    ) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>().set_ivars(DelegateIvars {
            inner,
            popups: RefCell::default(),
            is_popup,
        });
        // SAFETY: `NSObject::init` on a freshly allocated subclass instance on the main thread.
        unsafe { msg_send![super(alloc), init] }
    }

    fn open_popup(
        &self,
        configuration: &WKWebViewConfiguration,
        size: CGSize,
        origin: Option<String>,
    ) -> Option<Retained<WKWebView>> {
        let mtm = MainThreadMarker::new()?;
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), size);
        let state = Rc::new(RefCell::new(Inner {
            kind: ViewKind::WebPreview,
            direct: true,
            disposed: false,
            allow_next_offline_load: false,
            allowed_sidecar_scope: None,
            current_origin: origin,
            navigation: None,
            pending_initial_url: None,
            cookies_pending: 0,
            last_frame: None,
            last_visible: None,
            events: VecDeque::new(),
            wake: std::sync::Arc::new(|| {}),
        }));
        let delegate = Self::with_role(Rc::downgrade(&state), mtm, true);
        // WebKit binds window.opener only when we return a fresh view with its supplied configuration.
        let (window, child) = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc(),
                frame,
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            let child = WKWebView::initWithFrame_configuration(mtm.alloc(), frame, configuration);
            child.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            child.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            (window, child)
        };
        window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        window.setContentView(Some(&child));
        window.center();
        let mut popups = self.ivars().popups.try_borrow_mut().ok()?;
        popups.retain(|p| p.window.contentView().is_some());
        popups.push(Popup {
            window: window.clone(),
            _delegate: delegate,
            _state: state,
        });
        drop(popups);
        window.makeKeyAndOrderFront(None);
        Some(child)
    }

    fn emit_load_failed(&self, web_view: &WKWebView, navigation: Option<&WKNavigation>) {
        let Some(inner_rc) = self.ivars().inner.upgrade() else {
            return;
        };
        let (can_go_back, can_go_forward) = read_history_flags(web_view);
        if let Ok(mut guard) = inner_rc.try_borrow_mut()
            && !guard.disposed
            && guard.navigation
                == navigation.map(|navigation| std::ptr::from_ref(navigation) as usize)
        {
            guard.push_event(WebViewEvent::NavigationCompleted {
                success: false,
                can_go_back,
                can_go_forward,
            });
        }
    }
}

fn webview_url_string(web_view: &WKWebView) -> Option<String> {
    // SAFETY: `web_view` is a live main-thread `WKWebView`.
    unsafe { web_view.URL() }
        .and_then(|url| url.absoluteString())
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty())
}

fn read_history_flags(web_view: &WKWebView) -> (bool, bool) {
    // SAFETY: `web_view` is a live main-thread `WKWebView`.
    unsafe { (web_view.canGoBack(), web_view.canGoForward()) }
}

fn build_ns_cookie(seed: &CookieSeed) -> Option<Retained<NSHTTPCookie>> {
    let name = NSString::from_str(&seed.name);
    let value = NSString::from_str(&seed.value);
    let domain = NSString::from_str(&seed.domain);
    let path = NSString::from_str(&seed.path);
    // SAFETY: `NSHTTPCookie*` constants are static Foundation keys and `NSMutableDictionary`
    // retains inserted keys and values.
    unsafe {
        let props: Retained<NSMutableDictionary<NSHTTPCookiePropertyKey, AnyObject>> =
            NSMutableDictionary::from_slices(
                &[
                    NSHTTPCookieName,
                    NSHTTPCookieValue,
                    NSHTTPCookieDomain,
                    NSHTTPCookiePath,
                ],
                &[&*name, &*value, &*domain, &*path],
            );
        if seed.secure {
            props.insert(NSHTTPCookieSecure, ns_string!("TRUE"));
        }
        if seed.http_only {
            props.insert(ns_string!("HttpOnly"), ns_string!("TRUE"));
        }
        NSHTTPCookie::cookieWithProperties(&props)
    }
}

fn load_url_on_webview(web_view: &WKWebView, url: &str) -> Result<(), WebViewError> {
    let ns_str = NSString::from_str(url);
    let ns_url = NSURL::URLWithString(&ns_str).ok_or(WebViewError::InvalidUrl)?;
    let request = NSURLRequest::requestWithURL(&ns_url);
    // SAFETY: `web_view` is a live main-thread `WKWebView` and `request` is a valid `NSURLRequest`.
    unsafe {
        let _ = web_view.loadRequest(&request);
    }
    Ok(())
}

/// Converts top-left physical `Bounds` + display scale into AppKit logical `CGRect`,
/// respecting whether the parent `NSView` uses a flipped or bottom-left origin.
fn appkit_frame_for_bounds(
    bounds: Bounds,
    scale: f64,
    parent_height: f64,
    is_flipped: bool,
) -> CGRect {
    let lx = f64::from(bounds.x) / scale;
    let ly = f64::from(bounds.y) / scale;
    let lw = (f64::from(bounds.width) / scale).max(1.0);
    let lh = (f64::from(bounds.height) / scale).max(1.0);
    let origin_y = if is_flipped {
        ly
    } else {
        parent_height - ly - lh
    };
    CGRect::new(CGPoint::new(lx, origin_y), CGSize::new(lw, lh))
}

fn format_uuid_bytes(bytes: [u8; 16]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

fn nsuuid_from_identifier(identifier: [u8; 16]) -> Option<Retained<NSUUID>> {
    // Use `initWithUUIDString:` rather than `NSUUID::from_bytes` (`initWithUUIDBytes:`), because
    // `objc2-foundation 0.3.2` sends `[16C]` while macOS 15 reports `'*'` and debug-panics.
    let text = NSString::from_str(&format_uuid_bytes(identifier));
    NSUUID::initWithUUIDString(NSUUID::alloc(), &text)
}

fn select_data_store(
    kind: ViewKind,
    identifier: [u8; 16],
    mtm: MainThreadMarker,
) -> Retained<WKWebsiteDataStore> {
    if kind == ViewKind::OfflineHtml {
        return unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) };
    }
    // SAFETY: `respondsToSelector:` checks macOS 14+ availability of `dataStoreForIdentifier:`.
    let supports_identified: bool = unsafe {
        let ok: Bool = msg_send![
            WKWebsiteDataStore::class(),
            respondsToSelector: sel!(dataStoreForIdentifier:)
        ];
        ok.as_bool()
    };
    if supports_identified && let Some(uuid) = nsuuid_from_identifier(identifier) {
        // SAFETY: Checked above that macOS 14+ `dataStoreForIdentifier:` is available on main thread.
        unsafe { WKWebsiteDataStore::dataStoreForIdentifier(&uuid, mtm) }
    } else if kind == ViewKind::WebPreview {
        unsafe { WKWebsiteDataStore::defaultDataStore(mtm) }
    } else {
        // Keep SideCar isolated from the default persistent store on macOS < 14.
        unsafe { WKWebsiteDataStore::nonPersistentDataStore(mtm) }
    }
}

#[derive(Default)]
struct ObservedLocation {
    url: Option<String>,
    history: Option<(bool, bool)>,
}

impl ObservedLocation {
    fn sync(&mut self, events: &mut Vec<WebViewEvent>, url: String, history: (bool, bool)) {
        // Delegate callbacks may already have delivered part or all of this snapshot.
        for event in events.iter() {
            match event {
                WebViewEvent::SourceChanged(url) => self.url = Some(url.clone()),
                WebViewEvent::NavigationCompleted {
                    can_go_back,
                    can_go_forward,
                    ..
                }
                | WebViewEvent::HistoryChanged {
                    can_go_back,
                    can_go_forward,
                } => {
                    self.history = Some((*can_go_back, *can_go_forward));
                }
                _ => {}
            }
        }
        if self.url.as_ref() != Some(&url) {
            self.url = Some(url.clone());
            events.push(WebViewEvent::SourceChanged(url));
        }
        if self.history.replace(history) != Some(history) {
            events.push(WebViewEvent::HistoryChanged {
                can_go_back: history.0,
                can_go_forward: history.1,
            });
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
}

impl PlatformWebView {
    pub(crate) fn page_op(
        &self,
        op: crate::PageOp,
        expected_document: Option<&str>,
        callback: crate::SnapshotCallback,
    ) -> Result<(), WebViewError> {
        let mtm = MainThreadMarker::new().ok_or(WebViewError::RuntimeInitFailed)?;
        let state = self
            .inner
            .try_borrow()
            .map_err(|_| WebViewError::RuntimeInitFailed)?;
        if state.disposed || state.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        let (script, callback) = if let crate::PageOp::History { capture } = op {
            // SAFETY: live main-thread WKWebView. Retain the items for identity comparison.
            let items = unsafe {
                let list = view.backForwardList();
                [-1, 0, 1].map(|offset| list.itemAtIndex(offset))
            };
            let snapshot = self.history.borrow_mut().snapshot(
                capture,
                items,
                |a, b| Retained::as_ptr(a) == Retained::as_ptr(b),
                // SAFETY: this item belongs to the main-thread WebKit list.
                |item| {
                    unsafe { item.URL() }
                        .absoluteString()
                        .map(|url| url.to_string())
                },
            );
            crate::webkit_history::with_witness(snapshot, callback)
        } else {
            (
                crate::page::webkit_script(&op, expected_document)?,
                callback,
            )
        };
        let world = unsafe {
            objc2_web_kit::WKContentWorld::worldWithName(ns_string!("codenomad-browser"), mtm)
        };
        let callback = RefCell::new(Some(callback));
        let capture = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            let Some(callback) = callback.borrow_mut().take() else {
                return;
            };
            // SAFETY: WebKit's callback keeps the borrowed result alive for this call.
            let text = unsafe { value.as_ref() }
                .filter(|_| error.is_null())
                .and_then(|value| value.downcast_ref::<NSString>())
                .map(ToString::to_string);
            callback(text.ok_or(WebViewError::RuntimeInitFailed));
        });
        // SAFETY: validated fixed program in the preview's isolated content world on main thread.
        unsafe {
            view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(&script),
                None,
                &world,
                Some(&capture),
            )
        };
        Ok(())
    }

    pub(crate) fn read_diagnostics(&self, _after: u64) -> Result<String, WebViewError> {
        Err(WebViewError::UnsupportedPlatform)
    }

    pub(crate) fn restart_diagnostics(&self) {}

    pub(crate) fn title(&self) -> Option<String> {
        let view = self.webview.as_ref()?;
        // SAFETY: `view` is a live main-thread `WKWebView`.
        unsafe { view.title() }.map(|s| s.to_string())
    }

    pub(crate) fn snapshot(&self, callback: crate::SnapshotCallback) -> Result<(), WebViewError> {
        let mtm = MainThreadMarker::new().ok_or(WebViewError::RuntimeInitFailed)?;
        let state = self
            .inner
            .try_borrow()
            .map_err(|_| WebViewError::RuntimeInitFailed)?;
        if state.disposed || state.kind != ViewKind::WebPreview {
            return Err(WebViewError::RuntimeInitFailed);
        }
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        let world = unsafe {
            objc2_web_kit::WKContentWorld::worldWithName(ns_string!("codenomad-browser"), mtm)
        };
        let callback = RefCell::new(Some(callback));
        let capture = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            let Some(callback) = callback.borrow_mut().take() else {
                return;
            };
            // SAFETY: WebKit's callback keeps the borrowed result alive for this call.
            let text = unsafe { value.as_ref() }
                .filter(|_| error.is_null())
                .and_then(|value| value.downcast_ref::<NSString>())
                .map(ToString::to_string);
            callback(text.ok_or(WebViewError::RuntimeInitFailed));
        });
        // SAFETY: fixed read-only program in the preview's isolated content world, on its main thread.
        unsafe {
            view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(crate::SNAPSHOT_PROGRAM),
                None,
                &world,
                Some(&capture),
            )
        };
        Ok(())
    }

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
                        &NSString::from_str(include_str!("webkit-popup.js")),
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
                    .setCustomUserAgent(Some(&NSString::from_str(super::WEBKIT_MOBILE_USER_AGENT)));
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
            let ua = mobile.map(|_| NSString::from_str(super::WEBKIT_MOBILE_USER_AGENT));
            // These operations affect only the owned preview webview.
            unsafe {
                view.setCustomUserAgent(ua.as_deref());
                let _ = view.reload();
            }
        }
        true
    }

    pub(crate) fn preview_script(&self, script: &str, done: impl FnOnce(String) + 'static) -> bool {
        let (Some(view), Some(main)) = (&self.webview, MainThreadMarker::new()) else {
            return false;
        };
        let done = RefCell::new(Some(done));
        let callback = block2::RcBlock::new(
            move |value: *mut objc2::runtime::AnyObject, _: *mut NSError| {
                if let Some(done) = done.borrow_mut().take() {
                    // WKWebView holds a returned object for the duration of this callback.
                    let result = unsafe { value.as_ref() }
                        .and_then(|value| value.downcast_ref::<NSString>());
                    done(result.map(ToString::to_string).unwrap_or_default());
                }
            },
        );
        // Evaluation is limited to this preview's main frame on the owning thread.
        unsafe {
            view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                &NSString::from_str(script),
                None,
                &WKContentWorld::defaultClientWorld(main),
                Some(&callback),
            )
        };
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
        })
    }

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
            && let Some(url) = webview_url_string(view)
        {
            self.observed_location
                .sync(&mut events, url, read_history_flags(view));
        }
        events
    }

    pub(crate) fn close(&mut self) {
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.disposed = true;
            guard.pending_initial_url = None;
        }
        if let Some(webview) = self.webview.take() {
            // SAFETY: detach delegates before stopping and removing from superview so no
            // callback fires into dropped state.
            unsafe {
                webview.setNavigationDelegate(None);
                webview.setUIDelegate(None);
                webview.stopLoading();
                webview.setHidden(true);
                webview.removeFromSuperview();
            }
        }
        self._delegate = None;
    }
}

impl Drop for PlatformWebView {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_url_history_changes_are_reported_once() {
        let mut observed = ObservedLocation::default();
        let url = "https://example.test/";
        let mut events = vec![
            WebViewEvent::SourceChanged(url.into()),
            WebViewEvent::NavigationCompleted {
                success: true,
                can_go_back: false,
                can_go_forward: false,
            },
        ];
        observed.sync(&mut events, url.into(), (false, false));
        assert_eq!(events.len(), 2);
        for (can_go_back, can_go_forward) in [(true, false), (false, true)] {
            events.clear();
            observed.sync(&mut events, url.into(), (can_go_back, can_go_forward));
            assert_eq!(
                events,
                [WebViewEvent::HistoryChanged {
                    can_go_back,
                    can_go_forward
                }]
            );
            events.clear();
            observed.sync(&mut events, url.into(), (can_go_back, can_go_forward));
            assert!(events.is_empty());
        }
    }

    #[test]
    fn appkit_frame_flips_y_for_non_flipped_superview_and_scales_hidpi() {
        let bounds = Bounds {
            x: 20,
            y: 100,
            width: 800,
            height: 600,
        };
        let non_flipped = appkit_frame_for_bounds(bounds, 2.0, 500.0, false);
        assert_eq!(non_flipped.origin.x, 10.0);
        // Logical y=50, h=300 inside parent height=500 -> bottom-left y = 500 - 50 - 300 = 150
        assert_eq!(non_flipped.origin.y, 150.0);
        assert_eq!(non_flipped.size.width, 400.0);
        assert_eq!(non_flipped.size.height, 300.0);

        let flipped = appkit_frame_for_bounds(bounds, 2.0, 500.0, true);
        assert_eq!(flipped.origin.x, 10.0);
        assert_eq!(flipped.origin.y, 50.0);
    }

    #[test]
    fn nsuuid_from_identifier_preserves_exact_16_bytes() {
        let id = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        let uuid = nsuuid_from_identifier(id).expect("valid NSUUID");
        assert_eq!(
            uuid.UUIDString().to_string().to_ascii_lowercase(),
            "01234567-89ab-cdef-fedc-ba9876543210"
        );
    }
}
