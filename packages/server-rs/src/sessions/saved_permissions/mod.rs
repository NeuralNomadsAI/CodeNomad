//! Read-only saved ("allow always") permission rules for an owned workspace location.
//! Exposed via `GET /api/workspaces/{id}/permission/saved[?directory=...]` without
//! opening the generic native proxy allowlist.

mod parse;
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
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use parse::{
    MAX_ID_CHARS, SavedPermissionsPayload, coded_error, decode_upstream_rows, parse_query, valid_non_empty_text,
};

use crate::{
    Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::Endpoint,
    worktrees::{self, OwnedProof},
};

/// Leaves headroom under the client's 15 s `CONTROL_READ_BUDGET` so server timeouts
/// surface cleanly as `503` instead of racing into client transport timeouts.
const READ_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_LOCATION_BYTES: usize = 128 * 1024;
const MAX_UPSTREAM_BYTES: usize = 2 * 1024 * 1024;

/// Policy gate for a literal `"global"` project ID.
/// Ordinary non-VCS folders receive a per-directory `project.id` (`directoryID`) in OpenCode
/// (`v2.4.2..v2.6.6`) and are admitted normally; only a literal `"global"` scope is refused
/// explicitly (never simulating an empty list).
const ALLOW_GLOBAL_SCOPE: bool = false;

struct AdmittedLocation {
    directory: String,
    canonical: PathBuf,
    expected_project: Option<String>,
    proof: OwnedProof,
}

struct ResolvedProject {
    id: String,
    /// When `project.directory` or `project.canonical` differs from `admitted.canonical`
    /// (e.g., linked worktree or repo subfolder), store both canonical paths so post-I/O
    /// TOCTOU revalidation re-checks shared Git common directory ownership.
    shared_git_paths: Option<(PathBuf, PathBuf)>,
}

enum ReadBodyError {
    TooLarge,
    Transport,
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn run_guarded<T, F>(
    app: &Shared,
    workspace: &Workspace,
    endpoint: Option<&Arc<Endpoint>>,
    principal: &Principal,
    deadline: Instant,
    fut: F,
) -> Result<T, Error>
where
    F: std::future::Future<Output = T>,
{
    let unavailable = || error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable");
    if let Some(endpoint) = endpoint {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => Err(crate::auth_types::unauthorized()),
            _ = app.native.wait_retired(endpoint) => Err(unavailable()),
            _ = app.wait_workspace_closed(workspace) => Err(crate::not_found()),
            res = timeout_at(deadline, fut) => res.map_err(|_| unavailable()),
        }
    } else {
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => Err(crate::auth_types::unauthorized()),
            _ = app.wait_workspace_closed(workspace) => Err(crate::not_found()),
            res = timeout_at(deadline, fut) => res.map_err(|_| unavailable()),
        }
    }
}

async fn admit_directory(
    app: &Shared,
    workspace: &Workspace,
    principal: &Principal,
    opened: &str,
    requested: Option<&str>,
    deadline: Instant,
) -> Result<AdmittedLocation, Error> {
    let target = match requested {
        None => opened,
        Some(dir) => {
            if !crate::fs_util::paths::workspace_absolute(dir) {
                return Err(error(Status::BAD_REQUEST, "Invalid saved permissions directory"));
            }
            let dir_owned = dir.to_owned();
            let fixture_ok = run_guarded(
                app,
                workspace,
                None,
                principal,
                deadline,
                tokio::task::spawn_blocking(move || crate::bench::checked_fixture_path(Path::new(&dir_owned)).is_ok()),
            )
            .await?
            .unwrap_or(false);
            if !fixture_ok {
                return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
            }
            dir
        }
    };
    let proof_res =
        run_guarded(app, workspace, None, principal, deadline, worktrees::owns_proof(app, workspace, target)).await?;
    let proof = match proof_res {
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
    run_guarded(app, workspace, Some(endpoint), principal, deadline, request.send())
        .await?
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))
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
    let outcome =
        run_guarded(app, workspace, Some(endpoint), principal, deadline, read_body_bounded(response, limit)).await?;
    outcome.map_err(|err| match err {
        ReadBodyError::TooLarge if too_large_as_payload => {
            coded_error(Status::PAYLOAD_TOO_LARGE, "Saved permissions response exceeds size limit", "too_large")
        }
        ReadBodyError::TooLarge => error(Status::BAD_GATEWAY, "Invalid saved permissions location response"),
        ReadBodyError::Transport => error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"),
    })
}

fn canonicalize_scoped_path(scope: &Path, ws_path: &Path, raw: &str) -> Option<PathBuf> {
    let normalized = crate::fs_util::paths::normalize_git_output(raw);
    if !crate::fs_util::paths::admits_scoped_for(scope, ws_path, normalized.as_ref()) {
        return None;
    }
    let canonical = crate::bench::checked_fixture_path(Path::new(normalized.as_ref()))
        .and_then(crate::fs_util::paths::canonicalize)
        .ok()?;
    if !scope.as_os_str().is_empty() && !canonical.starts_with(scope) {
        return None;
    }
    Some(canonical)
}

async fn resolve_location_project(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    admitted: &AdmittedLocation,
    deadline: Instant,
) -> Result<ResolvedProject, Error> {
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
    let invalid_loc = || error(Status::BAD_GATEWAY, "Invalid saved permissions location response");
    let returned_dir = body["directory"].as_str().filter(|s| !s.is_empty()).ok_or_else(invalid_loc)?.to_owned();
    let project_dir_raw = body
        .pointer("/project/directory")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid_loc)?
        .to_owned();
    let project_canon_raw = body
        .pointer("/project/canonical")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(invalid_loc)?
        .to_owned();

    let scope = app.scope.clone();
    let ws_path = workspace.path.clone();
    let (dir_canon, project_dir, project_canon) = run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        tokio::task::spawn_blocking(move || {
            (
                canonicalize_scoped_path(&scope, &ws_path, &returned_dir),
                canonicalize_scoped_path(&scope, &ws_path, &project_dir_raw),
                canonicalize_scoped_path(&scope, &ws_path, &project_canon_raw),
            )
        }),
    )
    .await?
    .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?;

    if dir_canon.as_ref() != Some(&admitted.canonical) {
        return Err(error(Status::BAD_GATEWAY, "Saved permissions location directory mismatch"));
    }
    let (Some(project_dir), Some(project_canon)) = (project_dir, project_canon) else {
        return Err(error(Status::BAD_GATEWAY, "Saved permissions location project mismatch"));
    };

    let shared_git_paths = if project_dir == admitted.canonical && project_canon == admitted.canonical {
        None
    } else {
        if !admitted.canonical.starts_with(&project_dir) {
            return Err(error(Status::BAD_GATEWAY, "Saved permissions location project mismatch"));
        }
        let dir_shared = run_guarded(
            app,
            workspace,
            Some(endpoint),
            principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&admitted.canonical, &project_dir),
        )
        .await?;
        let canon_shared = run_guarded(
            app,
            workspace,
            Some(endpoint),
            principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&admitted.canonical, &project_canon),
        )
        .await?;
        if dir_shared != Ok(true) || canon_shared != Ok(true) {
            return Err(error(Status::BAD_GATEWAY, "Saved permissions location project mismatch"));
        }
        Some((project_dir, project_canon))
    };

    let Some(project_id) =
        valid_non_empty_text(body.pointer("/project/id"), MAX_ID_CHARS, true).filter(|id| id == id.trim())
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
    Ok(ResolvedProject { id: project_id, shared_git_paths })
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

    let deadline = Instant::now() + READ_TIMEOUT;
    let admitted = admit_directory(&app, &workspace, &principal, &opened, requested_dir.as_deref(), deadline).await?;

    let endpoint = run_guarded(&app, &workspace, None, &principal, deadline, app.native.acquire(deadline))
        .await?
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?;

    let resolved = resolve_location_project(&app, &workspace, &endpoint, &principal, &admitted, deadline).await?;

    let mut url = endpoint
        .url
        .join("/api/permission/saved")
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Saved permissions unavailable"))?;
    url.query_pairs_mut()
        .append_pair("location[directory]", &admitted.directory)
        .append_pair("projectID", &resolved.id);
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
    let items = decode_upstream_rows(&bytes, &resolved.id)?;

    // Post-I/O TOCTOU revalidation: principal, endpoint, workspace record, live directory
    // proof, and any shared Git checkout ancestry established for this project.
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
    let canonical = admitted.canonical;
    let proof = admitted.proof;
    let app_check = app.clone();
    let still_live = run_guarded(
        &app,
        &workspace,
        Some(&endpoint),
        &principal,
        deadline,
        tokio::task::spawn_blocking(move || proof.live(&app_check)),
    )
    .await?
    .unwrap_or(false);
    if !still_live {
        return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
    }
    if let Some((project_dir, project_canon)) = resolved.shared_git_paths {
        let dir_shared = run_guarded(
            &app,
            &workspace,
            Some(&endpoint),
            &principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&canonical, &project_dir),
        )
        .await?;
        let canon_shared = run_guarded(
            &app,
            &workspace,
            Some(&endpoint),
            &principal,
            deadline,
            worktrees::ownership::shares_common_directory_strict(&canonical, &project_canon),
        )
        .await?;
        if dir_shared != Ok(true) || canon_shared != Ok(true) {
            return Err(error(Status::FORBIDDEN, "Location does not belong to workspace"));
        }
    }

    Ok(Json(SavedPermissionsPayload { project_id: resolved.id, items }).into_response())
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
