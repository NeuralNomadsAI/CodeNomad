//! Windows WebView2 child-view adapter attached to Rune's native `HWND`.
use crate::backend::Backend;
use codenomad_windows_webview::{
    Bounds, CookieSeed, CreateConfig, EmbeddedWebView, StorageIdentity, ViewKind, WebViewError,
    WebViewEvent,
};
use rune::WindowHandle;
use std::path::PathBuf;

pub(super) struct PlatformHost {
    active_key: Option<(ViewKind, String)>,
    active_restricted: bool,
    failed_key: Option<(ViewKind, String)>,
    view: Option<EmbeddedWebView>,
    unavailable_key: Option<&'static str>,
}

impl Default for PlatformHost {
    fn default() -> Self {
        Self {
            active_key: None,
            active_restricted: false,
            failed_key: None,
            view: None,
            unavailable_key: None,
        }
    }
}

fn error_to_i18n_key(err: WebViewError) -> &'static str {
    match err {
        WebViewError::InvalidUrl => "sessionPreview.open.invalidUrl",
        WebViewError::InvalidWindowHandle
        | WebViewError::InvalidBounds
        | WebViewError::StorageInitFailed
        | WebViewError::UnsupportedPlatform
        | WebViewError::RuntimeInitFailed
        | WebViewError::NavigationFailed => "rune.open_error",
    }
}

fn parent_hwnd(window: &WindowHandle) -> Result<isize, WebViewError> {
    rune_theme_codenomad::web_preview::win32_hwnd(window)
        .map_err(|_| WebViewError::InvalidWindowHandle)
}

fn sidecar_cookie_seeds(backend: &Backend, url: &str) -> Vec<CookieSeed> {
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

fn storage_folder(kind: ViewKind) -> PathBuf {
    let profile = crate::platform::setting("CODENOMAD_PROFILE")
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| {
            if cfg!(debug_assertions) {
                "dev".into()
            } else {
                "stable".into()
            }
        });
    let config = crate::platform::setting("CLI_CONFIG").unwrap_or_default();
    let identity = StorageIdentity::new(profile, config);
    let root = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("CodeNomad")
        .join("Rune");
    identity.storage_dir(&root, kind)
}

impl PlatformHost {
    pub(super) fn is_native_active(&self) -> bool {
        self.view.is_some() && self.unavailable_key.is_none()
    }

    pub(super) fn active_key(&self) -> Option<&(ViewKind, String)> {
        self.active_key.as_ref()
    }

    pub(super) fn unavailable_key(&self) -> Option<&'static str> {
        self.unavailable_key
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure(
        &mut self,
        window: Option<&WindowHandle>,
        key: (ViewKind, String),
        url: &str,
        restricted: bool,
        sidecar_auth: Option<(&Backend, &str)>,
        wake: codenomad_client::Wake,
    ) {
        if self.active_key.as_ref() == Some(&key)
            && self.active_restricted == restricted
            && self.view.is_some()
        {
            return;
        }
        if self.failed_key.as_ref() == Some(&key) && self.active_restricted == restricted {
            return;
        }
        self.close();
        let Some(window) = window else {
            self.active_key = Some(key.clone());
            self.active_restricted = restricted;
            self.failed_key = Some(key);
            self.unavailable_key = Some("rune.open_error");
            return;
        };
        let hwnd = match parent_hwnd(window) {
            Ok(hwnd) => hwnd,
            Err(err) => {
                self.active_key = Some(key.clone());
                self.active_restricted = restricted;
                self.failed_key = Some(key);
                self.unavailable_key = Some(error_to_i18n_key(err));
                return;
            }
        };
        let (initial_cookies, allowed_path_prefix) = match sidecar_auth {
            Some((backend, prefix)) => {
                (sidecar_cookie_seeds(backend, url), Some(prefix.to_owned()))
            }
            None => (Vec::new(), None),
        };
        let config = CreateConfig {
            parent_hwnd: hwnd,
            kind: key.0,
            user_data_folder: storage_folder(key.0),
            initial_url: url.to_owned(),
            restricted,
            initial_cookies,
            allowed_path_prefix,
        };
        match EmbeddedWebView::create(config, wake) {
            Ok(view) => {
                self.active_key = Some(key);
                self.active_restricted = restricted;
                self.failed_key = None;
                self.view = Some(view);
                self.unavailable_key = None;
            }
            Err(err) => {
                self.active_key = Some(key.clone());
                self.active_restricted = restricted;
                self.failed_key = Some(key);
                self.view = None;
                self.unavailable_key = Some(error_to_i18n_key(err));
            }
        }
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<(), &'static str> {
        if let Some(view) = &mut self.view {
            view.navigate(url).map_err(error_to_i18n_key)
        } else {
            Ok(())
        }
    }

    pub(super) fn go_back(&mut self) {
        if let Some(view) = &mut self.view {
            view.go_back();
        }
    }

    pub(super) fn go_forward(&mut self) {
        if let Some(view) = &mut self.view {
            view.go_forward();
        }
    }

    pub(super) fn reload(&mut self) {
        if let Some(view) = &mut self.view {
            view.reload();
        }
    }

    pub(super) fn sync_geometry(
        &mut self,
        window: Option<&WindowHandle>,
        logical_rect: Option<[f32; 4]>,
        visible: bool,
    ) {
        let Some(view) = &mut self.view else {
            return;
        };
        if !visible {
            view.set_visible(false);
            return;
        }
        let scale = window
            .map(rune_theme_codenomad::web_preview::display_scale)
            .unwrap_or(1.0);
        if let Some(rect) = logical_rect
            && let Some(bounds) = Bounds::from_logical(rect, scale)
        {
            let _ = view.set_bounds(bounds);
            view.set_visible(true);
        } else {
            view.set_visible(false);
        }
    }

    pub(super) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        let Some(view) = &mut self.view else {
            return Vec::new();
        };
        let events = view.poll_events();
        for event in &events {
            if let WebViewEvent::InitFailed(err) = event {
                self.unavailable_key = Some(error_to_i18n_key(*err));
            }
        }
        events
    }

    pub(super) fn hide(&mut self) {
        if let Some(view) = &mut self.view {
            view.set_visible(false);
        }
    }

    pub(super) fn close(&mut self) {
        if let Some(mut view) = self.view.take() {
            view.close();
        }
        self.active_key = None;
        self.active_restricted = false;
        self.failed_key = None;
        self.unavailable_key = None;
    }
}

pub(super) fn event_init_error_key(err: WebViewError) -> &'static str {
    error_to_i18n_key(err)
}

impl Drop for PlatformHost {
    fn drop(&mut self) {
        self.close();
    }
}
