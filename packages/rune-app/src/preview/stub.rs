//! Non-desktop native fallback (e.g. iOS without embedded WebView).
use super::PreviewKey;
use super::host_common::{PreviewHost, ViewKind};
use crate::backend::Backend;
use rune::WindowHandle;

#[derive(Default)]
pub(super) struct PlatformHost {
    unavailable_key: Option<&'static str>,
}

impl PreviewHost for PlatformHost {
    fn unavailable_key(&self) -> Option<&'static str> {
        self.unavailable_key
    }

    fn close(&mut self) {
        self.unavailable_key = None;
    }
}

impl PlatformHost {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn ensure(
        &mut self,
        _window: Option<&WindowHandle>,
        _key: (ViewKind, PreviewKey),
        _url: &str,
        _restricted: bool,
        _sidecar_auth: Option<(&Backend, &str)>,
        _wake: codenomad_client::Wake,
    ) {
        self.unavailable_key = Some("rune.open_error");
    }

    pub(super) fn sync_geometry(
        &mut self,
        _window: Option<&WindowHandle>,
        _logical_rect: Option<[f32; 4]>,
        _visible: bool,
    ) {
    }
}
