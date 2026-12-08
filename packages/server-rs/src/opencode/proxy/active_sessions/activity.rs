//! Demand-driven native activity snapshots. A slow daemon read does not hold a display response.
use std::{
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Shared, Workspace,
    opencode::{Endpoint, read_json},
    shared::panic_guard::Lock,
};

const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const READ_BUDGET: Duration = Duration::from_secs(15);
// Coverage stays usable across the client's incomplete-page backoff.
const SNAPSHOT_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Default)]
pub(crate) struct Activity(Lock<State>);

#[derive(Default)]
struct State {
    endpoint: Weak<Endpoint>,
    stream: (u64, &'static str),
    cancel: CancellationToken,
    data: Map<String, Value>,
    refreshed: Option<Instant>,
    settled: Option<Instant>,
    refreshing: bool,
    failed: bool,
}

impl Activity {
    pub(super) fn snapshot(
        app: &Shared,
        workspace: &Workspace,
        endpoint: &Arc<Endpoint>,
    ) -> ((u64, &'static str), Value) {
        let mut state = app.active_inventory.0.lock().unwrap();
        let stream = app.active_stream();
        if stream != state.stream || !state.endpoint.ptr_eq(&Arc::downgrade(endpoint)) {
            state.cancel.cancel();
            *state = State { endpoint: Arc::downgrade(endpoint), stream, ..State::default() };
        }
        let complete = !state.failed && state.refreshed.is_some_and(|at| at.elapsed() < SNAPSHOT_LIFETIME);
        if !state.refreshing {
            state.refreshing = true;
            let delay = state.settled.map_or(Duration::ZERO, |at| REFRESH_INTERVAL.saturating_sub(at.elapsed()));
            let cancel = state.cancel.clone();
            let (app, workspace, endpoint) = (app.clone(), workspace.clone(), endpoint.clone());
            tokio::spawn(async move {
                let result = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => return,
                    _ = app.native.wait_retired(&endpoint) => None,
                    reply = async {
                        if !delay.is_zero() {
                            tokio::time::sleep(delay).await;
                        }
                        let started = Instant::now();
                        let data = tokio::time::timeout(READ_BUDGET, read(&app, &endpoint)).await.ok()??;
                        Some((data, started))
                    } => reply,
                };
                let ids = {
                    let mut state = app.active_inventory.0.lock().unwrap();
                    if cancel.is_cancelled() {
                        return;
                    }
                    state.refreshing = false;
                    state.settled = Some(Instant::now());
                    state.failed = result.is_none() || stream != app.active_stream();
                    let Some((data, started)) = result.filter(|_| !state.failed) else { return };
                    let ids = data.keys().cloned().collect();
                    state.data = data;
                    state.refreshed = Some(started);
                    ids
                };
                // A cold caller can benefit on its next page without having to first
                // request a page containing only unresolved placements.
                super::cached::Proofs::warm_activity(&app, &workspace, &endpoint, stream, ids);
            });
        }
        (stream, json!({"data":state.data, "incomplete":!complete}))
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
