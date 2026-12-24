//! Stops what a conversation is doing.
use std::{sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::Value;

use super::Engine;
use crate::{
    App, Error, Shared, error,
    host::log_file,
    opencode_wire::{self, Endpoint},
};

const TIMEOUT: Duration = Duration::from_secs(10);

/// Stops the coordinator, then the background work it and its subagents started. `asker` is the conversation that asks
/// for it, then those above it: it still has to answer the user, so its own turn ends by itself.
pub(super) async fn interrupt(
    app: &App,
    endpoint: &Arc<Endpoint>,
    session: &str,
    asker: &[String],
) -> Result<(), Error> {
    let place = asker.iter().position(|asker| asker == session);
    if !opencode_wire::valid_id(session) || place.is_some_and(|place| place > 0) {
        return Ok(());
    }
    if place.is_none() {
        send(app, endpoint, Method::POST, &format!("/api/session/{session}/interrupt")).await?;
    }
    let jobs = format!("/api/experimental/job?sessionID={session}&descendants=true&status=running");
    let jobs = send(app, endpoint, Method::GET, &jobs).await?;
    for job in jobs["data"].as_array().into_iter().flatten().filter(|job| job["status"] == "running") {
        if let Some(id) = job["id"].as_str().filter(|id| opencode_wire::valid_id(id)) {
            send(app, endpoint, Method::POST, &format!("/api/experimental/job/{id}/cancel?quiet=true")).await?;
        }
    }
    Ok(())
}

/// A conversation that does not exist has nothing to stop.
pub(super) async fn send(app: &App, endpoint: &Arc<Endpoint>, method: Method, path: &str) -> Result<Value, Error> {
    let failed = || error(Status::SERVICE_UNAVAILABLE, "OpenCode unavailable");
    let response = app.native.request_at(endpoint, method, path).timeout(TIMEOUT).send().await.map_err(|_| failed())?;
    let status = response.status();
    if status == Status::NO_CONTENT || status == Status::NOT_FOUND {
        return Ok(Value::Null);
    }
    if !status.is_success() {
        return Err(failed());
    }
    opencode_wire::read_json(response, 1024 * 1024).await.map_err(|_| failed())
}

impl Engine {
    /// Interrupts the sub-Missions that stopped with their parent. One that fails is tried again at the next tick.
    pub(super) async fn halt(&self, app: &Shared, endpoint: &Arc<Endpoint>) {
        let halts = match self.record(|store| store.halts()).await {
            Ok(halts) => halts,
            Err(err) => return log_file::warn("missions", &err),
        };
        for (pass, session) in halts {
            if self.principal.live().is_err() {
                return;
            }
            // The user may have launched it again since the first read.
            let pending = self.record(|store| store.halts()).await.unwrap_or_default();
            if !pending.iter().any(|(pending, _)| *pending == pass) {
                continue;
            }
            if interrupt(app, endpoint, &session, &[]).await.is_ok()
                && let Err(err) = self.record(move |store| store.halted(&pass)).await
            {
                log_file::warn("missions", &err);
            }
        }
    }
}
