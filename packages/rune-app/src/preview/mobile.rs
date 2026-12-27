//! Phone and tablet host adapter: the Android `WebView` on `CodeNomadActivity`, or the iOS
//! `WKWebView` above Rune's view.
//!
//! Supports both `ViewKind::WebPreview` and `ViewKind::SideCar` with safe-area-aware physical
//! bounds, occlusion hiding, cookie seeding for authenticated SideCars, and strict URL guards.
use super::PreviewKey;
use super::host_common::{EmbeddedHost, EmbeddedHostOwner, PreviewHost, create_config};
use crate::backend::Backend;
use codenomad_desktop_webview::{Bounds, ParentWindow, ViewKind};
use rune::WindowHandle;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct PlatformHost {
    embedded: EmbeddedHost,
}

impl EmbeddedHostOwner for PlatformHost {
    fn embedded(&self) -> &EmbeddedHost {
        &self.embedded
    }

    fn embedded_mut(&mut self) -> &mut EmbeddedHost {
        &mut self.embedded
    }
}

impl PlatformHost {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure(
        &mut self,
        _window: Option<&WindowHandle>,
        key: (ViewKind, PreviewKey),
        url: &str,
        restricted: bool,
        sidecar_auth: Option<(&Backend, &str)>,
        wake: codenomad_client::Wake,
    ) {
        if self.embedded.is_ready_or_failed(&key, restricted) {
            return;
        }
        self.close();
        #[cfg(target_os = "android")]
        let (parent, store) = (ParentWindow::Android, [0u8; 16]);
        #[cfg(target_os = "ios")]
        let (parent, store) = {
            codenomad_desktop_webview::set_dialog_labels(
                crate::strings::t("alertDialog.actions.ok"),
                crate::strings::t("alertDialog.actions.cancel"),
            );
            // One application profile; previews and SideCars keep separate stores.
            let identity = codenomad_desktop_webview::StorageIdentity::new(
                codenomad_desktop_webview::DEFAULT_PROFILE_KEY,
                "",
            );
            (ParentWindow::UiKit, identity.identifier(key.0.domain()))
        };
        let config = create_config(
            parent,
            key.0,
            PathBuf::new(),
            store,
            url,
            None,
            restricted,
            sidecar_auth,
        );
        self.embedded.create_view(config, key, restricted, wake);
    }

    pub(super) fn sync_geometry(
        &mut self,
        window: Option<&WindowHandle>,
        logical_rect: Option<[f32; 4]>,
        visible: bool,
    ) {
        // A failed page leaves the application's error in view.
        let visible = visible && self.unavailable_key().is_none();
        let Some(view) = &mut self.embedded.view else {
            return;
        };
        if !visible {
            view.set_visible(false);
            return;
        }
        #[cfg(target_os = "android")]
        let density = codenomad_desktop_webview::android_density();
        #[cfg(target_os = "ios")]
        let density = None::<f64>;
        let scale = density
            .filter(|s| s.is_finite() && *s > 0.0)
            .or_else(|| window.map(rune_theme_codenomad::web_preview::display_scale))
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0);
        if let Some(rect) = logical_rect
            && let Some(bounds) = Bounds::from_logical(rect, scale)
        {
            let _ = view.set_bounds(bounds, scale);
            view.set_visible(true);
        } else {
            view.set_visible(false);
        }
    }
}

impl Drop for PlatformHost {
    fn drop(&mut self) {
        self.close();
    }
}
