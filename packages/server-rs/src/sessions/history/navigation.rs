//! The navigation reads (`outline`, `outlinePreview`, `window`): the request, the session's
//! placement under a slot, then the answer read from the database.
mod fork;
mod native_reply;

use super::{Placement, Recheck, parse_window_filter_header, payload::blocked, unanswerable};
use crate::{
    Error, Shared, Workspace,
    auth::Principal,
    error,
    sessions::{history_search, media, pruning, user_files},
    shared::ResponsePool,
    unavailable,
};
use axum::{
    Extension, Json,
    body::to_bytes,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit};

const WINDOW_LIMIT: usize = 24 * 1024 * 1024 + 64 * 1024;

/// What the action and the request headers ask for.
struct Route {
    reference: bool,
    defer: bool,
    window_filter: Option<Value>,
    body_limit: usize,
}

impl Route {
    fn new(action: &str, headers: &HeaderMap) -> Option<Self> {
        let window = action == "window";
        let reference = window && headers.get("x-codenomad-user-files").is_some_and(|v| v == user_files::REFERENCE);
        let window_filter = window.then(|| parse_window_filter_header(headers)).flatten();
        let body_limit = match action {
            "outline" => 96 * 1024,
            "outlinePreview" | "window" => 8192,
            _ => return None,
        };
        let defer = window && media::wants_deferred(headers);
        Some(Self { reference, defer, window_filter, body_limit })
    }
}

/// One validated navigation request.
struct Read {
    app: Shared,
    principal: Principal,
    id: String,
    action: String,
    session: String,
    route: Route,
    headers: HeaderMap,
    input: Value,
    deadline: tokio::time::Instant,
}

fn invalid() -> Error {
    error(Status::BAD_REQUEST, "Invalid history navigation request")
}

/// The request's headers and its body, checked against the action's schema.
async fn read_input(
    principal: &Principal,
    action: &str,
    limit: usize,
    req: Request,
) -> Result<(HeaderMap, Value), Error> {
    let (parts, body) = req.into_parts();
    if let Some(kind) = parts.headers.get(header::CONTENT_TYPE) {
        let essence = kind.to_str().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if !matches!(essence.as_str(), "application/json" | "text/plain") {
            return Err(crate::shared::fastify::error(
                Status::UNSUPPORTED_MEDIA_TYPE,
                "FST_ERR_CTP_INVALID_MEDIA_TYPE",
                "Unsupported Media Type",
            ));
        }
    }
    let bytes = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
        res = tokio::time::timeout(Duration::from_secs(15), to_bytes(body, limit)) => match res {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return Err(crate::shared::fastify::error(
                Status::PAYLOAD_TOO_LARGE,
                "FST_ERR_CTP_BODY_TOO_LARGE",
                "Request body is too large",
            )),
            Err(_) => return Err(error(Status::REQUEST_TIMEOUT, "Request body timed out")),
        },
    };
    let parsed = match crate::shared::fastify::body(&parts.headers, &bytes)? {
        Some(crate::shared::fastify::Body::Json(value)) => Some(value),
        Some(crate::shared::fastify::Body::Text(_)) | None => None,
    };
    let schema = crate::sessions::contracts::get(action, false);
    let input = parsed.filter(|i| crate::sessions::contracts::valid(schema, i)).ok_or_else(invalid)?;
    Ok((parts.headers, input))
}

pub async fn handle(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path((id, action)): Path<(String, String)>,
    req: Request,
) -> Result<Response, Error> {
    if matches!(action.as_str(), "query" | "ranked") {
        return history_search::handle(app, principal, id, &action, req).await;
    }
    if action == "prune" {
        return pruning::batch(app, principal, id, req).await;
    }
    if action == "fork" {
        return fork::handle(app, principal, id, req).await;
    }
    let Some(route) = Route::new(&action, req.headers()) else { return Ok(unavailable()) };
    let (headers, input) = read_input(&principal, &action, route.body_limit, req).await?;
    let session = input["sessionID"].as_str().ok_or_else(invalid)?.to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let read = Read { app, principal, id, action, session, route, headers, input, deadline };
    let request = navigate(&read);
    tokio::select! {
        biased;
        _ = read.principal.0.cancelled() => Err(crate::auth::unauthorized()),
        result = tokio::time::timeout_at(deadline, request) => Ok(result.unwrap_or_else(|_| blocked("unavailable"))),
    }
}

/// A navigation slot; `None` once the workspace closes.
async fn acquire_slot(
    app: &Shared,
    workspace: &Workspace,
    slots: &'static Semaphore,
) -> Option<SemaphorePermit<'static>> {
    tokio::select! {
        biased;
        _ = app.wait_workspace_closed(workspace) => None,
        permit = slots.acquire() => permit.ok(),
    }
}

/// Captures the session's placement under a slot and answers while its daemon stays current.
async fn navigate(read: &Read) -> Response {
    // Bound concurrent 16 MiB `session.get` admissions, 24 MiB reads, and
    // `spawn_blocking` parses across all three navigation actions (`window`, `outline`,
    // `outlinePreview`).
    static WINDOW_SLOTS: Semaphore = Semaphore::const_new(2);
    static OUTLINE_SLOTS: Semaphore = Semaphore::const_new(2);
    let (slots, pool) = if read.action == "window" {
        (&WINDOW_SLOTS, ResponsePool::HistoryWindow)
    } else {
        (&OUTLINE_SLOTS, ResponsePool::HistoryOutline)
    };
    let Ok(workspace) = read.app.workspace(&read.id) else { return blocked("unavailable") };
    let Some(slot) = acquire_slot(&read.app, &workspace, slots).await else { return blocked("unavailable") };
    // Always capture deletion fences for history navigation (TS `session-navigation.ts:48-55`).
    let flight = read.app.history_placements.flight(&read.id, &read.session);
    let placement = match flight.get_or_init(|| Placement::capture_navigation(&read.app, &read.id, &read.session)).await
    {
        Ok(placement) => placement,
        Err((Status::FORBIDDEN, body)) => return (Status::FORBIDDEN, body.clone()).into_response(),
        Err(_) => return blocked("unavailable"),
    };
    // The app reads the window this way only as it opens a conversation or reads it again after a lost connection: its
    // folder is linked before the next send.
    if read.action == "window"
        && read.headers.contains_key("x-codenomad-history-placement")
        && let Some(directory) = placement.source()["location"]["directory"].as_str()
    {
        crate::tool_link::shown(&read.app, directory);
    }
    let navigation = Navigation { read, placement, workspace: &workspace, slots, pool };
    let mut slot = Some(slot);
    let work = async {
        match native_reply::answer(&navigation, &mut slot).await {
            Some(response) => response,
            None => {
                drop(slot.take());
                unanswered(&navigation).await
            }
        }
    };
    tokio::select! {
        biased;
        _ = read.app.native.wait_retired(&placement.endpoint) => blocked("unavailable"),
        response = work => response,
    }
}

/// A read whose placement is captured, with the limits its action shares.
struct Navigation<'a> {
    read: &'a Read,
    placement: &'a Placement,
    workspace: &'a Workspace,
    slots: &'static Semaphore,
    pool: ResponsePool,
}

impl Navigation<'_> {
    /// Memory an answer takes: a window also holds one message's JSON while it is read.
    fn reserve_bytes(&self) -> usize {
        if self.read.action == "window" { WINDOW_LIMIT + 8 * 1024 * 1024 } else { 56 * 1024 * 1024 }
    }

    /// `None` once the placement is no longer current or the pool refuses.
    async fn reserve_memory(&self, bytes: usize) -> Option<OwnedSemaphorePermit> {
        let (app, id) = (&self.read.app, &self.read.id);
        let workspace_closed = async {
            loop {
                let notified = app.workspace_closed.notified();
                if !self.placement.operation_current_fast(app, id) {
                    return;
                }
                notified.await;
            }
        };
        tokio::select! {
            biased;
            _ = workspace_closed => None,
            permit = crate::shared::reserve_response_memory(self.pool, bytes) => permit.ok(),
        }
    }

    /// Returns what a payload of this length does not keep.
    fn trim_memory(&self, mut mem: Option<OwnedSemaphorePermit>, payload_len: usize) -> Option<OwnedSemaphorePermit> {
        let keep_bytes = payload_len.saturating_add(4096);
        let keep_units =
            if keep_bytes == 0 { 0 } else { crate::shared::response_memory_units(self.pool, keep_bytes) as usize };
        if keep_units == 0 {
            None
        } else {
            if let Some(permit) = &mut mem {
                let excess = permit.num_permits().saturating_sub(keep_units);
                if excess > 0 {
                    let _ = permit.split(excess);
                }
            }
            mem
        }
    }

    fn finish_response(&self, payload: Bytes, mem: Option<OwnedSemaphorePermit>) -> Response {
        let principal = &self.read.principal;
        if principal.live().is_err() {
            return crate::auth::unauthorized().into_response();
        }
        const HISTORY_STREAM_MAX: Duration = Duration::from_secs(120);
        let length = axum::http::HeaderValue::from(payload.len());
        let abort = crate::shared::materialized_stream_abort(principal.0.clone(), HISTORY_STREAM_MAX);
        let response_body = crate::shared::permit_body(payload, mem, abort);
        let mut response = (
            [
                (header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json")),
                (header::CONTENT_LENGTH, length),
            ],
            response_body,
        )
            .into_response();
        if self.read.headers.contains_key("x-codenomad-history-placement")
            && let Ok(stamp) = axum::http::HeaderValue::from_str(&self.placement.history_stamp())
        {
            response.headers_mut().insert("x-codenomad-history-placement", stamp);
        }
        let write_abort = crate::shared::materialized_stream_abort(principal.0.clone(), HISTORY_STREAM_MAX);
        response.extensions_mut().insert(crate::shared::CancelWrite::new(write_abort));
        response
    }
}

/// Blocked for want of an answer, with the cause when the database can never give one.
async fn unanswered(navigation: &Navigation<'_>) -> Response {
    let read = navigation.read;
    match unanswerable(&read.app, &navigation.placement.endpoint, read.deadline).await {
        Some(cause) => Json(json!({"status":"blocked","reason":"unavailable","cause":cause})).into_response(),
        None => blocked("unavailable"),
    }
}

async fn navigation_slot(navigation: &Navigation<'_>) -> Result<SemaphorePermit<'static>, Response> {
    acquire_slot(&navigation.read.app, navigation.workspace, navigation.slots)
        .await
        .ok_or_else(|| blocked("unavailable"))
}

async fn recheck(navigation: &Navigation<'_>) -> Result<(), Response> {
    let read = navigation.read;
    match navigation.placement.current(&read.app, &read.id, &read.session).await {
        Recheck::Current => Ok(()),
        Recheck::Conflict => Err(blocked("conflict")),
        Recheck::Unavailable => Err(blocked("unavailable")),
    }
}
