use super::{ICoreWebView2, PCWSTR};
use serde_json::Value;
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;

pub(super) fn send(
    view: &ICoreWebView2,
    method: &str,
    params: Value,
    done: impl FnOnce(Option<Value>) + 'static,
) -> bool {
    send_raw(view, method, params, move |result| {
        done(result.and_then(|raw| serde_json::from_str(&raw).ok()));
    })
}

pub(super) fn send_raw(
    view: &ICoreWebView2,
    method: &str,
    params: Value,
    done: impl FnOnce(Option<String>) + 'static,
) -> bool {
    let method: Vec<_> = method.encode_utf16().chain([0]).collect();
    let params: Vec<_> = params.to_string().encode_utf16().chain([0]).collect();
    let handler =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, result| {
            done(status.ok().map(|_| result));
            Ok(())
        }));
    // The preview's STA owns the COM interface and WebView2 retains the callback.
    unsafe {
        view.CallDevToolsProtocolMethod(PCWSTR(method.as_ptr()), PCWSTR(params.as_ptr()), &handler)
    }
    .is_ok()
}
