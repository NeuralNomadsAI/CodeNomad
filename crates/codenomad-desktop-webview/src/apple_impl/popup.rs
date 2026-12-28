//! AppKit floating host windows for macOS `WKWebView` site popups and agent child views.
use super::{
    Inner, PlatformWebView,
    delegate::RuneWebViewDelegate,
    support::{ObservedLocation, load_url_on_webview},
};
use crate::{ViewKind, Wake, WebViewError, WebViewEvent, extract_origin};
use objc2::{DefinedClass, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSString, ns_string};
use objc2_web_kit::{
    WKContentWorld, WKNavigationAction, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWindowFeatures,
};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

const MAX_QUEUED_POPUPS: usize = 8;
const DEFAULT_AGENT_SIZE: (f64, f64) = (960.0, 720.0);

fn build_popup_view(
    mtm: MainThreadMarker,
    configuration: &WKWebViewConfiguration,
    size: CGSize,
    origin: Option<String>,
    relay_prefix: Option<String>,
    logical_origin: Option<String>,
    wake: Wake,
) -> (PlatformWebView, Retained<WKWebView>) {
    let frame = CGRect::new(CGPoint::new(0.0, 0.0), size);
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
        last_visible: Some(false),
        events: VecDeque::new(),
        relay_prefix,
        logical_origin,
        popups: Vec::new(),
        file_panel: None,
        agent_activation: Rc::default(),
        wake,
    }));
    let (window, child, delegate) = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            frame,
            NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        let delegate = RuneWebViewDelegate::with_role(Rc::downgrade(&state), mtm, Some(&window));
        let child = WKWebView::initWithFrame_configuration(mtm.alloc(), frame, configuration);
        child.setHidden(true);
        child.setAllowsBackForwardNavigationGestures(false);
        child.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        child.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        (window, child, delegate)
    };
    window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    window.center();
    if let Ok(mut guard) = state.try_borrow_mut() {
        guard.push_event(WebViewEvent::Ready);
    }
    // The agent drives popups too: each is a tab of its own.
    let input_monitor =
        super::file_panel::InputMonitor::new(&child, state.borrow().agent_activation.clone());
    let host = PlatformWebView {
        input_monitor,
        mobile: None,
        history: RefCell::default(),
        observed_location: ObservedLocation::default(),
        inner: state,
        webview: Some(child.clone()),
        _delegate: Some(delegate),
        popup_window: Some(window),
        drawing: RefCell::default(),
        parked_parent: RefCell::default(),
    };
    (host, child)
}

pub(super) fn open_agent_popup(
    parent: &PlatformWebView,
    url: &str,
    focus: bool,
) -> Result<PlatformWebView, WebViewError> {
    let mtm = MainThreadMarker::new().ok_or(WebViewError::RuntimeInitFailed)?;
    let (wake, relay_prefix, logical_origin) = parent
        .inner
        .try_borrow()
        .ok()
        .filter(|g| !g.disposed && g.site_popups())
        .map(|g| {
            (
                g.wake.clone(),
                g.relay_prefix.clone(),
                g.logical_origin.clone(),
            )
        })
        .ok_or(WebViewError::RuntimeInitFailed)?;
    let parent_view = parent
        .webview
        .as_ref()
        .ok_or(WebViewError::RuntimeInitFailed)?;
    // SAFETY: `parent_view` is a live main-thread `WKWebView`.
    let store = unsafe { parent_view.configuration().websiteDataStore() };
    let wk_config = unsafe { WKWebViewConfiguration::new(mtm) };
    unsafe {
        wk_config.setWebsiteDataStore(&store);
        let controller = wk_config.userContentController();
        let world = WKContentWorld::worldWithName(ns_string!("codenomad-browser"), mtm);
        let history_script =
            WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                mtm.alloc::<WKUserScript>(),
                &NSString::from_str(crate::webkit_history::SCRIPT),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
                &world,
            );
        controller.addUserScript(&history_script);
        let tab_script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            mtm.alloc(),
            &NSString::from_str(include_str!("../page_js/tab.js")),
            WKUserScriptInjectionTime::AtDocumentStart,
            true,
        );
        controller.addUserScript(&tab_script);
        #[allow(deprecated)]
        wk_config
            .preferences()
            .setJavaScriptCanOpenWindowsAutomatically(false);
    }
    let size = CGSize::new(DEFAULT_AGENT_SIZE.0, DEFAULT_AGENT_SIZE.1);
    let (mut host, child) = build_popup_view(
        mtm,
        &wk_config,
        size,
        extract_origin(url),
        relay_prefix,
        logical_origin,
        wake,
    );
    host.show_popup(focus);
    if let Err(err) = load_url_on_webview(&child, url) {
        host.close();
        return Err(err);
    }
    Ok(host)
}

impl RuneWebViewDelegate {
    pub(super) fn handle_new_window(
        &self,
        web_view: &WKWebView,
        configuration: &WKWebViewConfiguration,
        action: &WKNavigationAction,
        features: &WKWindowFeatures,
    ) -> Option<Retained<WKWebView>> {
        let inner = self.ivars().inner.upgrade()?;
        // `window.open("")` carries no address yet.
        let uri = unsafe { action.request().URL() }
            .and_then(|u| u.absoluteString())
            .map(|s| s.to_string())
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
        let relay_prefix = state.relay_prefix.clone();
        let logical_origin = state.logical_origin.clone();
        let wake = state.wake.clone();
        let visible = state.last_visible == Some(true);
        let queue_full = state.popups.len() >= MAX_QUEUED_POPUPS;
        drop(state);
        if !site_popups {
            if !uri.is_empty() {
                let _ = load_url_on_webview(web_view, &uri);
            }
            return None;
        }
        if queue_full {
            return None;
        }
        let (width, height) = unsafe { (features.width(), features.height()) };
        let mtm = MainThreadMarker::new()?;
        let size = CGSize::new(
            width.map_or(600.0, |w| w.doubleValue().clamp(240.0, 1600.0)),
            height.map_or(800.0, |h| h.doubleValue().clamp(160.0, 1200.0)),
        );
        // WebKit binds window.opener only when we return a fresh view with its supplied configuration.
        let (host, child) = build_popup_view(
            mtm,
            configuration,
            size,
            origin,
            relay_prefix,
            logical_origin,
            wake.clone(),
        );
        let mut pending = Some(host);
        let pushed = inner.try_borrow_mut().is_ok_and(|mut state| {
            if !state.disposed && state.popups.len() < MAX_QUEUED_POPUPS {
                if let Some(host) = pending.take() {
                    state.popups.push((host, visible));
                    return true;
                }
            }
            false
        });
        drop(pending);
        if !pushed {
            return None;
        }
        wake();
        Some(child)
    }
}
