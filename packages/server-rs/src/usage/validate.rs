//! Shared validation for live service/project usage responses and persisted Stats snapshots.

use serde_json::{Value, json};

use super::{DAY, MAX_EPOCH_MS, MAX_SPAN_DAYS, ToolMode};

pub(super) const MAX_TEXT_CHARS: usize = 256;
pub(super) const MAX_CACHE_MODELS: usize = 256;
pub(super) const MAX_LIVE_MODELS: usize = 2_000;
pub(super) const MAX_LIVE_TOOLS: usize = 2_000;
pub(super) const MAX_CACHE_ACTIVITY_DAYS: usize = 366;
/// A 366-day `[from, to)` window starting late in the day and crossing DST can touch 368 local dates.
pub(super) const MAX_LIVE_ACTIVITY_DAYS: usize = 368;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ValidateError {
    Invalid,
    TooLarge,
}

fn non_negative_u64(v: &Value) -> Option<u64> {
    v.as_u64()
}

fn non_negative_cost(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x >= 0.0)
}

fn bounded_text(v: &Value, allow_empty: bool) -> Option<&str> {
    let s = v.as_str()?;
    if (!allow_empty && s.is_empty()) || s.chars().count() > MAX_TEXT_CHARS || s.chars().any(char::is_control) {
        return None;
    }
    Some(s)
}

fn epoch_ms(v: &Value) -> Option<u64> {
    v.as_f64().filter(|x| x.is_finite() && x.fract() == 0.0 && *x >= 0.0 && *x <= MAX_EPOCH_MS as f64).map(|x| x as u64)
}

fn valid_date(day: &str) -> bool {
    day.len() == 10
        && day.bytes().enumerate().all(|(i, b)| if matches!(i, 4 | 7) { b == b'-' } else { b.is_ascii_digit() })
}

fn validate_tokens(v: &Value) -> Option<Value> {
    let cache = v.get("cache")?;
    Some(json!({
        "input": non_negative_u64(v.get("input")?)?,
        "output": non_negative_u64(v.get("output")?)?,
        "reasoning": non_negative_u64(v.get("reasoning")?)?,
        "cache": {
            "read": non_negative_u64(cache.get("read")?)?,
            "write": non_negative_u64(cache.get("write")?)?,
        },
    }))
}

fn validate_tool_totals(v: &Value) -> Option<Value> {
    Some(json!({
        "calls": non_negative_u64(v.get("calls")?)?,
        "succeeded": non_negative_u64(v.get("succeeded")?)?,
        "failed": non_negative_u64(v.get("failed")?)?,
        "unfinished": non_negative_u64(v.get("unfinished")?)?,
    }))
}

fn validate_tools(v: &Value, expected_mode: ToolMode, max_tools: usize) -> Result<Value, ValidateError> {
    let Some(mode) = v.get("mode").and_then(Value::as_str) else {
        return Err(ValidateError::Invalid);
    };
    if mode != expected_mode.as_str() {
        return Err(ValidateError::Invalid);
    }
    match expected_mode {
        ToolMode::None => Ok(json!({ "mode": "none" })),
        ToolMode::Summary => {
            let totals = v.get("totals").and_then(validate_tool_totals).ok_or(ValidateError::Invalid)?;
            Ok(json!({ "mode": "summary", "totals": totals }))
        }
        ToolMode::Detail => {
            let totals = v.get("totals").and_then(validate_tool_totals).ok_or(ValidateError::Invalid)?;
            let usage_rows = v.get("usage").and_then(Value::as_array).ok_or(ValidateError::Invalid)?;
            if usage_rows.len() > max_tools {
                return Err(ValidateError::TooLarge);
            }
            let mut usage = Vec::with_capacity(usage_rows.len());
            for row in usage_rows {
                let name = row.get("name").and_then(|s| bounded_text(s, false)).ok_or(ValidateError::Invalid)?;
                let calls = row.get("calls").and_then(non_negative_u64).ok_or(ValidateError::Invalid)?;
                let succeeded = row.get("succeeded").and_then(non_negative_u64).ok_or(ValidateError::Invalid)?;
                let failed = row.get("failed").and_then(non_negative_u64).ok_or(ValidateError::Invalid)?;
                let unfinished = row.get("unfinished").and_then(non_negative_u64).ok_or(ValidateError::Invalid)?;
                let mut item = json!({
                    "name": name,
                    "calls": calls,
                    "succeeded": succeeded,
                    "failed": failed,
                    "unfinished": unfinished,
                });
                if let Some(raw_p50) = row.get("durationP50")
                    && !raw_p50.is_null()
                {
                    let duration = raw_p50.as_f64().filter(|d| d.is_finite()).ok_or(ValidateError::Invalid)?;
                    item["durationP50"] = json!(duration);
                }
                usage.push(item);
            }
            Ok(json!({ "mode": "detail", "totals": totals, "usage": usage }))
        }
    }
}

/// Validates and strips unknown fields from a `SessionStats.Info` object.
/// When `expected_range` is `Some((from, to))`, the returned range must match exactly.
pub(super) fn validate_stats(
    s: &Value,
    expected_range: Option<(u64, u64)>,
    expected_tools: ToolMode,
    max_activity_days: usize,
    max_models: usize,
    max_tools: usize,
) -> Result<Value, ValidateError> {
    let range = s.get("range").ok_or(ValidateError::Invalid)?;
    let from = range.get("from").and_then(epoch_ms).ok_or(ValidateError::Invalid)?;
    let to = range.get("to").and_then(epoch_ms).ok_or(ValidateError::Invalid)?;
    let span = to.checked_sub(from).filter(|&d| d > 0 && d <= MAX_SPAN_DAYS * DAY).ok_or(ValidateError::Invalid)?;
    let _ = span;
    if let Some((exp_from, exp_to)) = expected_range
        && (from != exp_from || to != exp_to)
    {
        return Err(ValidateError::Invalid);
    }

    let tools = validate_tools(s.get("tools").ok_or(ValidateError::Invalid)?, expected_tools, max_tools)?;

    let model_rows = s.get("models").and_then(Value::as_array).ok_or(ValidateError::Invalid)?;
    if model_rows.len() > max_models {
        return Err(ValidateError::TooLarge);
    }
    let mut models = Vec::with_capacity(model_rows.len());
    for m in model_rows {
        let model = m.get("model").ok_or(ValidateError::Invalid)?;
        let provider = model.get("providerID").and_then(|x| bounded_text(x, true)).ok_or(ValidateError::Invalid)?;
        let model_id = model.get("id").and_then(|x| bounded_text(x, true)).ok_or(ValidateError::Invalid)?;
        let mut id = json!({ "providerID": provider, "id": model_id });
        if let Some(variant) = model.get("variant")
            && !variant.is_null()
        {
            let v = bounded_text(variant, true).ok_or(ValidateError::Invalid)?;
            id["variant"] = json!(v);
        }
        models.push(json!({
            "model": id,
            "steps": m.get("steps").and_then(non_negative_u64).ok_or(ValidateError::Invalid)?,
            "tokens": m.get("tokens").and_then(validate_tokens).ok_or(ValidateError::Invalid)?,
            "cost": m.get("cost").and_then(non_negative_cost).ok_or(ValidateError::Invalid)?,
        }));
    }

    let activity_rows = s.get("activity").and_then(Value::as_array).ok_or(ValidateError::Invalid)?;
    if activity_rows.len() > max_activity_days {
        return Err(ValidateError::Invalid);
    }
    let mut activity = Vec::with_capacity(activity_rows.len());
    for a in activity_rows {
        let day = a.get("date").and_then(Value::as_str).filter(|d| valid_date(d)).ok_or(ValidateError::Invalid)?;
        let steps = a.get("steps").and_then(non_negative_u64).ok_or(ValidateError::Invalid)?;
        activity.push(json!({ "date": day, "steps": steps }));
    }

    let mut stats = json!({
        "range": { "from": from, "to": to },
        "tokens": s.get("tokens").and_then(validate_tokens).ok_or(ValidateError::Invalid)?,
        "cost": s.get("cost").and_then(non_negative_cost).ok_or(ValidateError::Invalid)?,
        "tools": tools,
        "models": models,
        "activity": activity,
    });
    for key in ["sessions", "subagents", "prompts", "steps", "activeDays", "streak"] {
        stats[key] = json!(s.get(key).and_then(non_negative_u64).ok_or(ValidateError::Invalid)?);
    }
    Ok(stats)
}
