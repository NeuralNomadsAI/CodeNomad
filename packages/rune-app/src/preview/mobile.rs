//! Phone and tablet host adapter: the Android `WebView` on `CodeNomadActivity`, or the iOS
//! `WKWebView` above Rune's view.
//!
//! Supports both `ViewKind::WebPreview` and `ViewKind::SideCar` with safe-area-aware physical
//! bounds, occlusion hiding, cookie seeding for authenticated SideCars, and strict URL guards.
use super::host_common::{EmbeddedHost, EmbeddedHostOwner, PreviewHost, create_config};
use super::{PreviewKey, bridge, native_browser_bridge::Document, viewport_picker::Preset};
use crate::backend::Backend;
use codenomad_desktop_webview::{
    Bounds, EmbeddedWebView, ParentWindow, ViewKind, WebViewError, WebViewEvent,
};
use rune::WindowHandle;
use std::path::PathBuf;

#[cfg(target_os = "android")]
pub(crate) const PARENT: ParentWindow = ParentWindow::Android;
#[cfg(target_os = "ios")]
pub(crate) const PARENT: ParentWindow = ParentWindow::UiKit;

fn hidden_size(preset: Preset) -> Option<[u32; 2]> {
    preset
        .dimensions()
        .or_else(|| Preset::Mobile.dimensions())
        .map(|size| size.map(|px| px as u32))
}

/// Android lays out physical pixels. UIKit converts the bounds back to points.
pub(crate) fn view_scale(window: Option<&WindowHandle>) -> f64 {
    #[cfg(target_os = "android")]
    if let Some(scale) =
        codenomad_desktop_webview::android_density().filter(|s| s.is_finite() && *s > 0.0)
    {
        return scale;
    }
    window
        .map(rune_theme_codenomad::web_preview::display_scale)
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0)
}

#[derive(Default)]
pub(super) struct PlatformHost {
    embedded: EmbeddedHost,
    has_bounds: bool,
    document: Document,
}

impl EmbeddedHostOwner for PlatformHost {
    fn embedded(&self) -> &EmbeddedHost {
        &self.embedded
    }

    fn embedded_mut(&mut self) -> &mut EmbeddedHost {
        &mut self.embedded
    }

    fn on_event(&mut self, event: &WebViewEvent) {
        self.document.observe(event);
    }

    fn hide_host(&mut self) {
        self.document.visible = false;
        if let Some(view) = &mut self.embedded.view {
            // A failed return to the app window can also detach the drawing view.
            if self.document.needs_frames() {
                view.hide_for_rendering();
            } else {
                view.set_visible(false);
            }
        }
    }

    fn close_host(&mut self) {
        self.has_bounds = false;
        self.embedded.close();
        self.document = Document::default();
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
        preset: Preset,
        wake: codenomad_client::Wake,
    ) {
        if self.embedded.is_ready_or_failed(&key, restricted) {
            return;
        }
        self.close();
        #[cfg(target_os = "android")]
        let store = [0u8; 16];
        #[cfg(target_os = "ios")]
        let store = {
            codenomad_desktop_webview::set_dialog_labels(
                crate::strings::t("alertDialog.actions.ok"),
                crate::strings::t("alertDialog.actions.cancel"),
            );
            // One application profile; previews and SideCars keep separate stores.
            let identity = codenomad_desktop_webview::StorageIdentity::new(
                codenomad_desktop_webview::DEFAULT_PROFILE_KEY,
                "",
            );
            identity.identifier(key.0.domain())
        };
        // A new WKWebView can load behind another tab while a full-screen
        // sheet has temporarily removed the root needed for visible placement.
        let initial = if cfg!(target_os = "ios") && key.0 == ViewKind::WebPreview {
            hidden_size(preset)
        } else {
            None
        };
        let config = create_config(
            PARENT,
            key.0,
            PathBuf::new(),
            store,
            url,
            initial,
            restricted,
            sidecar_auth,
        );
        if self.embedded.create_view(config, key, restricted, wake) {
            self.has_bounds = initial.is_some();
            self.document = Document::new();
        }
    }

    pub(super) fn document(&self) -> &Document {
        &self.document
    }

    pub(super) fn document_mut(&mut self) -> &mut Document {
        &mut self.document
    }

    /// Names the site the view's proxied preview stands for.
    pub(super) fn set_site(&mut self, site: Option<bridge::Site>) {
        if self.document.site.as_ref().map(bridge::Site::grant)
            != site.as_ref().map(bridge::Site::grant)
        {
            self.document.forget_direct();
        }
        self.document.site = site;
        if let Some(view) = &mut self.embedded.view {
            let site = self.document.site.as_ref();
            view.set_popup_site_origin(
                site.map(bridge::Site::grant),
                site.map(bridge::Site::logical_origin),
            );
        }
    }

    pub(super) fn webview(&self) -> Option<&EmbeddedWebView> {
        self.embedded.view.as_ref()
    }

    pub(super) fn snapshot(
        &self,
        callback: impl FnOnce(Result<String, WebViewError>) + 'static,
    ) -> Result<(), WebViewError> {
        self.webview()
            .ok_or(WebViewError::RuntimeInitFailed)?
            .snapshot(callback)
    }

    /// Reading and captures need a nonzero viewport even before Rune measures one.
    pub(super) fn ensure_hidden_bounds(&mut self, preset: Preset) {
        let scale = view_scale(None);
        if !self.has_bounds
            && !self.document.geometry_held()
            && !self.document.needs_frames()
            && let Some(view) = &mut self.embedded.view
            && let Some([width, height]) = hidden_size(preset)
            && let Some(bounds) =
                Bounds::from_logical([0.0, 0.0, width as f32, height as f32], scale)
        {
            self.has_bounds = view.set_bounds(bounds, scale).is_ok();
        }
    }

    pub(super) fn sync_geometry(
        &mut self,
        window: Option<&WindowHandle>,
        logical_rect: Option<[f32; 4]>,
        visible: bool,
    ) {
        // A failed page leaves the application's error in view.
        let visible = visible && self.unavailable_key().is_none();
        if !visible {
            self.hide_host();
            return;
        }
        // Keep the coordinates of an agent's operation until it completes.
        if self.document.geometry_held() {
            return;
        }
        let scale = view_scale(window);
        if let Some(view) = &mut self.embedded.view
            && let Some(rect) = logical_rect
            && let Some(bounds) = Bounds::from_logical(rect, scale)
            && view.set_bounds(bounds, scale).is_ok()
        {
            self.has_bounds = true;
            self.document.visible = true;
            view.set_visible(true);
        } else {
            self.hide_host();
        }
    }
}

impl Drop for PlatformHost {
    fn drop(&mut self) {
        self.close();
    }
}
