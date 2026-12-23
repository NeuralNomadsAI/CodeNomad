//! `POST /api/workspaces/{id}/sessions/{session}/jobs/cancel`: stops one running job of the
//! session's own list through OpenCode.

use axum::{
    Extension, Json,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;

use super::{
    READ_TIMEOUT, no_store,
    parse::{SessionJobStatus, coded_error},
    read_jobs, run_guarded,
};
use crate::{Error, Shared, auth::Principal, error, opencode_wire};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CancelJob {
    id: String,
}

fn unsupported() -> Error {
    coded_error(Status::NOT_IMPLEMENTED, "Stopping jobs is not supported by this OpenCode runtime", "unsupported")
}

async fn cancel_inner(
    app: Shared,
    wid: String,
    session_id: String,
    job_id: String,
    principal: Principal,
) -> Result<Response, Error> {
    principal.live()?;
    // Also keeps "." and "..", which a URL path drops, out of the request below.
    if !opencode_wire::valid_id(&job_id) {
        return Err(error(Status::BAD_REQUEST, "Invalid job ID"));
    }
    let deadline = Instant::now() + READ_TIMEOUT;
    let read = read_jobs(&app, &wid, &session_id, &principal, deadline).await?;
    if !app.native.capabilities().job_cancel {
        return Err(unsupported());
    }
    // OpenCode cancels any job by ID, so only a running one of this session's list is named to it. One that
    // ended meanwhile needs nothing: the caller reads the list again.
    if !read.payload.jobs.iter().any(|job| job.id == job_id && job.status == SessionJobStatus::Running) {
        return Ok(Json(json!({})).into_response());
    }

    let failed = || error(Status::SERVICE_UNAVAILABLE, "Session job could not be stopped");
    let mut url = read.endpoint.url.join("/api/experimental/job").map_err(|_| failed())?;
    url.path_segments_mut().map_err(|()| failed())?.push(&job_id).push("cancel");
    // Not quiet: OpenCode tells the conversation that its job was cancelled.
    let request = app
        .native
        .client_for(&read.endpoint)
        .request(Method::POST, url)
        .basic_auth("opencode", Some(&read.endpoint.password));
    let response =
        match run_guarded(&app, &read.workspace, Some(&read.endpoint), &principal, deadline, request.send()).await? {
            Ok(response) => response,
            Err(err) => {
                app.native.handle_transport_error(&read.endpoint, &err);
                return Err(failed());
            }
        };
    match response.status() {
        status if status.is_success() => Ok(Json(json!({})).into_response()),
        Status::NOT_FOUND | Status::METHOD_NOT_ALLOWED | Status::NOT_IMPLEMENTED => Err(unsupported()),
        _ => Err(failed()),
    }
}

pub(crate) async fn cancel(
    State(app): State<Shared>,
    Route((wid, session_id)): Route<(String, String)>,
    Extension(principal): Extension<Principal>,
    Json(job): Json<CancelJob>,
) -> Response {
    no_store(cancel_inner(app, wid, session_id, job.id, principal).await.into_response())
}
