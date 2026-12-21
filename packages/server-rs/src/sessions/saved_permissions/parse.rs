//! Strict query parsing and upstream row validation for saved permissions.

use axum::{Json, http::StatusCode as Status};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{Error, error};

pub(super) const MAX_SAVED_PERMISSIONS: usize = 2_000;
const MAX_DIRECTORY_CHARS: usize = 4_096;
pub(super) const MAX_ID_CHARS: usize = 256;
const MAX_ACTION_CHARS: usize = 512;
const MAX_RESOURCE_CHARS: usize = 4_096;
const MAX_SAFE_INTEGER_MS_U64: u64 = 9_007_199_254_740_991;
const MAX_SAFE_INTEGER_MS_F64: f64 = 9_007_199_254_740_991.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedPermissionItem {
    pub(super) id: String,
    pub(super) action: String,
    pub(super) resource: String,
    pub(super) created_ms: u64,
    pub(super) updated_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SavedPermissionsPayload {
    pub(super) project_id: String,
    pub(super) items: Vec<SavedPermissionItem>,
}

pub(super) fn coded_error(status: Status, message: &str, code: &str) -> Error {
    (status, Json(json!({ "error": message, "code": code })))
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Strict `application/x-www-form-urlencoded` component decoder: rejects malformed `%`
/// escapes and invalid UTF-8 bytes instead of substituting `U+FFFD`.
fn strict_decode_query_component(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = hex_nibble(bytes[i + 1])?;
                let lo = hex_nibble(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn is_forbidden_scope_key(key: &str) -> bool {
    matches!(
        key,
        "projectID"
            | "projectId"
            | "project"
            | "location[project]"
            | "location[projectID]"
            | "location[projectId]"
            | "workspace"
            | "workspaceID"
            | "location[workspace]"
            | "location[workspaceID]"
    )
}

pub(super) fn parse_query(raw: Option<&str>) -> Result<Option<String>, Error> {
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let mut pairs = Vec::new();
    for segment in raw.split('&') {
        if segment.is_empty() {
            return Err(error(Status::BAD_REQUEST, "Invalid saved permissions query"));
        }
        let (raw_key, raw_val) = match segment.split_once('=') {
            Some((k, v)) => (k, Some(v)),
            None => (segment, None),
        };
        let key = strict_decode_query_component(raw_key)
            .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid saved permissions query"))?;
        if is_forbidden_scope_key(&key) {
            return Err(error(Status::FORBIDDEN, "Saved permissions cannot override workspace project scope"));
        }
        let raw_val = raw_val.ok_or_else(|| error(Status::BAD_REQUEST, "Invalid saved permissions query"))?;
        let value = strict_decode_query_component(raw_val)
            .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid saved permissions query"))?;
        pairs.push((key, value));
    }
    let mut directory: Option<String> = None;
    for (key, value) in pairs {
        if key != "directory" {
            return Err(error(Status::BAD_REQUEST, "Invalid saved permissions query"));
        }
        if value.is_empty()
            || value.chars().any(char::is_control)
            || value.chars().count() > MAX_DIRECTORY_CHARS
            || directory.replace(value).is_some()
        {
            return Err(error(Status::BAD_REQUEST, "Invalid saved permissions directory"));
        }
    }
    Ok(directory)
}

pub(super) fn valid_non_empty_text(value: Option<&Value>, max_chars: usize, reject_control: bool) -> Option<String> {
    let text = value.and_then(Value::as_str)?;
    if text.is_empty() || text.contains('\0') || text.chars().count() > max_chars {
        return None;
    }
    if reject_control && text.chars().any(char::is_control) {
        return None;
    }
    Some(text.to_owned())
}

fn parse_epoch_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return (n <= MAX_SAFE_INTEGER_MS_U64).then_some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f >= 0.0 && f <= MAX_SAFE_INTEGER_MS_F64 && f.fract() == 0.0 {
        return Some(f as u64);
    }
    None
}

pub(super) fn decode_upstream_rows(bytes: &[u8], expected_project_id: &str) -> Result<Vec<SavedPermissionItem>, Error> {
    let invalid = || error(Status::BAD_GATEWAY, "Invalid saved permissions response");
    let body: Value = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let rows = body.as_object().and_then(|obj| obj.get("data")).and_then(Value::as_array).ok_or_else(invalid)?;
    if rows.len() > MAX_SAVED_PERMISSIONS {
        return Err(coded_error(
            Status::PAYLOAD_TOO_LARGE,
            "Saved permissions response exceeds item limit",
            "too_large",
        ));
    }
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(obj) = row.as_object() else {
            return Err(invalid());
        };
        let id = valid_non_empty_text(obj.get("id"), MAX_ID_CHARS, true).ok_or_else(invalid)?;
        let row_project = valid_non_empty_text(obj.get("projectID"), MAX_ID_CHARS, true).ok_or_else(invalid)?;
        if row_project != expected_project_id {
            return Err(error(Status::BAD_GATEWAY, "Saved permissions response did not match workspace project"));
        }
        let action = valid_non_empty_text(obj.get("action"), MAX_ACTION_CHARS, true).ok_or_else(invalid)?;
        let resource = valid_non_empty_text(obj.get("resource"), MAX_RESOURCE_CHARS, false).ok_or_else(invalid)?;
        let time = obj.get("time").and_then(Value::as_object).ok_or_else(invalid)?;
        let created_ms = parse_epoch_ms(time.get("created")).ok_or_else(invalid)?;
        let updated_ms = parse_epoch_ms(time.get("updated")).ok_or_else(invalid)?;
        items.push(SavedPermissionItem { id, action, resource, created_ms, updated_ms });
    }
    Ok(items)
}
