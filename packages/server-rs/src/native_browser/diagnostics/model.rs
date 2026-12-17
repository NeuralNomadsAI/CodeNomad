use std::collections::{BTreeMap, VecDeque};

use serde_json::{Value, json};

use super::ResponseBodyPlan;
use super::format::{clip, is_text_mime};

#[derive(Clone)]
pub(super) struct ConsoleEntry {
    pub(super) id: String,
    pub(super) timestamp_ms: f64,
    pub(super) level: &'static str,
    pub(super) text: String,
    pub(super) text_truncated: bool,
    pub(super) source: Option<ConsoleSource>,
}

#[derive(Clone)]
pub(super) struct ConsoleSource {
    pub(super) url: String,
    pub(super) line: i64,
    pub(super) column: i64,
}

impl ConsoleEntry {
    pub(super) fn to_json(&self) -> Value {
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
pub(super) enum HopWire {
    Both,
    Request,
    Response,
    None,
}

#[derive(Clone)]
pub(super) enum HopPhase {
    Connecting,
    Pending { started: f64 },
    Redirected { duration_ms: f64 },
    Completed { duration_ms: f64 },
    Failed { duration_ms: f64, failure: String },
}

impl HopPhase {
    pub(super) fn is_open(&self) -> bool {
        matches!(self, Self::Connecting | Self::Pending { .. })
    }

    pub(super) fn elapsed(&self, timestamp: Option<f64>) -> f64 {
        match (self, timestamp) {
            (Self::Pending { started }, Some(ts)) => ((ts - started) * 1000.0).max(0.0),
            _ => 0.0,
        }
    }
}

#[derive(Clone)]
pub(super) struct HopResponse {
    pub(super) headers: BTreeMap<String, String>,
    pub(super) mime_type: String,
}

#[derive(Clone)]
pub(super) struct Hop {
    pub(super) extension: bool,
    pub(super) id: String,
    pub(super) native_id: String,
    pub(super) session_id: Option<String>,
    pub(super) url: String,
    pub(super) method: String,
    pub(super) resource_type: &'static str,
    pub(super) timestamp_ms: f64,
    pub(super) status_code: Option<i64>,
    pub(super) request_headers: BTreeMap<String, String>,
    pub(super) post_data: Option<String>,
    pub(super) has_post_data: bool,
    pub(super) post_data_truncated: bool,
    pub(super) response: Option<HopResponse>,
    pub(super) headers_truncated: bool,
    pub(super) wire: HopWire,
    pub(super) phase: HopPhase,
}

impl Hop {
    pub(super) fn awaits_response(&self) -> bool {
        matches!(self.wire, HopWire::Both | HopWire::Response)
    }

    pub(super) fn summary_json(&self) -> Value {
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

    pub(super) fn request_body_json(&self, include_body: bool, max_chars: usize) -> Value {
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

    pub(super) fn response_body_plan(&self, include_body: bool) -> ResponseBodyPlan {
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

#[derive(Default)]
pub(super) struct Chain {
    pub(super) hops: Vec<Hop>,
    pub(super) request_wire: VecDeque<BTreeMap<String, String>>,
    pub(super) response_wire: VecDeque<(BTreeMap<String, String>, i64)>,
}
