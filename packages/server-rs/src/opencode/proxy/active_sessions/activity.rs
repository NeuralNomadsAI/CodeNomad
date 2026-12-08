//! Shared native activity observations. A slow daemon read does not hold a display response.
use std::{
    collections::{HashMap, HashSet},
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
// uncertainty and stream gaps invalidate it immediately.
const SNAPSHOT_LIFETIME: Duration = Duration::from_secs(60);
const MAX_TRANSITIONS: usize = 4096;

#[derive(Default)]
pub(crate) struct Activity(Lock<State>);

#[derive(Clone, Copy)]
enum Transition {
    Running,
    Idle,
    Uncertain,
}

#[derive(Default)]
struct State {
    endpoint: Weak<Endpoint>,
    generation: u64,
    cancel: CancellationToken,
    data: Map<String, Value>,
    refreshed: Option<Instant>,
    refreshing: bool,
    changed: HashMap<String, Transition>,
    uncertain: HashSet<String>,
    overflowed: bool,
}

impl State {
    fn apply(&mut self, sid: &str, change: Transition) {
        self.uncertain.remove(sid);
        match change {
            Transition::Running if self.data.len() < MAX_TRANSITIONS || self.data.contains_key(sid) => {
                self.data.insert(sid.to_owned(), json!({"type":"running"}));
            }
            Transition::Idle => {
                self.data.remove(sid);
            }
            Transition::Uncertain | Transition::Running => {
                self.data.remove(sid);
                if self.uncertain.len() < MAX_TRANSITIONS {
                    self.uncertain.insert(sid.to_owned());
                } else {
                    self.refreshed = None;
                }
            }
        }
    }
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
        let change = match event["type"].as_str() {
            Some("session.execution.started" | "session.shell.started" | "session.compaction.started") => {
                Transition::Running
            }
            Some("session.idle" | "session.deleted") => Transition::Idle,
            Some(
                "session.execution.succeeded"
                | "session.execution.failed"
                | "session.execution.interrupted"
                | "session.shell.ended"
                | "session.compaction.ended",
            ) => Transition::Uncertain,
            _ => return,
        };
        let Some(sid) = event["data"]["sessionID"].as_str().filter(|id| valid_id(id)) else { return };
        let mut state = self.0.lock().unwrap();
        if !state.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            return;
        }
        state.apply(sid, change);
        if state.refreshing && !state.overflowed {
            if state.changed.len() >= MAX_TRANSITIONS && !state.changed.contains_key(sid) {
                state.overflowed = true;
                state.changed.clear();
            } else {
                state.changed.insert(sid.to_owned(), change);
            }
        }
    }

    pub(super) fn snapshot(app: &Shared, endpoint: &Arc<Endpoint>) -> Value {
        let mut state = app.active_inventory.0.lock().unwrap();
        if !state.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            return json!({"data":{}, "incomplete":true});
        }
        let complete = state.uncertain.is_empty() && state.refreshed.is_some_and(|at| at.elapsed() < SNAPSHOT_LIFETIME);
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
                    && let Some(data) = result
                {
                    state.data = data;
                    state.refreshed = Some(Instant::now());
                    state.uncertain.clear();
                    for (sid, change) in &changes {
                        state.apply(sid, *change);
                    }
                }
            });
        }
        json!({"data":state.data, "incomplete":!complete})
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
