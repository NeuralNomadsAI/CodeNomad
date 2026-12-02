//! Console and network readouts of one preview tab, ported from OpenCode's browser diagnostics
//! machine (`diagnostics.ts` / `diagnostics-machine.ts`) so CodeNomad's previews report
//! console entries and network hops identically to OpenCode's own browser.
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use base64::Engine;
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) const MAX_RETAINED_MESSAGES: usize = 500;
pub(super) const MAX_RETAINED_REQUESTS: usize = 500;
pub(super) const MAX_STASHED_CHAINS: usize = 128;
pub(super) const MAX_WIRE_QUEUE: usize = 16;
const MAX_TEXT: usize = 100_000;
const MAX_CONSOLE_TEXT: usize = 2_000;
const MAX_BODY_CHARS: usize = 20_000;

const LEVELS: [&str; 4] = ["debug", "info", "warning", "error"];
const RESOURCE_TYPES: [&str; 11] = [
    "document",
    "stylesheet",
    "image",
    "media",
    "font",
    "script",
    "xhr",
    "fetch",
    "eventsource",
    "websocket",
    "manifest",
];
const REDACTED_HEADERS: [&str; 4] = ["cookie", "set-cookie", "authorization", "proxy-authorization"];

fn level_rank(level: &str) -> usize {
    LEVELS.iter().position(|&l| l == level).unwrap_or(1)
}

fn resource_type(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    RESOURCE_TYPES.iter().copied().find(|&kind| kind == lower).unwrap_or("other")
}

fn clip(text: &str, max: usize) -> (String, bool) {
    let mut out = String::new();
    let mut count = 0;
    let mut truncated = false;
    for ch in text.chars() {
        if count >= max {
            truncated = true;
            break;
        }
        out.push(ch);
        count += 1;
    }
    (out, truncated)
}

fn extension_origin(input: Option<&str>) -> bool {
    let Some(input) = input.filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(url) = reqwest::Url::parse(input) else {
        return false;
    };
    let scheme = if url.scheme() == "blob" {
        reqwest::Url::parse(url.path())
            .map(|inner| inner.scheme().to_owned())
            .unwrap_or_else(|_| url.scheme().to_owned())
    } else {
        url.scheme().to_owned()
    };
    matches!(
        scheme.as_str(),
        "chrome-extension" | "moz-extension" | "safari-web-extension" | "ms-browser-extension" | "extension"
    )
}

fn extension_source(url: Option<&str>, stack: Option<&Value>) -> bool {
    if extension_origin(url) {
        return true;
    }
    let mut trace = stack;
    let mut depth = 0;
    while let Some(current) = trace
        && depth < 32
    {
        if current["callFrames"]
            .as_array()
            .is_some_and(|frames| frames.iter().any(|f| extension_origin(f["url"].as_str())))
        {
            return true;
        }
        trace = current.get("parent");
        depth += 1;
    }
    false
}

fn trim_headers(raw: &BTreeMap<String, String>) -> (BTreeMap<String, String>, bool) {
    let mut kept = BTreeMap::new();
    let mut size = 0usize;
    let mut truncated = raw.len() > 100;
    for (key, value) in raw.iter().take(100) {
        let (name, name_cut) = clip(&key.to_ascii_lowercase(), 2_048);
        let text = if REDACTED_HEADERS.contains(&name.as_str()) { "<redacted>".to_owned() } else { value.clone() };
        let remaining = 16_000usize.saturating_sub(size + name.len());
        if remaining == 0 {
            truncated = true;
            break;
        }
        let (bounded, val_cut) = clip(&text, 2_000.min(remaining));
        truncated |= name_cut || val_cut;
        size += name.len() + bounded.len();
        kept.insert(name, bounded);
    }
    (kept, truncated)
}

fn parse_headers(value: &Value) -> BTreeMap<String, String> {
    let Some(map) = value.as_object() else {
        return BTreeMap::new();
    };
    map.iter()
        .map(|(k, v)| {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.to_ascii_lowercase(), text)
        })
        .collect()
}

fn merge_headers(
    base: &BTreeMap<String, String>,
    overlay: &BTreeMap<String, String>,
) -> (BTreeMap<String, String>, bool) {
    let mut merged = base.clone();
    for (k, v) in overlay {
        merged.insert(k.clone(), v.clone());
    }
    trim_headers(&merged)
}

#[derive(Clone)]
struct ConsoleEntry {
    id: String,
    timestamp_ms: f64,
    level: &'static str,
    text: String,
    text_truncated: bool,
    source: Option<ConsoleSource>,
}

#[derive(Clone)]
struct ConsoleSource {
    url: String,
    line: i64,
    column: i64,
}

impl ConsoleEntry {
    fn to_json(&self) -> Value {
        let mut obj = json!({
            "id": self.id,
            "timestampMs": self.timestamp_ms,
            "level": self.level,
            "text": self.text,
            "textTruncated": self.text_truncated,
        });
        if let Some(src) = &self.source {
            obj["source"] = json!({ "url": src.url, "line": src.line, "column": src.column });
        }
        obj
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HopWire {
    Both,
    Request,
    Response,
    None,
}

#[derive(Clone)]
enum HopPhase {
    Connecting,
    Pending { started: f64 },
    Redirected { duration_ms: f64 },
    Completed { duration_ms: f64 },
    Failed { duration_ms: f64, failure: String },
}

impl HopPhase {
    fn is_open(&self) -> bool {
        matches!(self, Self::Connecting | Self::Pending { .. })
    }

    fn elapsed(&self, timestamp: Option<f64>) -> f64 {
        match (self, timestamp) {
            (Self::Pending { started }, Some(ts)) => ((ts - started) * 1000.0).max(0.0),
            _ => 0.0,
        }
    }
}

#[derive(Clone)]
struct HopResponse {
    headers: BTreeMap<String, String>,
    mime_type: String,
}

#[derive(Clone)]
struct Hop {
    extension: bool,
    id: String,
    native_id: String,
    session_id: Option<String>,
    url: String,
    method: String,
    resource_type: &'static str,
    timestamp_ms: f64,
    status_code: Option<i64>,
    request_headers: BTreeMap<String, String>,
    post_data: Option<String>,
    has_post_data: bool,
    post_data_truncated: bool,
    response: Option<HopResponse>,
    headers_truncated: bool,
    wire: HopWire,
    phase: HopPhase,
}

impl Hop {
    fn awaits_response(&self) -> bool {
        matches!(self.wire, HopWire::Both | HopWire::Response)
    }

    fn summary_json(&self) -> Value {
        let mut obj = json!({
            "id": self.id,
            "url": self.url,
            "method": self.method,
            "resourceType": self.resource_type,
            "timestampMs": self.timestamp_ms,
        });
        if let Some(code) = self.status_code {
            obj["statusCode"] = json!(code);
        }
        match &self.phase {
            HopPhase::Connecting | HopPhase::Pending { .. } => {
                obj["state"] = json!("pending");
            }
            HopPhase::Redirected { duration_ms } | HopPhase::Completed { duration_ms } => {
                obj["state"] = json!("completed");
                obj["durationMs"] = json!(duration_ms);
            }
            HopPhase::Failed { duration_ms, failure } => {
                obj["state"] = json!("failed");
                obj["durationMs"] = json!(duration_ms);
                obj["failure"] = json!(failure);
            }
        }
        obj
    }

    fn request_body_json(&self, include_body: bool, max_chars: usize) -> Value {
        if !include_body {
            return json!({ "state": "notRequested" });
        }
        if let Some(post_data) = &self.post_data {
            if post_data.is_empty() {
                return json!({ "state": "empty" });
            }
            let (text, cut) = clip(post_data, max_chars);
            return json!({ "state": "text", "text": text, "truncated": cut || self.post_data_truncated });
        }
        if self.has_post_data {
            json!({ "state": "unavailable", "reason": "notCaptured" })
        } else {
            json!({ "state": "empty" })
        }
    }

    fn response_body_plan(&self, include_body: bool) -> ResponseBodyPlan {
        if !include_body {
            return ResponseBodyPlan::Ready(json!({ "state": "notRequested" }));
        }
        if self.phase.is_open() {
            return ResponseBodyPlan::Ready(json!({ "state": "pending" }));
        }
        if matches!(self.phase, HopPhase::Redirected { .. })
            || self.response.is_none()
            || self.resource_type == "websocket"
        {
            return ResponseBodyPlan::Ready(json!({ "state": "unavailable", "reason": "notCaptured" }));
        }
        let mime = self.response.as_ref().map(|r| r.mime_type.as_str()).unwrap_or("");
        if !is_text_mime(mime) {
            return ResponseBodyPlan::Ready(json!({ "state": "unavailable", "reason": "binary" }));
        }
        ResponseBodyPlan::Fetch { native_id: self.native_id.clone(), session_id: self.session_id.clone() }
    }
}

pub(super) enum ResponseBodyPlan {
    Ready(Value),
    Fetch { native_id: String, session_id: Option<String> },
}

fn is_text_mime(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    let media = lower.split(';').next().unwrap_or("").trim();
    media.starts_with("text/")
        || matches!(
            media,
            "application/json" | "application/javascript" | "application/xml" | "application/x-www-form-urlencoded"
        )
        || (media.starts_with("application/") && (media.ends_with("+json") || media.ends_with("+xml")))
}

#[derive(Default)]
struct Chain {
    hops: Vec<Hop>,
    request_wire: VecDeque<BTreeMap<String, String>>,
    response_wire: VecDeque<(BTreeMap<String, String>, i64)>,
}

pub(super) struct Diagnostics {
    epoch: Option<String>,
    pub(super) cursor: u64,
    messages: VecDeque<ConsoleEntry>,
    request_order: VecDeque<String>,
    requests: HashMap<String, Hop>,
    chains: HashMap<String, Chain>,
    stashed: VecDeque<String>,
    contexts: HashMap<String, bool>,
    scope: String,
    sequence: u64,
    dropped_messages: u64,
    dropped_requests: u64,
    lost_messages: u64,
    lost_requests: u64,
}

impl Default for Diagnostics {
    fn default() -> Self {
        Self {
            epoch: None,
            cursor: 0,
            messages: VecDeque::new(),
            request_order: VecDeque::new(),
            requests: HashMap::new(),
            chains: HashMap::new(),
            stashed: VecDeque::new(),
            contexts: HashMap::new(),
            scope: Uuid::new_v4().to_string(),
            sequence: 0,
            dropped_messages: 0,
            dropped_requests: 0,
            lost_messages: 0,
            lost_requests: 0,
        }
    }
}

impl Diagnostics {
    /// A new tab starts with empty readouts; the host buffer cursor and contexts carry on.
    pub(super) fn forget(&mut self) {
        self.messages.clear();
        self.request_order.clear();
        self.requests.clear();
        self.chains.clear();
        self.stashed.clear();
        self.dropped_messages = 0;
        self.dropped_requests = 0;
    }

    fn clear(&mut self) {
        self.forget();
        self.contexts.clear();
        self.lost_messages = 0;
        self.lost_requests = 0;
        self.cursor = 0;
    }

    /// Ingests one diagnostic read from the preview host. Returns `false` when the host
    /// started a new epoch and the caller should re-read from cursor 0.
    pub(super) fn ingest(&mut self, read: &Value) -> bool {
        let epoch = read["epoch"].as_str().unwrap_or("");
        if self.epoch.as_deref() != Some(epoch) {
            let restart = self.epoch.is_some() && self.cursor > 0;
            self.clear();
            self.epoch = Some(epoch.to_owned());
            if restart {
                return false;
            }
        }
        let host_lost_msgs = read["lost"]["messages"].as_u64().unwrap_or(0);
        let host_lost_reqs = read["lost"]["requests"].as_u64().unwrap_or(0);
        self.dropped_messages += host_lost_msgs.saturating_sub(self.lost_messages);
        self.dropped_requests += host_lost_reqs.saturating_sub(self.lost_requests);
        self.lost_messages = host_lost_msgs;
        self.lost_requests = host_lost_reqs;

        if let Some(contexts) = read["contexts"].as_array() {
            for ctx in contexts {
                if let Some(id) = ctx["id"].as_i64() {
                    let session = ctx["session"].as_str().unwrap_or("");
                    let page = ctx["page"] == true;
                    self.contexts.insert(format!("{session}:{id}"), page);
                }
            }
        }

        if let Some(events) = read["events"].as_array() {
            for ev in events {
                let method = ev["method"].as_str().unwrap_or("");
                let session = ev["session"].as_str();
                let ts = ev["timestampMs"].as_f64();
                self.apply(method, &ev["params"], session, ts);
            }
        }

        if let Some(lost_requests) = read["lostRequests"].as_array() {
            for entry in lost_requests {
                let Some(key) = entry.as_str() else { continue };
                if let Some(prefix) = key.strip_suffix(":*") {
                    let matching: Vec<String> = self
                        .chains
                        .keys()
                        .filter(|k| k.starts_with(prefix) && k.as_bytes().get(prefix.len()) == Some(&b':'))
                        .cloned()
                        .collect();
                    for chain_key in matching {
                        self.fail_chain(&chain_key, "Frame detached.");
                    }
                } else if self.chains.contains_key(key) {
                    self.fail_chain(key, "The preview did not keep this request's later events.");
                }
            }
        }

        if read["more"] != true
            && let Some(contexts) = read["contexts"].as_array()
        {
            let live: HashSet<String> = contexts
                .iter()
                .filter_map(|ctx| {
                    let id = ctx["id"].as_i64()?;
                    let session = ctx["session"].as_str().unwrap_or("");
                    Some(format!("{session}:{id}"))
                })
                .collect();
            self.contexts.retain(|key, _| live.contains(key));
        }

        self.cursor = read["next"].as_u64().unwrap_or(self.cursor);
        true
    }

    pub(super) fn console(&self, level: Option<&str>, limit: Option<usize>) -> Value {
        let min_rank = level_rank(level.unwrap_or("info"));
        let matching: Vec<Value> = self
            .messages
            .iter()
            .filter(|entry| level_rank(entry.level) >= min_rank)
            .map(ConsoleEntry::to_json)
            .collect();
        let messages = bounded_json(&matching, limit.unwrap_or(100));
        json!({
            "messages": messages,
            "truncated": matching.len() > messages.len(),
            "dropped": self.dropped_messages,
        })
    }

    pub(super) fn list(&self, url_contains: Option<&str>, resource: Option<&str>, limit: Option<usize>) -> Value {
        let matching: Vec<Value> = self
            .request_order
            .iter()
            .filter_map(|id| self.requests.get(id))
            .filter(|hop| {
                !hop.extension
                    && url_contains.is_none_or(|needle| hop.url.contains(needle))
                    && resource.is_none_or(|kind| hop.resource_type == kind)
            })
            .map(Hop::summary_json)
            .collect();
        let requests = bounded_json(&matching, limit.unwrap_or(100));
        json!({
            "requests": requests,
            "truncated": matching.len() > requests.len(),
            "dropped": self.dropped_requests,
        })
    }

    pub(super) fn prepare_get(
        &self,
        id: &str,
        include_body: bool,
        include_response_body: bool,
        max_body_chars: Option<usize>,
    ) -> Result<(Value, ResponseBodyPlan, usize), String> {
        let Some(hop) = self.requests.get(id).filter(|h| !h.extension) else {
            return Err(
                "Request ID is no longer retained in this tab or belongs to another tab. Call browser.network.list({tabID}) and copy a current id into browser.network.get with the same tabID. Do not reload or resend a request just to inspect it."
                    .into(),
            );
        };
        let max_chars = max_body_chars.unwrap_or(MAX_BODY_CHARS).min(MAX_BODY_CHARS);
        let plan = hop.response_body_plan(include_response_body);
        let req_headers: Vec<Value> =
            hop.request_headers.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect();
        let res_headers: Vec<Value> = hop
            .response
            .as_ref()
            .map(|r| r.headers.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect())
            .unwrap_or_default();
        let base = json!({
            "request": hop.summary_json(),
            "requestHeaders": req_headers,
            "responseHeaders": res_headers,
            "headersTruncated": hop.headers_truncated,
            "requestBody": hop.request_body_json(include_body, max_chars),
        });
        Ok((base, plan, max_chars))
    }

    pub(super) fn format_fetched_body(raw: Option<&Value>, max_chars: usize) -> Value {
        let Some(body_str) = raw.and_then(|v| v["body"].as_str()) else {
            return json!({ "state": "unavailable", "reason": "backendUnavailable" });
        };
        let decoded = if raw.is_some_and(|v| v["base64Encoded"] == true) {
            base64::engine::general_purpose::STANDARD
                .decode(body_str)
                .ok()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default()
        } else {
            body_str.to_owned()
        };
        if decoded.is_empty() {
            return json!({ "state": "empty" });
        }
        let (text, truncated) = clip(&decoded, max_chars);
        json!({ "state": "text", "text": text, "truncated": truncated })
    }

    fn next_id(&mut self) -> String {
        self.sequence += 1;
        format!("{}:{}", self.scope, self.sequence)
    }

    fn add_message(&mut self, level: &'static str, text: &str, timestamp_ms: f64, source: Option<ConsoleSource>) {
        let id = self.next_id();
        let (clipped, truncated) = clip(text, MAX_CONSOLE_TEXT);
        self.messages.push_back(ConsoleEntry {
            id,
            timestamp_ms,
            level,
            text: clipped,
            text_truncated: truncated,
            source,
        });
        if self.messages.len() > MAX_RETAINED_MESSAGES {
            self.messages.pop_front();
            self.dropped_messages += 1;
        }
    }

    fn is_page_context(&self, context: Option<i64>, session: Option<&str>) -> bool {
        let Some(id) = context else { return true };
        self.contexts.get(&format!("{}:{id}", session.unwrap_or(""))).copied().unwrap_or(false)
    }

    fn apply(&mut self, method: &str, event: &Value, session: Option<&str>, timestamp_ms: Option<f64>) {
        let now_ms = timestamp_ms.unwrap_or_else(|| crate::shared::now_ms() as f64);
        match method {
            "Runtime.executionContextCreated" => {
                if let Some(id) = event["context"]["id"].as_i64() {
                    let aux = &event["context"]["auxData"];
                    let page = aux["frameId"].is_string() && aux["isDefault"] == true;
                    self.contexts.insert(format!("{}:{id}", session.unwrap_or("")), page);
                }
                return;
            }
            "Runtime.executionContextDestroyed" => {
                if let Some(id) = event["executionContextId"].as_i64() {
                    self.contexts.remove(&format!("{}:{id}", session.unwrap_or("")));
                }
                return;
            }
            "Runtime.executionContextsCleared" => {
                let prefix = format!("{}:", session.unwrap_or(""));
                self.contexts.retain(|k, _| !k.starts_with(&prefix));
                return;
            }
            "Target.detachedFromTarget" => {
                if let Some(frame) = event["sessionId"].as_str() {
                    let prefix = format!("{frame}:");
                    self.contexts.retain(|k, _| !k.starts_with(&prefix));
                    let matching: Vec<String> =
                        self.chains.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
                    for key in matching {
                        self.fail_chain(&key, "Frame detached.");
                    }
                }
                return;
            }
            "Runtime.consoleAPICalled" => {
                let ctx = event["executionContextId"].as_i64();
                if !self.is_page_context(ctx, session) || extension_source(None, event.get("stackTrace")) {
                    return;
                }
                let kind = event["type"].as_str().unwrap_or("log");
                let level = match kind {
                    "debug" => "debug",
                    "warning" | "warn" => "warning",
                    "error" | "assert" => "error",
                    _ => "info",
                };
                let text = event["args"]
                    .as_array()
                    .map(|args| args.iter().map(format_remote_arg).collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let source =
                    event["stackTrace"]["callFrames"].as_array().and_then(|frames| frames.first()).and_then(|frame| {
                        let url = frame["url"].as_str().filter(|u| !u.is_empty())?;
                        Some(ConsoleSource {
                            url: clip(url, MAX_TEXT).0,
                            line: frame["lineNumber"].as_i64().unwrap_or(0) + 1,
                            column: frame["columnNumber"].as_i64().unwrap_or(0) + 1,
                        })
                    });
                let ts = event["timestamp"].as_f64().unwrap_or(now_ms);
                self.add_message(level, &text, ts, source);
                return;
            }
            "Log.entryAdded" => {
                let entry = &event["entry"];
                if extension_source(entry["url"].as_str(), entry.get("stackTrace")) {
                    return;
                }
                let raw_level = entry["level"].as_str().unwrap_or("info");
                let level = match raw_level {
                    "verbose" | "debug" => "debug",
                    "warning" => "warning",
                    "error" => "error",
                    _ => "info",
                };
                let source = entry["url"].as_str().filter(|u| !u.is_empty()).map(|url| ConsoleSource {
                    url: clip(url, MAX_TEXT).0,
                    line: entry["lineNumber"].as_i64().unwrap_or(0) + 1,
                    column: 1,
                });
                let ts = entry["timestamp"].as_f64().unwrap_or(now_ms);
                self.add_message(level, entry["text"].as_str().unwrap_or(""), ts, source);
                return;
            }
            "Runtime.exceptionThrown" => {
                let err = &event["exceptionDetails"];
                let ctx = err["executionContextId"].as_i64();
                if (ctx.is_some() && !self.is_page_context(ctx, session))
                    || extension_source(err["url"].as_str(), err.get("stackTrace"))
                {
                    return;
                }
                let text = err["exception"]["description"].as_str().or_else(|| err["text"].as_str()).unwrap_or("");
                let source = err["url"].as_str().filter(|u| !u.is_empty()).map(|url| ConsoleSource {
                    url: clip(url, MAX_TEXT).0,
                    line: err["lineNumber"].as_i64().unwrap_or(0) + 1,
                    column: err["columnNumber"].as_i64().unwrap_or(0) + 1,
                });
                let ts = event["timestamp"].as_f64().unwrap_or(now_ms);
                self.add_message("error", text, ts, source);
                return;
            }
            _ => {}
        }

        let Some(request_id) = event["requestId"].as_str() else {
            return;
        };
        let key = format!("{}:{request_id}", session.unwrap_or(""));
        match method {
            "Network.requestWillBeSent" => self.on_request(&key, request_id, session, event),
            "Network.requestWillBeSentExtraInfo" => {
                let headers = parse_headers(&event["headers"]);
                self.on_request_extra(&key, headers);
            }
            "Network.responseReceived" => self.on_response(&key, event),
            "Network.responseReceivedExtraInfo" => {
                let headers = parse_headers(&event["headers"]);
                let status = event["statusCode"].as_i64().unwrap_or(0);
                self.on_response_extra(&key, headers, status);
            }
            "Network.webSocketCreated" => {
                self.on_ws_created(&key, request_id, session, event, now_ms / 1000.0);
            }
            "Network.webSocketWillSendHandshakeRequest" => {
                let headers = parse_headers(&event["request"]["headers"]);
                if let Some(chain) = self.chains.get_mut(&key)
                    && let Some(hop) = chain.hops.last_mut()
                    && hop.resource_type == "websocket"
                    && hop.phase.is_open()
                {
                    let (merged, cut) = merge_headers(&headers, &hop.request_headers);
                    hop.request_headers = merged;
                    hop.headers_truncated |= cut;
                    if let Some(wall) = event["wallTime"].as_f64() {
                        hop.timestamp_ms = wall * 1000.0;
                    }
                    if let Some(ts) = event["timestamp"].as_f64() {
                        hop.phase = HopPhase::Pending { started: ts };
                    }
                    let id = hop.id.clone();
                    let snapshot = hop.clone();
                    self.requests.insert(id, snapshot);
                }
            }
            "Network.webSocketHandshakeResponseReceived" => {
                let headers = parse_headers(&event["response"]["headers"]);
                let status = event["response"]["status"].as_i64();
                let ts = event["timestamp"].as_f64();
                if let Some(chain) = self.chains.get_mut(&key)
                    && let Some(hop) = chain.hops.last_mut()
                    && hop.resource_type == "websocket"
                    && hop.phase.is_open()
                {
                    let existing = hop.response.as_ref().map(|r| r.headers.clone()).unwrap_or_default();
                    let mime_type = hop.response.as_ref().map(|r| r.mime_type.clone()).unwrap_or_default();
                    let (merged, cut) = merge_headers(&headers, &existing);
                    hop.response = Some(HopResponse { headers: merged, mime_type });
                    hop.headers_truncated |= cut;
                    if hop.status_code.is_none() {
                        hop.status_code = status;
                    }
                    hop.phase = HopPhase::Completed { duration_ms: hop.phase.elapsed(ts) };
                    let id = hop.id.clone();
                    let snapshot = hop.clone();
                    self.requests.insert(id, snapshot);
                }
            }
            "Network.webSocketFrameError" => {
                let msg = event["errorMessage"].as_str().unwrap_or("");
                let ts = event["timestamp"].as_f64();
                self.fail_websocket(&key, ts, msg);
            }
            "Network.webSocketClosed" => {
                let ts = event["timestamp"].as_f64();
                self.fail_websocket(&key, ts, "Closed before the handshake completed");
            }
            "Network.loadingFinished" => {
                let ts = event["timestamp"].as_f64();
                if let Some(chain) = self.chains.get_mut(&key) {
                    if chain.hops.is_empty() {
                        self.chains.remove(&key);
                        self.stashed.retain(|k| k != &key);
                    } else if let Some(hop) = chain.hops.last_mut()
                        && hop.phase.is_open()
                    {
                        hop.phase = HopPhase::Completed { duration_ms: hop.phase.elapsed(ts) };
                        let id = hop.id.clone();
                        let snapshot = hop.clone();
                        self.requests.insert(id, snapshot);
                    }
                }
            }
            "Network.loadingFailed" => {
                let msg = event["errorText"].as_str().unwrap_or("");
                let ts = event["timestamp"].as_f64();
                self.finish_failed(&key, ts, msg);
            }
            _ => {}
        }
    }

    fn on_request(&mut self, key: &str, request_id: &str, session: Option<&str>, event: &Value) {
        let id = self.next_id();
        let req = &event["request"];
        let raw_headers = parse_headers(&req["headers"]);
        let (headers, headers_cut) = trim_headers(&raw_headers);
        let raw_post = req["postData"].as_str();
        let (post_data, post_cut) = match raw_post {
            Some(s) => {
                let (c, cut) = clip(s, MAX_BODY_CHARS);
                (Some(c), cut)
            }
            None => (None, false),
        };
        let ts = event["timestamp"].as_f64();
        let redirect = event.get("redirectResponse").filter(|v| v.is_object());
        let mut inherited_ext = false;

        let chain = self.chains.entry(key.to_owned()).or_default();
        if let Some(latest) = chain.hops.last_mut() {
            if let Some(redir) = redirect {
                inherited_ext = latest.extension;
                let redir_headers = parse_headers(&redir["headers"]);
                let existing = latest.response.as_ref().map(|r| r.headers.clone()).unwrap_or_default();
                let (merged, cut) = merge_headers(&redir_headers, &existing);
                latest.response = Some(HopResponse {
                    mime_type: redir["mimeType"].as_str().unwrap_or("").to_owned(),
                    headers: merged,
                });
                latest.headers_truncated |= cut;
                if latest.status_code.is_none() {
                    latest.status_code = redir["status"].as_i64();
                }
                if event["redirectHasExtraInfo"] != true {
                    latest.wire = HopWire::None;
                }
                latest.phase = HopPhase::Redirected { duration_ms: latest.phase.elapsed(ts) };
                self.requests.insert(latest.id.clone(), latest.clone());
            } else if latest.phase.is_open() {
                latest.phase = HopPhase::Failed {
                    duration_ms: latest.phase.elapsed(ts),
                    failure: "Superseded by a new request".into(),
                };
                latest.wire = HopWire::None;
                self.requests.insert(latest.id.clone(), latest.clone());
            } else if latest.wire != HopWire::None {
                latest.wire = HopWire::None;
                self.requests.insert(latest.id.clone(), latest.clone());
            }
        }

        let ext = inherited_ext
            || extension_origin(event["documentURL"].as_str())
            || extension_source(event["initiator"]["url"].as_str(), event["initiator"].get("stack"))
            || extension_origin(req["url"].as_str());
        let mut hop = Hop {
            extension: ext,
            id: id.clone(),
            native_id: request_id.to_owned(),
            session_id: session.map(str::to_owned),
            url: clip(req["url"].as_str().unwrap_or(""), 16_384).0,
            method: req["method"].as_str().unwrap_or("GET").to_owned(),
            resource_type: resource_type(event["type"].as_str().unwrap_or("other")),
            timestamp_ms: event["wallTime"].as_f64().unwrap_or(0.0) * 1000.0,
            status_code: None,
            request_headers: headers,
            post_data,
            has_post_data: req["hasPostData"] == true,
            post_data_truncated: post_cut,
            response: None,
            headers_truncated: headers_cut,
            wire: HopWire::Both,
            phase: match ts {
                Some(started) => HopPhase::Pending { started },
                None => HopPhase::Connecting,
            },
        };
        if let Some(extra_req) = chain.request_wire.pop_front() {
            apply_request_wire(&mut hop, &extra_req);
        }
        if let Some((extra_res, status)) = chain.response_wire.pop_front() {
            apply_response_wire(&mut hop, &extra_res, status);
        }
        chain.hops.push(hop.clone());
        self.stashed.retain(|k| k != key);
        self.insert_hop(hop);
    }

    fn on_ws_created(&mut self, key: &str, request_id: &str, session: Option<&str>, event: &Value, wall_time: f64) {
        let id = self.next_id();
        let ext = extension_source(event["initiator"]["url"].as_str(), event["initiator"].get("stack"))
            || extension_origin(event["url"].as_str());
        let chain = self.chains.entry(key.to_owned()).or_default();
        if let Some(latest) = chain.hops.last_mut() {
            if latest.phase.is_open() {
                latest.phase = HopPhase::Failed { duration_ms: 0.0, failure: "Superseded by a new request".into() };
                latest.wire = HopWire::None;
                self.requests.insert(latest.id.clone(), latest.clone());
            } else if latest.wire != HopWire::None {
                latest.wire = HopWire::None;
                self.requests.insert(latest.id.clone(), latest.clone());
            }
        }
        let mut hop = Hop {
            extension: ext,
            id: id.clone(),
            native_id: request_id.to_owned(),
            session_id: session.map(str::to_owned),
            url: clip(event["url"].as_str().unwrap_or(""), 16_384).0,
            method: "GET".into(),
            resource_type: "websocket",
            timestamp_ms: wall_time * 1000.0,
            status_code: None,
            request_headers: BTreeMap::new(),
            post_data: None,
            has_post_data: false,
            post_data_truncated: false,
            response: None,
            headers_truncated: false,
            wire: HopWire::Both,
            phase: HopPhase::Connecting,
        };
        if let Some(extra_req) = chain.request_wire.pop_front() {
            apply_request_wire(&mut hop, &extra_req);
        }
        if let Some((extra_res, status)) = chain.response_wire.pop_front() {
            apply_response_wire(&mut hop, &extra_res, status);
        }
        chain.hops.push(hop.clone());
        self.stashed.retain(|k| k != key);
        self.insert_hop(hop);
    }

    fn on_request_extra(&mut self, key: &str, headers: BTreeMap<String, String>) {
        let chain = self.chains.entry(key.to_owned()).or_default();
        if let Some(hop) = chain.hops.iter_mut().find(|h| matches!(h.wire, HopWire::Both | HopWire::Request)) {
            apply_request_wire(hop, &headers);
            self.requests.insert(hop.id.clone(), hop.clone());
            return;
        }
        if chain.request_wire.len() < MAX_WIRE_QUEUE {
            chain.request_wire.push_back(headers);
        }
        if chain.hops.is_empty() {
            self.note_stashed(key);
        }
    }

    fn on_response(&mut self, key: &str, event: &Value) {
        let Some(chain) = self.chains.get_mut(key) else {
            return;
        };
        let Some(hop) = chain.hops.last_mut() else {
            return;
        };
        if !matches!(hop.phase, HopPhase::Pending { .. }) {
            return;
        }
        let resp = &event["response"];
        let resp_headers = parse_headers(&resp["headers"]);
        let existing = hop.response.as_ref().map(|r| r.headers.clone()).unwrap_or_default();
        let (merged, cut) = merge_headers(&resp_headers, &existing);
        hop.response =
            Some(HopResponse { mime_type: resp["mimeType"].as_str().unwrap_or("").to_owned(), headers: merged });
        hop.headers_truncated |= cut;
        if hop.status_code.is_none() {
            hop.status_code = resp["status"].as_i64();
        }
        if event["hasExtraInfo"] != true {
            hop.wire = HopWire::None;
        }
        self.requests.insert(hop.id.clone(), hop.clone());
    }

    fn on_response_extra(&mut self, key: &str, headers: BTreeMap<String, String>, status: i64) {
        let chain = self.chains.entry(key.to_owned()).or_default();
        let Some(index) = chain.hops.iter().position(Hop::awaits_response) else {
            if chain.response_wire.len() < MAX_WIRE_QUEUE {
                chain.response_wire.push_back((headers, status));
            }
            if chain.hops.is_empty() {
                self.note_stashed(key);
            }
            return;
        };
        let is_redirect = (300..400).contains(&status);
        let later = chain.hops.iter().enumerate().find_map(|(at, hop)| {
            (at > index && !matches!(hop.phase, HopPhase::Redirected { .. }) && hop.awaits_response()).then_some(at)
        });
        if matches!(chain.hops[index].phase, HopPhase::Redirected { .. })
            && !is_redirect
            && let Some(target) = later
        {
            for hop in &mut chain.hops[index..target] {
                hop.wire = HopWire::None;
                self.requests.insert(hop.id.clone(), hop.clone());
            }
            apply_response_wire(&mut chain.hops[target], &headers, status);
            let updated = chain.hops[target].clone();
            self.requests.insert(updated.id.clone(), updated);
            return;
        }
        apply_response_wire(&mut chain.hops[index], &headers, status);
        let updated = chain.hops[index].clone();
        self.requests.insert(updated.id.clone(), updated);
    }

    fn fail_websocket(&mut self, key: &str, ts: Option<f64>, reason: &str) {
        if let Some(chain) = self.chains.get_mut(key)
            && let Some(hop) = chain.hops.last_mut()
            && hop.resource_type == "websocket"
            && hop.phase.is_open()
        {
            hop.phase = HopPhase::Failed { duration_ms: hop.phase.elapsed(ts), failure: clip(reason, 2_048).0 };
            self.requests.insert(hop.id.clone(), hop.clone());
        }
    }

    fn finish_failed(&mut self, key: &str, ts: Option<f64>, reason: &str) {
        let Some(chain) = self.chains.get_mut(key) else {
            return;
        };
        if chain.hops.is_empty() {
            self.chains.remove(key);
            self.stashed.retain(|k| k != key);
            return;
        }
        if let Some(hop) = chain.hops.last_mut()
            && hop.phase.is_open()
        {
            hop.phase = HopPhase::Failed { duration_ms: hop.phase.elapsed(ts), failure: clip(reason, 2_048).0 };
            self.requests.insert(hop.id.clone(), hop.clone());
        }
    }

    fn fail_chain(&mut self, key: &str, reason: &str) {
        let Some(chain) = self.chains.get_mut(key) else {
            return;
        };
        if chain.hops.is_empty() {
            self.chains.remove(key);
            self.stashed.retain(|k| k != key);
            return;
        }
        for hop in &mut chain.hops {
            if hop.phase.is_open() {
                hop.phase = HopPhase::Failed { duration_ms: 0.0, failure: clip(reason, 2_048).0 };
                hop.wire = HopWire::None;
                self.requests.insert(hop.id.clone(), hop.clone());
            } else if hop.wire != HopWire::None {
                hop.wire = HopWire::None;
                self.requests.insert(hop.id.clone(), hop.clone());
            }
        }
        chain.request_wire.clear();
        chain.response_wire.clear();
    }

    fn note_stashed(&mut self, key: &str) {
        if !self.stashed.iter().any(|k| k == key) {
            self.stashed.push_back(key.to_owned());
        }
        while self.stashed.len() > MAX_STASHED_CHAINS {
            if let Some(oldest) = self.stashed.pop_front() {
                self.chains.remove(&oldest);
            }
        }
    }

    fn insert_hop(&mut self, hop: Hop) {
        let id = hop.id.clone();
        if !self.requests.contains_key(&id) {
            self.request_order.push_back(id.clone());
        }
        self.requests.insert(id, hop);
        while self.request_order.len() > MAX_RETAINED_REQUESTS {
            let Some(oldest_id) = self.request_order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.requests.remove(&oldest_id) {
                self.dropped_requests += 1;
                let chain_key = format!("{}:{}", evicted.session_id.as_deref().unwrap_or(""), evicted.native_id);
                if let Some(chain) = self.chains.get_mut(&chain_key) {
                    chain.hops.retain(|h| h.id != evicted.id);
                    if chain.hops.is_empty() {
                        self.chains.remove(&chain_key);
                        self.stashed.retain(|k| k != &chain_key);
                    }
                }
            }
        }
    }
}

fn apply_request_wire(hop: &mut Hop, headers: &BTreeMap<String, String>) {
    let (merged, cut) = merge_headers(&hop.request_headers, headers);
    hop.request_headers = merged;
    hop.headers_truncated |= cut;
    hop.wire = match hop.wire {
        HopWire::Both => HopWire::Response,
        _ => HopWire::None,
    };
}

fn apply_response_wire(hop: &mut Hop, headers: &BTreeMap<String, String>, status: i64) {
    let base = hop.response.as_ref().map(|r| r.headers.clone()).unwrap_or_default();
    let (merged, cut) = merge_headers(&base, headers);
    hop.response = Some(HopResponse {
        mime_type: hop.response.as_ref().map(|r| r.mime_type.clone()).unwrap_or_default(),
        headers: merged,
    });
    hop.headers_truncated |= cut;
    hop.status_code = Some(status);
    hop.wire = match hop.wire {
        HopWire::Both => HopWire::Request,
        _ => HopWire::None,
    };
}

fn format_remote_arg(arg: &Value) -> String {
    if let Some(value) = arg.get("value") {
        match value {
            Value::String(s) => return s.clone(),
            Value::Null => return "null".into(),
            other => return other.to_string(),
        }
    }
    if let Some(desc) = arg["description"].as_str() {
        return desc.to_owned();
    }
    if let Some(unserializable) = arg["unserializableValue"].as_str() {
        return unserializable.to_owned();
    }
    arg["type"].as_str().unwrap_or("undefined").to_owned()
}

fn bounded_json(items: &[Value], limit: usize) -> Vec<Value> {
    let start = items.len().saturating_sub(limit);
    let mut selected = Vec::new();
    let mut size = 0usize;
    for item in items[start..].iter().rev() {
        size += item.to_string().len();
        if size > MAX_TEXT {
            break;
        }
        selected.push(item.clone());
    }
    selected.reverse();
    selected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page_ctx_read(events: Vec<Value>, next: u64) -> Value {
        json!({
            "epoch": "1:1",
            "events": events,
            "next": next,
            "lost": { "messages": 0, "requests": 0 },
            "lostRequests": [],
            "more": false,
            "contexts": [{ "id": 1, "page": true }, { "id": 2, "page": false }],
        })
    }

    #[test]
    fn console_filters_non_page_worlds_levels_and_bounds_ring_buffer() {
        let mut diag = Diagnostics::default();
        let mut events = vec![
            json!({
                "method": "Runtime.consoleAPICalled",
                "params": { "executionContextId": 2, "type": "error", "args": [{ "value": "isolated world" }] }
            }),
            json!({
                "method": "Runtime.consoleAPICalled",
                "params": { "executionContextId": 1, "type": "debug", "args": [{ "value": "dbg" }] }
            }),
            json!({
                "method": "Runtime.consoleAPICalled",
                "params": { "executionContextId": 1, "type": "error", "args": [{ "value": "boom" }] }
            }),
        ];
        for i in 0..MAX_RETAINED_MESSAGES + 5 {
            events.push(json!({
                "method": "Log.entryAdded",
                "params": { "entry": { "level": "info", "text": format!("msg-{i}") } }
            }));
        }
        assert!(diag.ingest(&page_ctx_read(events, 600)));
        let errors = diag.console(Some("error"), Some(10));
        assert!(errors["messages"].as_array().unwrap().is_empty()); // evicted by 505 newer info msgs
        assert_eq!(errors["dropped"], 7);

        let latest = diag.console(Some("info"), Some(2));
        let msgs = latest["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["text"], format!("msg-{}", MAX_RETAINED_MESSAGES + 3));
        assert_eq!(msgs[1]["text"], format!("msg-{}", MAX_RETAINED_MESSAGES + 4));
        assert_eq!(latest["truncated"], true);
    }

    #[test]
    fn network_redacts_sensitive_headers_merges_extra_info_and_bounds_retention() {
        let mut diag = Diagnostics::default();
        let read = page_ctx_read(
            vec![
                json!({
                    "method": "Network.requestWillBeSentExtraInfo",
                    "params": { "requestId": "r1", "headers": { "Cookie": "secret=1", "Authorization": "Bearer x", "X-Test": "ok" } }
                }),
                json!({
                    "method": "Network.requestWillBeSent",
                    "params": {
                        "requestId": "r1",
                        "timestamp": 1.0,
                        "wallTime": 100.0,
                        "type": "Fetch",
                        "request": { "url": "https://api.example.test/v1/items", "method": "POST", "headers": {}, "postData": "{\"a\":1}", "hasPostData": true }
                    }
                }),
                json!({
                    "method": "Network.responseReceived",
                    "params": {
                        "requestId": "r1",
                        "response": { "status": 200, "mimeType": "application/json", "headers": { "Set-Cookie": "sid=abc", "Content-Type": "application/json" } }
                    }
                }),
                json!({
                    "method": "Network.loadingFinished",
                    "params": { "requestId": "r1", "timestamp": 1.25 }
                }),
            ],
            4,
        );
        assert!(diag.ingest(&read));
        let listed = diag.list(Some("/v1/items"), Some("fetch"), Some(10));
        let reqs = listed["requests"].as_array().unwrap();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0]["statusCode"], 200);
        assert_eq!(reqs[0]["state"], "completed");
        let id = reqs[0]["id"].as_str().unwrap();

        let (base, plan, max_chars) = diag.prepare_get(id, true, true, Some(50)).unwrap();
        assert!(matches!(plan, ResponseBodyPlan::Fetch { .. }));
        let req_headers = base["requestHeaders"].as_array().unwrap();
        assert!(req_headers.iter().any(|h| h["name"] == "cookie" && h["value"] == "<redacted>"));
        assert!(req_headers.iter().any(|h| h["name"] == "authorization" && h["value"] == "<redacted>"));
        assert!(req_headers.iter().any(|h| h["name"] == "x-test" && h["value"] == "ok"));
        let res_headers = base["responseHeaders"].as_array().unwrap();
        assert!(res_headers.iter().any(|h| h["name"] == "set-cookie" && h["value"] == "<redacted>"));
        assert_eq!(base["requestBody"]["state"], "text");
        assert_eq!(base["requestBody"]["text"], "{\"a\":1}");

        let body =
            Diagnostics::format_fetched_body(Some(&json!({ "body": "aGVsbG8=", "base64Encoded": true })), max_chars);
        assert_eq!(body, json!({ "state": "text", "text": "hello", "truncated": false }));
    }

    #[test]
    fn websocket_transitions_and_wire_header_precedence_match_machine() {
        let mut diag = Diagnostics::default();
        let read = page_ctx_read(
            vec![
                // Console trace maps to info.
                json!({
                    "method": "Runtime.consoleAPICalled",
                    "params": { "executionContextId": 1, "type": "trace", "args": [{ "value": "stack" }] }
                }),
                // Pre-handshake WebSocket closed -> failed.
                json!({
                    "method": "Network.webSocketCreated",
                    "params": { "requestId": "ws-fail", "url": "wss://example.test/fail" }
                }),
                json!({
                    "method": "Network.webSocketWillSendHandshakeRequest",
                    "params": { "requestId": "ws-fail", "timestamp": 1.0, "wallTime": 100.0, "request": { "headers": {} } }
                }),
                json!({
                    "method": "Network.webSocketClosed",
                    "params": { "requestId": "ws-fail", "timestamp": 1.2 }
                }),
                // Wire ExtraInfo arrives before ws.created; wire headers & status win over renderer.
                json!({
                    "method": "Network.requestWillBeSentExtraInfo",
                    "params": { "requestId": "ws-ok", "headers": { "X-Client": "wire-req", "Cookie": "secret" } }
                }),
                json!({
                    "method": "Network.responseReceivedExtraInfo",
                    "params": { "requestId": "ws-ok", "statusCode": 101, "headers": { "X-Server": "wire-res", "Set-Cookie": "sid=1" } }
                }),
                json!({
                    "method": "Network.webSocketCreated",
                    "params": { "requestId": "ws-ok", "url": "wss://example.test/ok" }
                }),
                json!({
                    "method": "Network.webSocketWillSendHandshakeRequest",
                    "params": {
                        "requestId": "ws-ok",
                        "timestamp": 2.0,
                        "wallTime": 250.0,
                        "request": { "headers": { "X-Client": "renderer-req", "Upgrade": "websocket" } }
                    }
                }),
                json!({
                    "method": "Network.webSocketHandshakeResponseReceived",
                    "params": {
                        "requestId": "ws-ok",
                        "timestamp": 2.1,
                        "response": { "status": 200, "headers": { "X-Server": "renderer-res", "Connection": "Upgrade" } }
                    }
                }),
                // Post-handshake close does not flip completed WebSocket to failed.
                json!({
                    "method": "Network.webSocketClosed",
                    "params": { "requestId": "ws-ok", "timestamp": 2.5 }
                }),
            ],
            10,
        );
        assert!(diag.ingest(&read));

        let console = diag.console(Some("info"), Some(10));
        let msgs = console["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0]["level"], "info");

        let listed = diag.list(None, Some("websocket"), Some(10));
        let reqs = listed["requests"].as_array().unwrap();
        assert_eq!(reqs.len(), 2);
        assert_eq!(reqs[0]["state"], "failed");
        assert_eq!(reqs[0]["failure"], "Closed before the handshake completed");

        assert_eq!(reqs[1]["state"], "completed");
        assert_eq!(reqs[1]["statusCode"], 101);
        assert_eq!(reqs[1]["timestampMs"], 250_000.0);
        let ok_id = reqs[1]["id"].as_str().unwrap();
        let (detail, _, _) = diag.prepare_get(ok_id, false, false, None).unwrap();
        let req_headers = detail["requestHeaders"].as_array().unwrap();
        assert!(req_headers.iter().any(|h| h["name"] == "x-client" && h["value"] == "wire-req"));
        assert!(req_headers.iter().any(|h| h["name"] == "upgrade" && h["value"] == "websocket"));
        assert!(req_headers.iter().any(|h| h["name"] == "cookie" && h["value"] == "<redacted>"));
        let res_headers = detail["responseHeaders"].as_array().unwrap();
        assert!(res_headers.iter().any(|h| h["name"] == "x-server" && h["value"] == "wire-res"));
        assert!(res_headers.iter().any(|h| h["name"] == "connection" && h["value"] == "Upgrade"));
        assert!(res_headers.iter().any(|h| h["name"] == "set-cookie" && h["value"] == "<redacted>"));
    }

    #[test]
    fn omitted_has_extra_info_closes_wire_and_stashed_chains_are_cleaned() {
        let mut diag = Diagnostics::default();
        let read = page_ctx_read(
            vec![
                // Cached/synthetic response with omitted hasExtraInfo must close wire so later ExtraInfo cannot bind to it.
                json!({
                    "method": "Network.requestWillBeSent",
                    "params": {
                        "requestId": "cached-1",
                        "timestamp": 1.0,
                        "wallTime": 100.0,
                        "type": "Fetch",
                        "request": { "url": "https://example.test/cached", "method": "GET", "headers": {} }
                    }
                }),
                json!({
                    "method": "Network.responseReceived",
                    "params": {
                        "requestId": "cached-1",
                        "response": { "status": 200, "mimeType": "text/plain", "headers": { "X-Cached": "1" } }
                    }
                }),
                json!({
                    "method": "Network.responseReceivedExtraInfo",
                    "params": { "requestId": "cached-1", "statusCode": 304, "headers": { "X-Late": "wrong" } }
                }),
                // Stashed hop-less chains cleaned on loadingFinished, loadingFailed, and Target.detachedFromTarget.
                json!({
                    "method": "Network.requestWillBeSentExtraInfo",
                    "params": { "requestId": "stash-fin", "headers": { "X-A": "1" } }
                }),
                json!({
                    "method": "Network.loadingFinished",
                    "params": { "requestId": "stash-fin", "timestamp": 1.1 }
                }),
                json!({
                    "method": "Network.requestWillBeSentExtraInfo",
                    "params": { "requestId": "stash-fail", "headers": { "X-B": "1" } }
                }),
                json!({
                    "method": "Network.loadingFailed",
                    "params": { "requestId": "stash-fail", "timestamp": 1.2, "errorText": "aborted" }
                }),
                json!({
                    "method": "Network.requestWillBeSentExtraInfo",
                    "session": "frame-1",
                    "params": { "requestId": "stash-detach", "headers": { "X-C": "1" } }
                }),
                json!({
                    "method": "Target.detachedFromTarget",
                    "params": { "sessionId": "frame-1" }
                }),
            ],
            9,
        );
        assert!(diag.ingest(&read));
        assert!(!diag.chains.contains_key(":stash-fin"));
        assert!(!diag.chains.contains_key(":stash-fail"));
        assert!(!diag.chains.contains_key("frame-1:stash-detach"));
        assert!(diag.stashed.is_empty());

        let cached_chain = diag.chains.get(":cached-1").unwrap();
        assert_eq!(cached_chain.hops[0].status_code, Some(200));
        assert_eq!(cached_chain.hops[0].wire, HopWire::None);
        // The extra info was queued on response_wire rather than mutating the closed hop.
        assert_eq!(cached_chain.response_wire.len(), 1);

        // Evicting cached-1 past MAX_RETAINED_REQUESTS must remove the chain even though response_wire is non-empty.
        let mut flood = Vec::new();
        for i in 0..MAX_RETAINED_REQUESTS {
            flood.push(json!({
                "method": "Network.requestWillBeSent",
                "params": {
                    "requestId": format!("fill-{i}"),
                    "timestamp": 2.0 + i as f64 * 0.001,
                    "wallTime": 200.0,
                    "type": "Fetch",
                    "request": { "url": format!("https://example.test/{i}"), "method": "GET", "headers": {} }
                }
            }));
        }
        assert!(diag.ingest(&page_ctx_read(flood, 9 + MAX_RETAINED_REQUESTS as u64)));
        assert!(!diag.chains.contains_key(":cached-1"));
        assert!(diag.chains.len() <= MAX_RETAINED_REQUESTS);
    }
}
