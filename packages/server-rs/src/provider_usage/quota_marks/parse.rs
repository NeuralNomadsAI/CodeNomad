//! Parsing of OpenCode quota-limit events, structured Claude usage windows and reset timestamps.
use serde_json::Value;

use super::{HOUR_MS, Limit, SESSION_TTL_MS};
use crate::shared::now_ms;

const MAX_BODY_UTF16: usize = 65_536;
const MAX_MESSAGE_UTF16: usize = 4_096;
const MAX_RESET_HORIZON_MS: u64 = 31 * 24 * HOUR_MS;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::provider_usage) struct QuotaFailure {
    pub session_id: String,
    /// Native event time (daemon clock, milliseconds).
    pub failed_at: f64,
    pub kind: FailureKind,
    /// Go's `metadata.limitName` ("5 hour", "weekly", "monthly") or Claude's `rateLimitType`.
    pub limit_name: Option<String>,
    /// Optional provider-reported reset timestamp (epoch milliseconds).
    pub reset_at: Option<u64>,
    /// Switch watermark captured when the failure was received from the relay.
    pub watermark: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::provider_usage) enum FailureKind {
    Quota,
    AccountBudget,
    ModelBudget,
    Session,
    Weekly,
    SonnetWeekly,
    OpusWeekly,
    Chat,
    Premium,
}

fn claude_rejected_body(raw: Option<&str>) -> Option<Value> {
    let raw = raw.filter(|s| s.encode_utf16().count() <= MAX_BODY_UTF16)?;
    let parsed: Value = serde_json::from_str(raw).ok()?;
    parsed.get("status").and_then(Value::as_str).is_none_or(|s| s.eq_ignore_ascii_case("rejected")).then_some(parsed)
}

impl FailureKind {
    pub(in crate::provider_usage) fn from_error(kind: Option<&str>, message: Option<&str>, body: Option<&str>) -> Self {
        match kind {
            Some("provider.budget-limit") => Self::AccountBudget,
            Some("provider.model-budget-limit") => Self::ModelBudget,
            _ => {
                if let Some(parsed) = claude_rejected_body(body)
                    && let Some(window) = match parsed.get("rateLimitType").and_then(Value::as_str) {
                        Some("five_hour") => Some(Self::Session),
                        Some("seven_day") => Some(Self::Weekly),
                        Some("seven_day_sonnet") => Some(Self::SonnetWeekly),
                        Some("seven_day_opus") => Some(Self::OpusWeekly),
                        _ => None,
                    }
                {
                    return window;
                }
                for (text, max) in [(message, MAX_MESSAGE_UTF16), (body, MAX_BODY_UTF16)] {
                    if let Some(text) = text.filter(|s| s.encode_utf16().count() <= max) {
                        let words = text.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty());
                        for (name, next) in words.clone().zip(words.skip(1)) {
                            if next.eq_ignore_ascii_case("quota") || next.eq_ignore_ascii_case("limit") {
                                if name.eq_ignore_ascii_case("chat") {
                                    return Self::Chat;
                                }
                                if name.eq_ignore_ascii_case("premium") {
                                    return Self::Premium;
                                }
                            }
                        }
                    }
                }
                Self::Quota
            }
        }
    }

    pub(in crate::provider_usage) fn claude_limit_for(self, scope: &str) -> Option<Limit> {
        match self {
            Self::Session => Some(Limit::Session),
            Self::Weekly => Some(Limit::Weekly),
            Self::SonnetWeekly => (scope.is_empty() || super::super::model_rank(scope, "sonnet").is_some())
                .then(|| Limit::ModelWeekly("sonnet".into())),
            Self::OpusWeekly => (scope.is_empty() || super::super::model_rank(scope, "opus").is_some())
                .then(|| Limit::ModelWeekly("opus".into())),
            _ => None,
        }
    }
}

/// OpenCode keeps no reset time for undated `provider.quota` failures. A rolling 5-hour
/// limit expires after 5 h; weekly, monthly and unknown limits are rechecked
/// after 24 h rather than parked for their whole window.
pub(in crate::provider_usage) fn quota_mark_ttl(limit_name: Option<&str>) -> u64 {
    let Some(raw) = limit_name else {
        return 24 * HOUR_MS;
    };
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("five_hour")
        || trimmed.eq_ignore_ascii_case("five hour")
        || trimmed.eq_ignore_ascii_case("five-hour")
    {
        return SESSION_TTL_MS;
    }
    if let Some(rest) = trimmed.strip_prefix('5') {
        let rest = rest.trim_start();
        if rest.eq_ignore_ascii_case("h") || rest.eq_ignore_ascii_case("hour") || rest.eq_ignore_ascii_case("hours") {
            return SESSION_TTL_MS;
        }
    }
    24 * HOUR_MS
}

/// OpenCode's usage-limit error types; keep in step with `LIMIT_ERROR_TYPES` in
/// packages/opencode-plugins/src/opencode/memory/desktop-plugin.ts.
pub(in crate::provider_usage) fn is_limit_error(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            "provider.quota"
                | "provider.free-limit"
                | "provider.go-limit"
                | "provider.chatgpt-limit"
                | "provider.chatgpt-workspace-limit"
                | "provider.budget-limit"
                | "provider.model-budget-limit"
        )
    )
}

pub(in crate::provider_usage) fn parse_quota_failure(event: &Value) -> Option<QuotaFailure> {
    let kind = event["type"].as_str()?;
    if kind != "session.step.failed" && kind != "session.execution.failed" {
        return None;
    }
    let data = event.get("data")?;
    let error = data.get("error")?;
    if !is_limit_error(error["type"].as_str()) {
        return None;
    }
    let session_id = data["sessionID"].as_str()?;
    if session_id.is_empty() || session_id.encode_utf16().count() > 512 {
        return None;
    }
    let failed_at = event["created"].as_f64().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or_else(|| now_ms() as f64);
    let body = error.get("response").and_then(|r| r.get("body")).and_then(Value::as_str);
    let message = error.get("message").and_then(Value::as_str);
    let limit_name = parse_limit_name(body);
    let reset_at = error_reset(error, body, message, now_ms());
    Some(QuotaFailure {
        session_id: session_id.to_owned(),
        failed_at,
        kind: FailureKind::from_error(error["type"].as_str(), message, body),
        limit_name,
        reset_at,
        watermark: None,
    })
}

pub(in crate::provider_usage) fn parse_limit_name(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    if raw.encode_utf16().count() > MAX_BODY_UTF16 {
        return None;
    }
    let parsed: Value = serde_json::from_str(raw).ok()?;
    let rejected = parsed.get("status").and_then(Value::as_str).is_none_or(|s| s.eq_ignore_ascii_case("rejected"));
    let name = parsed["metadata"]["limitName"]
        .as_str()
        .or_else(|| rejected.then(|| parsed.get("rateLimitType").and_then(Value::as_str)).flatten())?;
    (name.encode_utf16().count() <= 64).then(|| name.to_owned())
}

fn future_epoch_ms(candidate: f64, now: u64) -> Option<u64> {
    if !candidate.is_finite() || candidate <= 0.0 {
        return None;
    }
    let ms = if candidate < 10_000_000_000.0 { candidate * 1000.0 } else { candidate };
    if !ms.is_finite() || ms <= now as f64 {
        return None;
    }
    let ms = ms.round() as u64;
    (ms > now && ms.saturating_sub(now) <= MAX_RESET_HORIZON_MS).then_some(ms)
}

fn parse_timestamp_value(value: &Value, now: u64) -> Option<u64> {
    if let Some(n) = value.as_f64() {
        return future_epoch_ms(n, now);
    }
    let text = value.as_str()?.trim();
    if text.is_empty() || text.len() > 128 {
        return None;
    }
    if let Ok(dt) = text.parse::<jiff::Timestamp>() {
        return future_epoch_ms(dt.as_millisecond() as f64, now);
    }
    if let Ok(n) = text.parse::<f64>() {
        return future_epoch_ms(n, now);
    }
    None
}

fn parse_duration_ms(value: &Value, key: &str) -> Option<u64> {
    if let Some(n) = value.as_f64() {
        if !n.is_finite() || n <= 0.0 {
            return None;
        }
        let ms = if key.ends_with("_ms") || key.ends_with("Ms") { n } else { n * 1000.0 };
        let ms = ms.round() as u64;
        return (ms > 0 && ms <= MAX_RESET_HORIZON_MS).then_some(ms);
    }
    let raw = value.as_str()?.trim();
    if raw.is_empty() || raw.len() > 64 {
        return None;
    }
    let lowered = raw.to_ascii_lowercase();
    let (num_str, mult) = if let Some(s) = lowered.strip_suffix("ms") {
        (s.trim(), 1.0)
    } else if let Some(s) = lowered.strip_suffix('s') {
        (s.trim(), 1_000.0)
    } else if let Some(s) = lowered.strip_suffix('m') {
        (s.trim(), 60_000.0)
    } else if let Some(s) = lowered.strip_suffix('h') {
        (s.trim(), 3_600_000.0)
    } else {
        (lowered.as_str(), if key.ends_with("_ms") || key.ends_with("Ms") { 1.0 } else { 1_000.0 })
    };
    let n = num_str.parse::<f64>().ok()?;
    if !n.is_finite() || n <= 0.0 {
        return None;
    }
    let ms = (n * mult).round() as u64;
    (ms > 0 && ms <= MAX_RESET_HORIZON_MS).then_some(ms)
}

fn extract_json_reset(value: &Value, now: u64, depth: u8) -> Option<u64> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::Object(map) => {
            for key in ["resetAt", "reset_at", "resetTime", "resets_at", "resetsAt", "quotaResetTimeStamp"] {
                if let Some(v) = map.get(key)
                    && let Some(ts) = parse_timestamp_value(v, now)
                {
                    return Some(ts);
                }
            }
            if (map.get("overageStatus").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case("rejected"))
                || map.get("rateLimitType").and_then(Value::as_str).is_some_and(|s| s.eq_ignore_ascii_case("overage")))
                && let Some(v) = map.get("overageResetsAt").or_else(|| map.get("overage_resets_at"))
                && let Some(ts) = parse_timestamp_value(v, now)
            {
                return Some(ts);
            }
            for key in ["retryAfter", "retry_after", "retryAfterMs", "retry_after_ms", "retryDelay", "retry_delay"] {
                if let Some(v) = map.get(key)
                    && let Some(ms) = parse_duration_ms(v, key)
                {
                    return Some(now.saturating_add(ms));
                }
            }
            for nested in ["error", "metadata", "rate_limit", "rateLimit", "details"] {
                if let Some(child) = map.get(nested)
                    && let Some(ts) = extract_json_reset(child, now, depth + 1)
                {
                    return Some(ts);
                }
            }
            None
        }
        Value::Array(items) => {
            for item in items.iter().take(16) {
                if let Some(ts) = extract_json_reset(item, now, depth + 1) {
                    return Some(ts);
                }
            }
            None
        }
        _ => None,
    }
}

/// OpenCode forwards the provider's own wait as `retryAfterMs`; it outranks any hint in the body.
pub(in crate::provider_usage) fn error_reset(
    error: &Value,
    body: Option<&str>,
    message: Option<&str>,
    now: u64,
) -> Option<u64> {
    error["retryAfterMs"]
        .as_f64()
        .and_then(|ms| future_epoch_ms(now as f64 + ms, now))
        .or_else(|| parse_error_reset(body, message, now))
}

pub(in crate::provider_usage) fn parse_error_reset(body: Option<&str>, message: Option<&str>, now: u64) -> Option<u64> {
    if let Some(raw) = body.filter(|s| s.encode_utf16().count() <= MAX_BODY_UTF16)
        && let Ok(parsed) = serde_json::from_str::<Value>(raw)
        && let Some(ts) = extract_json_reset(&parsed, now, 0)
    {
        return Some(ts);
    }
    let text = message.filter(|s| s.encode_utf16().count() <= MAX_MESSAGE_UTF16)?;
    for token in text.split_whitespace().take(128) {
        let trimmed = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | '.' | ';' | '"' | '\''));
        if trimmed.len() >= 20
            && trimmed.contains('T')
            && let Ok(dt) = trimmed.parse::<jiff::Timestamp>()
            && let Some(ts) = future_epoch_ms(dt.as_millisecond() as f64, now)
        {
            return Some(ts);
        }
    }
    None
}
