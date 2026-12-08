//! Exact deletion evidence for saved receipts whose project has no live workspace.
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{StatusCode as Status, header::CACHE_CONTROL},
    response::{IntoResponse, Response},
};
use serde_json::json;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

use crate::{Shared, auth::Principal, opencode};

pub(super) async fn probe(
    State(app): State<Shared>,
    Path(session): Path<String>,
    Extension(principal): Extension<Principal>,
) -> Response {
    let response = if !session.starts_with("ses") || !opencode::valid_id(&session) {
        Status::BAD_REQUEST.into_response()
    } else {
        let deadline = Instant::now() + Duration::from_secs(5);
        let read = async {
            let Ok(endpoint) = app.native.acquire(deadline).await else {
                return Status::SERVICE_UNAVAILABLE.into_response();
            };
            let result = opencode::session_record_at(&app, &endpoint, &session).await;
            if app.native.current(&endpoint) {
                deletion_response(&session, result)
            } else {
                Status::SERVICE_UNAVAILABLE.into_response()
            }
        };
        tokio::select! {
            biased;
            _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
            result = timeout_at(deadline, read) => result.unwrap_or_else(|_| Status::SERVICE_UNAVAILABLE.into_response()),
        }
    };
    ([(CACHE_CONTROL, "no-store")], response).into_response()
}

fn deletion_response(session: &str, result: Result<serde_json::Value, crate::Error>) -> Response {
    match result {
        Ok(_) => Status::NO_CONTENT.into_response(),
        Err((Status::NOT_FOUND, Json(body)))
            if body["_tag"] == "SessionNotFoundError" && body["sessionID"] == session =>
        {
            (Status::NOT_FOUND, Json(json!({"_tag": "SessionNotFoundError", "sessionID": session}))).into_response()
        }
        Err(_) => Status::SERVICE_UNAVAILABLE.into_response(),
    }
}

#[cfg(test)]
#[test]
fn archive_probe_returns_only_exact_deletion() {
    let path = "/api/session-absence/ses_exact";
    assert!(crate::auth::remote::in_catalog(&axum::http::Method::GET, path));
    assert!(!crate::auth::remote::in_catalog(&axum::http::Method::POST, path));
    for (tag, id, expected) in [
        ("SessionNotFoundError", "ses_exact", Status::NOT_FOUND),
        ("SessionNotFoundError", "ses_other", Status::SERVICE_UNAVAILABLE),
        ("OtherError", "ses_exact", Status::SERVICE_UNAVAILABLE),
    ] {
        let result = Err((Status::NOT_FOUND, Json(json!({"_tag": tag, "sessionID": id}))));
        assert_eq!(deletion_response("ses_exact", result).status(), expected);
    }
    assert_eq!(deletion_response("ses_exact", Ok(json!({"title": "private"}))).status(), Status::NO_CONTENT);
}
