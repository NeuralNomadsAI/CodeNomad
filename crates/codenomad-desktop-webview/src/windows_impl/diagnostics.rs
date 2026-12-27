//! Bounded console and network CDP event buffer for Windows WebView2 previews.
//!
//! Domains, event names and memory budgets come from `diagnostic-events.generated.json`,
//! keeping separate budgets for network and page/console events so a console flood never
//! evicts request lifecycles. The same subscription keeps the last intercepted file chooser.
use super::cdp;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
    DevToolsProtocolEventReceivedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2_11, ICoreWebView2DevToolsProtocolEventReceivedEventArgs2,
    },
};
use windows_core::Interface;

pub(super) struct Spec {
    pub(super) enable: Vec<(String, Value)>,
    pub(super) events: Vec<String>,
    message_events: Vec<String>,
    ending_events: Vec<String>,
    max_events: usize,
    max_bytes: usize,
    max_read: usize,
    max_read_bytes: usize,
    max_contexts: usize,
    max_text: usize,
}

pub(super) fn spec() -> &'static Spec {
    static SPEC: OnceLock<Spec> = OnceLock::new();
    SPEC.get_or_init(|| {
        let value: Value =
            serde_json::from_str(include_str!("../../page/diagnostic-events.generated.json"))
                .expect("generated diagnostic event specification");
        let number = |key: &str| value[key].as_u64().expect("diagnostic limit") as usize;
        let names = |key: &str| {
            value[key]
                .as_array()
                .expect("diagnostic event list")
                .iter()
                .map(|event| event.as_str().expect("event").to_string())
                .collect::<Vec<_>>()
        };
        Spec {
            enable: value["enable"]
                .as_array()
                .expect("diagnostic domains")
                .iter()
                .map(|entry| {
                    (
                        entry[0].as_str().expect("domain").to_string(),
                        entry[1].clone(),
                    )
                })
                .collect(),
            events: names("events"),
            message_events: names("messageEvents"),
            ending_events: names("endingEvents"),
            max_events: number("maxEvents"),
            max_bytes: number("maxBytes"),
            max_read: number("maxRead"),
            max_read_bytes: number("maxReadBytes"),
            max_contexts: number("maxContexts"),
            max_text: number("maxText"),
        }
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Network,
    Page,
}

fn class_of(method: &str) -> Class {
    if method.starts_with("Network.") || method == "Target.detachedFromTarget" {
        Class::Network
    } else {
        Class::Page
    }
}

/// Oversized console/exception/log text is cut one character past `max_text` so the server's
/// readout still marks it as truncated.
fn shrink(method: &str, mut params: Value, max_text: usize) -> Value {
    let cut = |value: &mut Value, pointer: &str| {
        if let Some(field) = value.pointer_mut(pointer)
            && let Some(text) = field.as_str()
        {
            *field = json!(text.chars().take(max_text + 1).collect::<String>());
        }
    };
    match method {
        "Runtime.consoleAPICalled" => {
            if let Some(args) = params["args"].as_array_mut() {
                for arg in args {
                    cut(arg, "/value");
                    cut(arg, "/description");
                    if let Some(arg) = arg.as_object_mut() {
                        arg.remove("preview");
                    }
                }
            }
        }
        "Runtime.exceptionThrown" => {
            cut(&mut params, "/exceptionDetails/text");
            cut(&mut params, "/exceptionDetails/exception/description");
            if let Some(exception) = params
                .pointer_mut("/exceptionDetails/exception")
                .and_then(Value::as_object_mut)
            {
                exception.remove("preview");
            }
        }
        "Log.entryAdded" => cut(&mut params, "/entry/text"),
        _ => {}
    }
    params
}

#[derive(Default)]
struct RequestWindow {
    keys: HashSet<Arc<str>>,
    order: VecDeque<Arc<str>>,
}

impl RequestWindow {
    fn remember(&mut self, key: Arc<str>) -> bool {
        if !self.keys.insert(key.clone()) {
            return false;
        }
        if self.order.len() == spec().max_events
            && let Some(oldest) = self.order.pop_front()
        {
            self.keys.remove(&oldest);
        }
        self.order.push_back(key);
        true
    }
}

struct Event {
    sequence: u64,
    method: String,
    params: Value,
    session: Option<String>,
    size: usize,
    timestamp_ms: Option<u64>,
}

struct State {
    instance: u64,
    epoch: u64,
    sequence: u64,
    delivered: u64,
    lost_messages: u64,
    lost_requests: u64,
    recent_losses: RequestWindow,
    ended_requests: RequestWindow,
    navigation: Option<u64>,
    tallies: [(usize, usize); 2],
    events: VecDeque<Event>,
    contexts: VecDeque<(Option<String>, i64, bool)>,
    file_chooser: Option<Value>,
}

impl State {
    fn new() -> Self {
        static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
        Self {
            instance: NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed),
            epoch: 1,
            sequence: 0,
            delivered: 0,
            lost_messages: 0,
            lost_requests: 0,
            recent_losses: RequestWindow::default(),
            ended_requests: RequestWindow::default(),
            navigation: None,
            tallies: [(0, 0); 2],
            events: VecDeque::new(),
            contexts: VecDeque::new(),
            file_chooser: None,
        }
    }

    fn track(&mut self, method: &str, params: &Value, session: Option<&str>, max: usize) {
        let session = session.map(str::to_string);
        match method {
            "Runtime.executionContextCreated" => {
                let Some(id) = params["context"]["id"].as_i64() else {
                    return;
                };
                let aux = &params["context"]["auxData"];
                let page = aux["frameId"].is_string() && aux["isDefault"] == true;
                self.contexts
                    .retain(|(owner, context, _)| *owner != session || *context != id);
                self.contexts.push_back((session, id, page));
                if self.contexts.len() > max {
                    self.contexts.pop_front();
                }
            }
            "Runtime.executionContextDestroyed" => {
                let id = params["executionContextId"].as_i64();
                self.contexts
                    .retain(|(owner, context, _)| *owner != session || Some(*context) != id);
            }
            "Runtime.executionContextsCleared" => {
                self.contexts.retain(|(owner, ..)| *owner != session);
            }
            "Target.detachedFromTarget" => {
                let detached = params["sessionId"].as_str().map(str::to_string);
                if detached.is_some() {
                    self.contexts.retain(|(owner, ..)| *owner != detached);
                }
            }
            _ => {}
        }
    }

    fn lose(&mut self, method: &str, params: &Value, session: Option<&str>) {
        let spec = spec();
        if spec.message_events.iter().any(|event| event == method) {
            self.lost_messages += 1;
            return;
        }
        if method == "Target.detachedFromTarget"
            && let Some(frame) = params["sessionId"].as_str()
        {
            self.ended_requests.remember(format!("{frame}:*").into());
            return;
        }
        let (Class::Network, Some(request)) = (class_of(method), params["requestId"].as_str())
        else {
            return;
        };
        let key: Arc<str> = format!("{}:{request}", session.unwrap_or_default()).into();
        if self.recent_losses.remember(key.clone()) {
            self.lost_requests += 1;
        }
        if spec.ending_events.iter().any(|event| event == method) {
            self.ended_requests.remember(key);
        }
    }
}

#[derive(Clone)]
pub(super) struct Buffer(Arc<Mutex<State>>);

impl Buffer {
    pub(super) fn new() -> Self {
        Self(Arc::new(Mutex::new(State::new())))
    }

    pub(super) fn record(&self, method: &str, params: &str, session: Option<&str>) {
        let spec = spec();
        if !spec.events.iter().any(|event| event == method) {
            return;
        }
        let Ok(mut value) = serde_json::from_str::<Value>(params) else {
            return;
        };
        let Ok(mut buffer) = self.0.lock() else {
            return;
        };
        buffer.track(method, &value, session, spec.max_contexts);
        let mut size = params.len();
        if size > spec.max_read_bytes {
            value = shrink(method, value, spec.max_text);
            size = value.to_string().len();
            if size > spec.max_read_bytes {
                buffer.lose(method, &value, session);
                return;
            }
        }
        let class = class_of(method) as usize;
        buffer.sequence += 1;
        let sequence = buffer.sequence;
        buffer.events.push_back(Event {
            sequence,
            method: method.to_string(),
            params: value,
            session: session.map(str::to_string),
            size,
            timestamp_ms: (method == "Network.webSocketCreated").then(|| {
                std::time::UNIX_EPOCH
                    .elapsed()
                    .unwrap_or_default()
                    .as_millis() as u64
            }),
        });
        buffer.tallies[class].0 += 1;
        buffer.tallies[class].1 += size;
        while buffer.tallies[class].0 > spec.max_events || buffer.tallies[class].1 > spec.max_bytes
        {
            let Some(index) = buffer
                .events
                .iter()
                .position(|event| class_of(&event.method) as usize == class)
            else {
                break;
            };
            let Some(event) = buffer.events.remove(index) else {
                break;
            };
            buffer.tallies[class].0 -= 1;
            buffer.tallies[class].1 -= event.size;
            if event.sequence > buffer.delivered {
                buffer.lose(&event.method, &event.params, event.session.as_deref());
            }
        }
    }

    /// Starts a fresh epoch for a new document or an explicit open dispatch; redirects with
    /// the same navigation ID preserve the current epoch.
    pub(super) fn restart(&self, navigation: Option<u64>) {
        if let Ok(mut buffer) = self.0.lock() {
            if navigation.is_some() && buffer.navigation == navigation {
                return;
            }
            buffer.navigation = navigation;
            buffer.file_chooser = None;
            buffer.events.clear();
            buffer.tallies = [(0, 0); 2];
            buffer.epoch += 1;
            buffer.delivered = buffer.sequence;
            buffer.lost_messages = 0;
            buffer.lost_requests = 0;
            buffer.recent_losses = RequestWindow::default();
            buffer.ended_requests = RequestWindow::default();
        }
    }

    /// `{backendNodeId, multiple}` of the last intercepted file chooser, or `{}`.
    pub(super) fn take_file_chooser(&self) -> Value {
        let taken = self.0.lock().ok().and_then(|mut b| b.file_chooser.take());
        taken.unwrap_or_else(|| json!({}))
    }

    /// Records the chooser and holds its input, which may be detached, against garbage
    /// collection until the next chooser or the document's end.
    fn open_file_chooser(&self, core: &ICoreWebView2, params: &str) {
        const GROUP: &str = "codenomad-file-chooser";
        let Ok(event) = serde_json::from_str::<Value>(params) else {
            return;
        };
        let Some(node) = event["backendNodeId"].as_u64() else {
            return;
        };
        if let Ok(mut buffer) = self.0.lock() {
            let multiple = event["mode"] == "selectMultiple";
            buffer.file_chooser = Some(json!({ "backendNodeId": node, "multiple": multiple }));
        }
        let group = json!({ "objectGroup": GROUP });
        let _ = cdp::send(core, "Runtime.releaseObjectGroup", group, |_| {});
        let held = json!({ "backendNodeId": node, "objectGroup": GROUP });
        let _ = cdp::send(core, "DOM.resolveNode", held, |_| {});
    }

    pub(super) fn read(&self, after: u64) -> Value {
        let spec = spec();
        let Ok(mut buffer) = self.0.lock() else {
            return json!({
                "epoch": "0:0",
                "events": [],
                "next": after,
                "lost": { "messages": 0, "requests": 0 },
                "lostRequests": [],
                "more": false,
                "contexts": [],
            });
        };
        let first = buffer
            .events
            .front()
            .map_or(buffer.sequence + 1, |event| event.sequence);
        let mut next = after.max(first.saturating_sub(1));
        let (mut events, mut bytes) = (Vec::new(), 0);
        for entry in &buffer.events {
            if entry.sequence <= after {
                continue;
            }
            if events.len() >= spec.max_read || bytes + entry.size > spec.max_read_bytes {
                break;
            }
            let mut event = json!({ "method": entry.method, "params": entry.params });
            if let Some(session) = &entry.session {
                event["session"] = json!(session);
            }
            if let Some(timestamp) = entry.timestamp_ms {
                event["timestampMs"] = json!(timestamp);
            }
            events.push(event);
            bytes += entry.size;
            next = entry.sequence;
        }
        buffer.delivered = buffer.delivered.max(next);
        json!({
            "epoch": format!("{}:{}", buffer.instance, buffer.epoch),
            "events": events,
            "next": next,
            "lost": { "messages": buffer.lost_messages, "requests": buffer.lost_requests },
            "lostRequests": buffer.ended_requests.order.iter().map(AsRef::as_ref).collect::<Vec<_>>(),
            "more": next < buffer.sequence,
            "contexts": buffer.contexts.iter().map(|(session, id, page)| {
                let mut context = json!({ "id": id, "page": page });
                if let Some(session) = session {
                    context["session"] = json!(session);
                }
                context
            }).collect::<Vec<_>>(),
        })
    }
}

/// Subscribes to CDP console/network events on a WebPreview WebView2 instance, including
/// out-of-process iframe sessions, and to the top session's file chooser.
pub(super) fn install(core: &ICoreWebView2, buffer: &Buffer) {
    const ATTACHED: &str = "Target.attachedToTarget";
    const CHOOSER: &str = "Page.fileChooserOpened";
    let host = [ATTACHED.to_string(), CHOOSER.to_string()];
    for method in spec().events.iter().chain(&host) {
        let name = CoTaskMemPWSTR::from(method.as_str());
        // SAFETY: `core` is a live STA WebView2 handle.
        let Ok(receiver) =
            (unsafe { core.GetDevToolsProtocolEventReceiver(*name.as_ref().as_pcwstr()) })
        else {
            continue;
        };
        let buffer = buffer.clone();
        let method = method.clone();
        let handler =
            DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let session_id = args
                    .cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()
                    .ok()
                    .and_then(|session| {
                        let mut raw = Default::default();
                        // SAFETY: COM getter allocates a CoTaskMem PWSTR owned by `CoTaskMemPWSTR`.
                        unsafe { session.SessionId(&mut raw) }
                            .ok()
                            .map(|()| CoTaskMemPWSTR::from(raw).to_string())
                    })
                    .unwrap_or_default();
                let mut parameters = Default::default();
                // SAFETY: COM getter allocates a CoTaskMem PWSTR owned by `CoTaskMemPWSTR`.
                if unsafe { args.ParameterObjectAsJson(&mut parameters) }.is_err() {
                    return Ok(());
                }
                let parameters = CoTaskMemPWSTR::from(parameters).to_string();
                if method == CHOOSER {
                    if let Some(core) = sender {
                        buffer.open_file_chooser(&core, &parameters);
                    }
                    return Ok(());
                }
                if method == ATTACHED {
                    if let Ok(value) = serde_json::from_str::<Value>(&parameters)
                        && let (Some(child), Some(core)) = (value["sessionId"].as_str(), sender)
                        && let Ok(core11) = core.cast::<ICoreWebView2_11>()
                    {
                        let kind = value["targetInfo"]["type"].as_str().unwrap_or_default();
                        let mut commands: Vec<(String, String)> = if kind == "iframe" {
                            spec()
                                .enable
                                .iter()
                                .map(|(command, params)| (command.clone(), params.to_string()))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        commands.push(("Runtime.runIfWaitingForDebugger".into(), "{}".into()));
                        let child_session = CoTaskMemPWSTR::from(child);
                        for (command, params) in &commands {
                            let command_w = CoTaskMemPWSTR::from(command.as_str());
                            let params_w = CoTaskMemPWSTR::from(params.as_str());
                            let done = CallDevToolsProtocolMethodCompletedHandler::create(
                                Box::new(|_, _| Ok(())),
                            );
                            let _ = unsafe {
                                core11.CallDevToolsProtocolMethodForSession(
                                    *child_session.as_ref().as_pcwstr(),
                                    *command_w.as_ref().as_pcwstr(),
                                    *params_w.as_ref().as_pcwstr(),
                                    &done,
                                )
                            };
                        }
                        if kind == "worker" {
                            let detach_m = CoTaskMemPWSTR::from("Target.detachFromTarget");
                            let detach_p = CoTaskMemPWSTR::from(
                                json!({ "sessionId": child }).to_string().as_str(),
                            );
                            let done = CallDevToolsProtocolMethodCompletedHandler::create(
                                Box::new(|_, _| Ok(())),
                            );
                            let _ = unsafe {
                                core.CallDevToolsProtocolMethod(
                                    *detach_m.as_ref().as_pcwstr(),
                                    *detach_p.as_ref().as_pcwstr(),
                                    &done,
                                )
                            };
                        }
                    }
                    return Ok(());
                }
                let session = (!session_id.is_empty()).then_some(session_id.as_str());
                buffer.record(&method, &parameters, session);
                Ok(())
            }));
        let mut token = 0;
        let _ = unsafe { receiver.add_DevToolsProtocolEventReceived(&handler, &mut token) };
    }
    for (command, params) in &spec().enable {
        let method_w = CoTaskMemPWSTR::from(command.as_str());
        let params_w = CoTaskMemPWSTR::from(params.to_string().as_str());
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe {
            core.CallDevToolsProtocolMethod(
                *method_w.as_ref().as_pcwstr(),
                *params_w.as_ref().as_pcwstr(),
                &done,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_flood_preserves_network_events_and_oversized_text_is_shrunk() {
        let buffer = Buffer::new();
        buffer.record("Network.loadingFinished", r#"{"requestId":"r1"}"#, None);
        for _ in 0..spec().max_events + 3 {
            buffer.record("Runtime.consoleAPICalled", r#"{"args":[]}"#, None);
        }
        let read = buffer.read(0);
        assert_eq!(read["events"][0]["method"], "Network.loadingFinished");
        assert_eq!(read["lost"]["messages"], 3);

        let wide = Buffer::new();
        let text = "x".repeat(spec().max_read_bytes + 1);
        let params = json!({ "args": [{ "type": "string", "value": text }] }).to_string();
        wide.record("Runtime.consoleAPICalled", &params, None);
        let kept = wide.read(0);
        assert_eq!(
            kept["events"][0]["params"]["args"][0]["value"]
                .as_str()
                .unwrap()
                .len(),
            spec().max_text + 1
        );
    }

    #[test]
    fn restart_clears_events_advances_epoch_and_keeps_live_contexts() {
        let buffer = Buffer::new();
        buffer.record(
            "Runtime.executionContextCreated",
            &json!({ "context": { "id": 1, "auxData": { "frameId": "f", "isDefault": true } } })
                .to_string(),
            None,
        );
        buffer.record("Log.entryAdded", r#"{"entry":{"text":"old"}}"#, None);
        let before = buffer.read(0);
        assert_eq!(before["events"].as_array().unwrap().len(), 2);

        buffer.restart(Some(10));
        // Same navigation ID (redirect) keeps the epoch.
        buffer.record("Log.entryAdded", r#"{"entry":{"text":"redirect"}}"#, None);
        buffer.restart(Some(10));
        let after = buffer.read(0);
        assert_ne!(after["epoch"], before["epoch"]);
        assert_eq!(after["events"].as_array().unwrap().len(), 1);
        assert_eq!(after["contexts"], json!([{ "id": 1, "page": true }]));

        // Explicit open restart (`None`) always advances the epoch.
        buffer.restart(None);
        let reopened = buffer.read(0);
        assert_ne!(reopened["epoch"], after["epoch"]);
        assert!(reopened["events"].as_array().unwrap().is_empty());
    }

    #[test]
    fn recent_endings_survive_more_than_one_buffer_of_losses() {
        let buffer = Buffer::new();
        let max = spec().max_events;
        for i in 0..max {
            buffer.record(
                "Network.loadingFinished",
                &format!(r#"{{"requestId":"{i}"}}"#),
                None,
            );
        }
        buffer.record(
            "Network.loadingFailed",
            r#"{"requestId":"live"}"#,
            Some("child"),
        );
        buffer.record(
            "Network.loadingFinished",
            r#"{"requestId":"live"}"#,
            Some("child"),
        );
        buffer.record(
            "Target.detachedFromTarget",
            r#"{"sessionId":"frame"}"#,
            None,
        );
        for _ in 0..max {
            buffer.record(
                "Network.responseReceivedExtraInfo",
                r#"{"requestId":"x"}"#,
                None,
            );
        }
        let read = buffer.read(0);
        assert_eq!(read["lost"]["requests"], max + 1);
        let endings = read["lostRequests"].as_array().unwrap();
        assert_eq!(endings.len(), max);
        assert!(endings.contains(&json!("child:live")));
        assert!(endings.contains(&json!("frame:*")));
        assert!(!endings.contains(&json!(":0")));
        buffer.restart(None);
        let read = buffer.read(0);
        assert_eq!(read["lost"]["requests"], 0);
        assert_eq!(read["lostRequests"], json!([]));
    }

    #[test]
    fn websocket_creation_keeps_its_capture_time() {
        let buffer = Buffer::new();
        let now = || std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
        let before = now();
        buffer.record("Network.webSocketCreated", r#"{"requestId":"ws"}"#, None);
        let after = now();
        let timestamp = buffer.read(0)["events"][0]["timestampMs"].as_u64().unwrap();
        assert!((before..=after).contains(&timestamp));
        assert_eq!(buffer.read(0)["events"][0]["timestampMs"], timestamp);
    }

    #[test]
    fn lost_ending_events_and_detached_frames_are_reported() {
        let buffer = Buffer::new();
        buffer.record(
            "Target.detachedFromTarget",
            r#"{"sessionId":"frame"}"#,
            None,
        );
        buffer.record("Network.loadingFinished", r#"{"requestId":"r2"}"#, None);
        for _ in 0..spec().max_events + 2 {
            buffer.record(
                "Network.responseReceivedExtraInfo",
                r#"{"requestId":"x"}"#,
                None,
            );
        }
        let read = buffer.read(0);
        let mut lost: Vec<_> = read["lostRequests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect();
        lost.sort();
        assert_eq!(lost, vec![":r2", "frame:*"]);
    }
}
