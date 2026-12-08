//! Shared native activity observations. A slow daemon read does not hold a display response.
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Shared,
    opencode::{Endpoint, read_json, valid_id},
    shared::panic_guard::Lock,
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
// Coverage stays usable across the client's incomplete-page backoff. Native
// transitions and stream gaps invalidate it immediately.
const SNAPSHOT_LIFETIME: Duration = Duration::from_secs(60);
const MAX_TRANSITIONS: usize = 4096;

#[derive(Default)]
pub(crate) struct Activity(Lock<State>);

#[derive(Default)]
struct State {
    endpoint: Weak<Endpoint>,
    generation: u64,
    cancel: CancellationToken,
    data: Map<String, Value>,
    refreshed: Option<Instant>,
    refreshing: bool,
    changed: HashMap<String, bool>,
    overflowed: bool,
}

impl Activity {
    pub(crate) fn reset(&self, endpoint: &Arc<Endpoint>, connected: bool) {
        let mut state = self.0.lock().unwrap();
        if connected || state.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            state.cancel.cancel();
            *state = State {
                endpoint: connected.then(|| Arc::downgrade(endpoint)).unwrap_or_default(),
                generation: state.generation.wrapping_add(1),
                ..Default::default()
            };
        }
    }

    pub(crate) fn observe(&self, endpoint: &Arc<Endpoint>, event: &Value) {
        let running = match event["type"].as_str() {
            Some("session.execution.started" | "session.shell.started" | "session.compaction.started") => true,
            Some(
                "session.execution.succeeded"
                | "session.execution.failed"
                | "session.execution.interrupted"
                | "session.shell.ended"
                | "session.compaction.ended"
                | "session.idle"
                | "session.deleted",
            ) => false,
            _ => return,
        };
        let Some(sid) = event["data"]["sessionID"].as_str().filter(|id| valid_id(id)) else { return };
        let mut state = self.0.lock().unwrap();
        if !state.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            return;
        }
        apply(&mut state.data, sid, running);
        state.refreshed = None;
        if state.refreshing && !state.overflowed {
            if state.changed.len() >= MAX_TRANSITIONS && !state.changed.contains_key(sid) {
                state.overflowed = true;
                state.changed.clear();
            } else {
                state.changed.insert(sid.to_owned(), running);
            }
        }
    }

    pub(super) fn snapshot(app: &Shared, endpoint: &Arc<Endpoint>) -> Value {
        let mut state = app.active_inventory.0.lock().unwrap();
        if !state.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            return json!({"data":{}, "incomplete":true});
        }
        let complete = state.refreshed.is_some_and(|at| at.elapsed() < SNAPSHOT_LIFETIME);
        if state.refreshed.is_none_or(|at| at.elapsed() >= REFRESH_INTERVAL) && !state.refreshing {
            state.refreshing = true;
            let generation = state.generation;
            let cancel = state.cancel.clone();
            let (app, endpoint) = (app.clone(), endpoint.clone());
            tokio::spawn(async move {
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return,
                    _ = app.native.wait_retired(&endpoint) => None,
                    reply = tokio::time::timeout(Duration::from_secs(4), read(&app, &endpoint)) => reply.ok().flatten(),
                };
                let mut state = app.active_inventory.0.lock().unwrap();
                if state.generation != generation || !state.endpoint.ptr_eq(&Arc::downgrade(&endpoint)) {
                    return;
                }
                state.refreshing = false;
                let changes = std::mem::take(&mut state.changed);
                if !std::mem::take(&mut state.overflowed)
                    && let Some(mut data) = result
                {
                    for (sid, running) in &changes {
                        apply(&mut data, sid, *running);
                    }
                    state.data = data;
                    state.refreshed = changes.is_empty().then(Instant::now);
                }
            });
        }
        json!({"data":state.data, "incomplete":!complete})
    }
}

fn apply(data: &mut Map<String, Value>, sid: &str, running: bool) {
    if running {
        if data.len() < MAX_TRANSITIONS || data.contains_key(sid) {
            data.insert(sid.to_owned(), json!({"type":"running"}));
        }
    } else {
        data.remove(sid);
    }
}

async fn read(app: &Shared, endpoint: &Endpoint) -> Option<Map<String, Value>> {
    let response = app
        .native
        .client
        .get(endpoint.url.join("/api/session/active").ok()?)
        .basic_auth("opencode", Some(&endpoint.password))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    read_json(response, super::MAX_PROXY_JSON_BYTES).await.ok()?.get_mut("data")?.as_object_mut().map(std::mem::take)
}
