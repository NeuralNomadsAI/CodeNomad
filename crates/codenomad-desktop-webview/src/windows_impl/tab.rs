//! Install ordinary link handling before the controller's first navigation
//! or SetNewWindow. Unclassified requests keep WebView2's native window.
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoTaskMemPWSTR,
    CreateCoreWebView2ControllerCompletedHandler,
    Microsoft::Web::WebView2::Win32::ICoreWebView2CreateCoreWebView2ControllerCompletedHandler as Created,
};
use windows_core::HRESULT;

pub(super) fn with_links(next: Created) -> Created {
    CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, controller| {
        // SAFETY: all callbacks run on the controller's STA. Keep the controller
        // and its original completion handler alive until the script is registered.
        unsafe {
            if hr.is_ok()
                && let Some(control) = &controller
                && let Ok(view) = control.CoreWebView2()
            {
                let _ = control.SetIsVisible(false);
                let ready = next.clone();
                let held = control.clone();
                let installed = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(
                    Box::new(move |_, _| ready.Invoke(HRESULT(0), &held)),
                );
                let script = CoTaskMemPWSTR::from(include_str!("../page_js/tab.js"));
                if view
                    .AddScriptToExecuteOnDocumentCreated(*script.as_ref().as_pcwstr(), &installed)
                    .is_ok()
                {
                    return Ok(());
                }
            }
            next.Invoke(
                hr.map_or_else(|e| e.code(), |()| HRESULT(0)),
                controller.as_ref(),
            )
        }
    }))
}
