//! Strict projection of native `SessionContextUsage.Info` into the minimal read-only DTO.
//! Strips all verbatim text, titles, excerpts, paths, labels, refs, items, prompt parts,
//! model metadata, and media payloads.

use axum::{Json, http::StatusCode as Status};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Error, error};

pub(super) const MAX_BUCKETS: usize = 64;
pub(super) const MAX_STEPS: usize = 256;
const MAX_BUCKET_ID_CHARS: usize = 64;
const MAX_SAFE_INT_U64: u64 = 9_007_199_254_740_991;
const MAX_SAFE_INT_I64: i64 = 9_007_199_254_740_991;
const MAX_SAFE_INT_F64: f64 = 9_007_199_254_740_991.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContextWindow {
    pub(super) measured: u64,
    pub(super) limit: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) compaction_trigger: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reserve: Option<u64>,
    pub(super) last_output: u64,
    pub(super) last_reasoning: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CacheTokens {
    pub(super) input: u64,
    pub(super) cache_read: u64,
    pub(super) cache_write: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContextCache {
    pub(super) last: CacheTokens,
    pub(super) session: CacheTokens,
    pub(super) misses: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContextBucket {
    pub(super) id: String,
    pub(super) tokens: u64,
    pub(super) count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ContextStep {
    pub(super) seq: u64,
    pub(super) prompt: u64,
    pub(super) delta: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionContextUsagePayload {
    pub(super) session_id: String,
    pub(super) through_seq: u64,
    pub(super) compacted: bool,
    pub(super) compaction_count: u64,
    pub(super) estimated_total: u64,
    pub(super) window: ContextWindow,
    pub(super) cache: ContextCache,
    pub(super) buckets: Vec<ContextBucket>,
    pub(super) steps: Vec<ContextStep>,
}

pub(super) fn coded_error(status: Status, message: &str, code: &str) -> Error {
    (status, Json(json!({ "error": message, "code": code })))
}

fn parse_u64(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return (n <= MAX_SAFE_INT_U64).then_some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f >= 0.0 && f <= MAX_SAFE_INT_F64 && f.fract() == 0.0 {
        return Some(f as u64);
    }
    None
}

fn parse_optional_u64(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<u64>, Error> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_u64(Some(v))
            .map(Some)
            .ok_or_else(|| error(Status::BAD_GATEWAY, "Invalid session context usage response")),
    }
}

fn parse_i64(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        return ((-MAX_SAFE_INT_I64..=MAX_SAFE_INT_I64).contains(&n)).then_some(n);
    }
    if let Some(n) = value.as_u64() {
        return (n <= MAX_SAFE_INT_U64).then_some(n as i64);
    }
    let f = value.as_f64()?;
    if f.is_finite() && (-MAX_SAFE_INT_F64..=MAX_SAFE_INT_F64).contains(&f) && f.fract() == 0.0 {
        return Some(f as i64);
    }
    None
}

fn parse_cache_tokens(value: Option<&Value>) -> Option<CacheTokens> {
    let obj = value?.as_object()?;
    Some(CacheTokens {
        input: parse_u64(obj.get("input"))?,
        cache_read: parse_u64(obj.get("cacheRead"))?,
        cache_write: parse_u64(obj.get("cacheWrite"))?,
    })
}

fn parse_bucket_id(value: Option<&Value>) -> Option<String> {
    let text = value.and_then(Value::as_str)?;
    if text.is_empty()
        || text != text.trim()
        || text.chars().count() > MAX_BUCKET_ID_CHARS
        || text.chars().any(char::is_control)
    {
        return None;
    }
    Some(text.to_owned())
}

pub(super) fn project_upstream(bytes: &[u8], expected_session_id: &str) -> Result<SessionContextUsagePayload, Error> {
    let invalid = || error(Status::BAD_GATEWAY, "Invalid session context usage response");
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let data = body.as_object().and_then(|obj| obj.get("data")).and_then(Value::as_object).ok_or_else(invalid)?;

    let session_id = data.get("sessionID").and_then(Value::as_str).ok_or_else(invalid)?;
    if session_id != expected_session_id {
        return Err(error(Status::BAD_GATEWAY, "Session context usage did not match requested session"));
    }

    let through_seq = parse_u64(data.get("throughSeq")).ok_or_else(invalid)?;
    let compacted = data.get("compacted").and_then(Value::as_bool).ok_or_else(invalid)?;
    let compaction_count = parse_u64(data.get("compactionCount")).ok_or_else(invalid)?;
    let estimated_total = parse_u64(data.get("estimatedTotal")).ok_or_else(invalid)?;

    let win_obj = data.get("window").and_then(Value::as_object).ok_or_else(invalid)?;
    let window = ContextWindow {
        measured: parse_u64(win_obj.get("measured")).ok_or_else(invalid)?,
        limit: parse_u64(win_obj.get("limit")).ok_or_else(invalid)?,
        compaction_trigger: parse_optional_u64(win_obj, "compactionTrigger")?,
        reserve: parse_optional_u64(win_obj, "reserve")?,
        last_output: parse_u64(win_obj.get("lastOutput")).ok_or_else(invalid)?,
        last_reasoning: parse_u64(win_obj.get("lastReasoning")).ok_or_else(invalid)?,
    };

    let cache_obj = data.get("cache").and_then(Value::as_object).ok_or_else(invalid)?;
    let cache = ContextCache {
        last: parse_cache_tokens(cache_obj.get("last")).ok_or_else(invalid)?,
        session: parse_cache_tokens(cache_obj.get("session")).ok_or_else(invalid)?,
        misses: parse_u64(cache_obj.get("misses")).ok_or_else(invalid)?,
    };

    let raw_buckets = data.get("buckets").and_then(Value::as_array).ok_or_else(invalid)?;
    if raw_buckets.len() > MAX_BUCKETS {
        return Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Session context usage exceeds bucket limit", "too_large"));
    }
    let mut buckets = Vec::with_capacity(raw_buckets.len());
    for raw in raw_buckets {
        let obj = raw.as_object().ok_or_else(invalid)?;
        buckets.push(ContextBucket {
            id: parse_bucket_id(obj.get("id")).ok_or_else(invalid)?,
            tokens: parse_u64(obj.get("tokens")).ok_or_else(invalid)?,
            count: parse_u64(obj.get("count")).ok_or_else(invalid)?,
        });
    }

    let raw_steps = data.get("steps").and_then(Value::as_array).ok_or_else(invalid)?;
    if raw_steps.len() > MAX_STEPS {
        return Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Session context usage exceeds step limit", "too_large"));
    }
    let mut steps = Vec::with_capacity(raw_steps.len());
    for raw in raw_steps {
        let obj = raw.as_object().ok_or_else(invalid)?;
        steps.push(ContextStep {
            seq: parse_u64(obj.get("seq")).ok_or_else(invalid)?,
            prompt: parse_u64(obj.get("prompt")).ok_or_else(invalid)?,
            delta: parse_i64(obj.get("delta")).ok_or_else(invalid)?,
        });
    }

    Ok(SessionContextUsagePayload {
        session_id: session_id.to_owned(),
        through_seq,
        compacted,
        compaction_count,
        estimated_total,
        window,
        cache,
        buckets,
        steps,
    })
}

pub(super) fn is_upstream_session_not_found(bytes: &[u8], expected_session_id: &str) -> bool {
    serde_json::from_slice::<Value>(bytes).ok().is_some_and(|v| {
        v.get("_tag").and_then(Value::as_str) == Some("SessionNotFoundError")
            && v.get("sessionID").and_then(Value::as_str).is_none_or(|id| id == expected_session_id)
    })
}
