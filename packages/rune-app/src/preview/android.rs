//! Android `android.webkit.WebView` host adapter attached to `CodeNomadActivity` via JNI.
//!
//! Supports both `ViewKind::WebPreview` and `ViewKind::SideCar` with safe-area-aware physical
//! bounds, occlusion hiding, cookie seeding for authenticated SideCars, and strict URL guards.
use super::PreviewKey;
use super::host_common::{EmbeddedHost, EmbeddedHostOwner, PreviewHost, create_config};
use crate::backend::Backend;
use codenomad_desktop_webview::{Bounds, ParentWindow, ViewKind, android_density};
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
        let config = create_config(
            ParentWindow::Android,
            key.0,
            PathBuf::new(),
            [0u8; 16],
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
        let Some(view) = &mut self.embedded.view else {
            return;
        };
        if !visible {
            view.set_visible(false);
            return;
        }
        let scale = android_density()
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
