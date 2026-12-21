//! Read-only saved ("allow always") permission rules for an owned workspace location.
//! Exposed via `GET /api/workspaces/{id}/permission/saved[?directory=...]` without
//! opening the generic native proxy allowlist.

#[cfg(test)]
mod tests;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    Extension, Json,
    extract::{Path as Route, RawQuery, State},
    http::{HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{
    App, Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::Endpoint,
    worktrees::{self, OwnedProof},
};

const READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LOCATION_BYTES: usize = 128 * 1024;
const MAX_UPSTREAM_BYTES: usize = 2 * 1024 * 1024;
const MAX_SAVED_PERMISSIONS: usize = 2_000;
const MAX_DIRECTORY_CHARS: usize = 4_096;
const MAX_ID_CHARS: usize = 256;
const MAX_ACTION_CHARS: usize = 512;
const MAX_RESOURCE_CHARS: usize = 4_096;
const MAX_SAFE_INTEGER_MS: f64 = 9_007_199_254_740_991.0;

/// Policy gate for a literal `"global"` project ID.
/// Ordinary non-VCS folders receive a per-directory `project.id` (`directoryID`) in OpenCode
/// (`v2.4.2..v2.6.6`) and are admitted normally; only a literal `"global"` scope is refused
/// explicitly (never simulating an empty list).
const ALLOW_GLOBAL_SCOPE: bool = false;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedPermissionItem {
    id: String,
    action: String,
    resource: String,
    created_ms: u64,
    updated_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedPermissionsPayload {
    project_id: String,
    items: Vec<SavedPermissionItem>,
}

struct AdmittedLocation {
    directory: String,
    canonical: PathBuf,
    expected_project: Option<String>,
    proof: OwnedProof,
}

enum ReadBodyError {
    TooLarge,
    Transport,
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn coded_error(status: Status, message: &str, code: &str) -> Error {
    (status, Json(json!({ "error": message, "code": code })))
}

fn parse_query(raw: Option<&str>) -> Result<Option<String>, Error> {
    let Some(raw) = raw.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let pairs: Vec<(String, String)> =
        url::form_urlencoded::parse(raw.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    for (key, _) in &pairs {
        if matches!(
            key.as_str(),
            "projectID" | "project" | "workspace" | "workspaceID" | "location[workspace]" | "location[workspaceID]"
        ) {
            return Err(error(Status::FORBIDDEN, "Saved permissions cannot override workspace project scope"));
        }
    }
    let mut directory: Option<String> = None;
    for (key, value) in pairs {
        if key != "directory" {
            return Err(error(Status::BAD_REQUEST, "Invalid saved permissions query"));
        }
        if value.is_empty()
            || value.contains('\0')
            || value.chars().count() > MAX_DIRECTORY_CHARS
            || directory.replace(value).is_some()
        {
            return Err(error(Status::BAD_REQUEST, "Invalid saved permissions directory"));
        }
    }
    Ok(directory)
}

async fn admit_directory(
    app: &App,
    workspace: &Workspace,
    opened: &str,
    requested: Option<&str>,
) -> Result<AdmittedLocation, Error> {
    let target = match requested {
        None => opened,
        Some(dir) => {
            if !crate::fs_util::paths::workspace_absolute(dir) {
                return Err(error(Status::BAD_REQUEST, "Invalid saved permissions directory"));
            }
            if crate::bench::checked_fixture_path(Path::new(dir)).is_err() {
                return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
            }
            dir
        }
    };
    let proof = match worktrees::owns_proof(app, workspace, target).await {
        Ok(Some(proof)) => proof,
        Ok(None) => return Err(error(Status::FORBIDDEN, "Location does not belong to workspace")),
        Err(()) => return Err(error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable")),
    };
    let (directory, canonical, expected_project) = match &proof {
        OwnedProof::Root { directory, path, .. } => (directory.clone(), path.clone(), None),
        OwnedProof::Linked { tree, project, .. } => (tree.service.clone(), tree.path.clone(), Some(project.clone())),
    };
    Ok(AdmittedLocation { directory, canonical, expected_project, proof })
}

async fn read_body_bounded(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, ReadBodyError> {
    if response.content_length().is_some_and(|len| len > limit as u64) {
        return Err(ReadBodyError::TooLarge);
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ReadBodyError::Transport)? {
        if chunk.len() > limit.saturating_sub(out.len()) {
            return Err(ReadBodyError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

async fn send_native(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    request: reqwest::RequestBuilder,
    deadline: Instant,
) -> Result<reqwest::Response, Error> {
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => Err(error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable")),
        _ = app.wait_workspace_closed(workspace) => Err(crate::not_found()),
        res = timeout_at(deadline, request.send()) => {
            res.map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?
                .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))
        }
    }
}

async fn read_native_body(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    response: reqwest::Response,
    limit: usize,
    deadline: Instant,
    too_large_as_payload: bool,
) -> Result<Vec<u8>, Error> {
    let outcome = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.native.wait_retired(endpoint) => return Err(error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable")),
        _ = app.wait_workspace_closed(workspace) => return Err(crate::not_found()),
        res = timeout_at(deadline, read_body_bounded(response, limit)) => {
            res.map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?
        }
    };
    outcome.map_err(|err| match err {
        ReadBodyError::TooLarge if too_large_as_payload => {
            coded_error(Status::PAYLOAD_TOO_LARGE, "Saved permissions response exceeds size limit", "too_large")
        }
        ReadBodyError::TooLarge => error(Status::BAD_GATEWAY, "Invalid saved permissions location response"),
        ReadBodyError::Transport => error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"),
    })
}

fn valid_non_empty_text(value: Option<&Value>, max_chars: usize, reject_newlines: bool) -> Option<String> {
    let text = value.and_then(Value::as_str)?;
    if text.is_empty() || text.contains('\0') || text.chars().count() > max_chars {
        return None;
    }
    if reject_newlines && text.chars().any(char::is_control) {
        return None;
    }
    Some(text.to_owned())
}

fn parse_epoch_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    let f = value.as_f64()?;
    if f.is_finite() && f >= 0.0 && f <= MAX_SAFE_INTEGER_MS && f.fract() == 0.0 {
        return Some(f as u64);
    }
    None
}

async fn resolve_location_project(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    admitted: &AdmittedLocation,
    deadline: Instant,
) -> Result<String, Error> {
    let mut url = endpoint
        .url
        .join("/api/location")
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?;
    url.query_pairs_mut().append_pair("location[directory]", &admitted.directory);
    let request =
        app.native.client_for(endpoint).request(Method::GET, url).basic_auth("opencode", Some(&endpoint.password));
    let response = send_native(app, workspace, endpoint, principal, request, deadline).await?;
    if !response.status().is_success() {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Saved permissions location unavailable"));
    }
    let bytes =
        read_native_body(app, workspace, endpoint, principal, response, MAX_LOCATION_BYTES, deadline, false).await?;
    let body: Value = serde_json::from_slice(&bytes)
        .map_err(|_| error(Status::BAD_GATEWAY, "Invalid saved permissions location response"))?;
    if !body.is_object() {
        return Err(error(Status::BAD_GATEWAY, "Invalid saved permissions location response"));
    }
    if body.get("workspaceID").is_some_and(|v| !v.is_null()) {
        return Err(error(Status::BAD_GATEWAY, "Saved permissions location workspace mismatch"));
    }
    let returned_dir = body["directory"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error(Status::BAD_GATEWAY, "Invalid saved permissions location response"))?
        .to_owned();
    let scope = app.scope.clone();
    let ws_path = workspace.path.clone();
    let expected_canonical = admitted.canonical.clone();
    let dir_matches = tokio::task::spawn_blocking(move || {
        let normalized = crate::fs_util::paths::normalize_git_output(&returned_dir);
        if !crate::fs_util::paths::admits_for(&scope, &ws_path, normalized.as_ref()) {
            return false;
        }
        crate::bench::checked_fixture_path(Path::new(normalized.as_ref()))
            .and_then(crate::fs_util::paths::canonicalize)
            .ok()
            .as_ref()
            == Some(&expected_canonical)
    })
    .await
    .unwrap_or(false);
    if !dir_matches {
        return Err(error(Status::BAD_GATEWAY, "Saved permissions location directory mismatch"));
    }
    let Some(project_id) =
        valid_non_empty_text(body.pointer("/project/id"), MAX_ID_CHARS, true).filter(|id| !id.trim().is_empty())
    else {
        return Err(error(Status::BAD_GATEWAY, "Saved permissions location project unavailable"));
    };
    if let Some(expected) = admitted.expected_project.as_deref()
        && project_id != expected
    {
        return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
    }
    if project_id == "global" && !ALLOW_GLOBAL_SCOPE {
        return Err(coded_error(
            Status::FORBIDDEN,
            "Saved permissions are not available for shared global scope",
            "global_scope_not_allowed",
        ));
    }
    Ok(project_id)
}

fn decode_upstream_rows(bytes: &[u8], expected_project_id: &str) -> Result<Vec<SavedPermissionItem>, Error> {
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

async fn list_inner(app: Shared, id: String, query: Option<String>, principal: Principal) -> Result<Response, Error> {
    principal.live()?;
    let requested_dir = parse_query(query.as_deref())?;
    let workspace = app.workspace(&id)?;
    let opened = workspace.location["directory"]
        .as_str()
        .filter(|s| !s.is_empty() && crate::fs_util::paths::workspace_absolute(s))
        .ok_or_else(|| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?
        .to_owned();

    let admitted = admit_directory(&app, &workspace, &opened, requested_dir.as_deref()).await?;
    let deadline = Instant::now() + READ_TIMEOUT;

    let endpoint = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth_types::unauthorized()),
        _ = app.wait_workspace_closed(&workspace) => return Err(crate::not_found()),
        res = app.native.acquire(deadline) => {
            res.map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?
        }
    };

    let project_id = resolve_location_project(&app, &workspace, &endpoint, &principal, &admitted, deadline).await?;

    let mut url = endpoint
        .url
        .join("/api/permission/saved")
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?;
    url.query_pairs_mut().append_pair("location[directory]", &admitted.directory).append_pair("projectID", &project_id);
    let request =
        app.native.client_for(&endpoint).request(Method::GET, url).basic_auth("opencode", Some(&endpoint.password));
    let response = send_native(&app, &workspace, &endpoint, &principal, request, deadline).await?;
    let status = response.status();
    if matches!(status, Status::NOT_FOUND | Status::METHOD_NOT_ALLOWED | Status::NOT_IMPLEMENTED) {
        return Err(coded_error(
            Status::NOT_IMPLEMENTED,
            "Saved permissions are not supported by this OpenCode runtime",
            "unsupported",
        ));
    }
    if !status.is_success() {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"));
    }
    let bytes =
        read_native_body(&app, &workspace, &endpoint, &principal, response, MAX_UPSTREAM_BYTES, deadline, true).await?;
    let items = decode_upstream_rows(&bytes, &project_id)?;

    // Post-I/O TOCTOU revalidation: principal, endpoint, workspace record, and live directory proof.
    principal.live()?;
    if !app.native.current(&endpoint) {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"));
    }
    if !app.workspace(&id).is_ok_and(|current| {
        current.id == workspace.id
            && current.path == workspace.path
            && current.created_at == workspace.created_at
            && current.location["directory"] == opened.as_str()
    }) {
        return Err(crate::not_found());
    }
    let proof = admitted.proof;
    let app_check = app.clone();
    let still_live = tokio::task::spawn_blocking(move || proof.live(&app_check)).await.unwrap_or(false);
    if !still_live {
        return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
    }

    Ok(Json(SavedPermissionsPayload { project_id, items }).into_response())
}

/// `GET /api/workspaces/{id}/permission/saved[?directory=…]`
pub async fn list(
    State(app): State<Shared>,
    Route(id): Route<String>,
    RawQuery(query): RawQuery,
    Extension(principal): Extension<Principal>,
) -> Response {
    no_store(list_inner(app, id, query, principal).await.into_response())
}
