//! Non-desktop native fallback (e.g. Android without embedded WebView).
use super::host_common::{ViewKind, WebViewEvent};
use crate::backend::Backend;
use rune::WindowHandle;

#[derive(Default)]
pub(super) struct PlatformHost {
    unavailable_key: Option<&'static str>,
}

impl PlatformHost {
    pub(super) fn is_native_active(&self) -> bool {
        false
    }

    pub(super) fn active_key(&self) -> Option<&(ViewKind, String)> {
        None
    }

    pub(super) fn unavailable_key(&self) -> Option<&'static str> {
        self.unavailable_key
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure(
        &mut self,
        _window: Option<&WindowHandle>,
        _key: (ViewKind, String),
        _url: &str,
        _restricted: bool,
        _sidecar_auth: Option<(&Backend, &str)>,
        _wake: codenomad_client::Wake,
    ) {
        self.unavailable_key = Some("rune.open_error");
    }

    pub(super) fn navigate(&mut self, _url: &str) -> Result<(), &'static str> {
        Ok(())
    }

    pub(super) fn go_back(&mut self) {}
    pub(super) fn go_forward(&mut self) {}
    pub(super) fn reload(&mut self) {}

    pub(super) fn sync_geometry(
        &mut self,
        _window: Option<&WindowHandle>,
        _logical_rect: Option<[f32; 4]>,
        _visible: bool,
    ) {
    }

    pub(super) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        Vec::new()
    }

    pub(super) fn hide(&mut self) {}

    pub(super) fn close(&mut self) {
        self.unavailable_key = None;
    }
}
