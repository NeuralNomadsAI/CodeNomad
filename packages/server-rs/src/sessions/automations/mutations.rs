//! Mutation routes for session-scoped automations (pause, resume, run, delete, delete done).

use std::{collections::HashMap, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::{Shared, auth::Principal};

use super::{
    ownership::{
        OwnedSession, ResolveOutcome, RevalidateOutcome, is_current, owned_location, resolve_owned_session,
        revalidate_owned_session, same_directory,
    },
    projection::{Projected, project_automation, valid_automation_id, valid_session_id},
    upstream::{automation_request, no_store, upstream_error_message},
};

const MUTATION_TIMEOUT: Duration = Duration::from_secs(10);
const RUN_TIMEOUT: Duration = Duration::from_secs(30);
const BULK_DELETE_TIMEOUT: Duration = Duration::from_secs(30);
const BULK_DELETE_CONCURRENCY: usize = 8;

#[derive(Clone, Copy)]
enum Action {
    Pause,
    Resume,
    Run,
    Delete,
}

/// An automation proven to belong to a conversation the workspace owns.
pub(super) struct Admitted {
    pub(super) owned: OwnedSession,
    pub(super) current: Projected,
    /// OpenCode's own record, whole.
    pub(super) record: Value,
}

fn project_target(body: &Value, automation_id: &str) -> Option<Projected> {
    let data = &body["data"];
    if data["id"] != automation_id {
        return None;
    }
    project_automation(data)
}

/// The checks every change of one automation passes before anything is written.
pub(super) async fn admit(
    app: &Shared,
    wid: &str,
    session_id: &str,
    automation_id: &str,
    deadline: Instant,
) -> Result<Admitted, Response> {
    if !valid_session_id(session_id) || !valid_automation_id(automation_id) {
        return Err(no_store(
            (Status::BAD_REQUEST, Json(json!({ "status": "error", "error": "Invalid automation request" })))
                .into_response(),
        ));
    }
    let owned = match resolve_owned_session(app, wid, session_id, deadline).await {
        ResolveOutcome::Ok(owned) => owned,
        ResolveOutcome::NotFound => {
            return Err(no_store(
                (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Session not found" }))).into_response(),
            ));
        }
        ResolveOutcome::Forbidden => {
            return Err(no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            ));
        }
        ResolveOutcome::Unavailable => {
            return Err(no_store(
                (
                    Status::SERVICE_UNAVAILABLE,
                    Json(json!({ "status": "error", "error": "OpenCode service unavailable" })),
                )
                    .into_response(),
            ));
        }
    };

    let inspect_path = format!("/api/experimental/automation/{automation_id}");
    let Ok((inspect_status, inspect_body)) =
        automation_request(app, &owned.endpoint, Method::GET, &inspect_path, &owned.directory, &[], deadline).await
    else {
        return Err(no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not inspect the automation" })))
                .into_response(),
        ));
    };
    if inspect_status == Status::NOT_FOUND {
        return Err(no_store(
            (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Automation not found" }))).into_response(),
        ));
    }
    if !inspect_status.is_success() {
        let upstream = upstream_error_message(inspect_body.as_ref());
        let payload = if let Some(msg) = upstream {
            json!({ "status": "error", "error": msg, "upstream": true })
        } else {
            json!({ "status": "error", "error": "Could not inspect the automation" })
        };
        return Err(no_store((Status::BAD_GATEWAY, Json(payload)).into_response()));
    }
    let Some(current) = inspect_body.as_ref().and_then(|body| project_target(body, automation_id)) else {
        return Err(no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Automation response was invalid" })))
                .into_response(),
        ));
    };
    let dir_owned = same_directory(&current.directory, &owned.directory)
        || timeout_at(deadline, owned_location(app, &owned.workspace, &current.directory)).await.unwrap_or(false);
    if current.session_id.as_deref() != Some(session_id) || current.project_id != owned.project_id || !dir_owned {
        return Err(no_store(
            (Status::FORBIDDEN, Json(json!({ "status": "error", "error": "Automation does not belong to session" })))
                .into_response(),
        ));
    }
    match revalidate_owned_session(app, wid, session_id, &owned, deadline).await {
        RevalidateOutcome::Ok => {}
        RevalidateOutcome::Forbidden => {
            return Err(no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            ));
        }
        RevalidateOutcome::Unavailable => {
            return Err(no_store(
                (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                    .into_response(),
            ));
        }
    }

    let record = inspect_body.map_or(Value::Null, |mut body| body["data"].take());
    Ok(Admitted { owned, current, record })
}

async fn mutate(app: Shared, wid: String, session_id: String, automation_id: String, action: Action) -> Response {
    let deadline = Instant::now() + if matches!(action, Action::Run) { RUN_TIMEOUT } else { MUTATION_TIMEOUT };
    let Admitted { owned, current, .. } = match admit(&app, &wid, &session_id, &automation_id, deadline).await {
        Ok(admitted) => admitted,
        Err(response) => return response,
    };
    let (method, target_path) = match action {
        Action::Pause => (Method::POST, format!("/api/experimental/automation/{automation_id}/pause")),
        Action::Resume => (Method::POST, format!("/api/experimental/automation/{automation_id}/resume")),
        Action::Run => (Method::POST, format!("/api/experimental/automation/{automation_id}/run")),
        Action::Delete => (Method::DELETE, format!("/api/experimental/automation/{automation_id}")),
    };
    let Ok((status, body)) =
        automation_request(&app, &owned.endpoint, method, &target_path, &current.directory, &[], deadline).await
    else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                .into_response(),
        );
    };
    if status == Status::NOT_FOUND {
        return no_store(
            (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Automation not found" }))).into_response(),
        );
    }
    if !status.is_success() {
        let upstream = upstream_error_message(body.as_ref());
        let payload = if let Some(msg) = upstream {
            json!({ "status": "error", "error": msg, "upstream": true })
        } else {
            json!({ "status": "error", "error": "Could not update the automation" })
        };
        return no_store((Status::BAD_GATEWAY, Json(payload)).into_response());
    }
    if !is_current(&app, &wid, &owned) {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                .into_response(),
        );
    }
    if matches!(action, Action::Delete) {
        return no_store(Json(json!({ "status": "ok" })).into_response());
    }
    if let Some(updated) = body.as_ref().and_then(|body| project_target(body, &automation_id))
        && updated.session_id == current.session_id
        && updated.project_id == current.project_id
        && same_directory(&updated.directory, &current.directory)
    {
        return no_store(Json(json!({ "status": "ok", "automation": updated.automation })).into_response());
    }
    no_store(Json(json!({ "status": "ok" })).into_response())
}

pub(crate) async fn pause(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Pause).await
}

pub(crate) async fn resume(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Resume).await
}

pub(crate) async fn run(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Run).await
}

pub(crate) async fn delete(
    State(app): State<Shared>,
    Path((wid, session_id, automation_id)): Path<(String, String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    mutate(app, wid, session_id, automation_id, Action::Delete).await
}

pub(crate) async fn delete_done(
    State(app): State<Shared>,
    Path((wid, session_id)): Path<(String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    if !valid_session_id(&session_id) {
        return no_store(
            (Status::BAD_REQUEST, Json(json!({ "status": "error", "error": "Invalid session ID" }))).into_response(),
        );
    }
    let deadline = Instant::now() + BULK_DELETE_TIMEOUT;
    let owned = match resolve_owned_session(&app, &wid, &session_id, deadline).await {
        ResolveOutcome::Ok(owned) => owned,
        ResolveOutcome::NotFound => {
            return no_store(
                (Status::NOT_FOUND, Json(json!({ "status": "error", "error": "Session not found" }))).into_response(),
            );
        }
        ResolveOutcome::Forbidden => {
            return no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            );
        }
        ResolveOutcome::Unavailable => {
            return no_store(
                (
                    Status::SERVICE_UNAVAILABLE,
                    Json(json!({ "status": "error", "error": "OpenCode service unavailable" })),
                )
                    .into_response(),
            );
        }
    };

    let Ok((status, body)) = automation_request(
        &app,
        &owned.endpoint,
        Method::GET,
        "/api/experimental/automation",
        &owned.directory,
        &[("sessionID", session_id.as_str())],
        deadline,
    )
    .await
    else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not inspect automations" })))
                .into_response(),
        );
    };
    if status == Status::NOT_FOUND || status == Status::METHOD_NOT_ALLOWED || status == Status::NOT_IMPLEMENTED {
        return no_store(Json(json!({ "status": "ok", "deleted": 0, "failed": 0 })).into_response());
    }
    if !status.is_success() {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not inspect automations" })))
                .into_response(),
        );
    }
    let Some(rows) = body.as_ref().and_then(|v| v["data"].as_array()) else {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Automation response was invalid" })))
                .into_response(),
        );
    };

    let mut targets: Vec<(String, String)> = Vec::new();
    let mut owned_dirs: HashMap<String, bool> = HashMap::new();
    for raw in rows {
        let Some(projected) = project_automation(raw) else {
            continue;
        };
        if projected.automation["status"].as_str() != Some("done") {
            continue;
        }
        if projected.session_id.as_deref() != Some(session_id.as_str()) || projected.project_id != owned.project_id {
            continue;
        }
        let allowed = if same_directory(&projected.directory, &owned.directory) {
            true
        } else if let Some(&cached) = owned_dirs.get(&projected.directory) {
            cached
        } else {
            let ok = timeout_at(deadline, owned_location(&app, &owned.workspace, &projected.directory))
                .await
                .unwrap_or(false);
            owned_dirs.insert(projected.directory.clone(), ok);
            ok
        };
        if allowed && let Some(id) = projected.automation["id"].as_str() {
            targets.push((id.to_owned(), projected.directory));
        }
    }

    match revalidate_owned_session(&app, &wid, &session_id, &owned, deadline).await {
        RevalidateOutcome::Ok => {}
        RevalidateOutcome::Forbidden => {
            return no_store(
                (
                    Status::FORBIDDEN,
                    Json(json!({ "status": "error", "error": "Session does not belong to workspace" })),
                )
                    .into_response(),
            );
        }
        RevalidateOutcome::Unavailable => {
            return no_store(
                (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                    .into_response(),
            );
        }
    }

    let mut deleted: usize = 0;
    let mut failed: usize = 0;
    for chunk in targets.chunks(BULK_DELETE_CONCURRENCY) {
        if !is_current(&app, &wid, &owned) || p.live().is_err() {
            failed += targets.len().saturating_sub(deleted + failed);
            break;
        }
        let mut set = tokio::task::JoinSet::new();
        for (id, dir) in chunk {
            let app = app.clone();
            let endpoint = owned.endpoint.clone();
            let path = format!("/api/experimental/automation/{id}");
            let dir = dir.clone();
            set.spawn(async move {
                matches!(
                    automation_request(&app, &endpoint, Method::DELETE, &path, &dir, &[], deadline).await,
                    Ok((st, _)) if st.is_success() || st == Status::NOT_FOUND
                )
            });
        }
        while let Some(res) = set.join_next().await {
            if matches!(res, Ok(true)) {
                deleted += 1;
            } else {
                failed += 1;
            }
        }
    }
    if !is_current(&app, &wid, &owned) {
        return no_store(
            (Status::BAD_GATEWAY, Json(json!({ "status": "error", "error": "Could not update the automation" })))
                .into_response(),
        );
    }
    no_store(Json(json!({ "status": "ok", "deleted": deleted, "failed": failed })).into_response())
}
