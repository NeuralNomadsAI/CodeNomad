//! Native iOS QR scanner bridge (`ios/QrScanner.m`) using AVFoundation + UIKit.

#[cfg(target_os = "ios")]
use std::ffi::{CStr, CString, c_char, c_void};

const STATUS_SCANNED: i32 = 0;
const STATUS_CANCELLED: i32 = 1;
const STATUS_PERMISSION_DENIED: i32 = 2;
const MAX_QR_PAYLOAD_BYTES: usize = 4096;

pub(crate) type QrOutcome = std::result::Result<Option<String>, &'static str>;

pub(crate) fn decode_outcome(status: i32, payload: Option<&[u8]>) -> QrOutcome {
    match status {
        STATUS_SCANNED => {
            let Some(bytes) = payload else {
                return Err("remoteBrowse.pairingExpired");
            };
            if bytes.is_empty() || bytes.len() > MAX_QR_PAYLOAD_BYTES {
                return Err("remoteBrowse.pairingExpired");
            }
            std::str::from_utf8(bytes)
                .map(|text| Some(text.to_owned()))
                .map_err(|_| "remoteBrowse.pairingExpired")
        }
        STATUS_CANCELLED => Ok(None),
        STATUS_PERMISSION_DENIED => Err("interruption.permission"),
        _ => Err("settings.info.actions.failed"),
    }
}

#[cfg(target_os = "ios")]
#[cfg_attr(test, allow(dead_code))]
type CallbackBox = Box<dyn FnOnce(QrOutcome) + Send + 'static>;

#[cfg(target_os = "ios")]
#[cfg_attr(test, allow(dead_code))]
unsafe extern "C" {
    fn codenomad_ios_start_qr_scan(
        title_utf8: *const c_char,
        cancel_utf8: *const c_char,
        ctx: *mut c_void,
        callback: unsafe extern "C" fn(*mut c_void, i32, *const c_char),
    );
}

#[cfg(target_os = "ios")]
#[cfg_attr(test, allow(dead_code))]
unsafe extern "C" fn on_qr_scan_complete(ctx: *mut c_void, status: i32, payload: *const c_char) {
    if ctx.is_null() {
        return;
    }
    let callback = unsafe { Box::from_raw(ctx.cast::<CallbackBox>()) };
    let bytes = if payload.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(payload) }.to_bytes())
    };
    callback(decode_outcome(status, bytes));
}

#[cfg(target_os = "ios")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn start(
    title: &str,
    cancel: &str,
    on_complete: impl FnOnce(QrOutcome) + Send + 'static,
) {
    let title_c = CString::new(title.replace('\0', "")).unwrap_or_default();
    let cancel_c = CString::new(cancel.replace('\0', "")).unwrap_or_default();
    let boxed: CallbackBox = Box::new(on_complete);
    let ctx = Box::into_raw(Box::new(boxed)).cast::<c_void>();
    unsafe {
        codenomad_ios_start_qr_scan(
            title_c.as_ptr(),
            cancel_c.as_ptr(),
            ctx,
            on_qr_scan_complete,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_outcome_maps_scanned_cancel_errors_and_bounds() {
        assert_eq!(
            decode_outcome(
                STATUS_SCANNED,
                Some(b"https://host.example/remote-pair#abc")
            ),
            Ok(Some("https://host.example/remote-pair#abc".to_owned()))
        );
        assert_eq!(decode_outcome(STATUS_CANCELLED, None), Ok(None));
        assert_eq!(
            decode_outcome(STATUS_PERMISSION_DENIED, None),
            Err("interruption.permission")
        );
        assert_eq!(decode_outcome(3, None), Err("settings.info.actions.failed"));
        assert_eq!(
            decode_outcome(STATUS_SCANNED, None),
            Err("remoteBrowse.pairingExpired")
        );
        assert_eq!(
            decode_outcome(STATUS_SCANNED, Some(b"")),
            Err("remoteBrowse.pairingExpired")
        );
        assert_eq!(
            decode_outcome(STATUS_SCANNED, Some(&vec![b'a'; MAX_QR_PAYLOAD_BYTES + 1])),
            Err("remoteBrowse.pairingExpired")
        );
        assert_eq!(
            decode_outcome(STATUS_SCANNED, Some(&[0xFF, 0xFE])),
            Err("remoteBrowse.pairingExpired")
        );
    }
}
