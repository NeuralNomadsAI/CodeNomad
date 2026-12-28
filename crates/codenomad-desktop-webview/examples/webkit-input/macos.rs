use codenomad_desktop_webview::ParentWindow;
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSBackingStoreType, NSTextField, NSWindow, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSRange, ns_string};

pub(super) fn pump() {
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, wake: u8) -> i32;
    }
    // SAFETY: pump AppKit on the process main thread with its built-in mode.
    unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.008, 0) };
}

pub(super) fn run() {
    let mtm = MainThreadMarker::new().unwrap();
    // SAFETY: initialize AppKit on the main thread and keep ownership through close.
    let window = unsafe {
        let _: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc(),
            CGRect::new(CGPoint::new(50., 60.), CGSize::new(600., 450.)),
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    let parent = window.contentView().unwrap();
    let field = NSTextField::textFieldWithString(ns_string!("Draft"), mtm);
    field.setFrame(CGRect::new(CGPoint::new(30., 20.), CGSize::new(200., 30.)));
    parent.addSubview(&field);
    // Cover the drawing panel's location with a floating window.
    window.center();
    window.setLevel(objc2_app_kit::NSFloatingWindowLevel);
    window.orderBack(None);
    assert!(window.makeFirstResponder(Some(&field)));
    let editor = field.currentEditor().unwrap();
    let selection = NSRange::new(1, 3);
    editor.setSelectedRange(selection);
    super::guest::exercise(
        ParentWindow::AppKit(Retained::as_ptr(&parent) as usize),
        || {
            let responder: &objc2_app_kit::NSResponder = &editor;
            assert_eq!(window.firstResponder().as_deref(), Some(responder));
            assert_eq!(field.currentEditor().as_deref(), Some(&*editor));
            assert_eq!(editor.string().to_string(), "Draft");
            assert_eq!(editor.selectedRange(), selection);
        },
    );
    window.close();
}
