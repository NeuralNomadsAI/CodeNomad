//! Bounded, directory-only OpenCode provider-usage RPC.
use super::{Owned, Refusal};
use crate::shared::{js_trim, now_ms};
use axum::http::{StatusCode as Status, header};
use serde_json::{Map, Value, json};
use tokio::time::Instant;

const MAX_RESPONSE_BYTES: usize = 256 * 1024;

pub(super) fn valid_id(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && !id.contains("..")
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(super) async fn read(owned: &Owned<'_>, id: &str, deadline: Instant) -> Result<Option<Value>, Refusal> {
    let model = owned.query.model.as_deref();
    let unavailable = || snapshot(id, model, id, true, false, json!({}), json!(now_ms()));
    let request = async {
        // Confirm placement after the ownership lookup, before invoking location-scoped plugin code.
        if owned.session().await? != owned.directory {
            return Err(Refusal::Foreign);
        }
        owned.current()?;
        let url =
            owned.endpoint.url.join(&format!("/api/rpc/provider-usage.{id}/read")).map_err(|_| Refusal::Unavailable)?;
        let input = model.filter(|m| !m.is_empty()).map_or_else(|| json!({}), |m| json!({"modelId":m}));
        let response = owned
            .app
            .native
            .client
            .post(url)
            .basic_auth("opencode", Some(&owned.endpoint.password))
            .query(&[("location[directory]", &owned.directory)])
            .json(&json!({"input":input}))
            .send()
            .await
            .map_err(|_| Refusal::Unavailable)?;
        let status = response.status();
        if !matches!(status, Status::OK | Status::BAD_REQUEST | Status::NOT_FOUND | Status::INTERNAL_SERVER_ERROR) {
            return Err(Refusal::Unavailable);
        }
        let is_json = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|s| {
            let mime = s.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            mime == "application/json" || mime.ends_with("+json")
        });
        if status == Status::NOT_FOUND && !is_json {
            return Ok(None);
        }
        let body = if is_json && response.content_length().is_none_or(|n| n <= MAX_RESPONSE_BYTES as u64) {
            crate::opencode_wire::read_json(response, MAX_RESPONSE_BYTES).await.ok()
        } else {
            None
        };
        owned.current()?;
        let body = body.as_ref();
        match status {
            Status::OK => {
                Ok(Some(body.and_then(|b| normalize(b.get("output")?, id, model)).unwrap_or_else(unavailable)))
            }
            Status::BAD_REQUEST
                if body.is_some_and(|b| {
                    b.as_object().is_some_and(|fields| fields.len() == 3)
                        && rpc_error(b, "RpcError", |kind| matches!(kind, "rpc.unavailable" | "rpc.method_not_found"))
                        && b["message"]
                            .as_str()
                            .is_some_and(|text| !text.is_empty() && text.encode_utf16().count() <= 4096)
                }) =>
            {
                Ok(None)
            }
            Status::BAD_REQUEST
                if body.is_some_and(|b| {
                    rpc_error(b, "RpcError", |kind| {
                        !kind.starts_with("rpc.")
                            || matches!(kind, "rpc.invalid_input" | "rpc.invalid_output" | "rpc.internal")
                    })
                }) =>
            {
                Ok(Some(unavailable()))
            }
            Status::NOT_FOUND
                if body.is_some_and(|b| {
                    !matches!(
                        b.get("_tag").and_then(Value::as_str),
                        Some("LocationNotFoundError" | "SessionNotFoundError" | "RpcError" | "RpcInternalError")
                    )
                }) =>
            {
                Ok(None)
            }
            Status::INTERNAL_SERVER_ERROR
                if body.is_some_and(|b| {
                    rpc_error(b, "RpcInternalError", |kind| matches!(kind, "rpc.invalid_output" | "rpc.internal"))
                }) =>
            {
                Ok(Some(unavailable()))
            }
            _ => Err(Refusal::Unavailable),
        }
    };
    tokio::select! {
        biased;
        _ = owned.app.native.wait_retired(&owned.endpoint) => Err(Refusal::Unavailable),
        result = tokio::time::timeout_at(deadline, request) => result.unwrap_or_else(|_| Ok(Some(unavailable()))),
    }
}

fn rpc_error(value: &Value, tag: &str, kind: impl FnOnce(&str) -> bool) -> bool {
    value.as_object().is_some_and(|obj| obj.keys().all(|k| matches!(k.as_str(), "_tag" | "type" | "message" | "data")))
        && value["_tag"] == tag
        && value["message"].is_string()
        && value["type"].as_str().is_some_and(kind)
}

fn snapshot(
    id: &str,
    model: Option<&str>,
    name: &str,
    configured: bool,
    ok: bool,
    windows: Value,
    fetched: Value,
) -> Value {
    let mut result = json!({
        "requestedProviderId":id, "providerId":id, "providerName":name, "configured":configured,
        "supported":true, "ok":ok, "windows":windows, "fetchedAt":fetched,
    });
    if let Some(model) = model {
        result["modelId"] = json!(model);
    }
    result
}

fn no_controls(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

fn display(value: &Value, max: usize) -> Option<&str> {
    let text = value.as_str()?;
    let trimmed = js_trim(text);
    (no_controls(text) && !trimmed.is_empty() && trimmed.encode_utf16().count() <= max).then_some(trimmed)
}

fn key_valid(key: &str) -> bool {
    fn allowed(key: &str) -> bool {
        !key.is_empty()
            && js_trim(key) == key
            && !matches!(
                key,
                "__proto__"
                    | "prototype"
                    | "constructor"
                    | "__defineGetter__"
                    | "__defineSetter__"
                    | "hasOwnProperty"
                    | "__lookupGetter__"
                    | "__lookupSetter__"
                    | "isPrototypeOf"
                    | "propertyIsEnumerable"
                    | "toString"
                    | "valueOf"
                    | "toLocaleString"
            )
    }
    no_controls(key)
        && key.encode_utf16().count() <= 64
        && allowed(key)
        && key
            .split_once(':')
            .is_none_or(|(base, detail)| allowed(base) && !detail.is_empty() && js_trim(detail) == detail)
}

fn number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| n.is_finite())
}
fn nonnegative(value: &Value) -> bool {
    number(value).is_some_and(|n| n >= 0.0)
}
fn epoch(value: &Value) -> bool {
    number(value).is_some_and(|n| n > 0.0 && n <= 8_640_000_000_000_000.0)
}

fn percent(value: &Value) -> Option<u16> {
    let n = number(value).filter(|n| (0.0..=100.0).contains(n))?;
    if n == 0.0 {
        return Some(0);
    }
    // Round the shortest decimal to hundredths, avoiding ties shifted by binary scaling.
    let scientific = format!("{n:e}");
    let (mantissa, exp) = scientific.split_once('e')?;
    let point = exp.parse::<i32>().ok()? + 3;
    if point < 0 {
        return Some(0);
    }
    let digits = mantissa.bytes().filter(|b| b.is_ascii_digit()).chain(std::iter::repeat(b'0'));
    let mut digits = digits.map(|b| u16::from(b - b'0'));
    let whole = digits.by_ref().take(point as usize).fold(0, |n, digit| 10 * n + digit);
    Some(whole + u16::from(digits.next()? >= 5))
}

fn window(value: &Value) -> Option<Value> {
    let mut used = None;
    let mut remaining = None;
    let mut result = json!({"windowSeconds":null, "resetAt":null});
    let mut amounts = 0;
    for (key, val) in value.as_object()? {
        match key.as_str() {
            "usedPercent" | "remainingPercent" => {
                if !val.is_null() {
                    let rounded = Some(percent(val)?);
                    if key == "usedPercent" {
                        used = rounded;
                    } else {
                        remaining = rounded;
                    }
                }
            }
            "windowSeconds" if val.is_null() || nonnegative(val) => result[key] = val.clone(),
            "resetAt" if val.is_null() || epoch(val) => result[key] = val.clone(),
            "valueLabel" => result[key] = json!(display(val, 128)?),
            "balanceUSD" | "limitUSD" | "consumption" if amount_valid(key, val) => {
                amounts += 1;
                result[key] = val.clone();
            }
            _ => return None,
        }
    }
    if amounts > 1
        || matches!((used, remaining), (Some(a), Some(b)) if (a + b).abs_diff(10_000) > 5)
        || (result["consumption"]["unlimited"] == true && (used.is_some() || remaining.is_some()))
    {
        return None;
    }
    used = used.or_else(|| remaining.map(|r| 10_000 - r));
    result["usedPercent"] = json!(used.map(|u| f64::from(u) / 100.0));
    result["remainingPercent"] = json!(used.map(|u| f64::from(10_000 - u) / 100.0));
    Some(result)
}

fn amount_valid(key: &str, val: &Value) -> bool {
    if key == "limitUSD" {
        return nonnegative(val);
    }
    let Some(fields) = val.as_object() else {
        return false;
    };
    if key == "balanceUSD" {
        return number(&val["remaining"]).is_some()
            && fields.iter().all(|(k, v)| k == "remaining" || (k == "total" && nonnegative(v)));
    }
    if fields.contains_key("used") {
        return fields.iter().all(|(k, v)| matches!(k.as_str(), "used" | "limit") && nonnegative(v));
    }
    fields.len() == 1 && (nonnegative(&val["creditsUsed"]) || val["unlimited"] == true)
}

fn normalize(output: &Value, id: &str, model: Option<&str>) -> Option<Value> {
    let configured = output["configured"].as_bool()?;
    let ok = output["ok"].as_bool()? && configured;
    let name = match output.get("providerName") {
        Some(name) => display(name, 128)?,
        None => id,
    };
    let fetched = match output.get("fetchedAt") {
        Some(value) if epoch(value) => value.clone(),
        Some(_) => return None,
        None => json!(now_ms()),
    };
    let input = output["windows"].as_object().filter(|w| w.len() <= 16)?;
    let mut windows = Map::new();
    for (key, value) in input {
        if !key_valid(key) {
            return None;
        }
        let row = window(value)?;
        if ok {
            windows.insert(key.clone(), row);
        }
    }
    Some(snapshot(id, model, name, configured, ok, Value::Object(windows), fetched))
}
