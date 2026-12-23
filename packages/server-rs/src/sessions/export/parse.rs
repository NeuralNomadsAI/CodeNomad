//! Query parsing and lossless `RawValue` validation for session JSON exports.
//! Unwraps OpenCode's `{ "data": { "info", "messages" } }` envelope into the
//! CLI-compatible `{ "info", "messages" }` JSON bytes while preserving every
//! unknown field without allocating a full `Value` DOM tree.

use axum::{Json, http::StatusCode as Status};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};

use crate::{Error, error, fs_util::node_path::Style};

pub const MAX_SESSION_EXPORT_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_UPSTREAM_EXPORT_BYTES: usize = MAX_SESSION_EXPORT_BYTES + 4 * 1024;

#[derive(Deserialize)]
struct ExportEnvelope<'a> {
    #[serde(borrow)]
    data: &'a RawValue,
}

#[derive(Deserialize)]
struct ExportLocation {
    directory: String,
    #[serde(default, rename = "workspaceID")]
    workspace_id: Option<Value>,
}

#[derive(Deserialize)]
struct ExportInfo {
    id: String,
    #[serde(rename = "projectID")]
    project_id: String,
    location: ExportLocation,
}

#[derive(Deserialize)]
struct ExportTransfer<'a> {
    info: ExportInfo,
    #[serde(borrow)]
    messages: &'a RawValue,
}

pub(in crate::sessions) fn coded_error(status: Status, message: &str, code: &str) -> Error {
    (status, Json(json!({ "error": message, "code": code })))
}

/// Parses optional `?sanitize=true|false` strictly.
/// Omitting the query defaults to `sanitize = true`; bare `?`, empty `&` segments,
/// unknown/duplicate keys, or any value other than `"true"` / `"false"` return `400`.
pub(super) fn parse_sanitize_query(raw: Option<&str>) -> Result<bool, Error> {
    let Some(raw) = raw else {
        return Ok(true);
    };
    if raw.is_empty() || raw.contains('&') {
        return Err(error(Status::BAD_REQUEST, "Invalid session export query"));
    }
    match raw {
        "sanitize=true" => Ok(true),
        "sanitize=false" => Ok(false),
        _ => Err(error(Status::BAD_REQUEST, "Invalid session export query")),
    }
}

fn normalize_directory(style: Style, raw: &str) -> String {
    let mut s = if style == Style::Win32 { raw.replace('\\', "/") } else { raw.to_owned() };
    while s.len() > 1 && s.ends_with('/') {
        if style == Style::Win32 && s.len() == 3 && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }
    if style == Style::Win32 { s.to_ascii_lowercase() } else { s }
}

fn reveals_cleartext_directory(exported: &str, expected: &str) -> bool {
    let style = Style::host();
    let exported_norm = normalize_directory(style, exported);
    let expected_norm = normalize_directory(style, expected);
    exported_norm == expected_norm || (expected_norm.len() > 1 && exported_norm.contains(&expected_norm))
}

/// Validates and extracts the unwrapped `{ "info", "messages" }` JSON bytes from OpenCode's
/// `{ "data": ... }` response without dropping unknown fields.
pub(super) fn unwrap_and_validate(
    upstream_bytes: &[u8],
    expected_session_id: &str,
    expected_project_id: &str,
    expected_directory: &str,
    sanitize: bool,
) -> Result<Vec<u8>, Error> {
    let invalid = || error(Status::BAD_GATEWAY, "Invalid session export response");
    let envelope: ExportEnvelope<'_> = serde_json::from_slice(upstream_bytes).map_err(|_| invalid())?;
    let raw_transfer = envelope.data.get().trim();
    if !raw_transfer.starts_with('{') || !raw_transfer.ends_with('}') {
        return Err(invalid());
    }
    if raw_transfer.len() > MAX_SESSION_EXPORT_BYTES {
        return Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Session export exceeds size limit", "too_large"));
    }
    let transfer: ExportTransfer<'_> = serde_json::from_str(raw_transfer).map_err(|_| invalid())?;
    if transfer.info.id != expected_session_id || transfer.info.project_id != expected_project_id {
        return Err(error(Status::BAD_GATEWAY, "Session export did not match requested session"));
    }
    if transfer.info.location.workspace_id.as_ref().is_some_and(|v| !v.is_null()) {
        return Err(error(Status::BAD_GATEWAY, "Session export location mismatch"));
    }
    if transfer.info.location.directory.is_empty() {
        return Err(invalid());
    }
    // `sanitize=true` rewrites `info.location.directory` to a redacted path; scope for sanitized
    // exports is established strictly from the authoritative `/api/session/{id}` record. If
    // upstream ignores `sanitize=true` and returns the cleartext directory, fail closed rather
    // than returning an unredacted payload as sanitized.
    if sanitize {
        if reveals_cleartext_directory(&transfer.info.location.directory, expected_directory) {
            return Err(error(Status::BAD_GATEWAY, "Session export was not sanitized"));
        }
    } else if transfer.info.location.directory != expected_directory {
        return Err(error(Status::BAD_GATEWAY, "Session export location mismatch"));
    }
    if !transfer.messages.get().trim_start().starts_with('[') {
        return Err(invalid());
    }
    Ok(raw_transfer.as_bytes().to_vec())
}

pub(super) fn is_upstream_session_not_found(bytes: &[u8], expected_session_id: &str) -> bool {
    serde_json::from_slice::<Value>(bytes).ok().is_some_and(|v| {
        v.get("_tag").and_then(Value::as_str) == Some("SessionNotFoundError")
            && match v.get("sessionID") {
                None => true,
                Some(Value::String(id)) => id == expected_session_id,
                Some(_) => false,
            }
    })
}
