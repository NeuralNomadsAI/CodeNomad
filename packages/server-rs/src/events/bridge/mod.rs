//! Bridge from the daemon's event stream to the workspaces: one FIFO lane per session (or
//! location) so a slow ownership or location read never holds the others, as the TS
//! `InstanceEventQueue` does, with its budget and the reference's session location cache.
mod delivery;
mod lanes;
mod routes;
#[cfg(test)]
mod tests;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) use self::routes::Routes;
use self::{
    lanes::{Lanes, ROUTING_BYTES},
    routes::lane,
};
use super::upstream;
use crate::{App, Shared, sessions::pruned};

/// Integration notifications carry invalidation only (`integrations/events.ts:4-10`).
fn is_integration_rpc_event(kind: &str) -> bool {
    let Some(rest) = kind.strip_prefix("rpc.neuralnomads.") else { return false };
    let Some(app) = rest.strip_suffix(".status_changed").or_else(|| rest.strip_suffix(".hosts_changed")) else {
        return false;
    };
    let bytes = app.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

#[derive(Debug, PartialEq)]
enum IntegrationRelay {
    Relay(Value),
    Drop,
    Malformed,
}

fn valid_location_str(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.trim().is_empty() && !s.contains('\0'))
}

fn integration_event_for_relay(event: Value) -> IntegrationRelay {
    let Some(kind) = event["type"].as_str() else {
        return IntegrationRelay::Malformed;
    };
    if !kind.starts_with("rpc.neuralnomads.") {
        return IntegrationRelay::Relay(event);
    }
    if !is_integration_rpc_event(kind) {
        return IntegrationRelay::Drop;
    }
    let Some(raw_location) = event.get("location") else {
        return IntegrationRelay::Drop;
    };
    // Match TS `if (!event.location) return undefined` (falsy values drop).
    let falsy = match raw_location {
        Value::Null | Value::Bool(false) => true,
        Value::String(s) if s.is_empty() => true,
        Value::Number(n) if n.as_f64() == Some(0.0) => true,
        _ => false,
    };
    if falsy {
        return IntegrationRelay::Drop;
    }
    // Match TS `readLocationRef(event.location)` (`location.ts:5-12`): malformed truthy
    // location objects throw in `eventKey()` and reconnect the upstream stream.
    let Some(location) = raw_location.as_object() else {
        return IntegrationRelay::Malformed;
    };
    let Some(directory) = location.get("directory").and_then(valid_location_str) else {
        return IntegrationRelay::Malformed;
    };
    let mut sanitized_location = serde_json::Map::new();
    sanitized_location.insert("directory".into(), Value::String(directory.to_owned()));
    if let Some(workspace_id) = location.get("workspaceID") {
        let Some(ws) = valid_location_str(workspace_id) else {
            return IntegrationRelay::Malformed;
        };
        sanitized_location.insert("workspaceID".into(), Value::String(ws.to_owned()));
    }
    IntegrationRelay::Relay(json!({
        "type": kind,
        "location": Value::Object(sanitized_location),
        "data": {},
    }))
}

/// Estimates the in-memory footprint of a retained `serde_json::Value` so dense numeric/object
/// arrays cannot exceed `ROUTING_BYTES` even when their serialized JSON text is compact.
fn value_bytes(value: &Value) -> usize {
    fn visit<'a>(v: &'a Value, depth: usize, total: &mut usize, spill: &mut Vec<&'a Value>) {
        match v {
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
            Value::String(s) => *total = total.saturating_add(s.capacity()),
            Value::Array(items) => {
                *total = total.saturating_add(items.capacity().saturating_mul(std::mem::size_of::<Value>()));
                if *total > ROUTING_BYTES {
                    return;
                }
                if depth < 32 {
                    for item in items {
                        visit(item, depth + 1, total, spill);
                        if *total > ROUTING_BYTES {
                            return;
                        }
                    }
                } else {
                    spill.extend(items.iter());
                }
            }
            Value::Object(map) => {
                *total = total.saturating_add(map.len().saturating_mul(std::mem::size_of::<Value>() + 64));
                if *total > ROUTING_BYTES {
                    return;
                }
                for (k, val) in map {
                    *total = total.saturating_add(k.capacity());
                    if *total > ROUTING_BYTES {
                        return;
                    }
                    if depth < 32 {
                        visit(val, depth + 1, total, spill);
                        if *total > ROUTING_BYTES {
                            return;
                        }
                    } else {
                        spill.push(val);
                    }
                }
            }
        }
    }
    let mut total = std::mem::size_of::<Value>();
    let mut spill = Vec::new();
    visit(value, 0, &mut total, &mut spill);
    while let Some(v) = spill.pop() {
        if total > ROUTING_BYTES {
            return total;
        }
        visit(v, 0, &mut total, &mut spill);
    }
    total
}

/// Reuses the upstream wire JSON directly when it is already a single trimmed line, falling back
/// to `event.to_string()` only when the event was modified or formatted across multiple lines.
fn normalize_raw_json(raw: Option<String>, event: &Value) -> String {
    match raw {
        Some(text)
            if !text.is_empty()
                && !text.as_bytes()[0].is_ascii_whitespace()
                && !text.as_bytes()[text.len() - 1].is_ascii_whitespace()
                && memchr::memchr2(b'\n', b'\r', text.as_bytes()).is_none() =>
        {
            text
        }
        _ => event.to_string(),
    }
}

#[derive(Debug)]
enum FrameLimit {
    Sdk,
    Routing,
}

fn routing_payload(event: &mut Value, raw: Option<String>) -> Result<(Arc<str>, usize), FrameLimit> {
    const SDK_FRAME_UNITS: usize = 16 * 1024 * 1024;
    let measure = |event: &Value, wire: &str| {
        if wire.len() > SDK_FRAME_UNITS && wire.encode_utf16().count() > SDK_FRAME_UNITS {
            return Err(FrameLimit::Sdk);
        }
        // All delivery jobs share one lease for both retained representations.
        let bytes = wire.len().saturating_add(value_bytes(event));
        (bytes <= ROUTING_BYTES).then_some(bytes).ok_or(FrameLimit::Routing)
    };
    let mut wire = normalize_raw_json(raw, event);
    let bytes = match measure(event, &wire) {
        Ok(bytes) => bytes,
        Err(limit) => {
            drop(wire);
            let files = crate::sessions::user_files::projected_inbox_files(event).ok_or(limit)?;
            event["data"]["item"]["payload"]["files"] = files;
            wire = event.to_string();
            measure(event, &wire)?
        }
    };
    Ok((Arc::from(wire), bytes))
}

fn status(app: &App, next: &'static str, reason: Option<&str>) -> u64 {
    let mut store = app.inner.lock().unwrap();
    if next == "connecting" {
        store.generation += 1;
    }
    store.status = next;
    for w in &store.workspaces {
        app.emit_status(w.id, next, store.generation, reason);
    }
    store.generation
}

#[cfg(test)]
pub async fn bridge(app: Shared, shutdown: CancellationToken) {
    bridge_with_boot(app, shutdown, false).await;
}

pub async fn bridge_with_boot(app: Shared, shutdown: CancellationToken, eager_opencode: bool) {
    let routes = app.events.routes.clone();
    bridge_inner(app, shutdown, routes, eager_opencode).await;
}

#[cfg(test)]
async fn bridge_with_routes(app: Shared, shutdown: CancellationToken, routes: Arc<Routes>) {
    bridge_inner(app, shutdown, routes, false).await;
}

async fn bridge_inner(app: Shared, shutdown: CancellationToken, routes: Arc<Routes>, eager_opencode: bool) {
    // Rotate the `server.connected` daemon token whenever the underlying daemon endpoint/credentials
    // change (TS `instance-events.ts:203-210`).
    let mut daemon_source: Option<(String, String)> = None;
    loop {
        if shutdown.is_cancelled() {
            return;
        }
        let generation = routes.reset_locations();
        while !eager_opencode && {
            let store = app.inner.lock().unwrap();
            store.workspaces.is_empty() && store.generation == 0
        } {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => return,
                _ = app.opened.notified() => {}
            }
        }
        let app_generation = status(&app, "connecting", None);
        // Reacquire the shared daemon on every subscription.
        let deadline = tokio::time::Instant::now() + crate::opencode::daemon::TIMEOUT;
        let endpoint = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            acquired = app.native.acquire(deadline) => match acquired {
                Ok(endpoint) => endpoint,
                Err(refusal) => {
                    eprintln!("Shared OpenCode event stream disconnected: {refusal}");
                    status(&app, "error", Some(&refusal.to_string()));
                    tokio::select! {
                        biased;
                        _ = shutdown.cancelled() => return,
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                    }
                    continue;
                }
            },
        };
        let mut keep_connection = false;
        let mut disconnect_reason = String::from("Shared OpenCode event stream ended");
        let Ok(event_url) = endpoint.url.join("/api/event") else {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => return,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            continue;
        };
        let response = tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            _ = app.native.wait_retired(&endpoint) => continue,
            res = app
                .native
                .client_for(&endpoint)
                .get(event_url)
                .basic_auth("opencode", Some(&endpoint.password))
                .header("accept", "text/event-stream")
                .header(reqwest::header::ACCEPT_ENCODING, "gzip")
                .send() => res,
        };
        if let Ok(response) = response
            && response.status().is_success()
            && response.headers().get("content-type").is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"))
        {
            let mut stream = Box::pin(upstream::events_with_raw(Box::pin(response.bytes_stream())));
            let lanes = Arc::new(Lanes::default());
            let permissions = Arc::new(crate::sessions::permission_mode::RefreshQueue::default());
            let mut connected = false;
            let mut browser_source = None;
            let mut committed = app.events.committed.0.subscribe();
            // The stream's ID, to follow what other servers clean on this daemon.
            let mut followed = None;
            let mut workspace_closed = std::pin::pin!(app.workspace_closed.notified());
            workspace_closed.as_mut().enable();
            routes.prune_closed_workspaces(&app);
            loop {
                let next = tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    _ = lanes.failed.cancelled() => {
                        keep_connection = true;
                        break;
                    }
                    _ = app.native.wait_retired(&endpoint) => break,
                    _ = workspace_closed.as_mut() => {
                        workspace_closed.set(app.workspace_closed.notified());
                        workspace_closed.as_mut().enable();
                        routes.prune_closed_workspaces(&app);
                        lanes.clear_workspaces_cache();
                        continue;
                    }
                    _ = app.opened.notified(), if connected => {
                        lanes.receipts.schedule();
                        continue;
                    }
                    // Routed like an event of the daemon, without the round trip.
                    Ok(event) = committed.recv(), if connected => {
                        let raw = event.to_string();
                        Some(Ok((event, raw)))
                    }
                    next = stream.next() => next,
                };
                let Some(Ok((event, raw))) = next else { break };
                if event["type"].as_str().is_none() {
                    break;
                }
                let (event, raw) = if connected && event["data"]["space"] == pruned::SPACE {
                    if event["type"] == "experimental.space.resync"
                        && let Some(stream) = followed.clone()
                    {
                        tokio::spawn(pruned::follow(app.native.clone(), endpoint.clone(), stream));
                    }
                    let Some(heard) = pruned::heard(&event) else { continue };
                    let raw = heard.to_string();
                    (heard, raw)
                } else {
                    (event, raw)
                };
                if connected && crate::extensions::script_plugin_data::ingest_rpc_event(&app, &event) {
                    continue;
                }
                let was_integration = event["type"].as_str().is_some_and(|kind| kind.starts_with("rpc.neuralnomads."));
                let mut event = match integration_event_for_relay(event) {
                    IntegrationRelay::Relay(event) => event,
                    IntegrationRelay::Drop => continue,
                    IntegrationRelay::Malformed => {
                        keep_connection = true;
                        disconnect_reason = "Invalid location".into();
                        break;
                    }
                };
                let mut raw = (!was_integration).then_some(raw);
                let Some(initial_kind) = event["type"].as_str() else { break };
                let received = (Instant::now(), jiff::Timestamp::now().as_millisecond());
                if !connected {
                    if initial_kind != "server.connected" {
                        keep_connection = true;
                        disconnect_reason = format!(
                            "Expected initial OpenCode event \"server.connected\", received \"{initial_kind}\""
                        );
                        break;
                    }
                    connected = true;
                    browser_source = Some(app.native_browser.event_source(endpoint.clone()));
                    status(&app, "connected", None);
                    crate::extensions::opencode_files::CHANGED.notify_one();
                    if let Some(stream) = event["data"]["stream"].as_str() {
                        followed = Some(stream.to_owned());
                        tokio::spawn(pruned::follow(app.native.clone(), endpoint.clone(), stream.to_owned()));
                    }
                    tokio::spawn(crate::direct::forms::reconcile(app.clone(), endpoint.clone()));
                    tokio::spawn(lanes.receipts.clone().run(app.clone(), endpoint.clone(), lanes.failed.clone()));
                }
                if initial_kind == crate::native_browser::CONTROL_EVENT {
                    app.native_browser.control(&endpoint, &event["data"]);
                    continue;
                }
                permissions.enqueue(&app, &endpoint, &lanes.failed, &event);
                crate::direct::forms::observe(&app, &endpoint, &event);
                crate::push::observe(&app, &endpoint, &event);
                app.live_voice.observe_event(&event);
                let is_server_connected = initial_kind == "server.connected";
                if is_server_connected {
                    let source_key =
                        format!("{}\0{}\0{}\0{}", endpoint.url, endpoint.password, endpoint.pid, endpoint.version);
                    let daemon = match &daemon_source {
                        Some((key, token)) if *key == source_key => token.clone(),
                        previous => {
                            if previous.is_some() {
                                routes.clear_held();
                            }
                            let token = Uuid::new_v4().simple().to_string();
                            daemon_source = Some((source_key, token.clone()));
                            token
                        }
                    };
                    if !event["data"].is_object() {
                        event["data"] = json!({});
                    }
                    event["data"]["daemon"] = json!(daemon);
                    raw = None;
                }
                let Some(kind) = event["type"].as_str() else { break };
                if kind.starts_with("worktree.") {
                    if let Some(project) = event["data"]["projectID"].as_str().filter(|p| !p.is_empty()) {
                        crate::worktrees::linked::invalidate_project(&app, project);
                        lanes.receipts.rescan_project(project);
                    } else {
                        crate::worktrees::linked::invalidate(&app);
                        lanes.receipts.rescan();
                    }
                } else if is_server_connected {
                    crate::worktrees::linked::invalidate(&app);
                    lanes.receipts.schedule();
                }
                if kind == "session.deleted"
                    && let Some(id) = event["data"]["sessionID"].as_str()
                {
                    lanes.receipts.retire(id);
                }
                app.wake_lock.observe_event(kind, &event["data"]);
                // Here rather than after routing: quota is followed with every window closed.
                app.provider_usage.accounts.observe_event(&app, &endpoint, &event);
                crate::tool_link::seen(&app, kind, &event);
                crate::session_instructions::observe(&app, &endpoint, kind, &event);
                let (raw_event, bytes) = match routing_payload(&mut event, raw) {
                    Ok(payload) => payload,
                    Err(limit) => {
                        keep_connection = matches!(limit, FrameLimit::Routing);
                        break;
                    }
                };
                let key = lane(&event);
                if !lanes.enqueue_root_with_raw(
                    &app,
                    &routes,
                    key,
                    bytes,
                    event,
                    Some(raw_event),
                    endpoint.clone(),
                    received,
                    generation,
                    app_generation,
                ) {
                    keep_connection = true;
                    break;
                }
            }
            drop(browser_source);
            lanes.failed.cancel();
            app.wake_lock.clear_work();
        }
        if shutdown.is_cancelled() {
            return;
        }
        // Only invalidate the shared daemon connection on transport disconnect/timeout, not on
        // local SSE backpressure or an unexpected initial event (TS `instance-events.ts:150-168`).
        if !keep_connection {
            app.native.invalidate(&endpoint);
        }
        eprintln!("Shared OpenCode event stream disconnected: {disconnect_reason}");
        status(&app, "error", Some(&disconnect_reason));
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}
