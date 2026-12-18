//! Win32 window ownership and WebView2 environment, settings, and cookie setup.
use crate::{CookieSeed, ViewKind, WebViewError};
use std::ffi::c_void;
use webview2_com::{
    CoTaskMemPWSTR, CoreWebView2EnvironmentOptions,
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT, ICoreWebView2, ICoreWebView2_2,
        ICoreWebView2Settings3, ICoreWebView2Settings4,
    },
};
use windows::Win32::{
    Foundation::HWND,
    Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName, MAX_LOCALE_NAME},
};
use windows_core::Interface;

const LOCALE_ALLOW_NEUTRAL_NAMES: u32 = 0x0800_0000;

pub(crate) fn set_window_owner(window: isize, owner: isize) -> Result<(), WebViewError> {
    use windows::Win32::{
        Foundation::{GetLastError, SetLastError, WIN32_ERROR},
        UI::WindowsAndMessaging::{GWLP_HWNDPARENT, IsWindow, SetWindowLongPtrW},
    };
    let (child, parent) = (HWND(window as *mut c_void), HWND(owner as *mut c_void));
    // SAFETY: IsWindow only reads whether each handle names an existing window.
    let live = unsafe { IsWindow(Some(child)).as_bool() && IsWindow(Some(parent)).as_bool() };
    if window == owner || !live {
        return Err(WebViewError::InvalidWindowHandle);
    }
    // SAFETY: both handles name live top-level windows; GWLP_HWNDPARENT on a top-level window
    // sets its owner, which Windows keeps above and minimizes with it. A zero return is an
    // error only when the cleared last error was set.
    unsafe {
        SetLastError(WIN32_ERROR(0));
        if SetWindowLongPtrW(child, GWLP_HWNDPARENT, owner) == 0 && GetLastError() != WIN32_ERROR(0)
        {
            return Err(WebViewError::InvalidWindowHandle);
        }
    }
    Ok(())
}

/// Exact Chromium arguments passed by Tauri's vendored `wry-0.57.1` for `browser/shared-v1` views
/// (default args + default `autoplay = true`). Matching these prevents WebView2 `0x8007139F` when
/// Tauri and Rune share the same `user_data_folder` simultaneously.
pub const TAURI_SHARED_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required";

pub(super) fn system_ui_language() -> String {
    let mut lang = [0u16; MAX_LOCALE_NAME as usize];
    // SAFETY: `GetUserDefaultUILanguage` and `LCIDToLocaleName` are standard Win32 globalization
    // calls writing into our stack buffer of length `MAX_LOCALE_NAME`.
    let written = unsafe {
        let lcid = GetUserDefaultUILanguage();
        LCIDToLocaleName(u32::from(lcid), Some(&mut lang), LOCALE_ALLOW_NEUTRAL_NAMES)
    };
    let slice = if written > 0 {
        &lang[..(written as usize).saturating_sub(1)]
    } else {
        &[]
    };
    String::from_utf16_lossy(slice)
}

pub(super) fn build_environment_options() -> CoreWebView2EnvironmentOptions {
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: `options` is uniquely owned here before being wrapped in COM interface form.
    unsafe {
        options.set_additional_browser_arguments(TAURI_SHARED_BROWSER_ARGS.to_owned());
        options.set_are_browser_extensions_enabled(false);
        options.set_language(system_ui_language());
        options.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT);
    }
    options
}

/// Remote previews behave like local ones; only CodeNomad's offline documents stay locked down.
fn locked(kind: ViewKind, restricted: bool) -> bool {
    restricted && kind == ViewKind::OfflineHtml
}

pub(super) fn configure_settings(webview: &ICoreWebView2, kind: ViewKind, restricted: bool) {
    // SAFETY: `webview` is a valid STA COM pointer; all settings calls are standard COM methods.
    let Ok(settings) = (unsafe { webview.Settings() }) else {
        return;
    };
    let locked = locked(kind, restricted);
    let _ = unsafe { settings.SetIsStatusBarEnabled(!locked) };
    let _ = unsafe { settings.SetAreDevToolsEnabled(kind == ViewKind::WebPreview) };
    if locked {
        let _ = unsafe { settings.SetAreDefaultContextMenusEnabled(false) };
        let _ = unsafe { settings.SetAreDefaultScriptDialogsEnabled(false) };
        let _ = unsafe { settings.SetIsBuiltInErrorPageEnabled(false) };
        if let Ok(settings4) = settings.cast::<ICoreWebView2Settings4>() {
            let _ = unsafe { settings4.SetIsPasswordAutosaveEnabled(false) };
            let _ = unsafe { settings4.SetIsGeneralAutofillEnabled(false) };
        }
        if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = unsafe { settings3.SetAreBrowserAcceleratorKeysEnabled(false) };
        }
    }
}

pub(super) fn seed_initial_cookies(webview: &ICoreWebView2, cookies: &[CookieSeed]) {
    if cookies.is_empty() {
        return;
    }
    let Ok(webview2) = webview.cast::<ICoreWebView2_2>() else {
        return;
    };
    // SAFETY: `webview2` is a valid STA COM pointer.
    let Ok(manager) = (unsafe { webview2.CookieManager() }) else {
        return;
    };
    for seed in cookies {
        let name = CoTaskMemPWSTR::from(seed.name.as_str());
        let value = CoTaskMemPWSTR::from(seed.value.as_str());
        let domain = CoTaskMemPWSTR::from(seed.domain.as_str());
        let path = CoTaskMemPWSTR::from(seed.path.as_str());
        // SAFETY: all wide strings outlive the COM CreateCookie call.
        let Ok(cookie) = (unsafe {
            manager.CreateCookie(
                *name.as_ref().as_pcwstr(),
                *value.as_ref().as_pcwstr(),
                *domain.as_ref().as_pcwstr(),
                *path.as_ref().as_pcwstr(),
            )
        }) else {
            continue;
        };
        let _ = unsafe { cookie.SetIsHttpOnly(seed.http_only) };
        let _ = unsafe { cookie.SetIsSecure(seed.secure) };
        let _ = unsafe { manager.AddOrUpdateCookie(&cookie) };
    }
}
