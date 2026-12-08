//! Demand-driven native activity snapshots. A slow daemon read does not hold a display response.
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use crate::{
    Shared, Workspace,
    opencode::{Endpoint, read_json},
    shared::panic_guard::Lock,
};
use serde_json::{Map, Value, json};

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const READ_BUDGET: Duration = Duration::from_secs(15);
const SNAPSHOT_LIFETIME: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Activity(Lock<State>);

#[derive(Default)]
struct State {
    endpoint: Weak<Endpoint>,
    data: Map<String, Value>,
    refreshed: Option<Instant>,
    settled: Option<Instant>,
    refreshing: bool,
    failed: bool,
}

impl State {
    fn complete(&self) -> bool {
        !self.refreshing && !self.failed && self.refreshed.is_some_and(|at| at.elapsed() < SNAPSHOT_LIFETIME)
    }
}

impl Activity {
    pub(super) fn snapshot(app: &Shared, workspace: &Workspace, endpoint: &Arc<Endpoint>) -> Value {
        let mut state = app.active_inventory.0.lock().unwrap();
        let source = Arc::downgrade(endpoint);
        if !state.endpoint.ptr_eq(&source) {
            *state = State { endpoint: source.clone(), ..State::default() };
        }
        if !state.complete() && !state.refreshing && state.settled.is_none_or(|at| at.elapsed() >= REFRESH_INTERVAL) {
            state.refreshing = true;
            let (app, workspace, endpoint) = (app.clone(), workspace.clone(), endpoint.clone());
            tokio::spawn(async move {
                let started = Instant::now();
                let result = tokio::select! {
                    biased;
                    _ = app.native.wait_retired(&endpoint) => None,
                    reply = tokio::time::timeout(READ_BUDGET, read(&app, &endpoint)) => reply.ok().flatten(),
                };
                let ids = {
                    let mut state = app.active_inventory.0.lock().unwrap();
                    if !state.endpoint.ptr_eq(&source) {
                        return;
                    }
                    state.refreshing = false;
                    state.settled = Some(Instant::now());
                    state.failed = result.is_none();
                    let Some(data) = result else { return };
                    let ids = data.keys().cloned().collect();
                    state.data = data;
                    state.refreshed = Some(started);
                    ids
                };
                // A cold caller can benefit on its next page without having to first
                // request a page containing only unresolved placements.
                super::cached::Proofs::warm_activity(&app, &workspace, &endpoint, ids);
            });
        }
        json!({"data":state.data, "incomplete":!state.complete()})
    }
}

#[cfg(test)]
#[test]
fn active_sessions_never_mark_old_or_refreshing_activity_complete() {
    let mut state = State { refreshed: Some(Instant::now() - SNAPSHOT_LIFETIME), ..State::default() };
    assert!(!state.complete());
    state.refreshed = Some(Instant::now());
    assert!(state.complete());
    state.refreshing = true;
    assert!(!state.complete());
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
