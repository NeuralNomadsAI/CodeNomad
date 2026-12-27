//! Offline workspace HTML preview host (desktop native WebViews + WASM sandboxed iframe).
//! Mirrors `#1897` (`packages/ui/src/components/workspace-html-preview.tsx`).
#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_arch = "wasm32",
    test
))]
pub(crate) mod document;

use crate::{
    State,
    files::{document::Format, presentation::Kind},
};
use rune::Tx;
use std::hash::{Hash, Hasher};

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use codenomad_desktop_webview::{Bounds, EmbeddedWebView, ViewKind, WebViewError, WebViewEvent};

pub(crate) const VIEWPORT_KEY: &str = "file-html-preview-viewport";

#[derive(Clone, Debug, PartialEq, Eq)]
struct RenderKey {
    document: u64,
    directory: String,
    path: String,
    revision: u64,
    text_len: usize,
    text_hash: u64,
}

impl RenderKey {
    fn of(document: u64, directory: &str, path: &str, revision: u64, text: &str) -> Self {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        Self {
            document,
            directory: directory.to_owned(),
            path: path.to_owned(),
            revision,
            text_len: text.len(),
            text_hash: hasher.finish(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Host {
    viewport: Option<(u64, bool, [f32; 4])>,
    active_key: Option<RenderKey>,
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_arch = "wasm32"
    ))]
    nonce_seq: u64,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    view: Option<EmbeddedWebView>,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    ready: bool,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    in_floating_window: bool,
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    last_geometry: Option<DesktopGeometry>,
    #[cfg(target_arch = "wasm32")]
    web: Option<web::Frame>,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, Debug, PartialEq)]
enum DesktopGeometry {
    Hidden,
    Shown(Bounds, f64),
}

pub(crate) fn supported() -> bool {
    cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_arch = "wasm32"
    ))
}

pub(crate) fn measure(s: &mut State, rect: [f32; 4], tx: &mut Tx) {
    let Some(ui) = s.files.as_ref() else { return };
    // Native views and frames sit outside Rune's interface zoom.
    let zoom = rune_theme_codenomad::shell::clamp_zoom(s.ui_zoom);
    let rect = rect.map(|value| value * zoom);
    let viewport = (ui.document.scope(), ui.detached, rect);
    if s.html_preview.viewport != Some(viewport) {
        s.html_preview.viewport = Some(viewport);
        let _ = sync(s, tx);
    } else {
        tx.live_only();
    }
}

pub(crate) fn close(s: &mut State) {
    s.html_preview.close_inner();
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn can_transfer(s: &State) -> bool {
    s.html_preview.view.is_none()
        || (s.html_preview.ready
            && (!s.html_preview.in_floating_window || target_window(s, false).is_some()))
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) fn transfer(s: &mut State, detached: bool) -> bool {
    if s.html_preview.view.is_some() && active_html_snapshot(s).is_none() {
        s.html_preview.close_inner();
    }
    if s.html_preview.view.is_none() {
        s.html_preview.viewport = None;
        s.html_preview.last_geometry = None;
        s.html_preview.in_floating_window = detached;
        return true;
    }
    if s.html_preview.in_floating_window == detached {
        return true;
    }
    let Some(window) = s
        .html_preview
        .ready
        .then(|| target_window(s, detached))
        .flatten()
    else {
        return false;
    };
    let was_shown = matches!(
        s.html_preview.last_geometry,
        Some(DesktopGeometry::Shown(..))
    );
    let Some(view) = s.html_preview.view.as_mut() else {
        return true;
    };
    view.set_visible(false);
    if window
        .with_raw_handle(|parent| view.reparent(parent))
        .unwrap_or(Err(WebViewError::InvalidWindowHandle))
        .is_err()
    {
        if was_shown {
            view.set_visible(true);
        }
        return false;
    }
    s.html_preview.in_floating_window = detached;
    s.html_preview.viewport = None;
    s.html_preview.last_geometry = None;
    true
}

impl Host {
    #[cfg(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_arch = "wasm32"
    ))]
    fn next_nonce(&mut self) -> String {
        self.nonce_seq = self.nonce_seq.wrapping_add(1);
        format!("cn-html-{:x}", self.nonce_seq)
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    fn hide(&mut self) {
        if let Some(view) = &mut self.view
            && self.last_geometry != Some(DesktopGeometry::Hidden)
        {
            view.set_visible(false);
            self.last_geometry = Some(DesktopGeometry::Hidden);
        }
    }

    fn close_inner(&mut self) {
        self.viewport = None;
        self.active_key = None;
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            self.ready = false;
            self.in_floating_window = false;
            self.last_geometry = None;
            if let Some(mut view) = self.view.take() {
                view.close();
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.web = None;
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn target_window(s: &State, detached: bool) -> Option<rune::WindowHandle> {
    let window = if detached {
        &s.document_window.handle
    } else {
        &s.preview.window
    };
    window
        .as_ref()
        .filter(|w| !w.is_closed() && (!detached || w.is_ready()))
        .cloned()
}

fn active_html_snapshot(s: &State) -> Option<(RenderKey, String, String)> {
    if !supported() || s.launcher_replaces_project() {
        return None;
    }
    let ui = s.files.as_ref()?;
    let target = ui.reader.target()?;
    let files_in_shell = crate::files::has_preview(s)
        && s.pending_selection().is_none()
        && !crate::preview::has_active_preview(s)
        && !crate::git::has_preview(s);
    if !ui.detached && !files_in_shell {
        return None;
    }
    if ui.presentation.source || ui.presentation.search.open {
        return None;
    }
    if ui.document_kind() != Some(Kind::Text(Format::Html)) {
        return None;
    }
    let text = ui.document.edit().text.clone();
    let key = RenderKey::of(
        ui.document.scope(),
        &target.directory,
        &target.path,
        ui.document.revision(),
        &text,
    );
    Some((key, target.path.clone(), text))
}

#[cfg(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux",
    target_arch = "wasm32"
))]
fn fallback_to_source(s: &mut State, tx: &mut Tx) {
    s.html_preview.close_inner();
    if let Some(ui) = s.files.as_mut() {
        ui.presentation.source = true;
    }
    tx.instant();
}

pub(crate) fn sync(s: &mut State, tx: &mut Tx) -> bool {
    let Some((key, title, html)) = active_html_snapshot(s) else {
        if s.html_preview.active_key.is_some() || s.html_preview.viewport.is_some() {
            s.html_preview.close_inner();
            return true;
        }
        return false;
    };

    let detached = s.files.as_ref().is_some_and(|ui| ui.detached);
    let viewport = s
        .html_preview
        .viewport
        .filter(|(doc, floating, _)| *doc == key.document && *floating == detached);
    let visible = viewport.is_some()
        && if detached {
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            {
                let min = |w: &Option<rune::WindowHandle>| {
                    w.as_ref()
                        .and_then(rune::WindowHandle::placement)
                        .is_some_and(|p| p.minimized)
                };
                s.document_window.visible
                    && !min(&s.document_window.handle)
                    && !(cfg!(target_os = "windows") && min(&s.preview.window))
                    && !s
                        .files
                        .as_ref()
                        .is_some_and(|ui| ui.document.confirmation().is_some())
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
            {
                false
            }
        } else {
            !crate::preview::is_occluded(s)
        };

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        let _ = title;
        let Some(window) = target_window(s, detached) else {
            // Headless / test runtimes have no native window handle; keep preview state intact.
            s.html_preview.hide();
            return false;
        };
        let mut changed = false;
        if s.html_preview.view.is_some() && s.html_preview.in_floating_window != detached {
            s.html_preview.close_inner();
            s.html_preview.viewport = viewport;
            changed = true;
        }
        let need_create = s.html_preview.view.is_none();
        let content_changed = s.html_preview.active_key.as_ref() != Some(&key);
        if need_create {
            let parent = match crate::preview::native::parent_window(&window) {
                Ok(parent) => parent,
                Err(_) => {
                    fallback_to_source(s, tx);
                    return true;
                }
            };
            let storage = match crate::preview::native::storage_for_kind(ViewKind::OfflineHtml) {
                Ok(storage) => storage,
                Err(_) => {
                    fallback_to_source(s, tx);
                    return true;
                }
            };
            let nonce = s.html_preview.next_nonce();
            let doc = document::preview_document(&html, &nonce);
            let harness = document::desktop_preview_harness(&doc, &nonce);
            match EmbeddedWebView::create_offline_html(
                parent,
                storage.storage_directory,
                harness,
                s.wake.clone(),
            ) {
                Ok(view) => {
                    s.html_preview.view = Some(view);
                    s.html_preview.ready = false;
                    s.html_preview.in_floating_window = detached;
                    s.html_preview.active_key = Some(key);
                    s.html_preview.last_geometry = Some(DesktopGeometry::Hidden);
                    changed = true;
                }
                Err(_) => {
                    fallback_to_source(s, tx);
                    return true;
                }
            }
        } else if content_changed {
            let nonce = s.html_preview.next_nonce();
            let doc = document::preview_document(&html, &nonce);
            let harness = document::desktop_preview_harness(&doc, &nonce);
            let loaded = s
                .html_preview
                .view
                .as_mut()
                .is_some_and(|view| view.load_html(&harness).is_ok());
            if loaded {
                s.html_preview.active_key = Some(key);
                changed = true;
            } else {
                fallback_to_source(s, tx);
                return true;
            }
        }

        for event in s
            .html_preview
            .view
            .as_mut()
            .map(EmbeddedWebView::poll_events)
            .unwrap_or_default()
        {
            match event {
                WebViewEvent::Ready if !s.html_preview.ready => {
                    s.html_preview.ready = true;
                    changed = true;
                }
                WebViewEvent::NavigationBlocked | WebViewEvent::InitFailed(_) => {
                    fallback_to_source(s, tx);
                    return true;
                }
                _ => {}
            }
        }

        if visible && let Some((_, _, rect)) = viewport {
            let scale = rune_theme_codenomad::web_preview::display_scale(&window);
            if let Some(bounds) = Bounds::from_logical(rect, scale) {
                let target_geom = DesktopGeometry::Shown(bounds, scale);
                if s.html_preview.last_geometry != Some(target_geom)
                    && let Some(view) = s.html_preview.view.as_mut()
                {
                    let ok = view.set_bounds(bounds, scale).is_ok();
                    view.set_visible(ok);
                    s.html_preview.last_geometry = Some(if ok {
                        target_geom
                    } else {
                        DesktopGeometry::Hidden
                    });
                    changed = true;
                }
            } else {
                s.html_preview.hide();
            }
        } else {
            s.html_preview.hide();
        }
        changed
    }

    #[cfg(target_arch = "wasm32")]
    {
        let mut changed = false;
        let content_changed = s.html_preview.active_key.as_ref() != Some(&key);
        if s.html_preview.web.is_none() || content_changed {
            let nonce = s.html_preview.next_nonce();
            let doc = document::preview_document(&html, &nonce);
            let harness = document::preview_harness(&doc);
            s.html_preview.web = web::Frame::mount(&title, &harness, nonce, s.wake.clone());
            s.html_preview.active_key = Some(key);
            changed = true;
        }
        if s.html_preview
            .web
            .as_ref()
            .is_some_and(web::Frame::leaving_requested)
        {
            fallback_to_source(s, tx);
            return true;
        }
        if let Some(frame) = s.html_preview.web.as_mut() {
            if visible && let Some((_, _, rect)) = viewport {
                frame.set_bounds(rect);
                frame.set_visible(true);
            } else {
                frame.set_visible(false);
            }
        }
        changed
    }

    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_arch = "wasm32"
    )))]
    {
        let _ = (key, title, html, visible, tx);
        false
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::document::{LEAVING_MESSAGE_TYPE, OFFLINE_FRAME_PERMISSIONS, OFFLINE_FRAME_SANDBOX};
    use std::{cell::Cell, rc::Rc};
    use wasm_bindgen::{JsCast, JsValue, closure::Closure};
    use web_sys::{HtmlIFrameElement, MessageEvent, Window};

    pub(super) struct Frame {
        window: Window,
        iframe: HtmlIFrameElement,
        _message: Closure<dyn FnMut(MessageEvent)>,
        leaving: Rc<Cell<bool>>,
        last_rect: Option<[f32; 4]>,
        visible: bool,
    }

    impl Frame {
        pub(super) fn mount(
            title: &str,
            harness_srcdoc: &str,
            nonce: String,
            wake: codenomad_client::Wake,
        ) -> Option<Self> {
            let window = web_sys::window()?;
            let document = window.document()?;
            let body = document.body()?;
            let iframe: HtmlIFrameElement =
                document.create_element("iframe").ok()?.dyn_into().ok()?;
            iframe.set_title(title);
            let _ = iframe.set_attribute("sandbox", OFFLINE_FRAME_SANDBOX);
            let _ = iframe.set_attribute("referrerpolicy", "no-referrer");
            let _ = iframe.set_attribute("allow", OFFLINE_FRAME_PERMISSIONS);
            let _ = iframe.set_attribute(
                "style",
                "position:fixed;display:none;z-index:10;border:0;color-scheme:light dark;background:#fff;background:Canvas;",
            );
            iframe.set_srcdoc(harness_srcdoc);
            body.append_child(&iframe).ok()?;

            let leaving = Rc::new(Cell::new(false));
            let leaving_flag = Rc::clone(&leaving);
            let win_check = window.clone();
            let message = Closure::wrap(Box::new(move |event: MessageEvent| {
                if event
                    .source()
                    .as_ref()
                    .is_some_and(|src| src.dyn_ref::<Window>().is_some_and(|w| w == &win_check))
                {
                    return;
                }
                let data = event.data();
                if !data.is_object() {
                    return;
                }
                let kind = js_sys::Reflect::get(&data, &JsValue::from_str("type"))
                    .ok()
                    .and_then(|v| v.as_string());
                let msg_nonce = js_sys::Reflect::get(&data, &JsValue::from_str("nonce"))
                    .ok()
                    .and_then(|v| v.as_string());
                if kind.as_deref() == Some(LEAVING_MESSAGE_TYPE)
                    && msg_nonce.as_deref() == Some(nonce.as_str())
                {
                    leaving_flag.set(true);
                    wake();
                }
            }) as Box<dyn FnMut(MessageEvent)>);
            let _ = window
                .add_event_listener_with_callback("message", message.as_ref().unchecked_ref());

            Some(Self {
                window,
                iframe,
                _message: message,
                leaving,
                last_rect: None,
                visible: false,
            })
        }

        pub(super) fn leaving_requested(&self) -> bool {
            self.leaving.get()
        }

        pub(super) fn set_bounds(&mut self, rect: [f32; 4]) {
            if self.last_rect == Some(rect) {
                return;
            }
            let style = self.iframe.style();
            let _ = style.set_property("left", &format!("{}px", rect[0]));
            let _ = style.set_property("top", &format!("{}px", rect[1]));
            let _ = style.set_property("width", &format!("{}px", rect[2].max(0.0)));
            let _ = style.set_property("height", &format!("{}px", rect[3].max(0.0)));
            self.last_rect = Some(rect);
        }

        pub(super) fn set_visible(&mut self, visible: bool) {
            if self.visible == visible {
                return;
            }
            let _ = self
                .iframe
                .style()
                .set_property("display", if visible { "block" } else { "none" });
            self.visible = visible;
        }
    }

    impl Drop for Frame {
        fn drop(&mut self) {
            let _ = self.window.remove_event_listener_with_callback(
                "message",
                self._message.as_ref().unchecked_ref(),
            );
            self.iframe.remove();
        }
    }
}
