//! `POST /api/workspaces/:id/session-history/:action`: history navigation through the
//! session-pruning plugin, schema-checked both ways.
mod payload;
mod placement;
#[cfg(test)]
mod readiness_tests;

use super::{media, user_files};
use crate::{App, Error, Shared, auth::Principal, error, unavailable};
use axum::{
    Extension,
    body::to_bytes,
    extract::{Path, Request, State},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use payload::{blocked, parse_envelope, process_history_payload, raw_str_eq};
pub use placement::PlacementFlights;
use placement::Recheck;
pub(super) use placement::{Placement, prepare};
use serde_json::{Value, json};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
pub fn pending_valid(value: &Value) -> bool {
    crate::sessions::contracts::valid(crate::sessions::contracts::get("pending", true), value)
}

pub(super) async fn rpc(
    app: &App,
    endpoint: &crate::opencode::Endpoint,
    directory: &str,
    method: &str,
    input: &Value,
) -> Result<(Status, Bytes), ()> {
    rpc_with_timeout(app, endpoint, directory, method, input, Duration::from_secs(10)).await
}

pub(super) async fn rpc_with_timeout(
    app: &App,
    endpoint: &crate::opencode::Endpoint,
    directory: &str,
    method: &str,
    input: &Value,
    timeout: Duration,
) -> Result<(Status, Bytes), ()> {
    let (status, mut body) =
        rpc_with_limit(app, endpoint, directory, method, input, timeout, 24 * 1024 * 1024).await.map_err(|_| ())?;
    body.shrink_to_fit();
    Ok((status, body.into()))
}

async fn rpc_with_limit(
    app: &App,
    endpoint: &crate::opencode::Endpoint,
    directory: &str,
    method: &str,
    input: &Value,
    timeout: Duration,
    limit: usize,
) -> Result<(Status, Vec<u8>), Status> {
    let read = async {
        let response = app
            .native
            .client
            .post(endpoint.url.join(&format!("/api/rpc/codenomad.session-pruning/{method}")).map_err(|_| ())?)
            .basic_auth("opencode", Some(&endpoint.password))
            .query(&[("location[directory]", directory)])
            .json(&json!({"input": input}))
            .send()
            .await
            .map_err(|_| ())?;
        let status = response.status();
        Ok((status, crate::opencode::read_bytes(response, limit).await?))
    };
    tokio::time::timeout(timeout, read).await.map_err(|_| Status::GATEWAY_TIMEOUT)?.map_err(|()| Status::BAD_GATEWAY)
}

async fn project<T: Send + 'static>(
    work: impl FnOnce(CancellationToken) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    // Drop aborts a queued task and signals a running projection; the worker owns its buffers.
    let cancelled = CancellationToken::new();
    let _stop = cancelled.clone().drop_guard();
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn_blocking(move || work(cancelled));
    tasks.join_next().await.expect("one history projection")
}

#[cfg(test)]
#[tokio::test]
async fn history_disconnect_releases_a_running_projection_reservation() {
    let memory = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    let reservation = memory.clone().acquire_owned().await.unwrap();
    let (active, started) = tokio::sync::oneshot::channel();
    let worker = tokio::spawn(project(move |cancel| {
        let _reservation = reservation;
        active.send(()).unwrap();
        while !cancel.is_cancelled() {
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }));
    started.await.unwrap();
    worker.abort();
    let _ = worker.await;
    let _next = tokio::time::timeout(Duration::from_secs(2), memory.acquire())
        .await
        .expect("cancellation must reach a running projection and release its reservation")
        .unwrap();
}

#[cfg(test)]
#[test]
fn parse_window_filter_header_accepts_valid_specs_and_rejects_malformed() {
    use axum::http::{HeaderMap, HeaderValue};
    let parse = |raw: &str| {
        let mut headers = HeaderMap::new();
        headers.insert("x-codenomad-window-filter", HeaderValue::from_str(raw).unwrap());
        parse_window_filter_header(&headers)
    };
    assert_eq!(
        parse("tools=all;reasoning=1;system=1"),
        Some(json!({"hideAllTools": true, "hideReasoning": true, "hideSystem": true}))
    );
    assert_eq!(
        parse("tools=read,grep;reasoning=1"),
        Some(json!({"hideTools": ["read", "grep"], "hideReasoning": true}))
    );
    assert_eq!(parse(""), None);
    assert_eq!(parse("tools=read,read"), None);
    assert_eq!(parse("tools=bogus"), None);
    assert_eq!(parse("reasoning=0"), None);
    assert_eq!(parse("tools=all;tools=read"), None);
    assert_eq!(parse("tools=all; reasoning=1"), None);
}

const WINDOW_FILTER_TOOLS: [&str; 15] = [
    "bash",
    "read",
    "write",
    "edit",
    "patch",
    "webfetch",
    "websearch",
    "glob",
    "grep",
    "task",
    "execute",
    "skill",
    "question",
    "invalid",
    "other",
];

fn parse_window_filter_header(headers: &axum::http::HeaderMap) -> Option<Value> {
    let raw = headers.get("x-codenomad-window-filter")?.to_str().ok()?;
    if raw.is_empty() || raw.len() > 256 || raw.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let mut seen_tools = false;
    let mut seen_reasoning = false;
    let mut seen_system = false;
    let mut obj = serde_json::Map::new();
    for part in raw.split(';') {
        let (key, value) = part.split_once('=')?;
        match key {
            "tools" if !seen_tools => {
                seen_tools = true;
                if value == "all" {
                    obj.insert("hideAllTools".into(), Value::Bool(true));
                } else {
                    let mut tools = Vec::new();
                    for item in value.split(',') {
                        if !WINDOW_FILTER_TOOLS.contains(&item)
                            || tools.iter().any(|t: &Value| t.as_str() == Some(item))
                        {
                            return None;
                        }
                        tools.push(Value::String(item.to_owned()));
                    }
                    if tools.is_empty() || tools.len() > WINDOW_FILTER_TOOLS.len() {
                        return None;
                    }
                    obj.insert("hideTools".into(), Value::Array(tools));
                }
            }
            "reasoning" if !seen_reasoning && value == "1" => {
                seen_reasoning = true;
                obj.insert("hideReasoning".into(), Value::Bool(true));
            }
            "system" if !seen_system && value == "1" => {
                seen_system = true;
                obj.insert("hideSystem".into(), Value::Bool(true));
            }
            _ => return None,
        }
    }
    (!obj.is_empty()).then_some(Value::Object(obj))
}

const NAVIGATION_BODY_BUDGET: Duration = Duration::from_secs(15);
const NAVIGATION_ADMISSION_BUDGET: Duration = Duration::from_secs(30);
const NAVIGATION_RPC_BUDGET: Duration = Duration::from_secs(15);
const NAVIGATION_PUBLICATION_BUDGET: Duration = Duration::from_secs(15);
const HISTORY_STREAM_MAX: Duration = Duration::from_secs(120);
static WINDOW_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static OUTLINE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub async fn handle(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path((id, action)): Path<(String, String)>,
    req: Request,
) -> Result<Response, Error> {
    if matches!(action.as_str(), "query" | "ranked") {
        return super::history_search::handle(app, principal, id, &action, req).await;
    }
    if action == "prune" {
        return super::pruning::batch(app, principal, id, req).await;
    }
    let reference =
        action == "window" && req.headers().get("x-codenomad-user-files").is_some_and(|v| v == user_files::REFERENCE);
    let window_filter = (action == "window").then(|| parse_window_filter_header(req.headers())).flatten();
    let fallback_window_method = if reference { "windowUserFilesV1" } else { "window" };
    let (method, limit) = match action.as_str() {
        "outline" => ("outlineLayout", 96 * 1024),
        "outlinePreview" => ("outlinePreview", 8192),
        "window" => (if window_filter.is_some() { "windowFilteredV1" } else { fallback_window_method }, 8192),
        _ => return Ok(unavailable()),
    };
    let defer = action == "window" && media::wants_deferred(req.headers());
    let invalid = || error(Status::BAD_REQUEST, "Invalid history navigation request");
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
        res = tokio::time::timeout(NAVIGATION_BODY_BUDGET, to_bytes(body, limit)) => match res {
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
    let schema = crate::sessions::contracts::get(&action, false);
    let input = parsed.filter(|i| crate::sessions::contracts::valid(schema, i)).ok_or_else(invalid)?;
    let session = input["sessionID"].as_str().ok_or_else(invalid)?;
    use tokio::time::{Instant, timeout_at};
    let admission = Instant::now() + NAVIGATION_ADMISSION_BUDGET;
    let request = async {
        // Bound concurrent 16 MiB `session.get` admissions, 24 MiB RPC reads, and
        // `spawn_blocking` parses across all three navigation actions (`window`, `outline`,
        // `outlinePreview`).
        use crate::shared::ResponsePool;
        let (slots, pool) = if action == "window" {
            (&WINDOW_SLOTS, ResponsePool::HistoryWindow)
        } else {
            (&OUTLINE_SLOTS, ResponsePool::HistoryOutline)
        };
        let initial_workspace = match app.workspace(&id) {
            Ok(workspace) => workspace,
            Err(_) => return blocked("unavailable"),
        };
        let acquire_slot = || async {
            let workspace_closed = async {
                loop {
                    let notified = app.workspace_closed.notified();
                    if !app
                        .workspace(&id)
                        .is_ok_and(|w| w.id == initial_workspace.id && w.path == initial_workspace.path)
                    {
                        return;
                    }
                    notified.await;
                }
            };
            tokio::select! {
                biased;
                _ = workspace_closed => None,
                permit = timeout_at(admission, slots.acquire()) => permit.ok()?.ok(),
            }
        };
        let capture_slot = match acquire_slot().await {
            Some(permit) => permit,
            None => return blocked("unavailable"),
        };
        // Always capture deletion fences for history navigation (TS `session-navigation.ts:48-55`).
        let flight = app.history_placements.flight(&id, session);
        let placement =
            match timeout_at(admission, flight.get_or_init(|| Placement::capture_navigation(&app, &id, session))).await
            {
                Ok(Ok(placement)) => placement,
                Ok(Err((Status::FORBIDDEN, body))) => return (Status::FORBIDDEN, body.clone()).into_response(),
                _ => return blocked("unavailable"),
            };
        // Release the heavy-memory slot across plugin/readiness waiting so slow cold worktrees
        // never starve warm sessions waiting on `WINDOW_SLOTS` / `OUTLINE_SLOTS`.
        drop(capture_slot);
        let work = async {
            let directory = match timeout_at(admission, placement.prepare_readiness(&app, &id)).await {
                Ok(Ok(directory)) => directory,
                Ok(Err(Recheck::Conflict)) => return blocked("conflict"),
                _ => return blocked("unavailable"),
            };
            let slot = match acquire_slot().await {
                Some(permit) => permit,
                None => return blocked("unavailable"),
            };
            // Revalidate after readiness while holding the navigation slot.
            match timeout_at(admission, placement.current(&app, &id, session)).await {
                Ok(Recheck::Current) => {}
                Ok(Recheck::Conflict) => return blocked("conflict"),
                _ => return blocked("unavailable"),
            }
            if !timeout_at(admission, placement.operation_current(&app, &id)).await.unwrap_or(false) {
                return blocked("unavailable");
            }
            let rpc_limit = 24 * 1024 * 1024 + 64 * 1024;
            // Outline expands JSON into a `Value` tree. Window projects bytes in place,
            // with up to 8 MiB more for decoding one deferred image URI.
            let reserve_bytes =
                if action == "window" { rpc_limit + if defer { 8 * 1024 * 1024 } else { 0 } } else { 56 * 1024 * 1024 };
            let mut mem = {
                let workspace_closed = async {
                    loop {
                        let notified = app.workspace_closed.notified();
                        if !placement.operation_current_fast(&app, &id) {
                            return;
                        }
                        notified.await;
                    }
                };
                tokio::select! {
                    biased;
                    _ = workspace_closed => return blocked("unavailable"),
                    permit = timeout_at(admission, crate::shared::reserve_response_memory(pool, reserve_bytes)) => {
                        match permit {
                            Ok(Ok(permit)) => Some(permit),
                            _ => return blocked("unavailable"),
                        }
                    }
                }
            };
            let filtered_input = window_filter.as_ref().map(|filter| {
                let mut payload = input.clone();
                if let Some(map) = payload.as_object_mut() {
                    if reference {
                        map.insert("referenceFiles".into(), Value::Bool(true));
                    }
                    map.insert("filter".into(), filter.clone());
                }
                payload
            });
            let rpc_input = filtered_input.as_ref().unwrap_or(&input);
            let rpc_failure = |status: Status| {
                if action == "outline" && status == Status::GATEWAY_TIMEOUT {
                    return status.into_response();
                }
                blocked("unavailable")
            };
            let (mut status, mut body) = match rpc_with_limit(
                &app,
                &placement.endpoint,
                directory,
                method,
                rpc_input,
                NAVIGATION_RPC_BUDGET,
                rpc_limit,
            )
            .await
            {
                Ok(reply) => reply,
                Err(status) => return rpc_failure(status),
            };
            let fallback_method = if action == "outline" {
                Some("outline")
            } else if window_filter.is_some() {
                Some(fallback_window_method)
            } else {
                None
            };
            if let Some(fallback_method) = fallback_method
                && matches!(status, Status::BAD_REQUEST | Status::NOT_FOUND)
            {
                let fallback_check = Instant::now() + NAVIGATION_PUBLICATION_BUDGET;
                let fallback = if body.len() > 32 * 1024 {
                    let Ok(Ok((found, returned_body, returned_mem))) = timeout_at(
                        fallback_check,
                        project(move |cancel| {
                            let found = parse_envelope(&body, || !cancel.is_cancelled()).is_some_and(|envelope| {
                                raw_str_eq(envelope.tag, "RpcError")
                                    && raw_str_eq(envelope.kind, "rpc.method_not_found")
                            });
                            (found, body, mem)
                        }),
                    )
                    .await
                    else {
                        return blocked("unavailable");
                    };
                    body = returned_body;
                    mem = returned_mem;
                    found
                } else {
                    parse_envelope(&body, || true).is_some_and(|envelope| {
                        raw_str_eq(envelope.tag, "RpcError") && raw_str_eq(envelope.kind, "rpc.method_not_found")
                    })
                };
                if fallback {
                    // Release the first RPC buffer before reading the fallback so two ~24 MiB
                    // bodies never coexist under a single reservation.
                    body.clear();
                    body.shrink_to_fit();
                    let recheck = async {
                        #[cfg(test)]
                        readiness_tests::hold_recheck("fallback").await;
                        placement.current(&app, &id, session).await
                    };
                    match timeout_at(fallback_check, recheck).await {
                        Ok(Recheck::Current) => {}
                        Ok(Recheck::Conflict) => return blocked("conflict"),
                        _ => return blocked("unavailable"),
                    }
                    (status, body) = match rpc_with_limit(
                        &app,
                        &placement.endpoint,
                        directory,
                        fallback_method,
                        &input,
                        NAVIGATION_RPC_BUDGET,
                        rpc_limit,
                    )
                    .await
                    {
                        Ok(reply) => reply,
                        Err(status) => return rpc_failure(status),
                    };
                }
            }
            let publication = Instant::now() + NAVIGATION_PUBLICATION_BUDGET;
            let body_len = body.len();
            // Disconnect drops the navigation slot with this request. A running projection
            // retains its memory reservation until it drops its buffers.
            let (projected, mut mem) = if body_len > 32 * 1024 {
                let (action_owned, id_owned, session_owned) = (action.clone(), id.clone(), session.to_owned());
                match timeout_at(
                    publication,
                    project(move |cancel| {
                        let result = process_history_payload(
                            status,
                            body,
                            &action_owned,
                            &id_owned,
                            &session_owned,
                            reference,
                            defer,
                            || !cancel.is_cancelled(),
                        );
                        (result, mem)
                    }),
                )
                .await
                {
                    Ok(Ok(triple)) => triple,
                    _ => return blocked("unavailable"),
                }
            } else {
                (process_history_payload(status, body, &action, &id, session, reference, defer, || true), mem)
            };
            if defer || body_len > 32 * 1024 {
                let keep_bytes = projected.as_ref().map_or(0, |(p, _)| p.len().saturating_add(4096));
                let keep_units =
                    if keep_bytes == 0 { 0 } else { crate::shared::response_memory_units(pool, keep_bytes) as usize };
                if keep_units == 0 {
                    mem = None;
                } else if let Some(permit) = &mut mem {
                    let excess = permit.num_permits().saturating_sub(keep_units);
                    if excess > 0 {
                        let _ = permit.split(excess);
                    }
                }
            } else {
                mem = None;
            }
            // Match TS `session-navigation.ts:86-91` exact error priority:
            // 1) RPC schema parse failure -> `blocked/unavailable`
            // 2) Final session/revert revalidation -> `blocked/conflict`
            // 3) Invalid `reference-v1` user files -> `blocked/unavailable`
            let (payload, refs_valid) = match projected {
                Ok(pair) => pair,
                Err(invalid_response) => return invalid_response,
            };
            let recheck = async {
                #[cfg(test)]
                readiness_tests::hold_recheck("publication").await;
                placement.current(&app, &id, session).await
            };
            match timeout_at(publication, recheck).await {
                Ok(Recheck::Current) => {}
                Ok(Recheck::Conflict) => return blocked("conflict"),
                _ => return blocked("unavailable"),
            }
            if !refs_valid {
                return blocked("unavailable");
            }
            drop(slot);
            if principal.live().is_err() {
                return crate::auth::unauthorized().into_response();
            }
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
            if parts.headers.contains_key("x-codenomad-history-placement")
                && let Ok(stamp) = axum::http::HeaderValue::from_str(&placement.history_stamp())
            {
                response.headers_mut().insert("x-codenomad-history-placement", stamp);
            }
            let write_abort = crate::shared::materialized_stream_abort(principal.0.clone(), HISTORY_STREAM_MAX);
            response.extensions_mut().insert(crate::shared::CancelWrite::new(write_abort));
            response
        };
        tokio::select! {
            biased;
            _ = app.native.wait_retired(&placement.endpoint) => blocked("unavailable"),
            response = work => response,
        }
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => Err(crate::auth::unauthorized()),
        response = request => Ok(response),
    }
}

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
            let directory = match placement.ready(&app, &id, &session).await {
                Ok(directory) => directory,
                Err(Recheck::Conflict) => return Err(error(Status::CONFLICT, "Session location changed")),
                Err(_) => return Err(missing()),
            };
            let mut input = json!({"sessionID":session,"messageID":message,"fileIndex":index,"sha256":sha});
            let (status, body) =
                rpc(&app, &placement.endpoint, directory, "sessionAttachment", &input).await.map_err(|_| missing())?;
            if !status.is_success() {
                return Err(missing());
            }
            let output: Value = serde_json::from_slice(&body).map_err(|_| missing())?;
            let output = &output["output"];
            if !valid_attachment_output(output) {
                return Err(missing());
            }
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
            input["confirm"] = true.into();
            let (status, reply) =
                rpc(&app, &placement.endpoint, directory, "sessionAttachment", &input).await.map_err(|_| missing())?;
            let reply: Value = serde_json::from_slice(&reply).map_err(|_| missing())?;
            if !status.is_success()
                || !valid_attachment_output(&reply["output"])
                || reply["output"]["status"] != "current"
            {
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
        result = tokio::time::timeout(Duration::from_secs(15), request) => result.unwrap_or_else(|_| Err(missing())),
    }
}

#[test]
fn directory_anchor_accepts_existing_or_missing_descendant_and_rejects_files() {
    use crate::worktrees::ownership::directory_anchor;
    let dir = crate::shared::test_dir("media-anchor");
    let file = dir.join("leaf.txt");
    std::fs::write(&file, "x").unwrap();
    assert_eq!(directory_anchor(&dir), Ok(Some(dir.as_path())));
    assert_eq!(directory_anchor(&dir.join("missing").join("nested")), Ok(Some(dir.as_path())));
    assert_eq!(directory_anchor(&file), Ok(None));
    assert_eq!(directory_anchor(&file.join("child")), Ok(None));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_outline_reservation_leaves_room_for_a_maximum_deferred_window() {
    use crate::shared::{ResponsePool, reserve_response_memory};
    let _outline = reserve_response_memory(ResponsePool::HistoryOutline, 56 * 1024 * 1024).await.unwrap();
    let _window = tokio::time::timeout(
        Duration::from_secs(1),
        reserve_response_memory(ResponsePool::HistoryWindow, 32 * 1024 * 1024 + 64 * 1024),
    )
    .await
    .expect("outline must not block window admission")
    .unwrap();
}
