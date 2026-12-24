//! The native reader's answer to a navigation read.
use super::{
    Navigation, RPC_LIMIT, Read,
    plugin_reply::{navigation_slot, recheck},
};
use crate::sessions::history::{
    Recheck, native,
    payload::{blocked, process_native_window_payload},
    project, wants_outline_tools,
};
use axum::{http::StatusCode as Status, response::Response};
use bytes::Bytes;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, SemaphorePermit};

/// The longest a window waits for its native reservation before taking the plugin's smaller one.
const POOL_WAIT: Duration = Duration::from_secs(1);

/// `None` leaves the request to the plugin, `slot` still held.
pub(super) async fn answer(
    navigation: &Navigation<'_>,
    slot: &mut Option<SemaphorePermit<'static>>,
) -> Option<Response> {
    let read = navigation.read;
    let kind = kind(read)?;
    // A proof can take the whole request: no slot is held while one is made.
    let release = || *slot = None;
    let plan =
        native::prepare(&read.app, &read.session, navigation.placement, &read.input, kind, read.deadline, release)
            .await;
    if slot.is_none() {
        match navigation_slot(navigation).await {
            Ok(taken) => *slot = Some(taken),
            Err(refused) => return Some(refused),
        }
        if let Err(refused) = recheck(navigation).await {
            return Some(refused);
        }
    }
    let plan = plan?;
    let native_mem = match reserve(navigation).await {
        Ok(permit) => permit?,
        Err(refused) => return Some(refused),
    };
    match native::execute(&read.app, &navigation.placement.endpoint, plan, Some(native_mem)).await {
        native::NativeOutcome::Ready { payload, db_time_updated, ticket, mem } => {
            let (payload, refs_valid, mem) = match project_payload(navigation, payload, mem).await {
                Ok(projected) => projected,
                Err(refused) => return Some(refused),
            };
            confirm(navigation, kind, &ticket, db_time_updated, payload, refs_valid, mem).await
        }
        native::NativeOutcome::Cancelled { .. } => Some(blocked("unavailable")),
        native::NativeOutcome::Fallback { mem } => {
            drop(mem);
            // A session that moved under the read is a conflict, whoever reads it.
            match navigation.placement.current(&read.app, &read.id, &read.session).await {
                Recheck::Conflict => Some(blocked("conflict")),
                _ => None,
            }
        }
    }
}

/// The native read of this action; `None` when only the plugin can answer.
fn kind(read: &Read) -> Option<native::NativeRequestKind> {
    match read.action.as_str() {
        "outline" => Some(native::NativeRequestKind::Outline(if wants_outline_tools(&read.headers) {
            native::LayoutMode::Tools
        } else {
            native::LayoutMode::Layout
        })),
        "outlinePreview" => Some(native::NativeRequestKind::OutlinePreview),
        // A filter the native reader cannot represent stays with the plugin.
        "window" => match read.route.window_filter.as_ref().map(native::WindowFilter::from_json) {
            Some(None) => None,
            filter => Some(native::NativeRequestKind::Window {
                reference_files: read.route.reference,
                filter: filter.flatten(),
            }),
        },
        _ => None,
    }
}

/// The native read's reservation; `Ok(None)` leaves the request to the plugin's smaller one.
async fn reserve(navigation: &Navigation<'_>) -> Result<Option<OwnedSemaphorePermit>, Response> {
    let reserve_bytes = navigation.reserve_bytes();
    // Native window bounds output + live single-message DOM <= 32 MiB, reserving at most
    // origin/dev's deferred ceiling (32 MiB + 64 KiB) so ~8 MiB stays free for streaming.
    let native_reserve_bytes =
        if navigation.read.action == "window" { RPC_LIMIT + 8 * 1024 * 1024 } else { reserve_bytes };
    if native_reserve_bytes > reserve_bytes {
        let reservation = navigation.reserve_memory(native_reserve_bytes);
        // The plugin keeps half of what is left of the request.
        let left = navigation.read.deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(POOL_WAIT.min(left / 2), reservation).await {
            Ok(Some(permit)) => Ok(Some(permit)),
            Ok(None) => Err(blocked("unavailable")),
            // Pool is busy with slow streaming responses: fall back to the smaller plugin
            // reservation instead of blocking WINDOW_SLOTS or failing as unavailable.
            Err(_) => {
                native::log_fallback_once(navigation.read.app.native.generation(), "window", "memory_busy");
                Ok(None)
            }
        }
    } else {
        match navigation.reserve_memory(native_reserve_bytes).await {
            Some(permit) => Ok(Some(permit)),
            None => Err(blocked("unavailable")),
        }
    }
}

/// A window's file references and deferred media, large payloads on a blocking thread.
async fn project_payload(
    navigation: &Navigation<'_>,
    payload: Vec<u8>,
    mem: Option<OwnedSemaphorePermit>,
) -> Result<(Bytes, bool, Option<OwnedSemaphorePermit>), Response> {
    let read = navigation.read;
    if read.action != "window" {
        let payload = Bytes::from(payload);
        let mem = if payload.len() > 32 * 1024 { navigation.trim_memory(mem, payload.len()) } else { None };
        return Ok((payload, true, mem));
    }
    let (reference, defer) = (read.route.reference, read.route.defer);
    let body_len = payload.len();
    let (projected, mem) = if body_len > 32 * 1024 {
        let (id_owned, session_owned) = (read.id.clone(), read.session.clone());
        match project(move |cancel| {
            let result = process_native_window_payload(payload, &id_owned, &session_owned, reference, defer, || {
                !cancel.is_cancelled()
            });
            (result, mem)
        })
        .await
        {
            Ok(pair) => pair,
            Err(_) => return Err(blocked("unavailable")),
        }
    } else {
        (process_native_window_payload(payload, &read.id, &read.session, reference, defer, || true), mem)
    };
    let mem = if defer || body_len > 32 * 1024 {
        projected.as_ref().ok().and_then(|(p, _)| navigation.trim_memory(mem, p.len()))
    } else {
        None
    };
    let (payload, refs_valid) = projected?;
    Ok((payload, refs_valid, mem))
}

/// Serves the native payload when the session did not move during the read.
async fn confirm(
    navigation: &Navigation<'_>,
    kind: native::NativeRequestKind,
    ticket: &native::NativeTicket,
    db_time_updated: i64,
    payload: Bytes,
    refs_valid: bool,
    mem: Option<OwnedSemaphorePermit>,
) -> Option<Response> {
    let (read, placement) = (navigation.read, navigation.placement);
    match placement.latest(&read.app, &read.id, &read.session).await {
        Ok(newest) if newest.get("revert") != placement.source().get("revert") => Some(blocked("conflict")),
        Ok(newest) => {
            if native::confirm_after_read(read.app.native.generation(), kind.label(), ticket, db_time_updated, &newest)
            {
                if !refs_valid {
                    return Some(blocked("unavailable"));
                }
                return Some(navigation.finish_response(payload, mem));
            }
            // Post-read timestamp bracket failed (e.g. daemon on restored backup):
            // drop native result and fall back cleanly to the plugin.
            drop(mem);
            None
        }
        Err((Status::CONFLICT, _)) => Some(blocked("conflict")),
        Err(_) => Some(blocked("unavailable")),
    }
}
