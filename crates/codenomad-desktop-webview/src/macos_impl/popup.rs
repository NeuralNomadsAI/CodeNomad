//! AppKit popup windows opened from direct macOS `WKWebView` previews.
use super::{Inner, delegate::RuneWebViewDelegate, support::load_url_on_webview};
use crate::ViewKind;
use objc2::{DefinedClass, rc::Retained, runtime::ProtocolObject};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::MainThreadMarker;
use objc2_web_kit::{WKNavigationAction, WKWebView, WKWebViewConfiguration, WKWindowFeatures};
use std::{cell::RefCell, collections::VecDeque, rc::Rc};

pub(super) struct Popup {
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

impl RuneWebViewDelegate {
    pub(super) fn handle_new_window(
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
}
