//! The bundled plugin's answer to a navigation read: readiness, the method the plugin declares,
//! then the schema-checked projection.
use super::{Navigation, RPC_LIMIT, acquire_slot};
use crate::sessions::history::{
    Recheck, RpcFailure,
    payload::{blocked, process_history_payload},
    project, rpc_failure, rpc_with_limit, unanswerable,
};
use axum::{
    Json,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::sync::{OwnedSemaphorePermit, SemaphorePermit};

/// What the request holds while the plugin answers.
struct Held<'a> {
    directory: &'a str,
    /// The readiness comes from the cache, unproven by this request.
    cached: bool,
    slot: Option<SemaphorePermit<'static>>,
    mem: Option<OwnedSemaphorePermit>,
}

/// The payload and whether its file references hold, or the refusal of the RPC's answer.
type Projection = Result<(Bytes, bool), Response>;

pub(super) async fn answer(navigation: &Navigation<'_>, slot: SemaphorePermit<'static>) -> Response {
    match reply(navigation, slot).await {
        Ok(response) | Err(response) => response,
    }
}

async fn reply(navigation: &Navigation<'_>, slot: SemaphorePermit<'static>) -> Result<Response, Response> {
    let mut held = ready(navigation, slot).await?;
    held.mem = Some(reserve(navigation).await?);
    let (method, status, body) = call(navigation, &mut held).await?;
    let body_len = body.len();
    // Disconnect drops the navigation slot with this request. A running projection
    // retains its memory reservation until it drops its buffers.
    let (projected, mem) = project_payload(navigation, method, status, body, held.mem.take()).await?;
    let mem = if navigation.read.route.defer || body_len > 32 * 1024 {
        projected.as_ref().ok().and_then(|(p, _)| navigation.trim_memory(mem, p.len()))
    } else {
        None
    };
    // Match TS `session-navigation.ts:86-91` exact error priority:
    // 1) RPC schema parse failure -> `blocked/unavailable`
    // 2) Final session/revert revalidation -> `blocked/conflict`
    // 3) Invalid `reference-v1` user files -> `blocked/unavailable`
    let (payload, refs_valid) = projected?;
    recheck(navigation).await?;
    if !refs_valid {
        return Err(blocked("unavailable"));
    }
    drop(held.slot);
    Ok(navigation.finish_response(payload, mem))
}

/// The plugin's readiness: cached, or proven without holding the slot.
async fn ready<'a>(navigation: &Navigation<'a>, slot: SemaphorePermit<'static>) -> Result<Held<'a>, Response> {
    let read = navigation.read;
    if let Some(directory) = navigation.placement.check_cached_readiness(&read.app, &read.id).await {
        return Ok(Held { directory, cached: true, slot: Some(slot), mem: None });
    }
    // Release the heavy-memory slot across plugin/readiness waiting so slow cold
    // worktrees never starve warm sessions waiting on `WINDOW_SLOTS` / `OUTLINE_SLOTS`.
    drop(slot);
    let directory = prepare_readiness(navigation).await?;
    let slot = navigation_slot(navigation).await?;
    // Revalidate after cold readiness while holding the navigation slot.
    recheck(navigation).await?;
    Ok(Held { directory, cached: false, slot: Some(slot), mem: None })
}

async fn prepare_readiness<'a>(navigation: &Navigation<'a>) -> Result<&'a str, Response> {
    let read = navigation.read;
    match navigation.placement.prepare_readiness_until(&read.app, &read.id, read.deadline).await {
        Ok(directory) => Ok(directory),
        Err(Recheck::Conflict) => Err(blocked("conflict")),
        Err(_) => Err(unanswered(navigation).await),
    }
}

/// Blocked because no plugin answered, with the cause when neither it nor the native reader ever can.
async fn unanswered(navigation: &Navigation<'_>) -> Response {
    let read = navigation.read;
    let directory = navigation.placement.source()["location"]["directory"].as_str();
    let cause = match directory {
        Some(directory) => unanswerable(&read.app, &navigation.placement.endpoint, directory, read.deadline).await,
        None => None,
    };
    match cause {
        Some(cause) => Json(json!({"status":"blocked","reason":"unavailable","cause":cause})).into_response(),
        None => blocked("unavailable"),
    }
}

pub(super) async fn navigation_slot(navigation: &Navigation<'_>) -> Result<SemaphorePermit<'static>, Response> {
    acquire_slot(&navigation.read.app, navigation.workspace, navigation.slots)
        .await
        .ok_or_else(|| blocked("unavailable"))
}

pub(super) async fn recheck(navigation: &Navigation<'_>) -> Result<(), Response> {
    let read = navigation.read;
    match navigation.placement.current(&read.app, &read.id, &read.session).await {
        Recheck::Current => Ok(()),
        Recheck::Conflict => Err(blocked("conflict")),
        Recheck::Unavailable => Err(blocked("unavailable")),
    }
}

async fn reserve(navigation: &Navigation<'_>) -> Result<OwnedSemaphorePermit, Response> {
    navigation.reserve_memory(navigation.reserve_bytes()).await.ok_or_else(|| blocked("unavailable"))
}

/// The answer of the first method the plugin declares.
async fn call(navigation: &Navigation<'_>, held: &mut Held<'_>) -> Result<(&'static str, Status, Vec<u8>), Response> {
    let read = navigation.read;
    let filtered_input = read.route.window_filter.as_ref().map(|filter| {
        let mut payload = read.input.clone();
        if let Some(map) = payload.as_object_mut() {
            if read.route.reference {
                map.insert("referenceFiles".into(), Value::Bool(true));
            }
            map.insert("filter".into(), filter.clone());
        }
        payload
    });
    let mut remaining = read.route.methods;
    let mut rpc_input = filtered_input.as_ref().unwrap_or(&read.input);
    loop {
        let Some((&method, fallback)) = remaining.split_first() else { return Err(blocked("unavailable")) };
        let rpc_timeout = read.deadline.saturating_duration_since(tokio::time::Instant::now());
        if rpc_timeout.is_zero() {
            return Err(blocked("unavailable"));
        }
        let endpoint = &navigation.placement.endpoint;
        let Ok((status, body)) =
            rpc_with_limit(&read.app, endpoint, held.directory, method, rpc_input, rpc_timeout, RPC_LIMIT).await
        else {
            if held.cached {
                navigation.placement.invalidate_cached_readiness(&read.app);
            }
            return Err(blocked("unavailable"));
        };
        if !matches!(status, Status::BAD_REQUEST | Status::NOT_FOUND) {
            return Ok((method, status, body));
        }
        // Release each failed response before reading the next under the same reservation.
        let found = failure(body, &mut held.mem).await?;
        match found {
            Some(RpcFailure::MissingMethod) if !fallback.is_empty() => {
                remaining = fallback;
                rpc_input = &read.input;
            }
            Some(_) if held.cached => prove_again(navigation, held).await?,
            _ => {
                // Finding the cause reads no response: others get the slot and the memory meanwhile.
                drop(held.mem.take());
                drop(held.slot.take());
                return Err(unanswered(navigation).await);
            }
        }
        recheck(navigation).await?;
        if held.mem.is_none() {
            held.mem = Some(reserve(navigation).await?);
        }
    }
}

/// Why the plugin refused the call, large answers classified on a blocking thread.
async fn failure(body: Vec<u8>, mem: &mut Option<OwnedSemaphorePermit>) -> Result<Option<RpcFailure>, Response> {
    if body.len() <= 32 * 1024 {
        return Ok(rpc_failure(&body, || true));
    }
    let taken = mem.take();
    let Ok((found, returned)) = project(move |cancel| (rpc_failure(&body, || !cancel.is_cancelled()), taken)).await
    else {
        return Err(blocked("unavailable"));
    };
    *mem = returned;
    Ok(found)
}

/// Replaces a refused cached readiness, holding neither slot nor memory meanwhile.
async fn prove_again(navigation: &Navigation<'_>, held: &mut Held<'_>) -> Result<(), Response> {
    held.cached = false;
    navigation.placement.invalidate_cached_readiness(&navigation.read.app);
    drop(held.mem.take());
    drop(held.slot.take());
    prepare_readiness(navigation).await?;
    held.slot = Some(navigation_slot(navigation).await?);
    Ok(())
}

async fn project_payload(
    navigation: &Navigation<'_>,
    method: &'static str,
    status: Status,
    body: Vec<u8>,
    mem: Option<OwnedSemaphorePermit>,
) -> Result<(Projection, Option<OwnedSemaphorePermit>), Response> {
    let read = navigation.read;
    let (reference, defer) = (read.route.reference, read.route.defer);
    if body.len() <= 32 * 1024 {
        let projected =
            process_history_payload(status, body, method, &read.id, &read.session, reference, defer, || true);
        return Ok((projected, mem));
    }
    let (id_owned, session_owned) = (read.id.clone(), read.session.clone());
    project(move |cancel| {
        let result = process_history_payload(status, body, method, &id_owned, &session_owned, reference, defer, || {
            !cancel.is_cancelled()
        });
        (result, mem)
    })
    .await
    .map_err(|_| blocked("unavailable"))
}
