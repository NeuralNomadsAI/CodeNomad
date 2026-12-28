//! UIKit side of the iOS view: the window that holds it, a popup's sheet, and the page's
//! JavaScript dialogs.
//! Rune gives no window handle on iOS, so both are found through `UIApplication`, as the
//! Android host attaches through its activity.
use super::{PlatformWebView, WKWebView};
use crate::{Bounds, ViewKind, WebViewError};
use block2::{Block, RcBlock};
use objc2::{
    msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyClass, AnyObject},
    sel,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{NSString, ns_string};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// `OK` and `Cancel` in the application's language, set by the app before a page can ask.
#[derive(Clone, Copy)]
struct Labels {
    ok: &'static str,
    cancel: &'static str,
}

thread_local! {
    static LABELS: Cell<Labels> = const { Cell::new(Labels { ok: "OK", cancel: "Cancel" }) };
}

pub(crate) fn set_dialog_labels(ok: &'static str, cancel: &'static str) {
    LABELS.set(Labels { ok, cancel });
}

fn elements(array: &AnyObject) -> impl Iterator<Item = Retained<AnyObject>> {
    // SAFETY: `array` is a live `NSArray`, read on the main thread within its bounds.
    let count: usize = unsafe { msg_send![array, count] };
    (0..count).map(move |index| unsafe { msg_send![array, objectAtIndex: index] })
}

fn contains_view(parent: &AnyObject, view: &AnyObject) -> bool {
    // SAFETY: both are live UIViews on the main thread.
    unsafe { msg_send![view, isDescendantOfView: parent] }
}

fn rune_root(window: &AnyObject) -> Option<Retained<AnyObject>> {
    let rune = AnyClass::get(c"RuneView")?;
    // SAFETY: the preview only passes a live UIWindow on the main thread.
    unsafe {
        let controller: Option<Retained<AnyObject>> = msg_send![window, rootViewController];
        let view: Option<Retained<AnyObject>> = msg_send![&*controller?, view];
        let view = view?;
        let is_rune: bool = msg_send![&*view, isKindOfClass: rune];
        is_rune.then_some(view)
    }
}

/// The window showing Rune and Rune's root view.
fn rune_window() -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    find_window(true).or_else(|| find_window(false))
}

fn find_window(placing: bool) -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    let application = AnyClass::get(c"UIApplication")?;
    let window_scene = AnyClass::get(c"UIWindowScene")?;
    // SAFETY: documented UIKit getters, only called from the main thread that owns the preview.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![application, sharedApplication];
        let scenes: Retained<AnyObject> = msg_send![&*app?, connectedScenes];
        let scenes: Retained<AnyObject> = msg_send![&*scenes, allObjects];
        for scene in elements(&scenes) {
            let windowed: bool = msg_send![&*scene, isKindOfClass: window_scene];
            if !windowed {
                continue;
            }
            let windows: Retained<AnyObject> = msg_send![&*scene, windows];
            for window in elements(&windows) {
                if let Some(view) = rune_root(&window)
                    && (!placing || contains_view(&window, &view))
                {
                    return Some((window, view));
                }
            }
        }
    }
    None
}

// A full-screen controller can temporarily remove its presenting view.
// The window still owns the guest; insertion waits until the root is back.
pub(super) fn parent() -> Option<objc2::rc::Weak<AnyObject>> {
    rune_window().map(|(window, _)| objc2::rc::Weak::from_retained(&window))
}

impl PlatformWebView {
    /// WebKit keeps running while the view has a window, even with `isHidden`.
    /// Use a separate, never shown window so the app keeps its keyboard and
    /// WebKit snapshots the document instead of a transparent layer.
    pub(crate) fn set_hidden_rendering(&self, active: bool) -> Result<(), WebViewError> {
        let Some(view) = &self.webview else {
            return Ok(());
        };
        if self.popup_sheet.is_some()
            || !self.inner.try_borrow().is_ok_and(|state| {
                !state.disposed
                    && state.kind == ViewKind::WebPreview
                    && state.last_visible == Some(false)
            })
        {
            return Ok(());
        }
        if self.drawing.borrow().is_some() {
            if !active {
                self.stop_drawing(view);
            }
            return Ok(());
        }
        if let Some(owner) = view.window() {
            self.parked_parent
                .replace(Some(objc2::rc::Weak::from_retained(&owner)));
        }
        if active {
            let owner = self.parked_parent.borrow().as_ref().and_then(|p| p.load());
            let drawing = owner.as_deref().and_then(drawing_window).or_else(|| {
                // The scene may have replaced its window while the tab was parked.
                let (owner, _) = rune_window()?;
                let window = drawing_window(&owner)?;
                self.parked_parent
                    .replace(Some(objc2::rc::Weak::from_retained(&owner)));
                Some(window)
            });
            // Between scenes the detached view can still supply a software
            // snapshot. The bridge retries placement while frames are needed.
            if let Some(window) = drawing {
                // WebKit uses the keyboard's position for fixed elements and
                // the window's intersection with the view to reveal a field.
                // Keep the full viewport inside the window, at its top edge.
                // SAFETY: both UIViews and the layout guide belong to this thread.
                let (frame, safe): (CGRect, CGRect) = unsafe {
                    let guide: Retained<AnyObject> = msg_send![&*window, safeAreaLayoutGuide];
                    (msg_send![&**view, frame], msg_send![&*guide, layoutFrame])
                };
                let origin = CGPoint::new(frame.origin.x, safe.origin.y.min(frame.origin.y));
                view.setFrame(CGRect::new(origin, frame.size));
                // Let UIKit move the view directly, without parking it mid-command.
                // SAFETY: main-thread UIView and a UIWindow in its original scene.
                let _: () = unsafe { msg_send![&*window, addSubview: &**view] };
                self.drawing.replace(Some((window, frame)));
                return Ok(());
            }
        }
        view.removeFromSuperview();
        Ok(())
    }

    pub(super) fn stop_drawing(&self, view: &WKWebView) {
        if let Some((window, frame)) = self.drawing.take() {
            if view.window().is_some_and(|w| std::ptr::eq(&*w, &*window)) {
                view.removeFromSuperview();
            }
            view.setFrame(frame);
            // SAFETY: release this private window's association with the scene.
            let _: () = unsafe { msg_send![&*window, setWindowScene: None::<&AnyObject>] };
        }
    }
}

fn drawing_window(owner: &AnyObject) -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"UIWindow")?;
    // SAFETY: the owner is the preview's live UIWindow, on the UIKit thread.
    unsafe {
        let scene: Option<Retained<AnyObject>> = msg_send![owner, windowScene];
        let scene = scene?;
        let window: Allocated<AnyObject> = msg_send![class, alloc];
        let window: Retained<AnyObject> = msg_send![window, initWithWindowScene: &*scene];
        let _: () = msg_send![&*window, setHidden: true];
        let _: () = msg_send![&*window, setUserInteractionEnabled: false];
        let _: () = msg_send![&*window, setAccessibilityElementsHidden: true];
        Some(window)
    }
}

fn attached_root(
    window: Retained<AnyObject>,
) -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    let root = rune_root(&window)?;
    contains_view(&window, &root).then_some((window, root))
}

/// Use the same live root for placement and coordinate conversion.
fn placement(
    host: &PlatformWebView,
    view: &WKWebView,
) -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    if let Some(pair) = view.window().and_then(attached_root) {
        return Some(pair);
    }
    let owner = host.parked_parent.borrow().as_ref().and_then(|p| p.load());
    let (window, root) = owner
        .and_then(attached_root)
        .or_else(|| find_window(true))?;
    // SAFETY: the window's direct child containing the root is below modal sheets.
    let children: Retained<AnyObject> = unsafe { msg_send![&*window, subviews] };
    let anchor = elements(&children).find(|child| contains_view(child, &root))?;
    let _: () = unsafe { msg_send![&*window, insertSubview: view, aboveSubview: &*anchor] };
    // Keep the drawing window while a sheet prevents reattachment.
    host.stop_drawing(view);
    Some((window, root))
}

/// The controller on screen, which can present another.
fn top_controller() -> Option<Retained<AnyObject>> {
    let (window, _) = rune_window()?;
    // SAFETY: documented UIKit getters on the main thread.
    let mut top: Option<Retained<AnyObject>> = unsafe { msg_send![&*window, rootViewController] };
    while let Some(current) = &top {
        let next: Option<Retained<AnyObject>> =
            unsafe { msg_send![&**current, presentedViewController] };
        match next {
            Some(next) => top = Some(next),
            None => break,
        }
    }
    top
}

/// The size a popup's view starts at, before its sheet lays it out.
pub(super) fn window_bounds() -> Option<CGRect> {
    let (window, _) = rune_window()?;
    // SAFETY: a live main-thread window.
    Some(unsafe { msg_send![&*window, bounds] })
}

/// Prepare the child and its origin bar even when the opener is behind another tab.
pub(super) fn popup_sheet(
    view: &WKWebView,
    target: &AnyObject,
    previous: Option<Retained<AnyObject>>,
) -> Option<Retained<AnyObject>> {
    let controllers = AnyClass::get(c"UIViewController")?;
    let navigations = AnyClass::get(c"UINavigationController")?;
    let appearances = AnyClass::get(c"UINavigationBarAppearance")?;
    let buttons = AnyClass::get(c"UIBarButtonItem")?;
    let arrays = AnyClass::get(c"NSArray")?;
    // SAFETY: documented UIKit calls on the main thread; a bar button keeps its target weakly.
    unsafe {
        let controller: Retained<AnyObject> = msg_send![controllers, new];
        let _: () = msg_send![&*controller, setView: view];
        let bar: Retained<AnyObject> = msg_send![&*controller, navigationItem];
        // An opaque bar at the top of the page too, so the origin stays readable.
        let appearance: Retained<AnyObject> = msg_send![appearances, new];
        let _: () = msg_send![&*bar, setScrollEdgeAppearance: &*appearance];
        let close: Allocated<AnyObject> = msg_send![buttons, alloc];
        // `UIBarButtonSystemItemClose`, which UIKit names itself.
        let close: Retained<AnyObject> = msg_send![
            close,
            initWithBarButtonSystemItem: 24isize,
            target: target,
            action: sel!(closePopup:),
        ];
        let _: () = msg_send![&*bar, setLeftBarButtonItem: &*close];
        if let Some(sheet) = previous {
            let stack: Retained<AnyObject> = msg_send![arrays, arrayWithObject: &*controller];
            let _: () = msg_send![&*sheet, setViewControllers: &*stack, animated: false];
            return Some(sheet);
        }
        let sheet: Allocated<AnyObject> = msg_send![navigations, alloc];
        let sheet: Retained<AnyObject> = msg_send![sheet, initWithRootViewController: &*controller];
        // `UIModalPresentationOverFullScreen` leaves Rune's view, and the preview above it, in
        // place; it has no swipe to dismiss.
        let _: () = msg_send![&*sheet, setModalPresentationStyle: 5isize];
        Some(sheet)
    }
}

pub(super) fn presented(sheet: &AnyObject) -> bool {
    // SAFETY: this is a live UIKit controller on its main thread.
    let current: Option<Retained<AnyObject>> =
        unsafe { msg_send![sheet, presentingViewController] };
    current.is_some()
}

/// A controller under another modal or in a transition cannot safely present
/// a child or replace the sign-in form the person is using.
pub(super) fn can_replace(controller: &AnyObject) -> bool {
    // SAFETY: the controller and its scene are queried on the main thread.
    unsafe {
        let view: Option<Retained<AnyObject>> = msg_send![controller, viewIfLoaded];
        let Some(view) = view else { return false };
        let window: Option<Retained<AnyObject>> = msg_send![&*view, window];
        let Some(window) = window else { return false };
        let scene: Option<Retained<AnyObject>> = msg_send![&*window, windowScene];
        let Some(scene) = scene else { return false };
        let active: isize = msg_send![&*scene, activationState];
        let modal: Option<Retained<AnyObject>> = msg_send![controller, presentedViewController];
        let transition: Option<Retained<AnyObject>> = msg_send![controller, transitionCoordinator];
        active == 0 && modal.is_none() && transition.is_none()
    }
}

pub(super) fn present_popup(sheet: &AnyObject) {
    // SAFETY: the preview owns this navigation controller on the UIKit thread.
    unsafe {
        if presented(sheet) {
            return;
        }
        // The active tab will try again once the current modal has gone away.
        let Some((window, _)) = find_window(true) else {
            return;
        };
        let root: Option<Retained<AnyObject>> = msg_send![&*window, rootViewController];
        let Some(root) = root else { return };
        if !can_replace(&root) {
            return;
        }
        // A page may close its window at once, which a running transition ignores.
        let _: () = msg_send![
            &*root,
            presentViewController: sheet,
            animated: false,
            completion: None::<&Block<dyn Fn()>>,
        ];
    }
}

/// Names the popup whose view is `view`, the root view of its controller.
pub(super) fn set_popup_title(view: &WKWebView, title: &str) {
    let title = NSString::from_str(title);
    // SAFETY: a controller's root view answers to it next; both live on the main thread.
    unsafe {
        let controller: Option<Retained<AnyObject>> = msg_send![view, nextResponder];
        if let Some(controller) = controller {
            let _: () = msg_send![&*controller, setTitle: &*title];
        }
    }
}

/// Takes a popup's sheet off screen, with anything presented above it.
pub(super) fn dismiss_sheet(sheet: &AnyObject) {
    // SAFETY: a live controller on the main thread.
    let presenting: Option<Retained<AnyObject>> =
        unsafe { msg_send![sheet, presentingViewController] };
    if let Some(presenting) = presenting {
        dismiss(&presenting);
    }
}

/// Window coordinates of physical `bounds` measured from the top left of Rune's view.
pub(super) fn frame_for_bounds(
    host: &PlatformWebView,
    view: &WKWebView,
    bounds: Bounds,
    scale: f64,
) -> Option<CGRect> {
    let (window, rune) = placement(host, view)?;
    let rect = CGRect::new(
        CGPoint::new(f64::from(bounds.x) / scale, f64::from(bounds.y) / scale),
        CGSize::new(
            (f64::from(bounds.width) / scale).max(1.0),
            (f64::from(bounds.height) / scale).max(1.0),
        ),
    );
    // SAFETY: both are live main-thread views of the same window.
    Some(unsafe { msg_send![&*window, convertRect: rect, fromView: &*rune] })
}

pub(super) enum Dialog<'a> {
    Alert,
    Confirm,
    Prompt(Option<&'a NSString>),
}

/// One page dialog's completion handler. WebKit raises unless it runs exactly once, so a dialog
/// that goes away unanswered, or never appears, answers as cancelled when this drops.
pub(super) struct Reply(RefCell<Option<Box<dyn FnOnce(Option<&NSString>)>>>);

impl Reply {
    /// `done` receives `None` for cancel, the typed text for a prompt, or an empty string.
    pub(super) fn new(done: impl FnOnce(Option<&NSString>) + 'static) -> Rc<Self> {
        Rc::new(Self(RefCell::new(Some(Box::new(done)))))
    }

    fn answer(&self, value: Option<&NSString>) {
        let done = self.0.borrow_mut().take();
        if let Some(done) = done {
            done(value);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.answer(None);
    }
}

/// Takes a dialog off screen with its view; once released, its reply answers as cancelled.
/// On the controller presenting a popup's sheet, takes the sheet off instead.
pub(super) fn dismiss(controller: &AnyObject) {
    // SAFETY: a live controller on the main thread; a dismissed one ignores this.
    let _: () = unsafe {
        msg_send![
            controller,
            dismissViewControllerAnimated: false,
            completion: None::<&Block<dyn Fn()>>,
        ]
    };
}

/// Returns the alert it built.
pub(super) fn present_dialog(
    kind: Dialog,
    title: &str,
    message: &NSString,
    reply: Rc<Reply>,
) -> Option<Retained<AnyObject>> {
    let alerts = AnyClass::get(c"UIAlertController")?;
    let actions = AnyClass::get(c"UIAlertAction")?;
    let labels = LABELS.get();
    // SAFETY: documented UIKit calls on the main thread. UIKit copies the handler blocks, and no
    // block holds the alert, so it is released once dismissed.
    unsafe {
        let title = NSString::from_str(title);
        let alert: Retained<AnyObject> = msg_send![
            alerts,
            alertControllerWithTitle: &*title,
            message: message,
            preferredStyle: 1isize,
        ];
        let field: Option<Retained<AnyObject>> = if let Dialog::Prompt(initial) = &kind {
            let _: () = msg_send![
                &*alert,
                addTextFieldWithConfigurationHandler: None::<&Block<dyn Fn(*mut AnyObject)>>,
            ];
            let fields: Option<Retained<AnyObject>> = msg_send![&*alert, textFields];
            let field = fields.as_deref().and_then(|fields| elements(fields).next());
            if let Some(field) = &field {
                let _: () = msg_send![&**field, setText: *initial];
            }
            field
        } else {
            None
        };
        let add = |label: &str, style: isize, handler: &Block<dyn Fn(*mut AnyObject)>| {
            let label = NSString::from_str(label);
            let action: Retained<AnyObject> = msg_send![
                actions,
                actionWithTitle: &*label,
                style: style,
                handler: handler,
            ];
            let _: () = msg_send![&*alert, addAction: &*action];
        };
        if !matches!(kind, Dialog::Alert) {
            let reply = reply.clone();
            let cancel = RcBlock::new(move |_: *mut AnyObject| reply.answer(None));
            add(labels.cancel, 1, &cancel);
        }
        let accept = RcBlock::new(move |_: *mut AnyObject| {
            let text = field
                .as_ref()
                .and_then(|field| -> Option<Retained<NSString>> { msg_send![&**field, text] });
            reply.answer(Some(text.as_deref().unwrap_or(ns_string!(""))));
        });
        add(labels.ok, 0, &accept);

        if let Some(top) = top_controller() {
            let _: () = msg_send![
                &*top,
                presentViewController: &*alert,
                animated: true,
                completion: None::<&Block<dyn Fn()>>,
            ];
        }
        Some(alert)
    }
}
