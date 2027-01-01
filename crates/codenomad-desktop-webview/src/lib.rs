//! Native child WebView host for CodeNomad Rune on Windows (WebView2), macOS and iOS
//! (`WKWebView`), Linux (`WebKitGTK`) and Android, aligned with Tauri's `browser/shared-v1`
//! storage layout.
mod embedded;
#[cfg(any(
    test,
    target_os = "windows",
    target_os = "linux",
    target_os = "macos",
    target_os = "ios"
))]
mod events;
pub mod page;
pub mod policy;
pub mod storage;
mod types;

#[cfg(target_os = "android")]
mod android_impl;
#[cfg(target_os = "android")]
mod android_install_impl;
#[cfg(any(test, target_os = "android"))]
mod android_reply;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_impl;
#[cfg(target_os = "ios")]
mod ios_backup_impl;
#[cfg(target_os = "linux")]
mod linux_impl;
#[cfg(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "ios",
    target_os = "android",
    all(test, target_os = "windows")
))]
mod webkit_history;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod webkit_pointer;
#[cfg(target_os = "windows")]
mod windows_impl;

#[cfg(test)]
mod tests;

#[cfg(target_os = "android")]
pub use android_impl::android_density;

/// JNI helpers shared with the app's other Android bridges.
#[cfg(target_os = "android")]
pub mod android_jni {
    pub use crate::android_impl::{
        LocalRef, jni_clear_exception, jni_method, new_jstring, read_jstring, with_jni_env,
    };
    pub use jni_sys;
}

/// Labels of the page dialogs an iOS preview shows.
#[cfg(target_os = "ios")]
pub fn set_dialog_labels(ok: &'static str, cancel: &'static str) {
    apple_impl::set_dialog_labels(ok, cancel);
}

/// Files kept out of iOS device backups.
#[cfg(target_os = "ios")]
pub mod ios_backup {
    pub use crate::ios_backup_impl::exclude;
}

/// In-place update of the Android app through the Kotlin `ApkInstaller`.
#[cfg(target_os = "android")]
pub mod android_install {
    pub use crate::android_install_impl::{OnFailed, install, ready, staging_root};
}

pub use embedded::{EmbeddedWebView, set_window_owner};
pub use page::{KeyboardEvent, MAX_SCRIPT_UNITS, PageArg, PageOp, PointerEvent, WheelEvent};
pub use policy::{
    download_destination, download_url_allowed, extract_origin, is_allowed_navigation_url,
    is_private_preview_url, sidecar_url_allowed, site_url_allowed,
};
pub use storage::{
    DEFAULT_PROFILE_KEY, DEFAULT_PROFILE_NAME, ProfileScope, ResolvedStorage, StorageIdentity,
    TAURI_STABLE_IDENTIFIER, legacy_channel_key, normalize_config_identity,
    normalize_config_identity_for_platform, parse_profile_name, profile_choice_key, profile_scope,
    resolve_explicit_profile_key, resolve_storage, resolve_storage_for_platform,
};
pub use types::{
    Bounds, CookieSeed, CreateConfig, ParentWindow, PendingOps, ViewKind, Wake, WebViewError,
    WebViewEvent,
};
#[cfg(target_os = "windows")]
pub use windows_impl::TAURI_SHARED_BROWSER_ARGS;

#[cfg(any(
    target_os = "windows",
    target_os = "linux",
    target_os = "macos",
    target_os = "ios"
))]
pub(crate) use events::queue_event;

#[cfg(any(target_os = "linux", target_os = "macos"))]
const WEBKIT_MOBILE_USER_AGENT: &str =
    "Mozilla/5.0 (Mobile) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile Safari/605.1.15";
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
const STOP_PREVIEW_COMMENT: &str = "window.__codenomadPreviewComment?.(false) ?? ''";

type SnapshotCallback = Box<dyn FnOnce(Result<String, WebViewError>)>;

/// The DOM reader every engine but `WebView2` runs.
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
pub(crate) const WEBKIT_READ_PROGRAM: &str = include_str!("../page/webkit/read.generated.js");

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "ios",
    target_os = "android"
))]
const SNAPSHOT_PROGRAM: &str = concat!(
    "(() => { const request = '{\"op\":\"tree\"}';",
    include_str!("../page/webkit/read.generated.js"),
    "})()"
);
