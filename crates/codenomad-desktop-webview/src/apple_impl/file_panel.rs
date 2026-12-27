//! The macOS chooser behind a page's file input: the person's own gesture, never an agent upload.
use super::{Inner, WKWebView, delegate::RuneWebViewDelegate};
use crate::ViewKind;
use block2::{Block, RcBlock};
use objc2::{DefinedClass, MainThreadOnly, msg_send, rc::Retained};
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSArray, NSURL};
use objc2_web_kit::WKOpenPanelParameters;
use std::{
    cell::{Cell, RefCell},
    ptr,
};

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
        if !inner
            .try_borrow()
            .is_ok_and(|g| !g.disposed && g.kind != ViewKind::OfflineHtml)
        {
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
            match web_view.window().filter(|window| window.isVisible()) {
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
