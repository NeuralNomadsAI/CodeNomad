//! Objective-C WebKit/AppKit delegates (`WKNavigationDelegate`, `WKDownloadDelegate`,
//! `NSWindowDelegate`, `WKUIDelegate`).
use super::{
    Inner,
    support::{read_history_flags, webview_url_string},
};
use crate::{
    ViewKind, WebViewEvent, download_destination, download_url_allowed, extract_origin,
    site_url_allowed,
};
use block2::Block;
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{NSWindow, NSWindowDelegate};
use objc2_foundation::{
    MainThreadMarker, NSError, NSHTTPURLResponse, NSObjectProtocol, NSString, NSURL, NSURLResponse,
    ns_string,
};
use objc2_web_kit::{
    WKDownload, WKDownloadDelegate, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy, WKUIDelegate,
    WKWebView, WKWebViewConfiguration, WKWindowFeatures,
};
use std::{cell::RefCell, rc::Weak};

pub(super) struct DelegateIvars {
    pub(super) inner: Weak<RefCell<Inner>>,
    is_popup: bool,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DelegateIvars]
    pub(super) struct RuneWebViewDelegate;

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
                if let Some(url) = &url {
                    guard.push_event(WebViewEvent::SourceChanged(url.clone()));
                }
                guard.push_event(WebViewEvent::NavigationCompleted {
                    success: true,
                    can_go_back,
                    can_go_forward,
                });
            }
            if self.ivars().is_popup
                && let Some(window) = web_view.window()
            {
                let title = unsafe { web_view.title() }
                    .map(|t| t.to_string())
                    .filter(|t| !t.is_empty())
                    .or_else(|| url.as_deref().and_then(extract_origin));
                if let Some(title) = title {
                    window.setTitle(&NSString::from_str(&title));
                }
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
                let (popups, wake) = self
                    .ivars()
                    .inner
                    .upgrade()
                    .and_then(|inner| {
                        inner.try_borrow_mut().ok().map(|mut state| {
                            state.disposed = true;
                            (std::mem::take(&mut state.popups), state.wake.clone())
                        })
                    })
                    .unzip();
                // Close descendants now, before the opener prunes this window on a later poll.
                drop(popups);
                window.setContentView(None);
                if let Some(wake) = wake {
                    wake();
                }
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
    pub(super) fn new(inner: Weak<RefCell<Inner>>, mtm: MainThreadMarker) -> Retained<Self> {
        Self::with_role(inner, mtm, false)
    }

    pub(super) fn with_role(
        inner: Weak<RefCell<Inner>>,
        mtm: MainThreadMarker,
        is_popup: bool,
    ) -> Retained<Self> {
        let alloc = mtm
            .alloc::<Self>()
            .set_ivars(DelegateIvars { inner, is_popup });
        // SAFETY: `NSObject::init` on a freshly allocated subclass instance on the main thread.
        unsafe { msg_send![super(alloc), init] }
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
