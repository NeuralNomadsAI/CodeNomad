use codenomad_desktop_webview::ParentWindow;
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowStyleMask};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::MainThreadMarker;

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
    window.orderBack(None);
    assert!(window.makeFirstResponder(None));
    let owner = window.firstResponder();
    super::guest::exercise(
        ParentWindow::AppKit(Retained::as_ptr(&parent) as usize),
        || {
            assert_eq!(
                window.firstResponder(),
                owner,
                "agent click took the keyboard"
            );
        },
    );
    window.close();
}
