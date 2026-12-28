//! The macOS chooser behind a page's file input: the person's own gesture, never an agent upload.
use super::{Inner, WKWebView, delegate::RuneWebViewDelegate};
use crate::ViewKind;
use block2::{Block, RcBlock};
use objc2::{DefinedClass, MainThreadOnly, class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSEvent, NSEventMask, NSEventType, NSModalResponse, NSModalResponseOK, NSOpenPanel, NSView,
};
use objc2_foundation::{MainThreadMarker, NSArray, NSURL};
use objc2_web_kit::WKOpenPanelParameters;
use std::{
    cell::{Cell, RefCell},
    ptr::{self, NonNull},
    rc::Rc,
};

/// Hands the chooser back to the person at their first click or key aimed at the view. Agent
/// steps call the view directly, so `NSApplication` never shows them to this monitor.
pub(super) struct InputMonitor(Retained<AnyObject>);

impl InputMonitor {
    pub(super) fn new(view: &WKWebView, agent: Rc<Cell<bool>>) -> Option<Self> {
        let mtm = view.mtm();
        let view = objc2::rc::Weak::new(view);
        let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit passes a live event to the handler.
            let input = unsafe { event.as_ref() };
            if agent.get() && view.load().is_some_and(|view| aims_at(&view, input, mtm)) {
                agent.set(false);
            }
            event.as_ptr()
        });
        let mask = NSEventMask::LeftMouseDown
            | NSEventMask::RightMouseDown
            | NSEventMask::OtherMouseDown
            | NSEventMask::KeyDown;
        // Sent by hand, like the sheet below.
        // SAFETY: the block matches `NSEvent *(^)(NSEvent *)` and returns the event it was given.
        let monitor: Option<Retained<AnyObject>> = unsafe {
            msg_send![
                class!(NSEvent),
                addLocalMonitorForEventsMatchingMask: mask,
                handler: &*handler
            ]
        };
        monitor.map(Self)
    }
}

impl Drop for InputMonitor {
    fn drop(&mut self) {
        // SAFETY: the token of a monitor added above, removed only here.
        unsafe { NSEvent::removeMonitor(&self.0) };
    }
}

/// A click inside the view, or a key while it holds the keyboard: typing elsewhere in the
/// window says nothing about the page.
fn aims_at(view: &WKWebView, event: &NSEvent, mtm: MainThreadMarker) -> bool {
    let Some(window) = view.window() else {
        return false;
    };
    if event.window(mtm).as_deref() != Some(&*window) {
        return false;
    }
    if event.r#type() == NSEventType::KeyDown {
        window.firstResponder().is_some_and(|responder| {
            responder
                .downcast_ref::<NSView>()
                .is_some_and(|v| v.isDescendantOf(view))
        })
    } else {
        !view.isHiddenOrHasHiddenAncestor()
            && view.mouse_inRect(
                view.convertPoint_fromView(event.locationInWindow(), None),
                view.bounds(),
            )
    }
}

/// WebKit raises an exception for a completion handler released unanswered: dropping this
/// cancels.
struct Reply(Cell<Option<RcBlock<dyn Fn(*mut NSArray<NSURL>)>>>);

impl Reply {
    fn send(&self, files: *mut NSArray<NSURL>) {
        if let Some(completion) = self.0.take() {
            completion.call((files,));
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.send(ptr::null_mut());
    }
}

/// Dismisses the view's open chooser, which then answers as cancelled.
pub(super) fn cancel_file_panel(inner: &RefCell<Inner>) {
    // The borrow ends first: `cancel` may run the completion handler.
    let panel = inner
        .try_borrow_mut()
        .ok()
        .and_then(|mut guard| guard.file_panel.take());
    if let Some(panel) = panel.and_then(|panel| panel.load()) {
        // SAFETY: live main-thread panel; the sender may be nil.
        unsafe { panel.cancel(None) };
    }
}

impl RuneWebViewDelegate {
    pub(super) fn choose_files(
        &self,
        web_view: &WKWebView,
        parameters: &WKOpenPanelParameters,
        completion: &Block<dyn Fn(*mut NSArray<NSURL>)>,
    ) {
        let reply = Reply(Cell::new(Some(completion.copy())));
        let Some(inner) = self.ivars().inner.upgrade() else {
            return;
        };
        // A site can ask for a file well after its click handler returned: an agent's click
        // stays the last word until the person's next one.
        if !inner.try_borrow().is_ok_and(|g| {
            !g.disposed && g.kind != ViewKind::OfflineHtml && !g.agent_activation.get()
        }) {
            return;
        }
        cancel_file_panel(&inner);
        let panel = NSOpenPanel::openPanel(self.mtm());
        // SAFETY: WebKit passes live parameters on the main thread.
        let (directories, multiple) = unsafe {
            (
                parameters.allowsDirectories(),
                parameters.allowsMultipleSelection(),
            )
        };
        panel.setCanChooseFiles(true);
        panel.setCanChooseDirectories(directories);
        panel.setAllowsMultipleSelection(multiple);
        if let Ok(mut guard) = inner.try_borrow_mut() {
            guard.file_panel = Some(objc2::rc::Weak::from_retained(&panel));
        }
        // AppKit releases the handler once it has run, which ends its hold on the panel.
        let chosen = panel.clone();
        let done = RcBlock::new(move |response: NSModalResponse| {
            if response == NSModalResponseOK {
                let urls = chosen.URLs();
                reply.send(Retained::as_ptr(&urls).cast_mut());
            } else {
                reply.send(ptr::null_mut());
            }
        });
        // Sent by hand: the bindings need `objc2-app-kit/block2`, which Cargo.lock does not have.
        // SAFETY: live main-thread objects, and the block matches `void (^)(NSModalResponse)`.
        unsafe {
            // A temporary drawing panel cannot present a person's file chooser.
            let shown = inner
                .try_borrow()
                .is_ok_and(|g| g.last_visible == Some(true));
            match web_view
                .window()
                .filter(|window| shown && window.isVisible())
            {
                Some(window) => {
                    let _: () = msg_send![
                        &*panel,
                        beginSheetModalForWindow: &*window,
                        completionHandler: &*done
                    ];
                }
                // No window on screen to hold a sheet.
                None => {
                    let _: () = msg_send![&*panel, beginWithCompletionHandler: &*done];
                }
            }
        }
    }
}
