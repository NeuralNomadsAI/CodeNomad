//! `POST /api/workspaces/:id/session-history/:action`: history navigation through the
//! native read-only SQLite outline reader (`outline`) with plugin fallback, and through the
//! session-pruning plugin for `outlinePreview` and `window`, schema-checked both ways.
mod native;
pub(crate) use native::{database, storage::open_readonly};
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
    let (status, mut body) = rpc_with_limit(app, endpoint, directory, method, input, timeout, 24 * 1024 * 1024).await?;
    body.shrink_to_fit();
    Ok((status, body.into()))
}

pub(super) async fn rpc_with_limit(
    app: &App,
    endpoint: &crate::opencode::Endpoint,
    directory: &str,
    method: &str,
    input: &Value,
    timeout: Duration,
    limit: usize,
) -> Result<(Status, Vec<u8>), ()> {
    let response = app
        .native
        .client
        .post(endpoint.url.join(&format!("/api/rpc/codenomad.session-pruning/{method}")).map_err(|_| ())?)
        .basic_auth("opencode", Some(&endpoint.password))
        .query(&[("location[directory]", directory)])
        .json(&json!({"input": input}))
        .timeout(timeout)
        .send()
        .await
        .map_err(|_| ())?;
    let status = response.status();
    Ok((status, crate::opencode::read_bytes(response, limit).await?))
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

const OUTLINE_TOOLS: &str = "outlineLayoutToolsV1";
pub(crate) const OUTLINE_TOOLS_HEADER: &str = "x-codenomad-outline-tools";

pub(crate) fn wants_outline_tools(headers: &axum::http::HeaderMap) -> bool {
    let mut versions = headers.get_all(OUTLINE_TOOLS_HEADER).into_iter();
    versions.next().is_some_and(|v| v == "1") && versions.next().is_none()
}

fn outline_methods(headers: &axum::http::HeaderMap) -> &'static [&'static str] {
    if wants_outline_tools(headers) {
        &[OUTLINE_TOOLS, "outlineLayout", "outline"]
    } else {
        &["outlineLayout", "outline"]
    }
}

#[derive(Debug, PartialEq, Eq)]
enum RpcFailure {
    MissingMethod,
    Unavailable,
}

fn rpc_failure(body: &[u8], current: impl Fn() -> bool + Copy) -> Option<RpcFailure> {
    let envelope = parse_envelope(body, current)?;
    if envelope.output.is_some() || !raw_str_eq(envelope.tag, "RpcError") {
        return None;
    }
    if raw_str_eq(envelope.kind, "rpc.method_not_found") {
        Some(RpcFailure::MissingMethod)
    } else if raw_str_eq(envelope.kind, "rpc.unavailable") {
        Some(RpcFailure::Unavailable)
    } else {
        None
    }
}

#[test]
fn outline_tools_require_explicit_opt_in_and_declared_missing_methods() {
    let mut headers = axum::http::HeaderMap::new();
    let legacy = &["outlineLayout", "outline"];
    assert_eq!(outline_methods(&headers), legacy);
    headers.insert("x-codenomad-outline-tools", "2".parse().unwrap());
    assert_eq!(outline_methods(&headers), legacy);
    headers.insert("x-codenomad-outline-tools", "1".parse().unwrap());
    assert_eq!(outline_methods(&headers), &["outlineLayoutToolsV1", "outlineLayout", "outline"]);
    headers.append("x-codenomad-outline-tools", "1".parse().unwrap());
    assert_eq!(outline_methods(&headers), legacy);
    let failure = |body: &[u8]| rpc_failure(body, || true);
    assert_eq!(failure(br#"{"_tag":"RpcError","type":"rpc.method_not_found"}"#), Some(RpcFailure::MissingMethod));
    assert_eq!(failure(br#"{"_tag":"RpcError","type":"rpc.unavailable"}"#), Some(RpcFailure::Unavailable));
    assert_eq!(failure(br#"{"type":"rpc.method_not_found"}"#), None);
    assert_eq!(failure(br#"{"_tag":"RpcError","type":"rpc.method_not_found","output":{}}"#), None);
}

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
    let window_methods = ["windowFilteredV1", if reference { "windowUserFilesV1" } else { "window" }];
    let (methods, limit): (&[&'static str], usize) = match action.as_str() {
        "outline" => (outline_methods(req.headers()), 96 * 1024),
        "outlinePreview" => (&["outlinePreview"], 8192),
        "window" => (&window_methods[usize::from(window_filter.is_none())..], 8192),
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
    let schema = crate::sessions::contracts::get(&action, false);
    let input = parsed.filter(|i| crate::sessions::contracts::valid(schema, i)).ok_or_else(invalid)?;
    let session = input["sessionID"].as_str().ok_or_else(invalid)?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let request = async {
        // Bound concurrent 16 MiB `session.get` admissions, 24 MiB RPC reads, and
        // `spawn_blocking` parses across all three navigation actions (`window`, `outline`,
        // `outlinePreview`).
        static WINDOW_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
        static OUTLINE_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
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
            tokio::select! {
                biased;
                _ = app.wait_workspace_closed(&initial_workspace) => None,
                permit = slots.acquire() => permit.ok(),
            }
        };
        let capture_slot = match acquire_slot().await {
            Some(permit) => permit,
            None => return blocked("unavailable"),
        };
        // Always capture deletion fences for history navigation (TS `session-navigation.ts:48-55`).
        let flight = app.history_placements.flight(&id, session);
        let placement = match flight.get_or_init(|| Placement::capture_navigation(&app, &id, session)).await {
            Ok(placement) => placement,
            Err((Status::FORBIDDEN, body)) => return (Status::FORBIDDEN, body.clone()).into_response(),
            Err(_) => return blocked("unavailable"),
        };
        let work = async {
            let reserve_mem = |reserve_bytes: usize| {
                let app = &app;
                let id = &id;
                async move {
                    let workspace_closed = async {
                        loop {
                            let notified = app.workspace_closed.notified();
                            if !placement.operation_current_fast(app, id) {
                                return;
                            }
                            notified.await;
                        }
                    };
                    tokio::select! {
                        biased;
                        _ = workspace_closed => None,
                        permit = crate::shared::reserve_response_memory(pool, reserve_bytes) => permit.ok(),
                    }
                }
            };
            let finish_response = |payload: Bytes, mem: Option<tokio::sync::OwnedSemaphorePermit>| -> Response {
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
                if parts.headers.contains_key("x-codenomad-history-placement")
                    && let Ok(stamp) = axum::http::HeaderValue::from_str(&placement.history_stamp())
                {
                    response.headers_mut().insert("x-codenomad-history-placement", stamp);
                }
                let write_abort = crate::shared::materialized_stream_abort(principal.0.clone(), HISTORY_STREAM_MAX);
                response.extensions_mut().insert(crate::shared::CancelWrite::new(write_abort));
                response
            };
            let trim_mem = |mut mem: Option<tokio::sync::OwnedSemaphorePermit>, payload_len: usize| {
                let keep_bytes = payload_len.saturating_add(4096);
                let keep_units =
                    if keep_bytes == 0 { 0 } else { crate::shared::response_memory_units(pool, keep_bytes) as usize };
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
            };
            let rpc_limit = 24 * 1024 * 1024 + 64 * 1024;
            // Window projects bytes in place, with up to 8 MiB more for decoding one deferred image URI.
            let reserve_bytes =
                if action == "window" { rpc_limit + if defer { 8 * 1024 * 1024 } else { 0 } } else { 56 * 1024 * 1024 };
            if action == "outline" {
                let mode = if wants_outline_tools(&parts.headers) {
                    native::LayoutMode::Tools
                } else {
                    native::LayoutMode::Layout
                };
                if let Some(plan) = native::prepare_outline(&app, session, &placement, &input, mode, deadline).await {
                    let native_mem = match reserve_mem(reserve_bytes).await {
                        Some(permit) => Some(permit),
                        None => return blocked("unavailable"),
                    };
                    match native::execute_outline(&app, &placement.endpoint, plan, native_mem).await {
                        native::NativeOutcome::Ready { payload, db_time_updated, ticket, mem } => {
                            let mem = if payload.len() > 32 * 1024 { trim_mem(mem, payload.len()) } else { None };
                            match placement.latest(&app, &id, session).await {
                                Ok(newest) if newest.get("revert") != placement.source().get("revert") => {
                                    return blocked("conflict");
                                }
                                Ok(newest) => {
                                    if native::confirm_after_read(
                                        app.native.generation(),
                                        &ticket,
                                        db_time_updated,
                                        &newest,
                                    ) {
                                        drop(capture_slot);
                                        return finish_response(payload, mem);
                                    }
                                    // Post-read timestamp bracket failed (e.g. daemon on restored backup):
                                    // drop native result and fall back cleanly to the plugin.
                                    drop(mem);
                                }
                                Err((Status::CONFLICT, _)) => return blocked("conflict"),
                                Err(_) => return blocked("unavailable"),
                            }
                        }
                        native::NativeOutcome::Cancelled { .. } => return blocked("unavailable"),
                        native::NativeOutcome::Fallback { mem } => drop(mem),
                    }
                }
            }
            let (directory, mut used_cached_readiness, mut slot) =
                if let Some(directory) = placement.check_cached_readiness(&app, &id).await {
                    (directory, true, Some(capture_slot))
                } else {
                    // Release the heavy-memory slot across plugin/readiness waiting so slow cold
                    // worktrees never starve warm sessions waiting on `WINDOW_SLOTS` / `OUTLINE_SLOTS`.
                    drop(capture_slot);
                    let directory = match placement.prepare_readiness_until(&app, &id, deadline).await {
                        Ok(directory) => directory,
                        Err(Recheck::Conflict) => return blocked("conflict"),
                        Err(_) => return blocked("unavailable"),
                    };
                    let slot = match acquire_slot().await {
                        Some(permit) => permit,
                        None => return blocked("unavailable"),
                    };
                    // Revalidate after cold readiness while holding the navigation slot.
                    match placement.current(&app, &id, session).await {
                        Recheck::Current => {}
                        Recheck::Conflict => return blocked("conflict"),
                        Recheck::Unavailable => return blocked("unavailable"),
                    }
                    (directory, false, Some(slot))
                };
            let mut mem = match reserve_mem(reserve_bytes).await {
                Some(permit) => Some(permit),
                None => return blocked("unavailable"),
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
            let mut remaining = methods;
            let mut rpc_input = filtered_input.as_ref().unwrap_or(&input);
            let (method, status, body) = loop {
                let Some((&method, fallback)) = remaining.split_first() else { return blocked("unavailable") };
                let rpc_timeout = deadline.saturating_duration_since(tokio::time::Instant::now());
                if rpc_timeout.is_zero() {
                    return blocked("unavailable");
                }
                let Ok((status, body)) =
                    rpc_with_limit(&app, &placement.endpoint, directory, method, rpc_input, rpc_timeout, rpc_limit)
                        .await
                else {
                    if used_cached_readiness {
                        placement.invalidate_cached_readiness(&app);
                    }
                    return blocked("unavailable");
                };
                if !matches!(status, Status::BAD_REQUEST | Status::NOT_FOUND) {
                    break (method, status, body);
                }
                // Release each failed response before reading the next under the same reservation.
                let failure = if body.len() > 32 * 1024 {
                    let Ok((found, returned_mem)) =
                        project(move |cancel| (rpc_failure(&body, || !cancel.is_cancelled()), mem)).await
                    else {
                        return blocked("unavailable");
                    };
                    mem = returned_mem;
                    found
                } else {
                    rpc_failure(&body, || true)
                };
                match failure {
                    Some(RpcFailure::MissingMethod) if !fallback.is_empty() => {
                        remaining = fallback;
                        rpc_input = &input;
                    }
                    Some(_) if used_cached_readiness => {
                        used_cached_readiness = false;
                        placement.invalidate_cached_readiness(&app);
                        drop(mem.take());
                        drop(slot.take());
                        match placement.prepare_readiness_until(&app, &id, deadline).await {
                            Ok(_) => {}
                            Err(Recheck::Conflict) => return blocked("conflict"),
                            Err(_) => return blocked("unavailable"),
                        }
                        slot = acquire_slot().await;
                        if slot.is_none() {
                            return blocked("unavailable");
                        }
                    }
                    _ => return blocked("unavailable"),
                }
                match placement.current(&app, &id, session).await {
                    Recheck::Current => {}
                    Recheck::Conflict => return blocked("conflict"),
                    Recheck::Unavailable => return blocked("unavailable"),
                }
                if mem.is_none() {
                    mem = reserve_mem(reserve_bytes).await;
                    if mem.is_none() {
                        return blocked("unavailable");
                    }
                }
            };
            let body_len = body.len();
            // Disconnect drops the navigation slot with this request. A running projection
            // retains its memory reservation until it drops its buffers.
            let (projected, mem) = if body_len > 32 * 1024 {
                let (id_owned, session_owned) = (id.clone(), session.to_owned());
                match project(move |cancel| {
                    let result = process_history_payload(
                        status,
                        body,
                        method,
                        &id_owned,
                        &session_owned,
                        reference,
                        defer,
                        || !cancel.is_cancelled(),
                    );
                    (result, mem)
                })
                .await
                {
                    Ok(triple) => triple,
                    Err(_) => return blocked("unavailable"),
                }
            } else {
                (process_history_payload(status, body, method, &id, session, reference, defer, || true), mem)
            };
            let mem = if defer || body_len > 32 * 1024 {
                projected.as_ref().ok().and_then(|(p, _)| trim_mem(mem, p.len()))
            } else {
                None
            };
            // Match TS `session-navigation.ts:86-91` exact error priority:
            // 1) RPC schema parse failure -> `blocked/unavailable`
            // 2) Final session/revert revalidation -> `blocked/conflict`
            // 3) Invalid `reference-v1` user files -> `blocked/unavailable`
            let (payload, refs_valid) = match projected {
                Ok(pair) => pair,
                Err(invalid_response) => return invalid_response,
            };
            match placement.current(&app, &id, session).await {
                Recheck::Current => {}
                Recheck::Conflict => return blocked("conflict"),
                Recheck::Unavailable => return blocked("unavailable"),
            }
            if !refs_valid {
                return blocked("unavailable");
            }
            drop(slot);
            finish_response(payload, mem)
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
        result = tokio::time::timeout_at(deadline, request) => Ok(result.unwrap_or_else(|_| blocked("unavailable"))),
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
