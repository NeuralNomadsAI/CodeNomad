//! Session JSON import (`POST /api/workspaces/{id}/sessions/import`): the file the export
//! writes, opened in the project's folder with the rules a new conversation takes there.
//! `prepare` decides what the file may say. OpenCode never overwrites, and nothing retries.

mod prepare;
#[cfg(test)]
mod tests;

use std::{sync::Arc, time::Duration};

use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use super::{
    export::{coded_error, ordinary_session_scope},
    permission_mode,
    pruning::location_project,
};
use crate::{
    Error, Shared, Workspace,
    auth::Principal,
    error,
    opencode::{self, Endpoint},
    worktrees,
};

const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);
/// A parsed file takes several times its 32 MiB: only this many are worked on at once.
static SLOTS: Semaphore = Semaphore::const_new(2);

fn unavailable() -> Error {
    error(Status::SERVICE_UNAVAILABLE, "Session import unavailable")
}

fn unsupported() -> Error {
    coded_error(Status::NOT_IMPLEMENTED, "Session import is not supported by this OpenCode runtime", "unsupported")
}

/// `None` when no conversation has this ID, else whether this project may open it.
async fn present(app: &Shared, workspace: &Workspace, endpoint: &Endpoint, id: &str) -> Result<Option<bool>, Error> {
    let record = match opencode::session_record_with_timeout_at(app, endpoint, id, READ_TIMEOUT).await {
        Ok(record) => record,
        Err((Status::NOT_FOUND, _)) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    Ok(Some(match ordinary_session_scope(id, &record) {
        Ok((directory, _)) => matches!(worktrees::conversation_proof(app, workspace, &directory).await, Ok(Some(_))),
        Err(_) => false,
    }))
}

fn exists(id: &str, openable: bool) -> Error {
    (
        Status::CONFLICT,
        Json(
            json!({ "error": "Conversation already present", "code": "exists", "sessionID": id, "openable": openable }),
        ),
    )
}

async fn import_inner(app: Shared, wid: String, principal: Principal, body: Bytes) -> Result<Response, Error> {
    principal.live()?;
    let workspace = app.workspace(&wid)?;
    let endpoint = app.native.acquire(tokio::time::Instant::now() + READ_TIMEOUT).await.map_err(|_| unavailable())?;
    if !app.native.capabilities().session_import {
        return Err(unsupported());
    }
    let directory = workspace.location["directory"].as_str().ok_or_else(unavailable)?.to_owned();
    if !Box::pin(worktrees::exact_root_supported(&app, &workspace)).await? {
        return Err(unavailable());
    }
    let slot = SLOTS.acquire().await.map_err(|_| unavailable())?;
    let conversation = prepare::read(&body)?;
    drop(body);
    if let Some(openable) = present(&app, &workspace, &endpoint, &conversation.id).await? {
        return Err(exists(&conversation.id, openable));
    }
    let permissions = permission_mode::new_root(&app, &endpoint, &directory, true).await?;
    let project = location_project(&app, &endpoint, &directory, READ_TIMEOUT).await.map_err(|_| unavailable())?;
    principal.live()?;
    // Finishes even when the caller leaves: a supervised conversation must get its record.
    tokio::spawn(async move {
        let _slot = slot;
        let id = conversation.id.clone();
        let payload = conversation.request(&project, &directory, permissions.as_ref());
        write(&app, &workspace, &endpoint, &id, &payload).await?;
        // The conversation exists with these rules; only CodeNomad's note that it added them can
        // still fail, which is what a later switch to Autonomous needs.
        let recorded = match permissions {
            Some(block) => {
                let authority = || app.workspace_current(&workspace);
                permission_mode::confirm_root(&app, &endpoint, &directory, &project, &id, &block, false, authority)
                    .await
                    .is_ok()
            }
            None => true,
        };
        Ok::<Response, Error>((Status::CREATED, Json(json!({ "sessionID": id, "recorded": recorded }))).into_response())
    })
    .await
    .map_err(|_| unavailable())?
}

async fn write(
    app: &Shared,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    id: &str,
    payload: &Value,
) -> Result<(), Error> {
    if !app.native.current(endpoint) || !app.workspace_current(workspace) {
        return Err(unavailable());
    }
    let url = endpoint.url.join("/api/experimental/session/import").map_err(|_| unavailable())?;
    let response = app
        .native
        .client_for(endpoint)
        .request(Method::POST, url)
        .basic_auth("opencode", Some(&endpoint.password))
        .json(payload)
        .timeout(WRITE_TIMEOUT)
        .send()
        .await
        .map_err(|err| {
            app.native.handle_transport_error(endpoint, &err);
            unavailable()
        })?;
    match response.status() {
        status if status.is_success() => Ok(()),
        // Either the conversation appeared meanwhile, or another one holds some of its messages.
        Status::CONFLICT => Err(match present(app, workspace, endpoint, id).await? {
            Some(openable) => exists(id, openable),
            None => coded_error(Status::CONFLICT, "Messages already belong to another conversation", "conflict"),
        }),
        Status::BAD_REQUEST => Err(coded_error(Status::BAD_REQUEST, "Not an exported conversation", "invalid")),
        Status::PAYLOAD_TOO_LARGE => {
            Err(coded_error(Status::PAYLOAD_TOO_LARGE, "Session import exceeds size limit", "too_large"))
        }
        Status::NOT_FOUND | Status::METHOD_NOT_ALLOWED | Status::NOT_IMPLEMENTED => Err(unsupported()),
        _ => Err(unavailable()),
    }
}

/// `POST /api/workspaces/{id}/sessions/import`, the exported file as the body.
pub async fn import(
    State(app): State<Shared>,
    Route(wid): Route<String>,
    Extension(principal): Extension<Principal>,
    body: Bytes,
) -> Response {
    import_inner(app, wid, principal, body).await.into_response()
}
