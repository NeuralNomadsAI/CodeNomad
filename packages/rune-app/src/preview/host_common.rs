//! Shared types and helpers for embedded preview platform hosts.
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
use crate::backend::Backend;
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
use codenomad_desktop_webview::{CookieSeed, WebViewError};
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
pub(super) use codenomad_desktop_webview::{ViewKind, WebViewEvent};

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
pub(super) fn error_to_i18n_key(err: WebViewError) -> &'static str {
    match err {
        WebViewError::InvalidUrl => "sessionPreview.open.invalidUrl",
        WebViewError::UnsupportedPlatform => "sessionPreview.embeddedUnavailable",
        WebViewError::InvalidWindowHandle
        | WebViewError::InvalidBounds
        | WebViewError::StorageInitFailed
        | WebViewError::RuntimeInitFailed
        | WebViewError::NavigationFailed => "rune.open_error",
    }
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
pub(super) fn event_init_error_key(err: WebViewError) -> &'static str {
    error_to_i18n_key(err)
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
))]
pub(super) fn sidecar_cookie_seeds(backend: &Backend, url: &str) -> Vec<CookieSeed> {
    let cookies = backend.client.cookies_for(url);
    if cookies.is_empty() {
        return Vec::new();
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Vec::new();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let domain = if authority.starts_with('[') {
        authority
            .split_once(']')
            .map(|(host, _)| format!("{host}]"))
            .unwrap_or_else(|| authority.to_owned())
    } else {
        authority
            .split_once(':')
            .map(|(host, _)| host.to_owned())
            .unwrap_or_else(|| authority.to_owned())
    };
    let secure = scheme.eq_ignore_ascii_case("https");
    cookies
        .into_iter()
        .map(|(name, value)| CookieSeed {
            name,
            value,
            domain: domain.clone(),
            path: "/".to_owned(),
            secure,
            http_only: true,
        })
        .collect()
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewKind {
    WebPreview,
    SideCar,
    OfflineHtml,
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WebViewEvent {
    Ready,
    InitFailed(&'static str),
    NavigationStarting(String),
    SourceChanged(String),
    NavigationCompleted {
        success: bool,
        can_go_back: bool,
        can_go_forward: bool,
    },
    HistoryChanged {
        can_go_back: bool,
        can_go_forward: bool,
    },
    NewWindowRequested(String),
    NavigationBlocked,
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android"
)))]
pub(super) fn event_init_error_key(key: &'static str) -> &'static str {
    key
}
