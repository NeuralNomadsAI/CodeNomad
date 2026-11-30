//! Web (`wasm32`) sandboxed `<iframe>` overlay synchronized to Rune's measured preview bounds.
use super::viewport_picker::{Frame, Preset};
use crate::backend::Backend;
use rune::WindowHandle;
use wasm_bindgen::JsCast;
use web_sys::HtmlIFrameElement;

const WEB_PREVIEW_SANDBOX: &str = "allow-forms allow-modals allow-popups allow-scripts";
const SIDECAR_SANDBOX: &str =
    "allow-forms allow-modals allow-popups allow-scripts allow-same-origin";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewKind {
    WebPreview,
    SideCar,
}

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
}

pub(super) fn event_init_error_key(key: &'static str) -> &'static str {
    key
}

#[derive(Default)]
pub(super) struct PlatformHost {
    active_key: Option<(ViewKind, String)>,
    iframe: Option<HtmlIFrameElement>,
    current_src: String,
    last_frame: Option<Frame>,
    last_visible: bool,
    unavailable_key: Option<&'static str>,
}

impl PlatformHost {
    pub(super) fn is_native_active(&self) -> bool {
        self.iframe.is_some() && self.unavailable_key.is_none()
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
        _window: Option<&WindowHandle>,
        key: (ViewKind, String),
        url: &str,
        _restricted: bool,
        _sidecar_auth: Option<(&Backend, &str)>,
        _wake: codenomad_client::Wake,
    ) {
        if self.active_key.as_ref() == Some(&key) && self.iframe.is_some() {
            return;
        }
        self.close();
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            self.unavailable_key = Some("rune.open_error");
            return;
        };
        let Some(body) = doc.body() else {
            self.unavailable_key = Some("rune.open_error");
            return;
        };
        let Ok(el) = doc.create_element("iframe") else {
            self.unavailable_key = Some("rune.open_error");
            return;
        };
        let Ok(iframe) = el.dyn_into::<HtmlIFrameElement>() else {
            self.unavailable_key = Some("rune.open_error");
            return;
        };
        let sandbox = match key.0 {
            ViewKind::WebPreview => WEB_PREVIEW_SANDBOX,
            ViewKind::SideCar => SIDECAR_SANDBOX,
        };
        let _ = iframe.set_attribute("sandbox", sandbox);
        let _ = iframe.set_attribute("allow", "microphone 'none'; camera 'none'");
        let _ = iframe.set_attribute("referrerpolicy", "same-origin");
        let _ = iframe.set_attribute("data-codenomad-preview", "1");
        let style = iframe.style();
        let _ = style.set_property("position", "fixed");
        let _ = style.set_property("border", "0");
        let _ = style.set_property("display", "none");
        let _ = style.set_property("z-index", "10");
        let _ = style.set_property("background", "transparent");
        iframe.set_src(url);
        if body.append_child(&iframe).is_err() {
            self.unavailable_key = Some("rune.open_error");
            return;
        }
        self.active_key = Some(key);
        self.iframe = Some(iframe);
        self.current_src = url.to_owned();
        self.last_frame = None;
        self.last_visible = false;
        self.unavailable_key = None;
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<(), &'static str> {
        if let Some(iframe) = &self.iframe {
            iframe.set_src(url);
            self.current_src = url.to_owned();
        }
        Ok(())
    }

    pub(super) fn go_back(&mut self) {}
    pub(super) fn go_forward(&mut self) {}

    pub(super) fn reload(&mut self) {
        if let Some(iframe) = &self.iframe {
            let src = self.current_src.clone();
            iframe.set_src(&src);
        }
    }

    pub(super) fn sync_geometry(
        &mut self,
        _window: Option<&WindowHandle>,
        logical_rect: Option<[f32; 4]>,
        visible: bool,
        preset: Preset,
        clip: Option<[f32; 4]>,
    ) {
        let Some(frame) = logical_rect
            .filter(|_| visible)
            .and_then(|rect| preset.fit(rect, clip))
        else {
            self.hide();
            return;
        };
        let Some(iframe) = &self.iframe else {
            return;
        };
        let style = iframe.style();
        if self.last_frame != Some(frame) {
            for (property, value) in ["left", "top", "width", "height"]
                .into_iter()
                .zip(frame.rect)
            {
                let _ = style.set_property(property, &format!("{value}px"));
            }
            // Scale the painted iframe, leaving the document's CSS viewport intact.
            let _ = style.set_property("transform-origin", "top left");
            let _ = style.set_property("transform", &format!("scale({})", frame.scale));
            if frame.insets == [0.0; 4] {
                let _ = style.remove_property("clip-path");
            } else {
                let [top, right, bottom, left] = frame.insets;
                let _ = style.set_property(
                    "clip-path",
                    &format!("inset({top}px {right}px {bottom}px {left}px)"),
                );
            }
            self.last_frame = Some(frame);
        }
        if !self.last_visible {
            let _ = style.set_property("display", "block");
            self.last_visible = true;
        }
    }

    pub(super) fn poll_events(&mut self) -> Vec<WebViewEvent> {
        Vec::new()
    }

    pub(super) fn hide(&mut self) {
        if let Some(iframe) = &self.iframe
            && self.last_visible
        {
            let _ = iframe.style().set_property("display", "none");
            self.last_visible = false;
        }
    }

    pub(super) fn close(&mut self) {
        if let Some(iframe) = self.iframe.take() {
            iframe.remove();
        }
        self.active_key = None;
        self.current_src.clear();
        self.last_frame = None;
        self.last_visible = false;
        self.unavailable_key = None;
    }
}

impl Drop for PlatformHost {
    fn drop(&mut self) {
        self.close();
    }
}
