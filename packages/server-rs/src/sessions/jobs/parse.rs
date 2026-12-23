//! Strict read-only projection of native `Job.Info` rows (`GET /api/experimental/job`)
//! into bounded session-scoped non-shell job summaries.
//! Excludes `shell` jobs and strips all previews, paths, commands, descriptions,
//! prompts, agent/model metadata, and child session IDs.

use axum::{Json, http::StatusCode as Status};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Error, error};

pub(super) const MAX_UPSTREAM_ROWS: usize = 1_024;
pub(super) const MAX_JOBS: usize = 256;
const MAX_ID_CHARS: usize = 256;
const MAX_TITLE_CHARS: usize = 256;
const MAX_PHASE_CHARS: usize = 64;
const MAX_MESSAGE_CHARS: usize = 256;
const MAX_EPOCH_MS: u64 = 8_640_000_000_000_000;
const MAX_EPOCH_MS_F64: f64 = MAX_EPOCH_MS as f64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SessionJobKind {
    Subagent,
    Image,
    Video,
    CodeMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum SessionJobStatus {
    Running,
    Completed,
    Error,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionJobProgress {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) progress: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) total: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) phase: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) eta_seconds: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionJob {
    pub(super) id: String,
    pub(super) session_id: String,
    pub(super) kind: SessionJobKind,
    pub(super) status: SessionJobStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) title: Option<String>,
    pub(super) started_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) completed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) progress: Option<SessionJobProgress>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(super) struct SessionJobsPayload {
    pub(super) jobs: Vec<SessionJob>,
    /// OpenCode declares job cancellation.
    #[serde(rename = "canCancel", skip_serializing_if = "std::ops::Not::not")]
    pub(super) can_cancel: bool,
}

pub(super) fn coded_error(status: Status, message: &str, code: &str) -> Error {
    (status, Json(json!({ "error": message, "code": code })))
}

fn invalid() -> Error {
    error(Status::BAD_GATEWAY, "Invalid session jobs response")
}

fn parse_id(value: Option<&Value>) -> Option<String> {
    let text = value.and_then(Value::as_str)?;
    if text.is_empty()
        || text != text.trim()
        || text.chars().count() > MAX_ID_CHARS
        || text.chars().any(char::is_control)
    {
        return None;
    }
    Some(text.to_owned())
}

fn parse_epoch_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return (n <= MAX_EPOCH_MS).then_some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f >= 0.0 && f <= MAX_EPOCH_MS_F64 && f.fract() == 0.0 {
        return Some(f as u64);
    }
    None
}

fn parse_optional_epoch_ms(obj: &serde_json::Map<String, Value>, key: &str) -> Result<Option<u64>, Error> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_epoch_ms(Some(v)).map(Some).ok_or_else(invalid),
    }
}

fn parse_optional_finite(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    non_negative: bool,
) -> Result<Option<f64>, Error> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().filter(|n| n.is_finite() && (!non_negative || *n >= 0.0)).map(Some).ok_or_else(invalid),
    }
}

/// Sanitizes and bounds an optional display text field (replacing control whitespace with spaces,
/// dropping other control characters, trimming, and capping at `max_chars` scalar values).
fn parse_optional_text(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    max_chars: usize,
) -> Result<Option<String>, Error> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v.as_str().ok_or_else(invalid)?.trim();
            let mut cleaned = String::with_capacity(raw.len().min(max_chars * 4));
            let mut count = 0usize;
            for ch in raw.chars() {
                let mapped =
                    if ch.is_control() { if matches!(ch, '\n' | '\r' | '\t') { ' ' } else { continue } } else { ch };
                if count >= max_chars {
                    break;
                }
                cleaned.push(mapped);
                count += 1;
            }
            let trimmed = cleaned.trim();
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
    }
}

fn parse_progress(obj: &serde_json::Map<String, Value>) -> Result<Option<SessionJobProgress>, Error> {
    let raw = match obj.get("progress") {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v.as_object().ok_or_else(invalid)?,
    };
    let progress = parse_optional_finite(raw, "progress", false)?;
    let total = parse_optional_finite(raw, "total", false)?;
    let phase = parse_optional_text(raw, "phase", MAX_PHASE_CHARS)?;
    let message = parse_optional_text(raw, "message", MAX_MESSAGE_CHARS)?;
    let eta_seconds = parse_optional_finite(raw, "etaSeconds", true)?;
    if progress.is_none() && total.is_none() && phase.is_none() && message.is_none() && eta_seconds.is_none() {
        return Ok(None);
    }
    Ok(Some(SessionJobProgress { progress, total, phase, message, eta_seconds }))
}

fn parse_status(value: Option<&Value>) -> Option<SessionJobStatus> {
    match value.and_then(Value::as_str)? {
        "running" => Some(SessionJobStatus::Running),
        "completed" => Some(SessionJobStatus::Completed),
        "error" => Some(SessionJobStatus::Error),
        "cancelled" => Some(SessionJobStatus::Cancelled),
        _ => None,
    }
}

pub(super) fn project_upstream(bytes: &[u8], expected_session_id: &str) -> Result<SessionJobsPayload, Error> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let rows = body.as_object().and_then(|o| o.get("data")).and_then(Value::as_array).ok_or_else(invalid)?;
    if rows.len() > MAX_UPSTREAM_ROWS {
        return Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Session jobs exceed row limit", "too_large"));
    }

    let mut jobs = Vec::with_capacity(rows.len().min(MAX_JOBS));
    for raw in rows {
        let obj = raw.as_object().ok_or_else(invalid)?;
        let session_id = obj.get("sessionID").and_then(Value::as_str).ok_or_else(invalid)?;
        if session_id != expected_session_id {
            return Err(error(Status::BAD_GATEWAY, "Session jobs did not match requested session"));
        }
        let kind_str = obj.get("kind").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(invalid)?;
        let kind = match kind_str {
            "shell" => continue,
            "subagent" => SessionJobKind::Subagent,
            "image" => SessionJobKind::Image,
            "video" => SessionJobKind::Video,
            "codemode" => SessionJobKind::CodeMode,
            _ => continue,
        };
        if jobs.len() >= MAX_JOBS {
            return Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Session jobs exceed row limit", "too_large"));
        }
        let id = parse_id(obj.get("id")).ok_or_else(invalid)?;
        let status = parse_status(obj.get("status")).ok_or_else(invalid)?;
        let title = parse_optional_text(obj, "title", MAX_TITLE_CHARS)?;
        let time = obj.get("time").and_then(Value::as_object).ok_or_else(invalid)?;
        let started_ms = parse_epoch_ms(time.get("started")).ok_or_else(invalid)?;
        let completed_ms = parse_optional_epoch_ms(time, "completed")?;
        let progress = parse_progress(obj)?;
        jobs.push(SessionJob {
            id,
            session_id: session_id.to_owned(),
            kind,
            status,
            title,
            started_ms,
            completed_ms,
            progress,
        });
    }

    Ok(SessionJobsPayload { jobs, can_cancel: false })
}

pub(super) fn is_upstream_session_not_found(bytes: &[u8], expected_session_id: &str) -> bool {
    serde_json::from_slice::<Value>(bytes).ok().is_some_and(|v| {
        v.get("_tag").and_then(Value::as_str) == Some("SessionNotFoundError")
            && v.get("sessionID").and_then(Value::as_str).is_none_or(|id| id == expected_session_id)
    })
}
