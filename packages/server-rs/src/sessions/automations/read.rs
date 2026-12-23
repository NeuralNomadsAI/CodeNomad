//! Read route for listing session-scoped automations.

use std::{collections::HashMap, time::Duration};

use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::json;
use tokio::time::{Instant, timeout_at};

use crate::{Shared, auth::Principal, error};

use super::{
    ownership::{
        ResolveOutcome, RevalidateOutcome, owned_location, resolve_owned_session, revalidate_owned_session,
        same_directory,
    },
    projection::{project_automation, valid_session_id},
    upstream::{automation_request, no_store},
};

const READ_TIMEOUT: Duration = Duration::from_secs(8);

pub(crate) async fn list(
    State(app): State<Shared>,
    Path((wid, session_id)): Path<(String, String)>,
    Extension(p): Extension<Principal>,
) -> Response {
    if p.live().is_err() {
        return no_store(crate::auth::unauthorized().into_response());
    }
    if !valid_session_id(&session_id) {
        return no_store(error(Status::BAD_REQUEST, "Invalid session ID").into_response());
    }
    let deadline = Instant::now() + READ_TIMEOUT;
    let owned = match resolve_owned_session(&app, &wid, &session_id, deadline).await {
        ResolveOutcome::Ok(owned) => owned,
        ResolveOutcome::NotFound => return no_store(error(Status::NOT_FOUND, "Session not found").into_response()),
        ResolveOutcome::Forbidden => {
            return no_store(error(Status::FORBIDDEN, "Session does not belong to workspace").into_response());
        }
        ResolveOutcome::Unavailable => {
            return no_store(Json(json!({ "status": "unavailable" })).into_response());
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
        return no_store(Json(json!({ "status": "unavailable" })).into_response());
    };

    if status == Status::NOT_FOUND || status == Status::METHOD_NOT_ALLOWED || status == Status::NOT_IMPLEMENTED {
        return no_store(Json(json!({ "status": "unsupported" })).into_response());
    }
    if !status.is_success() {
        return no_store(Json(json!({ "status": "unavailable" })).into_response());
    }
    let Some(rows) = body.as_ref().and_then(|v| v["data"].as_array()) else {
        return no_store(Json(json!({ "status": "unavailable" })).into_response());
    };

    let mut automations = Vec::new();
    let mut owned_dirs: HashMap<String, bool> = HashMap::new();
    for raw in rows {
        let Some(projected) = project_automation(raw) else {
            continue;
        };
        if projected.session_id.as_deref() != Some(session_id.as_str()) {
            continue;
        }
        if projected.project_id != owned.project_id {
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
        if allowed {
            automations.push(projected.automation);
        }
    }

    match revalidate_owned_session(&app, &wid, &session_id, &owned, deadline).await {
        RevalidateOutcome::Ok => {
            let mut payload = json!({ "status": "ok", "automations": automations });
            if app.native.capabilities().automation_run {
                payload["canRunNow"] = json!(true);
            }
            if app.native.capabilities().automation_update {
                payload["canEdit"] = json!(true);
            }
            no_store(Json(payload).into_response())
        }
        RevalidateOutcome::Forbidden => {
            no_store(error(Status::FORBIDDEN, "Session does not belong to workspace").into_response())
        }
        RevalidateOutcome::Unavailable => no_store(Json(json!({ "status": "unavailable" })).into_response()),
    }
}
