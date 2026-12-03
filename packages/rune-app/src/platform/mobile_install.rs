//! Installing an update in place on a phone: Android's package installer. iOS apps update only
//! through the store or a fresh sideload, so there the updater offers no in-place install.
#[cfg(target_os = "android")]
pub(crate) use codenomad_desktop_webview::android_install::{install, ready, staging_root};

#[cfg(target_os = "ios")]
pub(crate) fn ready() -> bool {
    false
}

#[cfg(target_os = "ios")]
pub(crate) fn staging_root() -> Option<std::path::PathBuf> {
    None
}

#[cfg(target_os = "ios")]
pub(crate) fn install(
    _: &std::path::Path,
    _: &str,
    _: Box<dyn FnOnce(String) + Send>,
) -> Result<(), String> {
    Err("In-place install is unavailable on iOS".into())
}
