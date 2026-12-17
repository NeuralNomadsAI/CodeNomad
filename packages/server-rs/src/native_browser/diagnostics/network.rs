use std::collections::BTreeMap;

use serde_json::Value;

use super::format::{
    clip, extension_origin, extension_source, merge_headers, parse_headers, resource_type, trim_headers,
};
use super::model::{Hop, HopPhase, HopResponse, HopWire};
use super::{Diagnostics, MAX_BODY_CHARS, MAX_RETAINED_REQUESTS, MAX_STASHED_CHAINS, MAX_WIRE_QUEUE};

impl Diagnostics {
    pub(super) fn apply_network(&mut self, method: &str, event: &Value, session: Option<&str>, now_ms: f64) {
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

    pub(super) fn fail_chain(&mut self, key: &str, reason: &str) {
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
