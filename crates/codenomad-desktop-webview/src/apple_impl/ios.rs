//! UIKit side of the iOS view: the window that holds it, and the page's JavaScript dialogs.
//! Rune gives no window handle on iOS, so both are found through `UIApplication`, as the
//! Android host attaches through its activity.
use super::WKWebView;
use crate::Bounds;
use block2::{Block, RcBlock};
use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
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

/// The window showing Rune and Rune's root view.
fn rune_window() -> Option<(Retained<AnyObject>, Retained<AnyObject>)> {
    let rune = AnyClass::get(c"RuneView")?;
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
                let controller: Option<Retained<AnyObject>> =
                    msg_send![&*window, rootViewController];
                let Some(controller) = controller else {
                    continue;
                };
                let view: Option<Retained<AnyObject>> = msg_send![&*controller, view];
                if let Some(view) = view {
                    let is_rune: bool = msg_send![&*view, isKindOfClass: rune];
                    if is_rune {
                        return Some((window, view));
                    }
                }
            }
        }
    }
    None
}

/// Adds the view above Rune's, as a sibling: Rune's gestures and accessibility list stay apart.
pub(super) fn attach(view: &WKWebView) -> bool {
    let Some((window, _)) = rune_window() else {
        return false;
    };
    // SAFETY: both are live main-thread views; `WKWebView` is a `UIView`.
    let _: () = unsafe { msg_send![&*window, addSubview: view] };
    true
}

/// Window coordinates of physical `bounds` measured from the top left of Rune's view.
pub(super) fn frame_for_bounds(bounds: Bounds, scale: f64) -> Option<CGRect> {
    let (window, rune) = rune_window()?;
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
pub(super) fn dismiss(alert: &AnyObject) {
    // SAFETY: a live `UIAlertController` on the main thread; a dismissed one ignores this.
    let _: () = unsafe {
        msg_send![
            alert,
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
    let (window, _) = rune_window()?;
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

        let mut top: Option<Retained<AnyObject>> = msg_send![&*window, rootViewController];
        while let Some(current) = &top {
            let next: Option<Retained<AnyObject>> = msg_send![&**current, presentedViewController];
            match next {
                Some(next) => top = Some(next),
                None => break,
            }
        }
        if let Some(top) = top {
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
