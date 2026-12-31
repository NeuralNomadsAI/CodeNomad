//! Shared types and helpers for embedded preview platform hosts.

use super::PreviewKey;

pub(super) trait PreviewHost {
    fn is_native_active(&self) -> bool {
        false
    }

    fn active_key(&self) -> Option<&(ViewKind, PreviewKey)> {
        None
    }

    fn unavailable_key(&self) -> Option<&'static str>;

    fn navigate(&mut self, _url: &str) -> Result<(), &'static str> {
        Ok(())
    }

    fn go_back(&mut self) {}
    fn go_forward(&mut self) {}
    fn reload(&mut self) {}

    fn poll_events(&mut self) -> Vec<WebViewEvent> {
        Vec::new()
    }

    fn hide(&mut self) {}
    fn close(&mut self);
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
mod embedded {
    use super::{PreviewHost, PreviewKey};
    use crate::backend::Backend;
    use codenomad_desktop_webview::{
        CookieSeed, CreateConfig, EmbeddedWebView, ParentWindow, WebViewError,
    };
    pub use codenomad_desktop_webview::{ViewKind, WebViewEvent};
    use std::path::PathBuf;

    #[derive(Default)]
    pub struct EmbeddedHost {
        pub active_key: Option<(ViewKind, PreviewKey)>,
        active_restricted: bool,
        failed_key: Option<(ViewKind, PreviewKey)>,
        pub view: Option<EmbeddedWebView>,
        unavailable_key: Option<&'static str>,
    }

    impl EmbeddedHost {
        fn is_native_active(&self) -> bool {
            self.view.is_some() && self.unavailable_key.is_none()
        }

        fn active_key(&self) -> Option<&(ViewKind, PreviewKey)> {
            self.active_key.as_ref()
        }

        fn unavailable_key(&self) -> Option<&'static str> {
            self.unavailable_key
        }

        pub fn is_ready_or_failed(&self, key: &(ViewKind, PreviewKey), restricted: bool) -> bool {
            (self.active_key.as_ref() == Some(key)
                && self.active_restricted == restricted
                && self.view.is_some())
                || (self.failed_key.as_ref() == Some(key) && self.active_restricted == restricted)
        }

        pub fn record_failure(
            &mut self,
            key: (ViewKind, PreviewKey),
            restricted: bool,
            unavailable_key: &'static str,
        ) {
            self.active_key = Some(key.clone());
            self.active_restricted = restricted;
            self.failed_key = Some(key);
            self.view = None;
            self.unavailable_key = Some(unavailable_key);
        }

        pub fn create_view(
            &mut self,
            config: CreateConfig,
            key: (ViewKind, PreviewKey),
            restricted: bool,
            wake: codenomad_client::Wake,
        ) -> bool {
            match EmbeddedWebView::create(config, wake) {
                Ok(view) => {
                    self.active_key = Some(key);
                    self.active_restricted = restricted;
                    self.failed_key = None;
                    self.view = Some(view);
                    self.unavailable_key = None;
                    true
                }
                Err(err) => {
                    self.record_failure(key, restricted, error_to_i18n_key(err));
                    false
                }
            }
        }

        fn navigate(&mut self, url: &str) -> Result<(), &'static str> {
            if let Some(view) = &mut self.view {
                view.navigate(url).map_err(error_to_i18n_key)
            } else {
                Ok(())
            }
        }

        fn go_back(&mut self) {
            if let Some(view) = &mut self.view {
                view.go_back();
            }
        }

        fn go_forward(&mut self) {
            if let Some(view) = &mut self.view {
                view.go_forward();
            }
        }

        fn reload(&mut self) {
            if let Some(view) = &mut self.view {
                view.reload();
            }
        }

        fn poll_events(&mut self) -> Vec<WebViewEvent> {
            let Some(view) = &mut self.view else {
                return Vec::new();
            };
            let events = view.poll_events();
            for event in &events {
                self.observe(event);
            }
            events
        }

        /// The view's last report decides whether it has a page to show.
        pub fn observe(&mut self, event: &WebViewEvent) {
            match event {
                WebViewEvent::InitFailed(err) => {
                    self.unavailable_key = Some(error_to_i18n_key(*err));
                }
                WebViewEvent::NavigationStarting(_)
                | WebViewEvent::NavigationCompleted { success: true, .. } => {
                    self.unavailable_key = None;
                }
                _ => {}
            }
        }

        pub fn close(&mut self) {
            if let Some(mut view) = self.view.take() {
                view.close();
            }
            self.active_key = None;
            self.active_restricted = false;
            self.failed_key = None;
            self.unavailable_key = None;
        }
    }

    pub trait EmbeddedHostOwner {
        fn embedded(&self) -> &EmbeddedHost;
        fn embedded_mut(&mut self) -> &mut EmbeddedHost;

        fn on_event(&mut self, _event: &WebViewEvent) {}

        fn hide_host(&mut self) {
            if let Some(view) = &mut self.embedded_mut().view {
                view.set_visible(false);
            }
        }

        fn close_host(&mut self) {
            self.embedded_mut().close();
        }

        /// A view that reported a failure may have no engine or no page left to load: the next
        /// load closes it and `ensure` builds a new one.
        fn close_failed_view(&mut self) {
            let host = self.embedded();
            if host.unavailable_key.is_some() && host.failed_key.is_none() {
                self.close_host();
            }
        }
    }

    impl<T: EmbeddedHostOwner> PreviewHost for T {
        fn is_native_active(&self) -> bool {
            self.embedded().is_native_active()
        }

        fn active_key(&self) -> Option<&(ViewKind, PreviewKey)> {
            self.embedded().active_key()
        }

        fn unavailable_key(&self) -> Option<&'static str> {
            self.embedded().unavailable_key()
        }

        fn navigate(&mut self, url: &str) -> Result<(), &'static str> {
            self.close_failed_view();
            self.embedded_mut().navigate(url)
        }

        fn go_back(&mut self) {
            self.embedded_mut().go_back();
        }

        fn go_forward(&mut self) {
            self.embedded_mut().go_forward();
        }

        fn reload(&mut self) {
            // Only a reload retries a failed creation: `navigate` also serves paths nobody asked
            // for, which must leave the host alone.
            let host = self.embedded_mut();
            if host.failed_key.take().is_some() {
                host.unavailable_key = None;
            }
            self.close_failed_view();
            self.embedded_mut().reload();
        }

        fn poll_events(&mut self) -> Vec<WebViewEvent> {
            let events = self.embedded_mut().poll_events();
            for event in &events {
                self.on_event(event);
            }
            events
        }

        fn hide(&mut self) {
            self.hide_host();
        }

        fn close(&mut self) {
            self.close_host();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_config(
        parent: ParentWindow,
        kind: ViewKind,
        storage_directory: PathBuf,
        data_store_identifier: [u8; 16],
        url: &str,
        initial_mobile: Option<[u32; 2]>,
        restricted: bool,
        sidecar_auth: Option<(&Backend, &str)>,
    ) -> CreateConfig {
        let (initial_cookies, allowed_path_prefix) = match sidecar_auth {
            Some((backend, prefix)) => {
                (sidecar_cookie_seeds(backend, url), Some(prefix.to_owned()))
            }
            None => (Vec::new(), None),
        };
        CreateConfig {
            parent,
            kind,
            storage_directory,
            data_store_identifier,
            initial_url: url.to_owned(),
            initial_mobile,
            restricted,
            initial_cookies,
            allowed_path_prefix,
        }
    }

    pub fn error_to_i18n_key(err: WebViewError) -> &'static str {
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

    pub fn event_init_error_key(err: WebViewError) -> &'static str {
        error_to_i18n_key(err)
    }

    fn sidecar_cookie_seeds(backend: &Backend, url: &str) -> Vec<CookieSeed> {
        // Cookies ignore ports: a tool at its own address must not get CodeNomad's session.
        if !url.starts_with(&backend.base) {
            return Vec::new();
        }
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
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) use embedded::error_to_i18n_key;
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
))]
pub(super) use embedded::{
    EmbeddedHost, EmbeddedHostOwner, ViewKind, WebViewEvent, create_config, event_init_error_key,
};

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
)))]
mod fallback {
    #[allow(dead_code)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ViewKind {
        WebPreview,
        SideCar,
        OfflineHtml,
    }

    #[allow(dead_code)]
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum WebViewEvent {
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
        OfflineHtmlLost,
    }

    pub fn event_init_error_key(key: &'static str) -> &'static str {
        key
    }
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_os = "android",
    target_os = "ios"
)))]
pub(super) use fallback::{ViewKind, WebViewEvent, event_init_error_key};
