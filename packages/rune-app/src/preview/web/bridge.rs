use crate::preview::bridge::{self, FrameScope, Message, steps::FrameSteps};
use codenomad_client::runtime::Instant;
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
    let document = read(value, "documentID", 32).filter(|id| !id.is_empty())?;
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
            let reload = js_sys::Reflect::get(value, &"reload".into()).ok()?;
            result["reload"] = reload.as_bool().into();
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
        "codenomad-preview-visit-intent"
        | "codenomad-preview-pageshow"
        | "codenomad-preview-pagehide" => {}
        _ => return None,
    }
    Some(result)
}

// A fast navigation can leave a window message without a source. Bind the
// one-bit visit signal while the sending document can still be authenticated.
#[derive(Default)]
struct VisitIntent {
    at: Rc<Cell<Option<Instant>>>,
    port: Option<(JsValue, Closure<dyn FnMut()>)>,
}

impl VisitIntent {
    fn bind(&mut self, event: &MessageEvent) {
        *self = Self::default();
        let Some(port) = event.ports().iter().next() else {
            return;
        };
        let at = self.at.clone();
        let message = Closure::<dyn FnMut()>::new(move || at.set(Some(Instant::now())));
        if js_sys::Reflect::set(&port, &"onmessage".into(), message.as_ref()) == Ok(true) {
            self.port = Some((port, message));
        }
    }
}

impl Drop for VisitIntent {
    fn drop(&mut self) {
        if let Some((port, _)) = &self.port {
            let _ = js_sys::Reflect::set(port, &"onmessage".into(), &JsValue::NULL);
        }
    }
}

pub(super) struct FrameBridge {
    window: Window,
    scope: Rc<FrameScope>,
    document: Rc<RefCell<bridge::Document>>,
    history: Rc<RefCell<FrameSteps>>,
    mode: Rc<Cell<bool>>,
    visible: Rc<Cell<bool>>,
    events: Rc<RefCell<VecDeque<Message>>>,
    message: Closure<dyn FnMut(MessageEvent)>,
    load: Closure<dyn FnMut()>,
    iframe: HtmlIFrameElement,
}

impl FrameBridge {
    fn attach(
        iframe: &HtmlIFrameElement,
        scope: FrameScope,
        wake: codenomad_client::Wake,
    ) -> Option<Self> {
        let scope = Rc::new(scope);
        let window = iframe.owner_document()?.default_view()?;
        let events = Rc::new(RefCell::new(VecDeque::new()));
        let mode = Rc::new(Cell::new(false));
        let visible = Rc::new(Cell::new(false));
        let document = Rc::new(RefCell::new(bridge::Document::default()));
        let history = Rc::new(RefCell::new(FrameSteps::default()));
        let message = Closure::new({
            let iframe = iframe.clone();
            let scope = scope.clone();
            let events = events.clone();
            let mode = mode.clone();
            let visible = visible.clone();
            let document = document.clone();
            let history = history.clone();
            let last_history_length = Cell::new(None);
            let mut visit_intent = VisitIntent::default();
            move |event: MessageEvent| {
                let Some(source) = iframe.content_window() else {
                    return;
                };
                let same_window = event
                    .source()
                    .is_some_and(|sender| js_sys::Object::is(sender.as_ref(), source.as_ref()));
                let origin = web_sys::MessageEvent::origin(&event);
                if !scope.accepts_sender(same_window, &origin) {
                    return;
                }
                let Some(data) = message_fields(&event.data()) else {
                    return;
                };
                if data["base"] == scope.base
                    && data["documentID"].as_str() == document.borrow().current()
                {
                    match data["type"].as_str() {
                        Some("codenomad-preview-visit-intent") => {
                            visit_intent.at.set(Some(Instant::now()));
                            return;
                        }
                        Some("codenomad-preview-pageshow" | "codenomad-preview-pagehide") => {
                            history.borrow_mut().ready =
                                data["type"] == "codenomad-preview-pageshow";
                            return;
                        }
                        _ => {}
                    }
                }
                if let Some(mut message) = bridge::route(&scope.base, mode.get(), &data)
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
                            && visit_intent.at.take().is_some_and(|at| {
                                at.elapsed() < std::time::Duration::from_secs(30)
                            });
                        if rotated {
                            history.borrow_mut().ready = false;
                            visit_intent.bind(&event);
                            // An inline script can focus a field well before the last image loads.
                            post_visibility(&iframe, &scope, visible.get());
                        }
                        // A reload can have a fresh entry key even after a gesture.
                        // Without a gesture the same length can also mean location.replace().
                        if rotated
                            && previous_length == length
                            && (!visit || data["reload"] == true)
                            && *action == bridge::HistoryAction::Load
                        {
                            *action = bridge::HistoryAction::SameLengthLoad;
                        }
                        history.borrow_mut().record(key, *action);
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
            let history = history.clone();
            let mode = mode.clone();
            let visible = visible.clone();
            let scope = scope.clone();
            move || {
                history.borrow_mut().loaded();
                post_visibility(&iframe, &scope, visible.get());
                post_comment_mode(&iframe, &scope, mode.get());
            }
        });
        let bridge = Self {
            window,
            scope,
            document,
            history,
            mode,
            visible,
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
            if !enabled {
                self.events
                    .borrow_mut()
                    .retain(|event| !matches!(event, Message::Select(_)));
            }
            post_comment_mode(&self.iframe, &self.scope, enabled);
        }
    }

    pub(super) fn set_visible(&self, visible: bool) {
        self.visible.set(visible);
        post_visibility(&self.iframe, &self.scope, visible);
    }

    pub(super) fn drain(&self) -> Vec<Message> {
        self.events.borrow_mut().drain(..).collect()
    }

    pub(super) fn document(&self) -> Option<String> {
        self.document.borrow().current().map(str::to_owned)
    }

    pub(super) fn document_ready(&self) -> bool {
        self.history.borrow().ready
    }

    pub(super) fn step(&self, entry: &str, forward: bool) -> bool {
        if !self.history.borrow().can_step(entry) {
            return false;
        }
        post(
            &self.iframe,
            &self.scope,
            "codenomad-preview-history-step",
            "delta",
            &JsValue::from(if forward { 1 } else { -1 }),
        )
    }
}

pub(super) fn fenced_guest(
    shell: &HtmlIFrameElement,
    src: &str,
    wake: codenomad_client::Wake,
) -> Option<FrameBridge> {
    let url = url::Url::parse(src).ok()?;
    let doc = shell.content_document()?;
    // The trusted wrapper's frame-src governs the sandboxed guest's subsequent navigations
    // as well as its initial source. A foreign document cannot inherit the guest's WindowProxy.
    let location = web_sys::window()?.location();
    let owner_origin = web_sys::Location::origin(&location).ok()?;
    let scope = FrameScope::new(&url, &owner_origin)?;
    let (path, origin) = bridge::frame_csp(&url, &scope.base, &owner_origin)?;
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
    // wasm-bindgen checks against the host realm's HTMLIFrameElement constructor.
    // The wrapper adopts the guest on append, before its navigation starts.
    let guest = shell
        .owner_document()?
        .create_element("iframe")
        .ok()?
        .dyn_into::<HtmlIFrameElement>()
        .ok()?;
    guest
        .set_attribute("sandbox", super::sandbox(scope.dedicated_origin.is_some()))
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
    FrameBridge::attach(&guest, scope, wake)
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

fn post_comment_mode(iframe: &HtmlIFrameElement, scope: &FrameScope, enabled: bool) {
    post(
        iframe,
        scope,
        "codenomad-preview-comment-mode",
        "enabled",
        &JsValue::from_bool(enabled),
    );
}

fn post_visibility(iframe: &HtmlIFrameElement, scope: &FrameScope, visible: bool) {
    post(
        iframe,
        scope,
        "codenomad-preview-visibility",
        "visible",
        &JsValue::from_bool(visible),
    );
}

fn post(
    iframe: &HtmlIFrameElement,
    scope: &FrameScope,
    kind: &str,
    key: &str,
    value: &JsValue,
) -> bool {
    if let Some(window) = iframe.content_window() {
        let data = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&data, &"type".into(), &kind.into());
        let _ = js_sys::Reflect::set(&data, &key.into(), value);
        let _ = js_sys::Reflect::set(&data, &"base".into(), &scope.base.as_str().into());
        return window
            .post_message(&data, scope.dedicated_origin.as_deref().unwrap_or("*"))
            .is_ok();
    }
    false
}
