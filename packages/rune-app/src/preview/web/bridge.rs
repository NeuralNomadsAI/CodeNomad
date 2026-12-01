use crate::preview::bridge::{self, Message};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{HtmlIFrameElement, MessageEvent, Window};

fn message_fields(value: &JsValue) -> Option<serde_json::Value> {
    let read = |object: &JsValue, key: &str, max: usize| {
        let value = js_sys::Reflect::get(object, &key.into()).ok()?;
        if !value.is_string() || js_sys::JsString::from(value.clone()).length() > max as u32 {
            return None;
        }
        value.as_string()
    };
    let kind = read(value, "type", 40)?;
    let base = read(value, "base", 128)?;
    let document = read(value, "documentID", 32)?;
    let mut result = serde_json::json!({ "type": kind, "base": base, "documentID": document });
    match kind.as_str() {
        "codenomad-preview-location" => {
            result["path"] = read(value, "path", 2048)?.into();
            result["action"] = read(value, "action", 10)?.into();
            result["entryID"] = read(value, "entryID", 32)?.into();
            let length = js_sys::Reflect::get(value, &"historyLength".into())
                .ok()?
                .as_f64()?;
            if !(1.0..=u32::MAX as f64).contains(&length) || length.fract() != 0.0 {
                return None;
            }
            result["historyLength"] = (length as u32).into();
        }
        "codenomad-preview-comment" => {
            result["kind"] = read(value, "kind", 10)?.into();
            if result["kind"] != "select" {
                return None;
            }
            let target = js_sys::Reflect::get(value, &"target".into()).ok()?;
            result["target"] = serde_json::json!({
                "pagePath": read(&target, "pagePath", 2048)?,
                "tagName": read(&target, "tagName", 128)?,
                "text": read(&target, "text", 512),
                "ariaLabel": read(&target, "ariaLabel", 512),
                "role": read(&target, "role", 128),
                "selector": read(&target, "selector", 1024),
            });
        }
        "codenomad-preview-visit-intent" => {}
        _ => return None,
    }
    Some(result)
}

pub(super) struct FrameBridge {
    window: Window,
    base: String,
    document: Rc<RefCell<bridge::Document>>,
    history: Rc<RefCell<VecDeque<String>>>,
    mode: Rc<Cell<bool>>,
    events: Rc<RefCell<VecDeque<Message>>>,
    message: Closure<dyn FnMut(MessageEvent)>,
    load: Closure<dyn FnMut()>,
    iframe: HtmlIFrameElement,
}

impl FrameBridge {
    pub(super) fn attach(
        iframe: &HtmlIFrameElement,
        src: &str,
        wake: codenomad_client::Wake,
    ) -> Option<Self> {
        let (_, base) = proxy_scope(src)?;
        let window = iframe.owner_document()?.default_view()?;
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let mode = Rc::new(Cell::new(false));
        let document = Rc::new(RefCell::new(bridge::Document::default()));
        let history = Rc::new(RefCell::new(VecDeque::<String>::new()));
        let message = Closure::new({
            let iframe = iframe.clone();
            let base = base.clone();
            let events = events.clone();
            let mode = mode.clone();
            let document = document.clone();
            let history = history.clone();
            let last_history_length = Cell::new(None);
            let visit_intent = Cell::new(None);
            move |event: MessageEvent| {
                let Some(source) = iframe.content_window() else {
                    return;
                };
                let same_window = event
                    .source()
                    .is_some_and(|sender| js_sys::Object::is(sender.as_ref(), source.as_ref()));
                let origin = web_sys::MessageEvent::origin(&event);
                if !same_window || origin != "null" {
                    return;
                }
                let Some(data) = message_fields(&event.data()) else {
                    return;
                };
                if data["type"] == "codenomad-preview-visit-intent"
                    && data["base"] == base
                    && data["documentID"].as_str() == document.borrow().current()
                {
                    visit_intent.set(Some(codenomad_client::runtime::Instant::now()));
                    return;
                }
                if let Some(mut message) =
                    bridge::route(same_window, &origin, &base, mode.get(), &data)
                    && let Some(id) = data["documentID"].as_str()
                {
                    let mut doc = document.borrow_mut();
                    let rotated = doc.current() != Some(id);
                    if !doc.admit(id, &message) {
                        return;
                    }
                    if let Message::Location(_, key, action) = &mut message {
                        let length = data["historyLength"].as_u64();
                        let previous_length = last_history_length.replace(length);
                        let visit = rotated
                            && visit_intent.take().is_some_and(|at| {
                                at.elapsed() < std::time::Duration::from_secs(30)
                            });
                        // A different document with a new key and no new stack slot
                        // can be a location.replace(), rather than another visit.
                        if rotated
                            && previous_length == length
                            && !visit
                            && *action == bridge::HistoryAction::Load
                        {
                            *action = bridge::HistoryAction::SameLengthLoad;
                        }
                        let mut history = history.borrow_mut();
                        if !history.contains(key) {
                            if history.len() == 128 {
                                history.pop_front();
                            }
                            history.push_back(key.clone());
                        }
                    }
                    let mut events = events.borrow_mut();
                    if rotated {
                        events.retain(|message| !matches!(message, Message::Select(_)));
                    }
                    if events.len() == 32 {
                        events.pop_front();
                    }
                    events.push_back(message);
                    wake();
                }
            }
        });
        let load = Closure::new({
            let iframe = iframe.clone();
            let mode = mode.clone();
            let base = base.clone();
            move || post_comment_mode(&iframe, &base, mode.get())
        });
        let bridge = Self {
            window,
            base,
            document,
            history,
            mode,
            events,
            message,
            load,
            iframe: iframe.clone(),
        };
        bridge
            .window
            .add_event_listener_with_callback("message", bridge.message.as_ref().unchecked_ref())
            .ok()?;
        bridge
            .iframe
            .add_event_listener_with_callback("load", bridge.load.as_ref().unchecked_ref())
            .ok()?;
        Some(bridge)
    }

    pub(super) fn set_comment_mode(&self, enabled: bool) {
        if self.mode.replace(enabled) != enabled {
            post_comment_mode(&self.iframe, &self.base, enabled);
        }
    }

    pub(super) fn drain(&self) -> Vec<Message> {
        self.events.borrow_mut().drain(..).collect()
    }

    pub(super) fn document(&self) -> Option<String> {
        self.document.borrow().current().map(str::to_owned)
    }

    pub(super) fn step(&self, entry: &str, forward: bool) -> bool {
        if !self.history.borrow().iter().any(|key| key == entry) {
            return false;
        }
        post(
            &self.iframe,
            &self.base,
            "codenomad-preview-history-step",
            "delta",
            &JsValue::from(if forward { 1 } else { -1 }),
        )
    }
}

fn proxy_scope(src: &str) -> Option<(url::Url, String)> {
    let url = url::Url::parse(src).ok()?;
    let token = url.path().strip_prefix("/previews/")?.split('/').next()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || token.is_empty()
        || !token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    let base = format!("/previews/{token}");
    Some((url, base))
}

pub(super) fn fenced_guest(shell: &HtmlIFrameElement, src: &str) -> Option<HtmlIFrameElement> {
    let (url, base) = proxy_scope(src)?;
    let doc = shell.content_document()?;
    // The trusted wrapper's frame-src governs the sandboxed guest's subsequent navigations
    // as well as its initial source. A foreign document cannot inherit the guest's WindowProxy.
    let location = web_sys::window()?.location();
    let owner_origin = web_sys::Location::origin(&location).ok()?;
    let (path, origin) = bridge::frame_csp(&url, &base, &owner_origin)?;
    let head = doc.query_selector("head").ok()??;
    for policy in std::iter::once(path.as_str()).chain(origin) {
        let csp = doc.create_element("meta").ok()?;
        csp.set_attribute("http-equiv", "Content-Security-Policy")
            .ok()?;
        csp.set_attribute("content", policy).ok()?;
        head.append_child(&csp).ok()?;
    }
    let body = doc.body()?;
    body.style().set_property("margin", "0").ok()?;
    body.style().set_property("overflow", "hidden").ok()?;
    let guest = doc
        .create_element("iframe")
        .ok()?
        .dyn_into::<HtmlIFrameElement>()
        .ok()?;
    guest
        .set_attribute("sandbox", super::WEB_PREVIEW_SANDBOX)
        .ok()?;
    guest
        .set_attribute("allow", "microphone 'none'; camera 'none'")
        .ok()?;
    guest.set_attribute("referrerpolicy", "no-referrer").ok()?;
    guest
        .set_attribute("style", "display:block;width:100vw;height:100vh;border:0")
        .ok()?;
    guest.set_title(crate::strings::t("sessionPreview.title"));
    guest.set_src(url.as_str());
    body.append_child(&guest).ok()?;
    Some(guest)
}

impl Drop for FrameBridge {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("message", self.message.as_ref().unchecked_ref());
        let _ = self
            .iframe
            .remove_event_listener_with_callback("load", self.load.as_ref().unchecked_ref());
    }
}

fn post_comment_mode(iframe: &HtmlIFrameElement, base: &str, enabled: bool) {
    post(
        iframe,
        base,
        "codenomad-preview-comment-mode",
        "enabled",
        &JsValue::from_bool(enabled),
    );
}

fn post(iframe: &HtmlIFrameElement, base: &str, kind: &str, key: &str, value: &JsValue) -> bool {
    if let Some(window) = iframe.content_window() {
        let data = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&data, &"type".into(), &kind.into());
        let _ = js_sys::Reflect::set(&data, &key.into(), value);
        let _ = js_sys::Reflect::set(&data, &"base".into(), &base.into());
        return window.post_message(&data, "*").is_ok();
    }
    false
}
