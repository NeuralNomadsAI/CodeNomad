//! The name iOS gives this device. Since iOS 16 it is the model ("iPhone", "iPad") for an app
//! without Apple's user-assigned-device-name entitlement.
use objc2::{
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use std::ffi::{CStr, c_char};

pub(crate) fn name() -> Option<String> {
    let class = AnyClass::get(c"UIDevice")?;
    // SAFETY: documented `UIDevice` and `NSString` selectors; the UTF-8 bytes are copied while
    // the string is retained.
    let name = unsafe {
        let device: Option<Retained<AnyObject>> = objc2::msg_send![class, currentDevice];
        let device = device?;
        let name: Option<Retained<AnyObject>> = objc2::msg_send![&*device, name];
        let name = name?;
        let utf8: *const c_char = objc2::msg_send![&*name, UTF8String];
        if utf8.is_null() {
            return None;
        }
        CStr::from_ptr(utf8).to_string_lossy().into_owned()
    };
    codenomad_client::pairing::validate_device_name(&name)
}
