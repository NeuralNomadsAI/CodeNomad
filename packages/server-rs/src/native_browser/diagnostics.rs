//! Console and network readouts of one preview tab, ported from OpenCode's browser diagnostics
//! machine (`diagnostics.ts` / `diagnostics-machine.ts`) so CodeNomad's previews report
//! console entries and network hops identically to OpenCode's own browser.
mod console;
mod format;
mod model;
mod network;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};

use base64::Engine;
use serde_json::{Value, json};
use uuid::Uuid;

use self::format::{bounded_json, clip, level_rank};
use self::model::{Chain, ConsoleEntry, Hop};

pub(super) const MAX_RETAINED_MESSAGES: usize = 500;
pub(super) const MAX_RETAINED_REQUESTS: usize = 500;
pub(super) const MAX_STASHED_CHAINS: usize = 128;
pub(super) const MAX_WIRE_QUEUE: usize = 16;
const MAX_BODY_CHARS: usize = 20_000;

pub(super) enum ResponseBodyPlan {
    Ready(Value),
    Fetch { native_id: String, session_id: Option<String> },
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

    fn apply(&mut self, method: &str, event: &Value, session: Option<&str>, timestamp_ms: Option<f64>) {
        let now_ms = timestamp_ms.unwrap_or_else(|| crate::shared::now_ms() as f64);
        if self.apply_console(method, event, session, now_ms) {
            return;
        }
        self.apply_network(method, event, session, now_ms);
    }
}
