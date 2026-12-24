use crate::platform::speech::CaptureError;
use std::{
    ffi::{c_char, c_void},
    mem,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: *const c_void;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

unsafe extern "C" {
    static _NSConcreteGlobalBlock: u8;
}

#[cfg(not(all(target_os = "macos", target_arch = "x86_64")))]
type ObjcBool = bool;
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
type ObjcBool = i8;

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
}

#[repr(C)]
struct CompletionBlock {
    isa: *const u8,
    flags: i32,
    reserved: i32,
    invoke: extern "C" fn(*const CompletionBlock, ObjcBool),
    descriptor: &'static BlockDescriptor,
}

// SAFETY: this Apple Blocks ABI global literal and its descriptor are immutable, with
// process lifetime. Its callback only touches the atomic below and captures no state.
unsafe impl Sync for CompletionBlock {}

static COMPLETION: CompletionBlock = CompletionBlock {
    isa: &raw const _NSConcreteGlobalBlock,
    flags: 1 << 28, // BLOCK_IS_GLOBAL; no copy/dispose helpers or signature.
    reserved: 0,
    invoke: completed,
    descriptor: &BlockDescriptor {
        reserved: 0,
        size: size_of::<CompletionBlock>(),
    },
};

static REQUEST_PENDING: AtomicBool = AtomicBool::new(false);

extern "C" fn completed(_: *const CompletionBlock, _: ObjcBool) {
    REQUEST_PENDING.store(false, Ordering::Release);
}

struct AutoreleasePool(*mut c_void);

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        // SAFETY: this token was pushed on this thread, and is popped only here.
        unsafe { objc_autoreleasePoolPop(self.0) };
    }
}

/// Waits for the user's answer to the system prompt, as long as `wanted` holds.
pub(crate) fn ensure_permission(wanted: &dyn Fn() -> bool) -> Result<(), CaptureError> {
    type Status = unsafe extern "C" fn(*const c_void, *const c_void, *const c_void) -> isize;
    type Request =
        unsafe extern "C" fn(*const c_void, *const c_void, *const c_void, *const CompletionBlock);

    // SAFETY: the AVFoundation class and selectors use these exact method ABIs
    // (NSInteger status; void request with a void (^)(BOOL) completion block).
    let (_pool, class, media, status_selector, request_selector, status, request) = unsafe {
        (
            AutoreleasePool(objc_autoreleasePoolPush()),
            objc_getClass(c"AVCaptureDevice".as_ptr()),
            AVMediaTypeAudio,
            sel_registerName(c"authorizationStatusForMediaType:".as_ptr()),
            sel_registerName(c"requestAccessForMediaType:completionHandler:".as_ptr()),
            mem::transmute::<unsafe extern "C" fn(), Status>(objc_msgSend),
            mem::transmute::<unsafe extern "C" fn(), Request>(objc_msgSend),
        )
    };
    if class.is_null() || media.is_null() {
        return Err(CaptureError::Unavailable);
    }
    let mut requested = false;
    loop {
        if !wanted() {
            return Err(CaptureError::Empty);
        }
        let pending = REQUEST_PENDING.load(Ordering::Acquire);
        // SAFETY: class, selector and AVMediaTypeAudio are live Objective-C values.
        match unsafe { status(class, status_selector, media) } {
            3 => return Ok(()), // AVAuthorizationStatusAuthorized
            1 | 2 => return Err(CaptureError::PermissionDenied), // Restricted or denied.
            0 if !pending && !requested => {
                if REQUEST_PENDING
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    // SAFETY: completion is a valid process-lifetime global block. An
                    // answer may arrive after capture cancellation and touches no capture state.
                    unsafe { request(class, request_selector, media, &COMPLETION) };
                }
                requested = true;
            }
            0 if pending => {}
            _ => return Err(CaptureError::Failed),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
