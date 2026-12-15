//! Upstream session-list response filtering, cursor wrapping, and error sanitization.
use std::{borrow::Cow, collections::HashSet, sync::Arc};

use axum::{
    Json,
    http::{HeaderMap, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::{Value, json, value::RawValue};

use super::{MAX_SESSION_LIST_BYTES, SessionListContinuation, SessionListFilter, continuations, foreign};
use crate::opencode::{
    Endpoint, PROXY_IDLE, proxy::wait_workspace_closed, read_bytes, scope::decode_cursor_token, upstream_error,
};
use crate::worktrees::SessionListBatchError;
use crate::{Error, Shared, Workspace, not_found};

fn decode_json_str(raw: &str) -> Option<Cow<'_, str>> {
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        let inner = &raw[1..raw.len() - 1];
        if !inner.as_bytes().contains(&b'\\') {
            return Some(Cow::Borrowed(inner));
        }
        return serde_json::from_str::<String>(raw).ok().map(Cow::Owned);
    }
    None
}

fn present_raw<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

fn present_any<'de, D>(d: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let _ = serde::de::IgnoredAny::deserialize(d)?;
    Ok(true)
}

#[derive(Deserialize)]
struct RawListEnvelope<'a> {
    #[serde(borrow, default, deserialize_with = "present_raw")]
    data: Option<&'a RawValue>,
    #[serde(borrow, default)]
    cursor: Option<&'a RawValue>,
    #[serde(rename = "_tag", borrow, default)]
    tag: Option<&'a RawValue>,
    #[serde(borrow, default)]
    message: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawRowHeader<'a> {
    #[serde(rename = "projectID", borrow, default)]
    project_id: Option<&'a RawValue>,
    #[serde(borrow, default)]
    location: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawRowLocation<'a> {
    #[serde(borrow, default)]
    directory: Option<&'a RawValue>,
    #[serde(rename = "workspaceID", default, deserialize_with = "present_any")]
    has_workspace_id: bool,
}

fn is_json_media_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.split(';').next().is_some_and(|m| m.trim_end().eq_ignore_ascii_case("application/json")))
}

fn invalid_list_response() -> Response {
    (
        Status::BAD_GATEWAY,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": "Invalid upstream session list response" })),
    )
        .into_response()
}

pub(in crate::opencode::proxy) async fn read_filtered_session_list(
    app: &Shared,
    id: &str,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &crate::auth_types::Principal,
    response: reqwest::Response,
    filter: SessionListFilter,
) -> Result<Response, Error> {
    let status = response.status();
    if !is_json_media_type(response.headers()) {
        drop(response);
        return Ok(invalid_list_response());
    }
    let body_res = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        res = tokio::time::timeout(PROXY_IDLE, read_bytes(response, MAX_SESSION_LIST_BYTES)) => res,
    };
    let Ok(Ok(body)) = body_res else {
        return Ok(invalid_list_response());
    };
    let Ok(text) = std::str::from_utf8(&body) else {
        return Ok(invalid_list_response());
    };
    let Ok(envelope) = serde_json::from_str::<RawListEnvelope<'_>>(text) else {
        return Ok(invalid_list_response());
    };
    if !status.is_success() {
        let tag = envelope.tag.and_then(|raw| decode_json_str(raw.get()));
        let has_message = envelope.message.is_some_and(|raw| decode_json_str(raw.get()).is_some());
        if has_message && envelope.data.is_none() {
            if status == Status::BAD_REQUEST && tag.as_deref() == Some("InvalidCursorError") {
                return Ok((
                    Status::BAD_REQUEST,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({ "_tag": "InvalidCursorError", "message": "Invalid session list cursor" })),
                )
                    .into_response());
            }
            if status == Status::UNAUTHORIZED && tag.as_deref() == Some("UnauthorizedError") {
                return Ok((
                    Status::UNAUTHORIZED,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({ "_tag": "UnauthorizedError", "message": "Unauthorized" })),
                )
                    .into_response());
            }
        }
        return Ok(invalid_list_response());
    }
    let (Some(data_raw), Some(cursor_raw)) = (envelope.data, envelope.cursor) else {
        return Ok(invalid_list_response());
    };
    let (Ok(rows), Ok(cursor_obj)) = (
        serde_json::from_str::<Vec<&RawValue>>(data_raw.get()),
        serde_json::from_str::<serde_json::Map<String, Value>>(cursor_raw.get()),
    ) else {
        return Ok(invalid_list_response());
    };
    for key in ["previous", "next"] {
        if let Some(value) = cursor_obj.get(key)
            && !value.is_null()
            && !value.as_str().is_some_and(|raw| decode_cursor_token(raw).is_ok())
        {
            return Ok(invalid_list_response());
        }
    }
    let mut candidates: Vec<(&RawValue, Cow<'_, str>)> = Vec::with_capacity(rows.len());
    let mut unique_dirs: Vec<String> = Vec::new();
    let mut seen_dirs: HashSet<String> = HashSet::new();
    for raw_item in rows {
        let Ok(header) = serde_json::from_str::<RawRowHeader<'_>>(raw_item.get()) else { continue };
        let Some(project_id) = header.project_id.and_then(|raw| decode_json_str(raw.get())) else {
            continue;
        };
        if project_id.as_ref() != filter.project_id.as_str() {
            continue;
        }
        let Some(loc_raw) = header.location else { continue };
        let Ok(loc) = serde_json::from_str::<RawRowLocation<'_>>(loc_raw.get()) else { continue };
        if loc.has_workspace_id {
            continue;
        }
        let Some(dir) = loc.directory.and_then(|raw| decode_json_str(raw.get())).filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        if filter.directory.as_deref().is_some_and(|expected| dir.as_ref() != expected) {
            continue;
        }
        if !seen_dirs.contains(dir.as_ref()) {
            let owned_dir = dir.as_ref().to_owned();
            seen_dirs.insert(owned_dir.clone());
            unique_dirs.push(owned_dir);
        }
        candidates.push((raw_item, dir));
    }
    let ownership = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        res = crate::worktrees::verify_session_list_batch(app, workspace, &filter.project_id, &unique_dirs) => res,
    };
    let ownership = match ownership {
        Ok(map) => map,
        Err(SessionListBatchError::ForeignProject) => return Err(foreign()),
        Err(SessionListBatchError::Upstream) => return Ok(invalid_list_response()),
    };
    let mut cursor = serde_json::Map::new();
    for key in ["previous", "next"] {
        match cursor_obj.get(key) {
            Some(Value::String(native_cursor)) => {
                let Some(handle) = continuations().issue(SessionListContinuation {
                    workspace_id: workspace.id,
                    native_cursor: native_cursor.clone(),
                    filter: filter.clone(),
                }) else {
                    return Ok(invalid_list_response());
                };
                cursor.insert(key.into(), Value::String(handle));
            }
            Some(Value::Null) => {
                cursor.insert(key.into(), Value::Null);
            }
            _ => {}
        }
    }
    app.workspace(id)?;
    principal.live()?;
    if !app.native.current(endpoint) {
        return Err(upstream_error());
    }
    let cursor_bytes = serde_json::to_vec(&cursor).map_err(|_| upstream_error())?;
    let mut out = Vec::with_capacity(body.len().min(MAX_SESSION_LIST_BYTES) + cursor_bytes.len() + 32);
    out.extend_from_slice(br#"{"data":["#);
    let mut first = true;
    for (raw_item, dir) in candidates {
        if ownership.get(dir.as_ref()).copied().unwrap_or(false) {
            if !first {
                out.push(b',');
            }
            first = false;
            out.extend_from_slice(raw_item.get().as_bytes());
        }
    }
    out.extend_from_slice(br#"],"cursor":"#);
    out.extend_from_slice(&cursor_bytes);
    out.push(b'}');
    Ok((
        status,
        [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")],
        out,
    )
        .into_response())
}
