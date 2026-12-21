//! Read-only on-demand session context usage projection.
//! Exposed via `GET /api/workspaces/{id}/sessions/{session}/context/usage` without
//! opening the generic native proxy allowlist or `/raw`.

mod parse;
#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path as Route, RawQuery, State},
    http::{HeaderValue, Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};

use parse::{coded_error, is_upstream_session_not_found, project_upstream};

use crate::{
    Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::{self, Endpoint},
    worktrees::{self, OwnedProof},
};

/// Leaves headroom under the client's 15 s `CONTROL_READ_BUDGET` so server timeouts
/// surface cleanly as `503` instead of racing into client transport timeouts.
const READ_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_UPSTREAM_BYTES: usize = 2 * 1024 * 1024;
const MAX_ERROR_BYTES: usize = 16 * 1024;

enum ReadBodyError {
    TooLarge,
    Transport,
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn valid_session_id(id: &str) -> bool {
    opencode::valid_id(id) && id.len() <= 512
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
    let unavailable = || error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable");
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

async fn read_native_body(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    response: reqwest::Response,
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>, Error> {
    let outcome =
        run_guarded(app, workspace, Some(endpoint), principal, deadline, read_body_bounded(response, limit)).await?;
    outcome.map_err(|err| match err {
        ReadBodyError::TooLarge => {
            coded_error(Status::PAYLOAD_TOO_LARGE, "Session context usage response exceeds size limit", "too_large")
        }
        ReadBodyError::Transport => error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"),
    })
}

async fn fetch_ordinary_session(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    session_id: &str,
    deadline: Instant,
) -> Result<Value, Error> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"));
    }
    let lookup = run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        opencode::session_record_with_timeout_at(app, endpoint, session_id, remaining),
    )
    .await?;
    match lookup {
        Ok(record) => Ok(record),
        Err((Status::NOT_FOUND, _)) => Err(error(Status::NOT_FOUND, "Session not found")),
        Err((Status::BAD_REQUEST, _)) => Err(error(Status::BAD_REQUEST, "Invalid session ID")),
        Err(_) => Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable")),
    }
}

fn ordinary_session_directory(session_id: &str, record: &Value) -> Result<String, Error> {
    let Some(dir) = record["location"]["directory"]
        .as_str()
        .filter(|s| !s.is_empty() && crate::fs_util::paths::workspace_absolute(s))
    else {
        return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
    };
    crate::opencode_wire::check_ordinary_session(session_id, dir, None, record)?;
    Ok(dir.to_owned())
}

async fn admit_session(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    principal: &Principal,
    session_id: &str,
    deadline: Instant,
) -> Result<(String, OwnedProof), Error> {
    let record = fetch_ordinary_session(app, workspace, endpoint, principal, session_id, deadline).await?;
    let directory = ordinary_session_directory(session_id, &record)?;
    let proof_res = run_guarded(
        app,
        workspace,
        Some(endpoint),
        principal,
        deadline,
        worktrees::owns_proof(app, workspace, &directory),
    )
    .await?;
    let proof = match proof_res {
        Ok(Some(proof)) => proof,
        Ok(None) => return Err(error(Status::FORBIDDEN, "Session does not belong to workspace")),
        Err(()) => return Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable")),
    };
    Ok((directory, proof))
}

async fn read_inner(
    app: Shared,
    wid: String,
    session_id: String,
    query: Option<String>,
    principal: Principal,
) -> Result<Response, Error> {
    principal.live()?;
    if query.as_deref().is_some_and(|q| !q.is_empty()) {
        return Err(error(Status::BAD_REQUEST, "Session context usage does not accept query parameters"));
    }
    if !valid_session_id(&session_id) {
        return Err(error(Status::BAD_REQUEST, "Invalid session ID"));
    }
    if session_id.starts_with("ses_cn_schedule_") {
        return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
    }

    let workspace = app.workspace(&wid)?;
    let deadline = Instant::now() + READ_TIMEOUT;
    let endpoint = run_guarded(&app, &workspace, None, &principal, deadline, app.native.acquire(deadline))
        .await?
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"))?;

    let (admitted_directory, proof) =
        admit_session(&app, &workspace, &endpoint, &principal, &session_id, deadline).await?;

    let mut url = endpoint
        .url
        .join(&format!("/api/experimental/session/{session_id}/context/usage"))
        .map_err(|_| error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"))?;
    url.query_pairs_mut().append_pair("topItems", "1").append_pair("includeText", "false");
    let request =
        app.native.client_for(&endpoint).request(Method::GET, url).basic_auth("opencode", Some(&endpoint.password));
    let response = match run_guarded(
        &app,
        &workspace,
        Some(&endpoint),
        &principal,
        deadline,
        opencode::send_idempotent_with_retry(request),
    )
    .await?
    {
        Ok(resp) => resp,
        Err(err) => {
            app.native.handle_transport_error(&endpoint, &err);
            return Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"));
        }
    };

    let status = response.status();
    if status == Status::NOT_FOUND {
        let err_bytes = match run_guarded(
            &app,
            &workspace,
            Some(&endpoint),
            &principal,
            deadline,
            read_body_bounded(response, MAX_ERROR_BYTES),
        )
        .await?
        {
            Ok(bytes) => bytes,
            Err(ReadBodyError::TooLarge) => Vec::new(),
            Err(ReadBodyError::Transport) => {
                return Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"));
            }
        };
        if is_upstream_session_not_found(&err_bytes) {
            return Err(error(Status::NOT_FOUND, "Session not found"));
        }
        return Err(coded_error(
            Status::NOT_IMPLEMENTED,
            "Session context usage is not supported by this OpenCode runtime",
            "unsupported",
        ));
    }
    if matches!(status, Status::METHOD_NOT_ALLOWED | Status::NOT_IMPLEMENTED) {
        return Err(coded_error(
            Status::NOT_IMPLEMENTED,
            "Session context usage is not supported by this OpenCode runtime",
            "unsupported",
        ));
    }
    if !status.is_success() {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"));
    }

    let bytes =
        read_native_body(&app, &workspace, &endpoint, &principal, response, MAX_UPSTREAM_BYTES, deadline).await?;
    let projected = project_upstream(&bytes, &session_id)?;

    // Post-I/O TOCTOU revalidation: principal, endpoint, workspace record, ordinary session
    // placement, and live directory ownership proof.
    principal.live()?;
    if !app.native.current(&endpoint) {
        return Err(error(Status::SERVICE_UNAVAILABLE, "Session context usage unavailable"));
    }
    if !app.workspace(&wid).is_ok_and(|current| {
        current.id == workspace.id
            && current.path == workspace.path
            && current.created_at == workspace.created_at
            && current.location == workspace.location
    }) {
        return Err(crate::not_found());
    }
    let fresh = fetch_ordinary_session(&app, &workspace, &endpoint, &principal, &session_id, deadline).await?;
    crate::opencode_wire::check_ordinary_session(&session_id, &admitted_directory, None, &fresh)?;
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
        return Err(error(Status::FORBIDDEN, "Session does not belong to workspace"));
    }

    Ok(Json(projected).into_response())
}

/// `GET /api/workspaces/{id}/sessions/{session}/context/usage`
pub async fn read(
    State(app): State<Shared>,
    Route((wid, session_id)): Route<(String, String)>,
    RawQuery(query): RawQuery,
    Extension(principal): Extension<Principal>,
) -> Response {
    no_store(read_inner(app, wid, session_id, query, principal).await.into_response())
}
