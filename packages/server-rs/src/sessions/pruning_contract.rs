//! Strict request schemas and Fastify body parsing for `session-pruning/{preview,prune}` and
//! `session-history/prune`, matching `opencode/session-pruning/contract.ts` and
//! `history-contract.ts`.
use axum::{
    Json,
    extract::Request,
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::Arc, time::Duration};

use crate::{
    Error,
    auth::Principal,
    error,
    sessions::history::cleanup::{Candidate, Write},
};

const MAX_SAFE_INT: u64 = 9_007_199_254_740_991;
const MAX_BATCH_CANDIDATES: usize = 512;
const SINGLE_BODY_LIMIT: usize = 1024 * 1024;
const BATCH_BODY_LIMIT: usize = 256 * 1024;
const SINGLE_TIMEOUT: Duration = Duration::from_secs(15);
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Preview,
    Prune,
    Batch,
}

impl Action {
    pub(super) fn body_limit(self) -> usize {
        match self {
            Self::Preview | Self::Prune => SINGLE_BODY_LIMIT,
            Self::Batch => BATCH_BODY_LIMIT,
        }
    }
    pub(super) fn timeout(self) -> Duration {
        match self {
            Self::Preview | Self::Prune => SINGLE_TIMEOUT,
            Self::Batch => BATCH_TIMEOUT,
        }
    }
    pub(super) fn invalid_error(self) -> Error {
        match self {
            Self::Preview | Self::Prune => error(Status::BAD_REQUEST, "Invalid pruning request"),
            Self::Batch => error(Status::BAD_REQUEST, "Invalid pruning batch"),
        }
    }
    pub(super) fn mutating(self) -> bool {
        !matches!(self, Self::Preview)
    }
}

pub(super) enum Kind {
    /// The preview of one answer, or of a trim without a message.
    Preview(Option<String>),
    Write(Arc<Write>),
}

pub(super) struct ParsedInput {
    pub(super) session_id: String,
    pub(super) kind: Kind,
}

impl ParsedInput {
    /// A trim walks the whole history, so it is given a batch's time.
    pub(super) fn trims(&self) -> bool {
        match &self.kind {
            Kind::Preview(message) => message.is_none(),
            Kind::Write(write) => matches!(**write, Write::Trim { .. }),
        }
    }

    /// The reply when nothing was read or written.
    pub(super) fn refused(&self, reason: &str) -> Value {
        match &self.kind {
            Kind::Preview(_) => json!({ "status": "blocked", "reason": reason }),
            Kind::Write(write) => write.refused(reason),
        }
    }

    pub(super) fn blocked_response(&self) -> Response {
        Json(self.refused("unavailable")).into_response()
    }
}
fn close_connection(err: Error) -> Response {
    let mut res = err.into_response();
    res.headers_mut().insert(header::CONNECTION, HeaderValue::from_static("close"));
    res
}

fn fastify_too_large(close: bool) -> Response {
    let err = crate::shared::fastify::error(
        Status::PAYLOAD_TOO_LARGE,
        "FST_ERR_CTP_BODY_TOO_LARGE",
        "Request body is too large",
    );
    if close { close_connection(err) } else { err.into_response() }
}

fn fastify_unsupported_media() -> Response {
    crate::shared::fastify::error(
        Status::UNSUPPORTED_MEDIA_TYPE,
        "FST_ERR_CTP_INVALID_MEDIA_TYPE",
        "Unsupported Media Type",
    )
    .into_response()
}

pub(super) async fn parse_request(
    principal: &Principal,
    action: Action,
    req: Request,
) -> Result<ParsedInput, Box<Response>> {
    let (parts, body) = req.into_parts();
    let content_length = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .and_then(|s| s.parse::<u64>().ok());

    match parts.headers.get(header::CONTENT_TYPE) {
        Some(kind) => {
            let essence = kind.to_str().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            if !matches!(essence.as_str(), "application/json" | "text/plain") {
                return Err(Box::new(fastify_unsupported_media()));
            }
        }
        None => {
            // Fastify `handleRequest.js:33-41`: without Content-Type, Transfer-Encoding or a
            // non-zero Content-Length enters the content-type parser with `""` -> 415.
            let has_te = parts.headers.contains_key(header::TRANSFER_ENCODING);
            let non_zero_cl =
                parts.headers.get(header::CONTENT_LENGTH).is_some_and(|v| v.to_str().ok().map(str::trim) != Some("0"));
            if has_te || non_zero_cl {
                return Err(Box::new(fastify_unsupported_media()));
            }
            return Err(Box::new(action.invalid_error().into_response()));
        }
    }

    let limit = action.body_limit();
    if content_length.is_some_and(|len| len > limit as u64) {
        return Err(Box::new(fastify_too_large(true)));
    }

    let mut bytes = Vec::with_capacity(content_length.map_or(0, |n| (n as usize).min(limit)));
    let mut stream = body.into_data_stream();
    loop {
        let next = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(Box::new(crate::auth::unauthorized().into_response())),
            frame = stream.next() => frame,
        };
        match next {
            Some(Ok(chunk)) => {
                if bytes.len().saturating_add(chunk.len()) > limit {
                    return Err(Box::new(fastify_too_large(true)));
                }
                bytes.extend_from_slice(&chunk);
            }
            Some(Err(_)) => {
                return Err(Box::new(close_connection(crate::shared::fastify::error(
                    Status::BAD_REQUEST,
                    "FST_ERR_CTP_INVALID_CONTENT_LENGTH",
                    "Request body size did not match Content-Length",
                ))));
            }
            None => break,
        }
    }

    if let Some(expected) = content_length
        && bytes.len() as u64 != expected
    {
        return Err(Box::new(close_connection(crate::shared::fastify::error(
            Status::BAD_REQUEST,
            "FST_ERR_CTP_INVALID_CONTENT_LENGTH",
            "Request body size did not match Content-Length",
        ))));
    }

    let value = match crate::shared::fastify::body(&parts.headers, &bytes).map_err(|e| Box::new(close_connection(e)))? {
        Some(crate::shared::fastify::Body::Json(value)) => value,
        Some(crate::shared::fastify::Body::Text(_)) | None => {
            return Err(Box::new(action.invalid_error().into_response()));
        }
    };
    validate_input(action, &value).ok_or_else(|| Box::new(action.invalid_error().into_response()))
}

fn valid_id(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        let len = s.encode_utf16().count();
        (1..=256).contains(&len)
    })
}

fn valid_revision(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')))
}

fn exact_int_in(value: &Value, min: u64, max: u64) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        (min..=max).contains(&n).then_some(n)
    } else if let Some(n) = value.as_f64() {
        (n.is_finite() && n.fract() == 0.0 && n >= min as f64 && n <= max as f64 && n <= MAX_SAFE_INT as f64)
            .then_some(n as u64)
    } else {
        None
    }
}

fn validate_input(action: Action, value: &Value) -> Option<ParsedInput> {
    let obj = value.as_object()?;
    let session_id = valid_id(obj.get("sessionID")?)?.to_owned();
    let kind = match action {
        Action::Preview => {
            if obj.len() != 2 {
                return None;
            }
            if value["scope"] == "older" {
                Kind::Preview(None)
            } else {
                Kind::Preview(Some(valid_id(obj.get("messageID")?)?.to_owned()))
            }
        }
        Action::Prune if obj.len() == 5 && value["scope"] == "older" => {
            let keep_id = valid_id(obj.get("keepID")?)?.to_owned();
            let revision = valid_revision(obj.get("revision")?)?.to_owned();
            let count = exact_int_in(obj.get("count")?, 1, MAX_SAFE_INT)?;
            Kind::Write(Arc::new(Write::Trim { keep_id, revision, count }))
        }
        Action::Prune => {
            if obj.len() != 4 {
                return None;
            }
            let message = valid_id(obj.get("messageID")?)?.to_owned();
            let revision = valid_revision(obj.get("revision")?)?.to_owned();
            let raw_indexes = obj.get("indexes")?.as_array()?;
            if raw_indexes.is_empty() || raw_indexes.len() > 100_001 {
                return None;
            }
            let mut indexes = Vec::with_capacity(raw_indexes.len());
            let mut seen = HashSet::with_capacity(raw_indexes.len());
            for item in raw_indexes {
                let index = exact_int_in(item, 0, 100_000)? as usize;
                if !seen.insert(index) {
                    return None;
                }
                indexes.push(index);
            }
            Kind::Write(Arc::new(Write::Prune { message, revision, indexes }))
        }
        Action::Batch => {
            let only = match obj.get("only").map(Value::as_str) {
                None => None,
                Some(Some("tool")) => Some("tool"),
                Some(Some("reasoning")) => Some("reasoning"),
                Some(_) => return None,
            };
            if obj.len() != 2 + usize::from(only.is_some()) {
                return None;
            }
            let raw_candidates = obj.get("candidates")?.as_array()?;
            if raw_candidates.is_empty() || raw_candidates.len() > MAX_BATCH_CANDIDATES {
                return None;
            }
            let mut candidates = Vec::with_capacity(raw_candidates.len());
            let mut seen = HashSet::with_capacity(raw_candidates.len());
            for item in raw_candidates {
                let c = item.as_object()?;
                if c.len() != 4 {
                    return None;
                }
                let message = valid_id(c.get("messageID")?)?.to_owned();
                let revision = valid_revision(c.get("revision")?)?.to_owned();
                let tools = exact_int_in(c.get("toolCount")?, 0, MAX_SAFE_INT)? as usize;
                let reasoning = exact_int_in(c.get("reasoningCount")?, 0, MAX_SAFE_INT)? as usize;
                let nothing = match only {
                    Some("tool") => tools == 0,
                    Some("reasoning") => reasoning == 0,
                    _ => false,
                };
                if nothing || !seen.insert(message.clone()) {
                    return None;
                }
                candidates.push(Candidate { message, revision, tools, reasoning });
            }
            Kind::Write(Arc::new(Write::Batch { candidates, only }))
        }
    };
    Some(ParsedInput { session_id, kind })
}
#[test]
fn cleanup_never_takes_a_narrow_choice_for_a_whole_message_prune() {
    let candidate = json!({"messageID":"m","revision":"a".repeat(64),"toolCount":2,"reasoningCount":1});
    let mut batch = json!({"sessionID":"s","only":"reasoning","candidates":[candidate]});
    let parsed = validate_input(Action::Batch, &batch).unwrap();
    assert!(
        matches!(parsed.kind, Kind::Write(write) if matches!(*write, Write::Batch { only: Some("reasoning"), .. }))
    );
    batch["only"] = json!("anything");
    assert!(validate_input(Action::Batch, &batch).is_none());

    let mut trim = json!({"sessionID":"s","scope":"older","keepID":"keep","count":8,"revision":"a".repeat(64)});
    assert!(validate_input(Action::Prune, &trim).unwrap().trims());
    trim.as_object_mut().unwrap().remove("scope");
    assert!(validate_input(Action::Prune, &trim).is_none());
}
