//! Upstream session-list response filtering, cursor wrapping, and error sanitization.
use std::{collections::HashMap, sync::Arc};

use axum::{
    Json,
    http::{HeaderMap, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};

use super::{MAX_SESSION_LIST_BYTES, SessionListContinuation, SessionListFilter, continuations, foreign};
use crate::opencode::{
    Endpoint, PROXY_IDLE, proxy::wait_workspace_closed, read_json, scope::decode_cursor_token, upstream_error,
};
use crate::{Error, Shared, Workspace, not_found};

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
    let payload_res = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
        _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
        res = tokio::time::timeout(PROXY_IDLE, read_json(response, MAX_SESSION_LIST_BYTES)) => res,
    };
    let Ok(Ok(payload)) = payload_res else {
        return Ok(invalid_list_response());
    };
    let Some(obj) = payload.as_object() else {
        return Ok(invalid_list_response());
    };
    if !status.is_success() {
        let tag = obj.get("_tag").and_then(Value::as_str);
        if obj.get("message").and_then(Value::as_str).is_some() && !obj.contains_key("data") {
            if status == Status::BAD_REQUEST && tag == Some("InvalidCursorError") {
                return Ok((
                    Status::BAD_REQUEST,
                    [(header::CACHE_CONTROL, "no-store")],
                    Json(json!({ "_tag": "InvalidCursorError", "message": "Invalid session list cursor" })),
                )
                    .into_response());
            }
            if status == Status::UNAUTHORIZED && tag == Some("UnauthorizedError") {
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
    let (Some(rows), Some(cursor_obj)) =
        (obj.get("data").and_then(Value::as_array), obj.get("cursor").and_then(Value::as_object))
    else {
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
    if filter.project_id != "global" && !crate::worktrees::native_project(app, workspace, &filter.project_id).await? {
        return Err(foreign());
    }
    let mut ownership: HashMap<String, bool> = HashMap::new();
    let mut data: Vec<Value> = Vec::with_capacity(rows.len());
    for item in rows {
        let Some(row) = item.as_object() else { continue };
        if row.get("projectID").and_then(Value::as_str) != Some(filter.project_id.as_str()) {
            continue;
        }
        let Some(loc) = row.get("location").and_then(Value::as_object) else { continue };
        if loc.contains_key("workspaceID") {
            continue;
        }
        let Some(dir) = loc.get("directory").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        if filter.directory.as_deref().is_some_and(|expected| dir != expected) {
            continue;
        }
        let owned = if let Some(&cached) = ownership.get(dir) {
            cached
        } else {
            let check = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
                _ = app.native.wait_retired(endpoint) => return Err(upstream_error()),
                _ = wait_workspace_closed(app, id, workspace) => return Err(not_found()),
                res = crate::worktrees::owns_checked(app, workspace, dir) => res,
            };
            let Ok(owned) = check else {
                return Ok(invalid_list_response());
            };
            ownership.insert(dir.to_owned(), owned);
            owned
        };
        if owned {
            data.push(item.clone());
        }
    }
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
    Ok((status, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "data": data, "cursor": cursor }))).into_response())
}
