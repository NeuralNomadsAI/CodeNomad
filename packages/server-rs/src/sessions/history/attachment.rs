//! `GET /api/workspaces/:id/session-attachment/:session/:message/:index/:sha`:
//! bounded user-file attachment download, read natively with session-pruning plugin fallback.
use super::{Placement, Recheck, native, rpc};
use crate::{Error, Shared, auth::Principal, error, sessions::user_files};
use axum::{
    Extension,
    extract::{Path, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::time::Instant;

fn valid_attachment_output(output: &Value) -> bool {
    let Some(obj) = output.as_object() else {
        return false;
    };
    match obj.get("status").and_then(Value::as_str) {
        Some("missing" | "too_large" | "current") => obj.len() == 1,
        Some("file") => {
            obj.len() == 2
                && obj
                    .get("data")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s.len() <= user_files::FILE_BYTES.div_ceil(3) * 4)
        }
        Some("blocked") => {
            obj.len() == 2
                && obj.get("reason").and_then(Value::as_str).is_some_and(|r| {
                    matches!(
                        r,
                        "busy"
                            | "conflict"
                            | "unavailable"
                            | "maintenance_required"
                            | "not_deletable"
                            | "unsupported_storage"
                    )
                })
        }
        _ => false,
    }
}

/// The `sessionAttachment` answer: read natively, else by the plugin, which only then is waited for.
async fn ask(
    app: &Shared,
    placement: &Placement,
    id: &str,
    session: &str,
    input: &Value,
    deadline: Instant,
) -> Result<Option<Value>, Error> {
    if let Some(output) = native::attachment(app, placement, input.clone(), deadline).await {
        return Ok(Some(output));
    }
    let directory = match placement.ready(app, id, session).await {
        Ok(directory) => directory,
        Err(Recheck::Conflict) => return Err(error(Status::CONFLICT, "Session location changed")),
        Err(_) => return Ok(None),
    };
    let Ok((status, body)) = rpc(app, &placement.endpoint, directory, "sessionAttachment", input).await else {
        return Ok(None);
    };
    if !status.is_success() {
        return Ok(None);
    }
    Ok(serde_json::from_slice::<Value>(&body).ok().and_then(|mut reply| reply.get_mut("output").map(Value::take)))
}

pub async fn attachment(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path((id, session, message, index, sha)): Path<(String, String, String, String, String)>,
) -> Result<Response, Error> {
    let missing = || error(Status::NOT_FOUND, "Attachment not found");
    let invalid = || error(Status::BAD_REQUEST, "Invalid attachment reference");
    let canonical_decimal =
        !index.is_empty() && (index == "0" || (!index.starts_with('0') && index.bytes().all(|b| b.is_ascii_digit())));
    if [session.as_str(), message.as_str()].iter().any(|id| id.len() > 256 || !crate::opencode::valid_id(id))
        || !canonical_decimal
        || !user_files::valid_digest(&sha)
    {
        return Err(invalid());
    }
    let Some(index) = index.parse::<usize>().ok().filter(|&n| n < user_files::FILE_COUNT) else {
        return Err(error(Status::BAD_REQUEST, "Invalid history navigation request"));
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    let request = async {
        let placement = Placement::capture(&app, &id, &session, true)
            .await
            .map_err(|e| if e.0 == Status::FORBIDDEN { e } else { missing() })?;
        let after_capture = async {
            if !placement.operation_current(&app, &id).await {
                return Err(missing());
            }
            if !placement.live(&app, &id).await {
                return Err(error(Status::CONFLICT, "Session location changed"));
            }
            let mut input = json!({"sessionID":session,"messageID":message,"fileIndex":index,"sha256":sha});
            let output = ask(&app, &placement, &id, &session, &input, deadline)
                .await?
                .filter(valid_attachment_output)
                .ok_or_else(missing)?;
            match placement.current(&app, &id, &session).await {
                Recheck::Current => {}
                Recheck::Conflict => return Err(error(Status::CONFLICT, "Session location changed")),
                Recheck::Unavailable => return Err(missing()),
            }
            if output["status"] == "too_large" {
                return Err(error(Status::PAYLOAD_TOO_LARGE, "Attachment exceeds the size limit"));
            }
            if output["status"] != "file" {
                return Err(missing());
            }
            let bytes = user_files::inline(&output["data"])
                .filter(|bytes| user_files::digest(bytes) == sha)
                .ok_or_else(missing)?;
            // The base64 is not held through the second read.
            drop(output);
            input["confirm"] = true.into();
            let confirmed =
                ask(&app, &placement, &id, &session, &input, deadline).await?.filter(valid_attachment_output);
            if confirmed.is_none_or(|reply| reply["status"] != "current") {
                return Err(missing());
            }
            if !placement.operation_current(&app, &id).await {
                return Err(missing());
            }
            if !placement.live(&app, &id).await {
                return Err(error(Status::CONFLICT, "Session location changed"));
            }
            principal.live()?;
            const ATTACHMENT_STREAM_MAX: Duration = Duration::from_secs(60);
            let length = axum::http::HeaderValue::from(bytes.len());
            let abort = crate::shared::materialized_stream_abort(principal.0.clone(), ATTACHMENT_STREAM_MAX);
            let write_abort = crate::shared::materialized_stream_abort(principal.0.clone(), ATTACHMENT_STREAM_MAX);
            let mut response = (
                [
                    (header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/octet-stream")),
                    (header::CONTENT_LENGTH, length),
                    (header::CACHE_CONTROL, axum::http::HeaderValue::from_static("private, no-store")),
                    (header::CONTENT_DISPOSITION, axum::http::HeaderValue::from_static("attachment")),
                    (header::X_CONTENT_TYPE_OPTIONS, axum::http::HeaderValue::from_static("nosniff")),
                ],
                crate::shared::permit_body(bytes.into(), None, abort),
            )
                .into_response();
            response.extensions_mut().insert(crate::shared::CancelWrite::new(write_abort));
            Ok(response)
        };
        tokio::select! {
            biased;
            _ = app.native.wait_retired(&placement.endpoint) => Err(missing()),
            result = after_capture => result,
        }
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => Err(crate::auth::unauthorized()),
        result = tokio::time::timeout_at(deadline, request) => result.unwrap_or_else(|_| Err(missing())),
    }
}
