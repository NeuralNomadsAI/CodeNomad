//! What a coordinator conversation is doing, read from OpenCode.
use std::time::Duration;

use axum::http::{Method, StatusCode as Status};
use codenomad_missions::{Ending, Observed, Stop};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    App,
    opencode_wire::{self, Endpoint},
};

const READ_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BYTES: usize = 1024 * 1024;

pub(super) enum Unread {
    /// The conversation was deleted.
    Gone,
    /// The server is shutting down.
    Stopped,
    Failed(String),
}

pub(super) async fn latest_stop(
    app: &App,
    endpoint: &Endpoint,
    stop: &CancellationToken,
    session: &str,
) -> Result<Option<Stop>, Unread> {
    if !opencode_wire::valid_id(session) {
        return Err(Unread::Gone);
    }
    let path = format!("/api/session/{session}/message?type=idle&order=desc&limit=1");
    let data = read(app, endpoint, stop, session, &path).await?;
    let rows = data.as_array().ok_or_else(|| unexpected(&path))?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let ending = match row["outcome"].as_str() {
        Some("succeeded") => Ending::Succeeded,
        Some("failed") => Ending::Failed,
        Some("interrupted") => Ending::Interrupted,
        _ => return Err(unexpected(&path)),
    };
    match (row["type"].as_str(), row["id"].as_str(), row["time"]["created"].as_i64()) {
        (Some("idle"), Some(id), Some(at)) => Ok(Some(Stop { id: id.to_owned(), ending, at })),
        _ => Err(unexpected(&path)),
    }
}

/// Where the conversation runs.
pub(super) async fn directory(
    app: &App,
    endpoint: &Endpoint,
    stop: &CancellationToken,
    session: &str,
) -> Result<String, Unread> {
    if !opencode_wire::valid_id(session) {
        return Err(Unread::Gone);
    }
    let path = format!("/api/session/{session}");
    let record = read(app, endpoint, stop, session, &path).await?;
    record["location"]["directory"].as_str().map(str::to_owned).ok_or_else(|| unexpected(&path))
}

/// The reads that follow `stop`, in the order `Observed` requires. Any missing answer is an error: never guess idle.
/// A command started before the pass was `opened` is not its work, and can last forever, such as a server.
pub(super) async fn rest(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    session: &str,
    stop: Option<Stop>,
    opened: Option<i64>,
) -> Result<Observed, Unread> {
    let earlier = |job: &Value| {
        let started = job["time"]["started"].as_i64();
        job["kind"] == "shell" && opened.is_none_or(|opened| started.is_some_and(|started| started < opened))
    };
    let jobs_path = format!("/api/experimental/job?sessionID={session}&descendants=true&status=running");
    let jobs = read(app, endpoint, cancel, session, &jobs_path)
        .await?
        .as_array()
        .ok_or_else(|| unexpected(&jobs_path))?
        .iter()
        .filter(|job| job["status"].as_str().is_none_or(|status| status == "running") && !earlier(job))
        .count();
    let inbox_path = format!("/api/session/{session}/inbox");
    let inbox = read(app, endpoint, cancel, session, &inbox_path)
        .await?
        .as_array()
        .map(Vec::len)
        .ok_or_else(|| unexpected(&inbox_path))?;
    let path = "/api/session/active";
    let active = read(app, endpoint, cancel, session, path).await?;
    let active = active.as_object().ok_or_else(|| unexpected(path))?.contains_key(session);
    let stop_again = latest_stop(app, endpoint, cancel, session).await?;
    Ok(Observed { stop, jobs, inbox, active, stop_again, now: super::now() })
}

async fn read(
    app: &App,
    endpoint: &Endpoint,
    cancel: &CancellationToken,
    session: &str,
    path: &str,
) -> Result<Value, Unread> {
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Unread::Stopped),
        res = app.native.request_at(endpoint, Method::GET, path).timeout(READ_TIMEOUT).send() => {
            res.map_err(|_| Unread::Failed("OpenCode did not answer".to_owned()))?
        }
    };
    let status = response.status();
    if status == Status::NOT_FOUND {
        let body = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(Unread::Stopped),
            res = opencode_wire::read_json(response, MAX_BYTES) => res.ok(),
        };
        if body.is_some_and(|body| body["_tag"] == "SessionNotFoundError" && body["sessionID"] == session) {
            return Err(Unread::Gone);
        }
        return Err(Unread::Failed(format!("OpenCode answered HTTP 404 to {path}")));
    }
    if status != Status::OK {
        return Err(Unread::Failed(format!("OpenCode answered HTTP {} to {path}", status.as_u16())));
    }
    let mut body = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(Unread::Stopped),
        res = opencode_wire::read_json(response, MAX_BYTES) => res.map_err(|_| unexpected(path))?,
    };
    Ok(body["data"].take())
}

fn unexpected(path: &str) -> Unread {
    Unread::Failed(format!("OpenCode gave an unexpected answer to {path}"))
}
