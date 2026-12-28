//! AppKit stops frame callbacks for a detached view. Keeping it in the user's
//! window instead lets a page take the keyboard, even outside the window's clip.
use super::{PlatformWebView, ViewKind, WKWebView, WebViewError};
use block2::RcBlock;
use objc2::{
    MainThreadOnly,
    rc::{Retained, Weak},
    runtime::AnyObject,
};
use objc2_app_kit::{
    NSAccessibility, NSBackingStoreType, NSImage, NSPanel, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior as Behavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSArray, NSError, ns_string};
use objc2_web_kit::WKContentWorld;

pub(super) struct Panel {
    window: Retained<NSPanel>,
    origin: CGPoint,
}

/// AppKit's software snapshot can precede even the first animation frame.
/// Still take the snapshot if the OS suspends the frame clock.
pub(super) fn snapshot_after_frame(
    view: &Retained<WKWebView>,
    capture: RcBlock<dyn Fn(*mut NSImage, *mut NSError)>,
) {
    let target = Weak::from_retained(view);
    let panel = view.window().map(|w| Weak::from_retained(&w));
    let ready = RcBlock::new(move |_: *mut AnyObject, _: *mut NSError| {
        // A document without script support can still supply an image. The
        // panel must be the same and the bridge rechecks the document on reply.
        if let Some(view) = target.load()
            && let Some(panel) = panel.as_ref().and_then(Weak::load)
            && view.window().as_deref() == Some(&*panel)
        {
            // SAFETY: main-thread view. The default rect is the guest's own bounds.
            unsafe { view.takeSnapshotWithConfiguration_completionHandler(None, &capture) };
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
    pub(crate) fn set_hidden_rendering(&self, active: bool) -> Result<(), WebViewError> {
        let Some(view) = &self.webview else {
            return Ok(());
        };
        if !active {
            self.stop_drawing(view);
            return Ok(());
        }
        if self.drawing.borrow().is_some()
            || !view.isHidden()
            || !self
                .inner
                .try_borrow()
                .is_ok_and(|state| !state.disposed && state.kind == ViewKind::WebPreview)
        {
            return Ok(());
        }

        // WebKit needs an unoccluded window. A transparent, nonactivating
        // one-point panel runs the clock with the entire guest outside it.
        let window = NSPanel::initWithContentRect_styleMask_backing_defer(
            view.mtm().alloc(),
            CGRect::new(CGPoint::new(0., 0.), CGSize::new(1., 1.)),
            NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: the retained panel stays owned by this host through close.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setAlphaValue(0.);
        window.setAnimationBehavior(NSWindowAnimationBehavior::None);
        window.setAccessibilityElement(false);
        // Otherwise AppKit lists the hidden page itself among the user's windows.
        // SAFETY: the empty array contains no objects with a mismatched class.
        unsafe { window.setAccessibilityChildren(Some(&NSArray::new())) };
        window.setOpaque(false);
        window.setHasShadow(false);
        window.setIgnoresMouseEvents(true);
        // A palette can move to the front mid-gesture. Stay one level above
        // floating windows so it cannot occlude WebKit's one-point panel.
        window.setLevel(objc2_app_kit::NSFloatingWindowLevel + 1);
        window.setHidesOnDeactivate(false);
        window.setExcludedFromWindowsMenu(true);
        window.setCollectionBehavior(
            Behavior::Transient | Behavior::IgnoresCycle | Behavior::FullScreenAuxiliary,
        );
        let parent = window
            .contentView()
            .ok_or(WebViewError::InvalidWindowHandle)?;
        window.center();
        // Order the empty panel first or AppKit focuses the page's first field.
        // Keep it unoccluded even while another application owns the keyboard.
        window.orderFrontRegardless();
        self.park_for_input(view);
        let frame = view.frame();
        view.setFrameOrigin(CGPoint::new(-frame.size.width - 1., 0.));
        parent.addSubview(view);
        view.setHidden(false);
        self.drawing.replace(Some(Panel {
            window,
            origin: frame.origin,
        }));
        Ok(())
    }

    pub(super) fn stop_drawing(&self, view: &WKWebView) {
        if let Some(panel) = self.drawing.take() {
            view.setHidden(true);
            view.removeFromSuperview();
            view.setFrameOrigin(panel.origin);
            panel.window.close();
        }
    }
}
