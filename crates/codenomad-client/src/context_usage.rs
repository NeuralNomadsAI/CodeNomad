//! On-demand read-only session context usage client (`GET /api/workspaces/{id}/sessions/{session}/context/usage`).
//! Returns the minimal projected summary without exposing verbatim prompts, tool bodies, paths,
//! or `/raw` payloads, and never falls back to reading transcript history.
use std::{fmt, time::Duration};

use serde_json::Value;

use crate::{
    backend::{Backend, OversizedResponse, read_json_limited},
    history::{Result, valid_id},
};

pub const MAX_CONTEXT_BUCKETS: usize = 64;
pub const MAX_CONTEXT_STEPS: usize = 256;
const MAX_BUCKET_ID_CHARS: usize = 64;
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_SAFE_INT_U64: u64 = 9_007_199_254_740_991;
const MAX_SAFE_INT_I64: i64 = 9_007_199_254_740_991;
const MAX_SAFE_INT_F64: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextWindow {
    pub measured: u64,
    /// `0` indicates that the model's context limit is unknown.
    pub limit: u64,
    pub compaction_trigger: Option<u64>,
    pub reserve: Option<u64>,
    pub last_output: u64,
    pub last_reasoning: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheTokens {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextCache {
    pub last: CacheTokens,
    pub session: CacheTokens,
    pub misses: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextBucket {
    pub id: String,
    pub tokens: u64,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextStep {
    pub seq: u64,
    pub prompt: u64,
    /// Signed prompt token delta relative to the previous step (negative after compaction/trim).
    pub delta: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionContextUsage {
    pub session_id: String,
    pub through_seq: u64,
    pub compacted: bool,
    pub compaction_count: u64,
    pub estimated_total: u64,
    pub window: ContextWindow,
    pub cache: ContextCache,
    pub buckets: Vec<ContextBucket>,
    /// Native recent steps in native order (OpenCode v2.6.6 retains at most the last 200 steps).
    pub steps: Vec<ContextStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextUsageError {
    /// Capability absent on server or OpenCode runtime (non-workspace/session 404, 405, or 501).
    Unavailable,
    /// Authentication required or invalidated (401).
    Unauthorized,
    /// Workspace missing or closed (404 "Workspace not found").
    WorkspaceUnavailable,
    /// Session missing or deleted (404 "Session not found").
    SessionUnavailable,
    /// Scope or carrier refusal (403).
    Forbidden(String),
    /// Response exceeded server or client byte/bucket/step ceilings; never partial.
    TooLarge,
    /// Invalid workspace/session ID or server rejected query (400 / 422).
    InvalidRequest(String),
    /// Temporary upstream or server unavailability (non-501 5xx).
    TemporaryUnavailable(String),
    /// Malformed, incomplete, or mismatched-session response payload.
    UnexpectedResponse,
    /// Network or transport failure.
    Transport(String),
}

impl fmt::Display for ContextUsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("context_usage_unavailable"),
            Self::Unauthorized => f.write_str("context_usage_unauthorized"),
            Self::WorkspaceUnavailable => f.write_str("context_usage_workspace_unavailable"),
            Self::SessionUnavailable => f.write_str("context_usage_session_unavailable"),
            Self::Forbidden(msg) => write!(f, "context_usage_forbidden: {msg}"),
            Self::TooLarge => f.write_str("context_usage_too_large"),
            Self::InvalidRequest(msg) => write!(f, "context_usage_invalid_request: {msg}"),
            Self::TemporaryUnavailable(msg) => {
                write!(f, "context_usage_temporary_unavailable: {msg}")
            }
            Self::UnexpectedResponse => f.write_str("context_usage_unexpected_response"),
            Self::Transport(msg) => write!(f, "context_usage_transport: {msg}"),
        }
    }
}

impl std::error::Error for ContextUsageError {}

impl Backend {
    /// Fetches the projected context-usage summary for `self.workspace` and `self.session`.
    pub async fn session_context_usage(&self) -> Result<SessionContextUsage> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err(ContextUsageError::InvalidRequest(
                "invalid workspace or session id".into(),
            )
            .into());
        }
        if self.session.starts_with("ses_cn_schedule_") {
            return Err(ContextUsageError::Forbidden(
                "Session does not belong to workspace".into(),
            )
            .into());
        }
        let request = self
            .client
            .get(format!(
                "{}api/workspaces/{}/sessions/{}/context/usage",
                self.base, self.workspace, self.session
            ))
            .timeout(READ_TIMEOUT);
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let response = request
            .send()
            .await
            .map_err(|err| ContextUsageError::Transport(err.to_string()))?;
        if !response.status().is_success() {
            let status = response.status();
            let message = read_error_message(response).await;
            return Err(classify_status(status, message.as_deref()).into());
        }
        let body = read_json_limited(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(map_body_error)?;
        decode_context_usage(&body, &self.session)
    }
}

async fn read_error_message(response: reqwest::Response) -> Option<String> {
    read_json_limited(response, 4096)
        .await
        .ok()
        .and_then(|body| {
            body["error"]
                .as_str()
                .or_else(|| body["message"].as_str())
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
}

fn classify_status(status: reqwest::StatusCode, message: Option<&str>) -> ContextUsageError {
    let text = |fallback: &str| message.unwrap_or(fallback).to_owned();
    match status {
        reqwest::StatusCode::UNAUTHORIZED => ContextUsageError::Unauthorized,
        reqwest::StatusCode::FORBIDDEN => {
            ContextUsageError::Forbidden(text("Session context usage access denied"))
        }
        reqwest::StatusCode::NOT_FOUND => match message {
            Some("Workspace not found") => ContextUsageError::WorkspaceUnavailable,
            Some("Session not found") => ContextUsageError::SessionUnavailable,
            _ => ContextUsageError::Unavailable,
        },
        reqwest::StatusCode::METHOD_NOT_ALLOWED | reqwest::StatusCode::NOT_IMPLEMENTED => {
            ContextUsageError::Unavailable
        }
        reqwest::StatusCode::PAYLOAD_TOO_LARGE => ContextUsageError::TooLarge,
        reqwest::StatusCode::BAD_REQUEST | reqwest::StatusCode::UNPROCESSABLE_ENTITY => {
            ContextUsageError::InvalidRequest(text("Invalid session context usage request"))
        }
        s if s.is_server_error() => {
            ContextUsageError::TemporaryUnavailable(text("Session context usage unavailable"))
        }
        other => ContextUsageError::Transport(format!("HTTP {}", other.as_u16())),
    }
}

fn map_body_error(err: crate::history::Error) -> ContextUsageError {
    if err.is::<OversizedResponse>() {
        ContextUsageError::TooLarge
    } else if err.is::<reqwest::Error>() {
        ContextUsageError::Transport(err.to_string())
    } else {
        ContextUsageError::UnexpectedResponse
    }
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

fn parse_optional_u64(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<u64>, ContextUsageError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_u64(Some(v))
            .map(Some)
            .ok_or(ContextUsageError::UnexpectedResponse),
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

fn decode_context_usage(data: &Value, expected_session_id: &str) -> Result<SessionContextUsage> {
    let Some(obj) = data.as_object() else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    let Some(session_id) = obj.get("sessionId").and_then(Value::as_str) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    if session_id != expected_session_id {
        return Err(ContextUsageError::UnexpectedResponse.into());
    }

    let Some(through_seq) = parse_u64(obj.get("throughSeq")) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    let Some(compacted) = obj.get("compacted").and_then(Value::as_bool) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    let Some(compaction_count) = parse_u64(obj.get("compactionCount")) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    let Some(estimated_total) = parse_u64(obj.get("estimatedTotal")) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };

    let Some(win_obj) = obj.get("window").and_then(Value::as_object) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    let window = ContextWindow {
        measured: parse_u64(win_obj.get("measured"))
            .ok_or(ContextUsageError::UnexpectedResponse)?,
        limit: parse_u64(win_obj.get("limit")).ok_or(ContextUsageError::UnexpectedResponse)?,
        compaction_trigger: parse_optional_u64(win_obj, "compactionTrigger")?,
        reserve: parse_optional_u64(win_obj, "reserve")?,
        last_output: parse_u64(win_obj.get("lastOutput"))
            .ok_or(ContextUsageError::UnexpectedResponse)?,
        last_reasoning: parse_u64(win_obj.get("lastReasoning"))
            .ok_or(ContextUsageError::UnexpectedResponse)?,
    };

    let Some(cache_obj) = obj.get("cache").and_then(Value::as_object) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    let cache = ContextCache {
        last: parse_cache_tokens(cache_obj.get("last"))
            .ok_or(ContextUsageError::UnexpectedResponse)?,
        session: parse_cache_tokens(cache_obj.get("session"))
            .ok_or(ContextUsageError::UnexpectedResponse)?,
        misses: parse_u64(cache_obj.get("misses")).ok_or(ContextUsageError::UnexpectedResponse)?,
    };

    let Some(raw_buckets) = obj.get("buckets").and_then(Value::as_array) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    if raw_buckets.len() > MAX_CONTEXT_BUCKETS {
        return Err(ContextUsageError::TooLarge.into());
    }
    let mut buckets = Vec::with_capacity(raw_buckets.len());
    for raw in raw_buckets {
        let Some(row) = raw.as_object() else {
            return Err(ContextUsageError::UnexpectedResponse.into());
        };
        buckets.push(ContextBucket {
            id: parse_bucket_id(row.get("id")).ok_or(ContextUsageError::UnexpectedResponse)?,
            tokens: parse_u64(row.get("tokens")).ok_or(ContextUsageError::UnexpectedResponse)?,
            count: parse_u64(row.get("count")).ok_or(ContextUsageError::UnexpectedResponse)?,
        });
    }

    let Some(raw_steps) = obj.get("steps").and_then(Value::as_array) else {
        return Err(ContextUsageError::UnexpectedResponse.into());
    };
    if raw_steps.len() > MAX_CONTEXT_STEPS {
        return Err(ContextUsageError::TooLarge.into());
    }
    let mut steps = Vec::with_capacity(raw_steps.len());
    for raw in raw_steps {
        let Some(row) = raw.as_object() else {
            return Err(ContextUsageError::UnexpectedResponse.into());
        };
        steps.push(ContextStep {
            seq: parse_u64(row.get("seq")).ok_or(ContextUsageError::UnexpectedResponse)?,
            prompt: parse_u64(row.get("prompt")).ok_or(ContextUsageError::UnexpectedResponse)?,
            delta: parse_i64(row.get("delta")).ok_or(ContextUsageError::UnexpectedResponse)?,
        });
    }

    Ok(SessionContextUsage {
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

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "context_usage_tests.rs"]
mod tests;
