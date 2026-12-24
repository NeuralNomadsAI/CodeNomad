//! `POST …/session-history/fork`: what a fork asks for around OpenCode's own `session.fork`. With
//! a `messageID`, the message that follows it, read from the database, and this machine's time,
//! which is OpenCode's. Without, whether a copy of the conversation is still being made, answered
//! while OpenCode is busy making it.
use super::{Placement, invalid};
use crate::{
    Error, Shared,
    auth::Principal,
    sessions::{history::native, long_write},
};
use axum::{
    Json,
    body::to_bytes,
    extract::Request,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

pub(super) async fn handle(app: Shared, principal: Principal, id: String, req: Request) -> Result<Response, Error> {
    // Shorter than the client's wait, which then reads the messages itself.
    let deadline = Instant::now() + Duration::from_secs(10);
    let body = tokio::time::timeout_at(deadline, to_bytes(req.into_body(), 4096))
        .await
        .map_err(|_| invalid())?
        .map_err(|_| invalid())?;
    let input: Value = serde_json::from_slice(&body).map_err(|_| invalid())?;
    let session = input["sessionID"].as_str().ok_or_else(invalid)?.to_owned();
    app.workspace(&id)?;
    let Some(message) = input["messageID"].as_str().map(str::to_owned) else {
        return Ok(Json(json!({ "forking": long_write::forking(&id, &session) })).into_response());
    };
    // Taken before the answer: a copy asked for afterwards is created later than this.
    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
    let answer = move |mut found: Value| {
        found["time"] = time.into();
        Json(found).into_response()
    };
    let boundary = async {
        let placement = match Placement::capture_navigation(&app, &id, &session).await {
            Ok(placement) => placement,
            Err((Status::FORBIDDEN, body)) => return (Status::FORBIDDEN, body).into_response(),
            Err(_) => return answer(unavailable()),
        };
        let found = native::fork_boundary(&app, &placement, message, deadline).await;
        answer(found.filter(|_| placement.operation_current_fast(&app, &id)).unwrap_or_else(unavailable))
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => Err(crate::auth::unauthorized()),
        result = tokio::time::timeout_at(deadline, boundary) => Ok(result.unwrap_or_else(|_| answer(unavailable()))),
    }
}

fn unavailable() -> Value {
    json!({ "status": "unavailable" })
}
