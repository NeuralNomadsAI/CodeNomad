//! Bridge from the daemon's event stream to the workspaces: one FIFO lane per session (or
//! location) so a slow ownership or location read never holds the others, as the TS
//! `InstanceEventQueue` does, with its budget and the reference's session location cache.
mod delivery;
mod lanes;
mod routes;
#[cfg(test)]
mod tests;

use std::{
    sync::{
        Arc, LazyLock,
        atomic::{AtomicI64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use self::{
    lanes::{Lanes, ROUTING_BYTES, observe_native_placement_change},
    routes::{Routes, lane},
};
use super::upstream;
use crate::{App, Shared};

/// Integration notifications carry invalidation only (`integrations/events.ts:4-10`).
static INTEGRATION_RPC_EVENT: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^rpc\.neuralnomads\.[a-z][a-z0-9-]{0,31}\.(status_changed|hosts_changed)$").unwrap()
});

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
    if !INTEGRATION_RPC_EVENT.is_match(kind) {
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
    let mut total = std::mem::size_of::<Value>();
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
            Value::String(s) => total = total.saturating_add(s.capacity()),
            Value::Array(items) => {
                total = total.saturating_add(items.capacity().saturating_mul(std::mem::size_of::<Value>()));
                for item in items {
                    stack.push(item);
                }
            }
            Value::Object(map) => {
                // Account for `BTreeMap` node/entry overhead plus owned key strings.
                total = total.saturating_add(map.len().saturating_mul(std::mem::size_of::<Value>() + 64));
                for (k, val) in map {
                    total = total.saturating_add(k.capacity());
                    stack.push(val);
                }
            }
        }
        if total > ROUTING_BYTES {
            return total;
        }
    }
    total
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

fn reset_routing(app: &App, routes: &Routes) -> (u64, u64) {
    // Keep old publications behind the same generation change as the resync markers.
    let mut store = app.inner.lock().unwrap();
    let generation = routes.reset_locations();
    store.generation += 1;
    for w in &store.workspaces {
        app.emit_status(w.id, "error", store.generation, Some("event routing failed"));
        app.emit_status(w.id, "connected", store.generation, None);
    }
    (generation, store.generation)
}

pub async fn bridge(app: Shared, shutdown: CancellationToken) {
    // Rotate the `server.connected` daemon token whenever the underlying daemon endpoint/credentials
    // change (TS `instance-events.ts:203-210`).
    let mut daemon_source: Option<(String, String)> = None;
    let routes = Arc::new(Routes::default());
    loop {
        if shutdown.is_cancelled() {
            return;
        }
        let mut generation = routes.reset_locations();
        while {
            let store = app.inner.lock().unwrap();
            store.workspaces.is_empty() && store.generation == 0
        } {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => return,
                _ = app.opened.notified() => {}
            }
        }
        let mut app_generation = status(&app, "connecting", None);
        // Reacquire the shared daemon on every subscription and prepare its bundled plugins.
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
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => return,
            _ = app.native.wait_retired(&endpoint) => continue,
            _ = tokio::time::timeout(Duration::from_secs(20), crate::extensions::lifecycle::prepare(&app, &endpoint)) => {}
        }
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
                .client
                .get(event_url)
                .basic_auth("opencode", Some(&endpoint.password))
                .header("accept", "text/event-stream")
                .send() => res,
        };
        if let Ok(response) = response
            && response.status().is_success()
            && response.headers().get("content-type").is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"))
        {
            // Any chunk, including the daemon's `: heartbeat` comments (every 15 s when idle),
            // proves the stream alive: only 60 s without a byte reconnects and resynchronizes the UI.
            let now = || chrono::Utc::now().timestamp_millis();
            let seen = Arc::new(AtomicI64::new(now()));
            let mark = seen.clone();
            let mut stream = Box::pin(upstream::events::<Value, _, _>(Box::pin(response.bytes_stream()), move || {
                mark.store(now(), Relaxed)
            }));
            let mut lanes = Arc::new(Lanes::default());
            let mut permissions = Arc::new(crate::sessions::permission_mode::RefreshQueue::default());
            let mut connected = false;
            let mut browser_source = None;
            let mut workspace_closed = std::pin::pin!(app.workspace_closed.notified());
            routes.prune_closed_workspaces(&app);
            loop {
                let next = tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => break,
                    _ = app.native.wait_retired(&endpoint) => break,
                    _ = lanes.failed.cancelled() => {
                        (generation, app_generation) = reset_routing(&app, &routes);
                        lanes = Arc::new(Lanes::default());
                        permissions = Arc::new(crate::sessions::permission_mode::RefreshQueue::default());
                        tokio::spawn(lanes.receipts.clone().run(app.clone(), endpoint.clone(), lanes.failed.clone()));
                        lanes.receipts.schedule();
                        continue;
                    }
                    _ = workspace_closed.as_mut() => {
                        workspace_closed.set(app.workspace_closed.notified());
                        routes.prune_closed_workspaces(&app);
                        continue;
                    }
                    _ = app.opened.notified(), if connected => {
                        lanes.receipts.schedule();
                        continue;
                    }
                    next = tokio::time::timeout(Duration::from_secs(60), stream.next()) => next,
                };
                let next = match next {
                    Ok(next) => next,
                    Err(_) if now() - seen.load(Relaxed) < 60_000 => continue,
                    Err(_) => break,
                };
                let Some(Ok(event)) = next else { break };
                if event["type"].as_str().is_none() {
                    break;
                }
                let mut event = match integration_event_for_relay(event) {
                    IntegrationRelay::Relay(event) => event,
                    IntegrationRelay::Drop => continue,
                    IntegrationRelay::Malformed => {
                        keep_connection = true;
                        disconnect_reason = "Invalid location".into();
                        break;
                    }
                };
                let Some(kind) = event["type"].as_str().map(str::to_owned) else { break };
                let received = (Instant::now(), now());
                if !connected {
                    if kind != "server.connected" {
                        keep_connection = true;
                        disconnect_reason =
                            format!("Expected initial OpenCode event \"server.connected\", received \"{kind}\"");
                        break;
                    }
                    connected = true;
                    crate::missions::activity::cache::observe_status(&endpoint, true);
                    browser_source = Some(app.native_browser.event_source(endpoint.clone()));
                    status(&app, "connected", None);
                    // Reference: bundled plugins are provisioned on every OpenCode connection.
                    crate::extensions::lifecycle::connected();
                    tokio::spawn(lanes.receipts.clone().run(app.clone(), endpoint.clone(), lanes.failed.clone()));
                }
                crate::missions::activity::cache::observe_event(&endpoint, &kind);
                if kind == crate::native_browser::CONTROL_EVENT {
                    app.native_browser.control(&endpoint, &event["data"]);
                    continue;
                }
                permissions.enqueue(&app, &endpoint, &lanes.failed, &event);
                if kind == "server.connected" {
                    let source_key =
                        format!("{}\0{}\0{}\0{}", endpoint.url, endpoint.password, endpoint.pid, endpoint.version);
                    let daemon = match &daemon_source {
                        Some((key, token)) if *key == source_key => token.clone(),
                        _ => {
                            let token = Uuid::new_v4().simple().to_string();
                            daemon_source = Some((source_key, token.clone()));
                            token
                        }
                    };
                    if !event["data"].is_object() {
                        event["data"] = json!({});
                    }
                    event["data"]["daemon"] = json!(daemon);
                }
                if kind.starts_with("worktree.") || kind == "server.connected" {
                    // Match TS `instance-events.ts:170-173` & `manager.ts:506-511`: any worktree
                    // event invalidates every workspace's cached worktree inventory.
                    crate::worktrees::linked::invalidate(&app);
                    lanes.receipts.schedule();
                }
                observe_native_placement_change(&app, &event);
                if kind == "session.deleted"
                    && let Some(id) = event["data"]["sessionID"].as_str()
                {
                    lanes.receipts.retire(id);
                }
                const SDK_FRAME_UNITS: usize = 16 * 1024 * 1024;
                let wire = event.to_string();
                let mut bytes = wire.len().max(value_bytes(&event));
                if bytes > ROUTING_BYTES {
                    break;
                }
                if wire.len() > SDK_FRAME_UNITS && wire.encode_utf16().count() > SDK_FRAME_UNITS {
                    drop(wire);
                    // Matches TS `native-event-stream.ts:30-38`: an oversized upstream SSE event
                    // fails the stream and invalidates the shared connection (`keep_connection = false`).
                    let Some(files) = crate::sessions::user_files::projected_inbox_files(&event) else {
                        break;
                    };
                    event["data"]["item"]["payload"]["files"] = files;
                    let projected = event.to_string();
                    bytes = projected.len().max(value_bytes(&event));
                    if bytes > ROUTING_BYTES
                        || (projected.len() > SDK_FRAME_UNITS && projected.encode_utf16().count() > SDK_FRAME_UNITS)
                    {
                        break;
                    }
                }
                let key = lane(&event);
                lanes.enqueue_root(
                    &app,
                    &routes,
                    key,
                    bytes,
                    event,
                    endpoint.clone(),
                    received,
                    generation,
                    app_generation,
                );
            }
            drop(browser_source);
            lanes.failed.cancel();
            crate::missions::activity::cache::observe_status(&endpoint, false);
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
