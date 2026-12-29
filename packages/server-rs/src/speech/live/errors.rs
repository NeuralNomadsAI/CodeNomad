//! Structured provider error classification and anti-loop breaker for live voice calls.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use serde_json::{Map, Value};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};

use super::contract::LiveVoiceEndReason;

const BREAKER_LIMIT: usize = 3;
const BREAKER_WINDOW: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::speech) enum ErrorClass {
    BenignRace,
    Reconnectable,
    Fatal,
}

/// Classifies an OpenAI Realtime error strictly from structured `code` and `type` fields.
pub(in crate::speech) fn classify_openai_error(err: &Map<String, Value>) -> ErrorClass {
    let code = err.get("code").and_then(Value::as_str);
    let kind = err.get("type").and_then(Value::as_str);
    match code {
        Some(
            "response_cancel_not_active"
            | "conversation_already_has_active_response"
            | "input_audio_buffer_commit_empty"
            | "item_truncate_invalid_item_id",
        ) => ErrorClass::BenignRace,
        Some(
            "session_expired"
            | "server_error"
            | "service_unavailable"
            | "overloaded"
            | "rate_limit_exceeded"
            | "timeout",
        ) => ErrorClass::Reconnectable,
        _ if kind == Some("server_error") => ErrorClass::Reconnectable,
        _ => ErrorClass::Fatal,
    }
}

/// Classifies a Gemini Live JSON error payload from structured `status` and HTTP/gRPC `code`.
pub(in crate::speech) fn classify_gemini_error(err: &Map<String, Value>) -> LiveVoiceEndReason {
    let status = err.get("status").and_then(Value::as_str);
    let code = err.get("code").and_then(Value::as_u64);
    let transient =
        matches!(status, Some("UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED" | "ABORTED" | "RESOURCE_EXHAUSTED"))
            || matches!(code, Some(409 | 429 | 500 | 503 | 504));
    if transient { LiveVoiceEndReason::ProviderDisconnected } else { LiveVoiceEndReason::ProviderError }
}

/// Classifies a Gemini Live WebSocket close frame. Only `1007` (invalid payload) is fatal.
pub(in crate::speech) fn classify_gemini_close(frame: Option<&CloseFrame>) -> LiveVoiceEndReason {
    if matches!(frame, Some(f) if f.code == CloseCode::Invalid) {
        LiveVoiceEndReason::ProviderError
    } else {
        LiveVoiceEndReason::ProviderDisconnected
    }
}

/// Caps repeated benign provider races so a broken loop ends cleanly instead of spinning forever.
#[derive(Default)]
pub(in crate::speech) struct ErrorBreaker {
    hits: VecDeque<Instant>,
}

impl ErrorBreaker {
    /// Records one hit and returns `true` once `BREAKER_LIMIT` hits fall within `BREAKER_WINDOW`.
    pub(in crate::speech) fn trip(&mut self, now: Instant) -> bool {
        while self.hits.front().is_some_and(|at| now.saturating_duration_since(*at) > BREAKER_WINDOW) {
            self.hits.pop_front();
        }
        self.hits.push_back(now);
        self.hits.len() >= BREAKER_LIMIT
    }
}
