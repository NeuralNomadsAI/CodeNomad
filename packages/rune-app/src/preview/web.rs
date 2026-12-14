//! Web (`wasm32`) sandboxed `<iframe>` overlay synchronized to Rune's measured preview bounds.
mod bridge;

use super::{
    bridge::{FrameScope, Message},
    viewport_picker::{Frame, Preset},
};
use crate::backend::Backend;
use bridge::FrameBridge;
use rune::WindowHandle;
use wasm_bindgen::JsCast;
use web_sys::HtmlIFrameElement;

fn sandbox(retain_origin: bool) -> &'static str {
    if retain_origin {
        "allow-forms allow-modals allow-popups allow-scripts allow-same-origin"
    } else {
        "allow-forms allow-modals allow-popups allow-scripts"
    }
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ViewKind {
    WebPreview,
    SideCar,
    OfflineHtml,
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
    NavigationBlocked,
}

pub(super) fn event_init_error_key(key: &'static str) -> &'static str {
    key
}

#[derive(Default)]
pub(super) struct PlatformHost {
    active_key: Option<(ViewKind, String)>,
    active_restricted: bool,
    iframe: Option<HtmlIFrameElement>,
    current_src: String,
    last_frame: Option<Frame>,
    last_visible: bool,
    unavailable_key: Option<&'static str>,
    bridge: Option<FrameBridge>,
    wake: Option<codenomad_client::Wake>,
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
        restricted: bool,
        _sidecar_auth: Option<(&Backend, &str)>,
        wake: codenomad_client::Wake,
    ) {
        if self.active_key.as_ref() == Some(&key)
            && self.active_restricted == restricted
            && self.current_src == url
            && self.iframe.is_some()
        {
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
        let _ = iframe.set_attribute("allow", "microphone 'none'; camera 'none'");
        let _ = iframe.set_attribute("referrerpolicy", "same-origin");
        let _ = iframe.set_attribute("data-codenomad-preview", "1");
        if key.0 == ViewKind::WebPreview {
            iframe.set_title(crate::strings::t("sessionPreview.title"));
        } else {
            // A saved server's SideCar is preview content, never the app's origin: its own
            // isolated `<capability>.preview.localhost` origin, or an opaque one on a host path.
            let trusted = key.0 == ViewKind::SideCar && !restricted;
            let isolated = url::Url::parse(url).ok().and_then(|url| {
                let owner = web_sys::Location::origin(&web_sys::window()?.location()).ok()?;
                FrameScope::new(&url, &owner)?.dedicated_origin
            });
            if iframe
                .set_attribute("sandbox", sandbox(trusted || isolated.is_some()))
                .is_err()
            {
                self.unavailable_key = Some("rune.open_error");
                return;
            }
            iframe.set_src(url);
        }
        let style = iframe.style();
        let _ = style.set_property("position", "fixed");
        let _ = style.set_property("border", "0");
        let _ = style.set_property("display", "none");
        let _ = style.set_property("z-index", "10");
        let _ = style.set_property("background", "transparent");
        if body.append_child(&iframe).is_err() {
            self.unavailable_key = Some("rune.open_error");
            return;
        }
        if key.0 == ViewKind::WebPreview {
            self.bridge = bridge::fenced_guest(&iframe, url, wake.clone());
            if self.bridge.is_none() {
                iframe.remove();
                self.unavailable_key = Some("rune.open_error");
                return;
            }
        }
        self.active_key = Some(key);
        self.active_restricted = restricted;
        self.iframe = Some(iframe);
        self.current_src = url.to_owned();
        self.wake = Some(wake);
        self.last_frame = None;
        self.last_visible = false;
        self.unavailable_key = None;
    }

    pub(super) fn navigate(&mut self, url: &str) -> Result<(), &'static str> {
        if let (Some(key), Some(wake)) = (&self.active_key, &self.wake) {
            // A new WindowProxy fences messages posted by the document being replaced.
            let key = key.clone();
            let restricted = self.active_restricted;
            let wake = wake.clone();
            self.close();
            self.ensure(None, key, url, restricted, None, wake);
            if let Some(key) = self.unavailable_key {
                return Err(key);
            }
        }
        Ok(())
    }

    pub(super) fn go_back(&mut self) {}
    pub(super) fn go_forward(&mut self) {}

    pub(super) fn reload(&mut self) {
        let src = self.current_src.clone();
        let _ = self.navigate(&src);
    }

    pub(super) fn set_comment_mode(&mut self, enabled: bool) {
        if let Some(bridge) = &self.bridge {
            bridge.set_comment_mode(enabled);
        }
    }

    pub(super) fn poll_bridge(&mut self) -> Vec<Message> {
        self.bridge
            .as_ref()
            .map_or_else(Vec::new, FrameBridge::drain)
    }

    pub(super) fn document(&self) -> Option<String> {
        self.bridge.as_ref().and_then(FrameBridge::document)
    }

    pub(super) fn step(&self, entry: &str, forward: bool) -> bool {
        self.bridge
            .as_ref()
            .is_some_and(|bridge| bridge.step(entry, forward))
    }

    pub(super) fn record_location(&mut self, resolved: &str) {
        self.current_src = resolved.to_owned();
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
        self.bridge = None;
        self.wake = None;
        if let Some(iframe) = self.iframe.take() {
            iframe.remove();
        }
        self.active_key = None;
        self.active_restricted = false;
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
