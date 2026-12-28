//! `WKWebView` page automation operations, snapshots, scripts, title, and diagnostics.
use super::{PlatformWebView, WKWebView};
use crate::{PageOp, ViewKind, WebViewError};
use block2::RcBlock;
use objc2::{
    MainThreadOnly,
    rc::{Retained, Weak},
    runtime::AnyObject,
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage as Image};
#[cfg(target_os = "macos")]
use objc2_foundation::NSDictionary;
use objc2_foundation::{
    MainThreadMarker, NSData, NSDataBase64EncodingOptions, NSError, NSString, ns_string,
};
use objc2_web_kit::{WKContentWorld, WKSnapshotConfiguration};
use std::cell::RefCell;

/// A `UIImage`: `objc2-ui-kit` is not a dependency.
#[cfg(target_os = "ios")]
type Image = AnyObject;

#[cfg(target_os = "ios")]
#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIImagePNGRepresentation(image: *const AnyObject) -> *mut NSData;
}

#[cfg(target_os = "macos")]
fn png(image: &Image) -> Option<Retained<NSData>> {
    // WebKit can return a representation AppKit's PNG encoder cannot use directly.
    let tiff = image.TIFFRepresentation()?;
    let bitmap = NSBitmapImageRep::imageRepWithData(&tiff)?;
    // SAFETY: an empty property dictionary selects the default PNG encoder options.
    unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
}

#[cfg(target_os = "ios")]
fn png(image: &Image) -> Option<Retained<NSData>> {
    // SAFETY: `image` is a live `UIImage`; the function returns autoreleased data or nil.
    unsafe { Retained::retain_autoreleased(UIImagePNGRepresentation(image)) }
}

fn screenshot(image: &Image) -> Option<String> {
    let data = png(image)?.base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty());
    Some(format!(r#"{{"data":"{data}"}}"#))
}

/// WebKit's software snapshot can precede even the first animation frame.
/// Still take the snapshot if the OS suspends the frame clock.
fn snapshot_after_frame(
    owner: &PlatformWebView,
    view: &Retained<WKWebView>,
    config: Option<Retained<WKSnapshotConfiguration>>,
    capture: RcBlock<dyn Fn(*mut Image, *mut NSError)>,
) {
    let owner = std::rc::Rc::downgrade(&owner.inner);
    let target = Weak::from_retained(view);
    #[cfg(target_os = "macos")]
    let panel = view.window().map(|w| Weak::from_retained(&w));
    let ready = RcBlock::new(move |_: *mut AnyObject, _: *mut NSError| {
        // A visible iOS page may have moved into its drawing window in the
        // meantime. The bridge checks registration and revision on reply.
        // WebKit can retain the native view after its host has closed.
        let view = target.load().filter(|_| {
            owner
                .upgrade()
                .is_some_and(|s| s.try_borrow().is_ok_and(|s| !s.disposed))
        });
        #[cfg(target_os = "macos")]
        let view = view.filter(|view| {
            panel
                .as_ref()
                .and_then(Weak::load)
                .is_some_and(|p| view.window().is_some_and(|w| std::ptr::eq(&*w, &*p)))
        });
        if let Some(view) = view {
            // SAFETY: main-thread view. The default rect is the guest's own bounds.
            unsafe {
                view.takeSnapshotWithConfiguration_completionHandler(config.as_deref(), &capture)
            };
        } else {
            capture.call((std::ptr::null_mut(), std::ptr::null_mut()));
        }
    });
    // SAFETY: fixed program isolated from the site, without arguments or page data.
    unsafe {
        view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            ns_string!(
                "return new Promise(done => {
                    const id = requestAnimationFrame(() => { clearTimeout(timer); done() })
                    const timer = setTimeout(() => { cancelAnimationFrame(id); done() }, 500)
                })"
            ),
            None,
            None,
            &WKContentWorld::defaultClientWorld(view.mtm()),
            Some(&ready),
        )
    };
}

impl PlatformWebView {
    pub(crate) fn page_op(
        &self,
        op: PageOp,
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
        #[cfg(target_os = "macos")]
        let activation = state.agent_activation.clone();
        drop(state);
        let view = self
            .webview
            .as_ref()
            .ok_or(WebViewError::RuntimeInitFailed)?;
        let input = matches!(
            op,
            PageOp::Pointer(_) | PageOp::Wheel(_) | PageOp::Call { .. } | PageOp::InsertText { .. }
        );
        if input {
            op.validate()?;
        }
        if matches!(op, PageOp::Screenshot) {
            #[cfg(target_os = "ios")]
            // Wait for the page's frame, not the current window's presentation:
            // the person can switch tabs before WebKit delivers the image.
            // SAFETY: `mtm` proves main-thread access.
            let config = Some(unsafe {
                let config = WKSnapshotConfiguration::new(mtm);
                config.setAfterScreenUpdates(false);
                config
            });
            #[cfg(target_os = "macos")]
            let config = None;
            let callback = RefCell::new(Some(callback));
            let capture = RcBlock::new(move |image: *mut Image, error: *mut NSError| {
                let Some(callback) = callback.borrow_mut().take() else {
                    return;
                };
                // SAFETY: WebKit keeps the image alive throughout the completion block.
                let result = unsafe { image.as_ref() }
                    .filter(|_| error.is_null())
                    .and_then(screenshot);
                callback(result.ok_or(WebViewError::RuntimeInitFailed));
            });
            #[cfg(target_os = "ios")]
            let wait_for_frame = view.window().is_some();
            #[cfg(target_os = "macos")]
            let wait_for_frame = self.drawing.borrow().is_some();
            if wait_for_frame {
                snapshot_after_frame(self, view, config, capture);
                return Ok(());
            }
            // SAFETY: main-thread WKWebView. The default rect is the guest's own bounds.
            unsafe {
                view.takeSnapshotWithConfiguration_completionHandler(config.as_deref(), &capture)
            };
            return Ok(());
        }
        // A label or a click handler can focus a field only on mouse-up.
        #[cfg(target_os = "macos")]
        let callback = if input && self.drawing.borrow().is_none() {
            self.park_for_input(view);
            crate::webkit_pointer::keep_keyboard(view, callback)
        } else {
            callback
        };
        #[cfg(target_os = "macos")]
        let op = {
            // Already validated above: every activating step is a pointer or a call.
            let armed = crate::webkit_pointer::activates(&op) && !activation.replace(true);
            crate::webkit_pointer::dispatch(view, op).inspect_err(|_| {
                if armed {
                    activation.set(false);
                }
            })?
        };
        let (script, callback) = if let PageOp::History { capture } = op {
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
        let world = unsafe { WKContentWorld::worldWithName(ns_string!("codenomad-browser"), mtm) };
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
        let world = unsafe { WKContentWorld::worldWithName(ns_string!("codenomad-browser"), mtm) };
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

    #[cfg(target_os = "macos")]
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
}
