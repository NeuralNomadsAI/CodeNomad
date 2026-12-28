//! Objective-C WebKit delegates (`WKNavigationDelegate`, `WKUIDelegate`, and on macOS
//! `WKDownloadDelegate` and `NSWindowDelegate`).
#[cfg(target_os = "ios")]
use super::ios::{Dialog, Reply};
use super::{
    Inner, WKWebView,
    support::{read_history_flags, webview_url_string},
};
use crate::{ViewKind, WebViewEvent, extract_origin, site_url_allowed};
#[cfg(target_os = "macos")]
use crate::{download_destination, download_url_allowed};
use block2::Block;
#[cfg(target_os = "ios")]
use objc2::runtime::AnyObject;
#[cfg(target_os = "macos")]
use objc2::runtime::ProtocolObject;
use objc2::{
    DefinedClass, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, NSObject},
    sel,
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSWindow, NSWindowDelegate};
use objc2_foundation::{
    MainThreadMarker, NSError, NSHTTPURLResponse, NSObjectProtocol, NSString, ns_string,
};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSArray, NSURL, NSURLResponse};
#[cfg(target_os = "macos")]
use objc2_web_kit::{WKDownload, WKDownloadDelegate, WKFrameInfo, WKOpenPanelParameters};
use objc2_web_kit::{
    WKNavigation, WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate,
    WKNavigationResponse, WKNavigationResponsePolicy, WKUIDelegate, WKWebViewConfiguration,
    WKWindowFeatures,
};
use std::{cell::RefCell, rc::Weak};

pub(super) struct DelegateIvars {
    pub(super) inner: Weak<RefCell<Inner>>,
    #[cfg(target_os = "ios")]
    pub(super) is_popup: bool,
    // While an unshown child draws, `web_view.window()` is the temporary panel.
    #[cfg(target_os = "macos")]
    popup: Option<objc2::rc::Weak<NSWindow>>,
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
                    // An iOS SideCar's new window leaves the view, so its scope does not apply;
                    // the UI delegate checks a preview's.
                    !g.disposed
                        && g.kind != ViewKind::OfflineHtml
                        && (cfg!(target_os = "ios")
                            || uri.is_empty()
                            || g.url_allowed_for_view(&uri))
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
                        #[cfg(target_os = "macos")]
                        {
                            if download_url_allowed(&uri, guard.current_origin.as_deref()) {
                                WKNavigationActionPolicy::Download
                            } else {
                                WKNavigationActionPolicy::Cancel
                            }
                        }
                        #[cfg(target_os = "ios")]
                        {
                            guard.open_outside(&uri);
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
                #[cfg(target_os = "macos")]
                {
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
                }
                #[cfg(target_os = "ios")]
                {
                    if let Ok(mut guard) = inner_rc.try_borrow_mut()
                        && !guard.disposed
                        && guard.kind != ViewKind::OfflineHtml
                    {
                        guard.open_outside(&uri);
                    }
                    WKNavigationResponsePolicy::Cancel
                }
            };
            decision_handler.call((policy,));
        }

        #[cfg(target_os = "macos")]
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

        #[cfg(target_os = "macos")]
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
            #[cfg(target_os = "ios")]
            if let Ok(mut guard) = inner_rc.try_borrow_mut() {
                guard.shows_page = true;
                if let Some(url) = &url {
                    guard.requested_url.clone_from(url);
                }
                // The bar names the committed page, never a pending navigation's.
                if self.ivars().is_popup {
                    super::ios::set_popup_title(web_view, &guard.popup_title(url.as_deref()));
                }
            }
            #[cfg(target_os = "macos")]
            if let Some(window) = self.popup_window() {
                let fallback = inner_rc
                    .try_borrow()
                    .ok()
                    .map(|g| g.popup_title(url.as_deref()))
                    .unwrap_or_default();
                window.setTitle(&NSString::from_str(&fallback));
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
                #[cfg(target_os = "ios")]
                if self.ivars().is_popup {
                    super::ios::set_popup_title(web_view, &guard.popup_title(url.as_deref()));
                }
            }
            #[cfg(target_os = "macos")]
            if let Some(window) = self.popup_window() {
                let fallback = inner_rc
                    .try_borrow()
                    .ok()
                    .map(|g| g.popup_title(url.as_deref()))
                    .unwrap_or_default();
                let title = unsafe { web_view.title() }
                    .map(|t| t.to_string())
                    .filter(|t| !t.is_empty())
                    .unwrap_or(fallback);
                window.setTitle(&NSString::from_str(&title));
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
            error: &NSError,
        ) {
            self.emit_load_failed(web_view, navigation);
            #[cfg(target_os = "ios")]
            {
                // Neither a cancelled load nor one the policy interrupted is a failure.
                // Without a page to keep, show the application's error.
                let interrupted = match error.code() {
                    -999 => error.domain().to_string() == "NSURLErrorDomain",
                    102 => error.domain().to_string() == "WebKitErrorDomain",
                    _ => false,
                };
                if !interrupted
                    && let Some(inner) = self.ivars().inner.upgrade()
                    && let Ok(mut guard) = inner.try_borrow_mut()
                    && !guard.disposed
                    && guard.navigation
                        == navigation.map(|navigation| std::ptr::from_ref(navigation) as usize)
                    && !guard.shows_page
                {
                    guard.push_event(WebViewEvent::InitFailed(
                        crate::WebViewError::NavigationFailed,
                    ));
                }
            }
            #[cfg(target_os = "macos")]
            let _ = error;
        }

        #[cfg(target_os = "ios")]
        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn content_process_ended(&self, web_view: &WKWebView) {
            let Some(inner_rc) = self.ivars().inner.upgrade() else {
                return;
            };
            let reload = match inner_rc.try_borrow_mut() {
                Ok(mut guard) if !guard.disposed => {
                    // A process that ends again before the reload shows a page does not loop.
                    let reload = std::mem::replace(&mut guard.shows_page, false);
                    if reload && guard.kind == ViewKind::OfflineHtml {
                        // Reloading about:blank cannot restore the reader's current draft.
                        guard.push_event(WebViewEvent::OfflineHtmlLost);
                        return;
                    }
                    if !reload {
                        guard.push_event(WebViewEvent::InitFailed(
                            crate::WebViewError::RuntimeInitFailed,
                        ));
                    }
                    reload
                }
                _ => false,
            };
            if reload {
                // SAFETY: live main-thread `WKWebView`; no RefCell borrow held.
                let _ = unsafe { web_view.reload() };
            }
        }
    }

    #[cfg(target_os = "macos")]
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

    #[cfg(target_os = "macos")]
    unsafe impl NSWindowDelegate for RuneWebViewDelegate {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &objc2_foundation::NSNotification) {
            if let Some(window) = notification
                .object()
                .and_then(|o| o.downcast::<NSWindow>().ok())
            {
                if let Some(inner) = self.ivars().inner.upgrade() {
                    super::file_panel::cancel_file_panel(&inner);
                }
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

    // The action of the Close button on a popup's sheet.
    #[cfg(target_os = "ios")]
    impl RuneWebViewDelegate {
        #[unsafe(method(closePopup:))]
        fn close_button(&self, _sender: &AnyObject) {
            self.close_popup();
        }
    }

    unsafe impl WKUIDelegate for RuneWebViewDelegate {
        #[unsafe(method(webViewDidClose:))]
        fn web_view_did_close(&self, _web_view: &WKWebView) {
            #[cfg(target_os = "macos")]
            if let Some(window) = self.popup_window() {
                window.close();
            }
            #[cfg(target_os = "ios")]
            if self.ivars().is_popup {
                self.close_popup();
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

        // Without this method, WKWebView on macOS cancels every file input.
        #[cfg(target_os = "macos")]
        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn open_panel(
            &self,
            web_view: &WKWebView,
            parameters: &WKOpenPanelParameters,
            _frame: &WKFrameInfo,
            completion: &Block<dyn Fn(*mut NSArray<NSURL>)>,
        ) {
            self.choose_files(web_view, parameters, completion);
        }

        // Like Android, only an unrestricted page gets dialogs; a restricted one is cancelled.
        #[cfg(target_os = "ios")]
        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert_panel(
            &self,
            web_view: &WKWebView,
            message: &NSString,
            _frame: &AnyObject,
            completion: &Block<dyn Fn()>,
        ) {
            let completion = completion.copy();
            let reply = Reply::new(move |_| completion.call(()));
            self.page_dialog(web_view, Dialog::Alert, message, reply);
        }

        #[cfg(target_os = "ios")]
        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm_panel(
            &self,
            web_view: &WKWebView,
            message: &NSString,
            _frame: &AnyObject,
            completion: &Block<dyn Fn(Bool)>,
        ) {
            let completion = completion.copy();
            let reply = Reply::new(move |answer| completion.call((Bool::new(answer.is_some()),)));
            self.page_dialog(web_view, Dialog::Confirm, message, reply);
        }

        #[cfg(target_os = "ios")]
        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt_panel(
            &self,
            web_view: &WKWebView,
            message: &NSString,
            initial: Option<&NSString>,
            _frame: &AnyObject,
            completion: &Block<dyn Fn(*mut NSString)>,
        ) {
            let completion = completion.copy();
            let reply = Reply::new(move |text| {
                completion.call((text.map_or(std::ptr::null_mut(), |text| {
                    std::ptr::from_ref(text).cast_mut()
                }),));
            });
            self.page_dialog(web_view, Dialog::Prompt(initial), message, reply);
        }
    }
);

impl RuneWebViewDelegate {
    pub(super) fn new(inner: Weak<RefCell<Inner>>, mtm: MainThreadMarker) -> Retained<Self> {
        Self::with_role(inner, mtm, Default::default())
    }

    #[cfg(target_os = "macos")]
    fn popup_window(&self) -> Option<Retained<NSWindow>> {
        self.ivars().popup.as_ref()?.load()
    }

    pub(super) fn with_role(
        inner: Weak<RefCell<Inner>>,
        mtm: MainThreadMarker,
        #[cfg(target_os = "ios")] is_popup: bool,
        #[cfg(target_os = "macos")] popup: Option<&NSWindow>,
    ) -> Retained<Self> {
        let alloc = mtm.alloc::<Self>().set_ivars(DelegateIvars {
            inner,
            #[cfg(target_os = "ios")]
            is_popup,
            #[cfg(target_os = "macos")]
            popup: popup.map(objc2::rc::Weak::new),
        });
        // SAFETY: `NSObject::init` on a freshly allocated subclass instance on the main thread.
        unsafe { msg_send![super(alloc), init] }
    }

    #[cfg(target_os = "ios")]
    fn page_dialog(
        &self,
        web_view: &WKWebView,
        kind: Dialog,
        message: &NSString,
        reply: std::rc::Rc<Reply>,
    ) {
        let Some(inner) = self.ivars().inner.upgrade() else {
            return;
        };
        let asks = inner
            .try_borrow()
            .is_ok_and(|g| !g.disposed && !g.restricted && g.kind != ViewKind::OfflineHtml);
        if asks {
            let title = webview_url_string(web_view)
                .as_deref()
                .and_then(extract_origin)
                .unwrap_or_default();
            let alert = super::ios::present_dialog(kind, &title, message, reply);
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.dialog = alert.as_ref().map(objc2::rc::Weak::from_retained);
            }
        }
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
