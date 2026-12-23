//! "Needs input" and "Session done" alerts, from the server's own OpenCode connection, with or
//! without an open window or project. A question is announced by its Direct card (`direct/forms.rs`).
//!
//! Only live events ring: a request asked while the server was away stays in the dock, so a restart
//! or a reconnection never rings twice.
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::Value;

use super::{
    routes::dispatch_alert,
    store::{PushAlertKind, RouteTarget},
    transport::topic_header,
};
use crate::{
    App, Shared,
    opencode::{Endpoint, read_json, session_record_with_timeout_at, valid_id},
    opencode_wire::is_carrier_session,
    shared::panic_guard::Lock,
};

const TIMEOUT: Duration = Duration::from_secs(10);
/// The time an automatic answer or a queued message has to arrive before a phone rings.
const GRACE: Duration = Duration::from_millis(if cfg!(test) { 100 } else { 3_000 });

#[derive(Default)]
pub(super) struct Waiting {
    /// Unanswered permission requests: request ID to session ID.
    permissions: Lock<HashMap<String, String>>,
    /// Ended turns that no new turn replaced: session ID to event ID.
    turns: Lock<HashMap<String, String>>,
}

impl Waiting {
    #[cfg(test)]
    pub(super) fn held(&self) -> usize {
        self.permissions.lock().unwrap().len() + self.turns.lock().unwrap().len()
    }
}

/// One entry of `Waiting`, owned by its task and then by `still_needed`: it goes when the task
/// gives up, or after the last send that asks.
struct Entry {
    app: Shared,
    kind: PushAlertKind,
    key: String,
    value: String,
}

impl Entry {
    fn map(&self) -> &Lock<HashMap<String, String>> {
        match self.kind {
            PushAlertKind::SessionDone => &self.app.push.waiting.turns,
            _ => &self.app.push.waiting.permissions,
        }
    }

    fn waits(&self) -> bool {
        self.map().lock().unwrap().get(&self.key) == Some(&self.value)
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        let mut map = self.map().lock().unwrap();
        if map.get(&self.key) == Some(&self.value) {
            map.remove(&self.key);
        }
    }
}

/// Runs on the event bridge: memory only, never the disk.
pub(crate) fn observe(app: &Shared, endpoint: &Arc<Endpoint>, event: &Value) {
    let data = &event["data"];
    let Some(kind) = event["type"].as_str() else { return };
    let waiting = &app.push.waiting;
    if kind == "server.connected" {
        // Whatever ended while the connection was down went unseen.
        waiting.permissions.lock().unwrap().clear();
        waiting.turns.lock().unwrap().clear();
        return;
    }
    if kind == "permission.replied" {
        if let Some(request) = data["requestID"].as_str().or_else(|| data["id"].as_str()) {
            waiting.permissions.lock().unwrap().remove(request);
        }
        return;
    }
    let Some(session) = data["sessionID"].as_str().filter(|id| valid_id(id)) else { return };
    match kind {
        "permission.asked" => {
            let request = data["id"].as_str().or_else(|| data["permissionID"].as_str()).filter(|id| valid_id(id));
            let Some(request) = request else { return };
            // One task per entry.
            if waiting.permissions.lock().unwrap().insert(request.to_owned(), session.to_owned()).is_none() {
                let entry = Entry {
                    app: app.clone(),
                    kind: PushAlertKind::NeedsInput,
                    key: request.to_owned(),
                    value: session.to_owned(),
                };
                tokio::spawn(needs_input(entry, endpoint.clone()));
            }
        }
        // The same ends of a turn as the desktop "session done" notification.
        "session.execution.succeeded" | "session.execution.failed" | "session.execution.interrupted" => {
            waiting.permissions.lock().unwrap().retain(|_, asking| asking != session);
            let done = kind != "session.execution.interrupted" || data["reason"] == "inactivity";
            match event["id"].as_str().filter(|_| done) {
                Some(turn) => {
                    let previous = waiting.turns.lock().unwrap().insert(session.to_owned(), turn.to_owned());
                    if previous.as_deref() != Some(turn) {
                        let entry = Entry {
                            app: app.clone(),
                            kind: PushAlertKind::SessionDone,
                            key: session.to_owned(),
                            value: turn.to_owned(),
                        };
                        tokio::spawn(session_done(entry, endpoint.clone()));
                    }
                }
                None => {
                    waiting.turns.lock().unwrap().remove(session);
                }
            }
        }
        "session.execution.started"
        | "session.step.started"
        | "session.retry.scheduled"
        | "session.compaction.started" => {
            waiting.turns.lock().unwrap().remove(session);
        }
        "session.deleted" => {
            waiting.permissions.lock().unwrap().retain(|_, asking| asking != session);
            waiting.turns.lock().unwrap().remove(session);
        }
        _ => {}
    }
}

/// The grace period, then whether the entry still waits and some phone wants its alert.
async fn due(entry: &Entry) -> bool {
    tokio::time::sleep(GRACE).await;
    if !entry.waits() {
        return false;
    }
    let (app, kind) = (entry.app.clone(), entry.kind);
    // The subscriptions may have to be read from a busy disk.
    tokio::task::spawn_blocking(move || app.push.wants(kind)).await.unwrap_or(false)
}

async fn needs_input(entry: Entry, endpoint: Arc<Endpoint>) {
    if !due(&entry).await {
        return;
    }
    let (app, request, session) = (entry.app.clone(), entry.key.clone(), entry.value.clone());
    let Some(conversation) = conversation(&app, &endpoint, &session).await else { return };
    // OpenCode owns the request: it can end without an event this server saw.
    let Some(pending) = read(&app, &endpoint, &format!("/api/session/{session}/permission")).await else { return };
    if !pending.as_array().is_some_and(|rows| rows.iter().any(|row| row["id"] == request.as_str())) {
        return;
    }
    let event = format!("permission:{request}");
    alert(&app, PushAlertKind::NeedsInput, &event, &conversation, move |_: &Shared| entry.waits()).await;
}

/// The desktop rule: a conversation, never a subagent, that OpenCode reports at rest.
async fn session_done(entry: Entry, endpoint: Arc<Endpoint>) {
    if !due(&entry).await {
        return;
    }
    let (app, session) = (entry.app.clone(), entry.key.clone());
    let Some(active) = read(&app, &endpoint, "/api/session/active").await else { return };
    if !active.as_object().is_some_and(|active| !active.contains_key(&session)) {
        return;
    }
    let Ok(record) = session_record_with_timeout_at(&app, &endpoint, &session, TIMEOUT).await else { return };
    let time = (record["time"]["busy"].as_u64(), record["time"]["idle"].as_u64());
    if record["id"] != session.as_str()
        || !record["parentID"].is_null()
        || is_carrier_session(&session, &record)
        || !matches!(time, (Some(busy), Some(idle)) if busy <= idle)
    {
        return;
    }
    let event = format!("done:{}", entry.value);
    alert(&app, PushAlertKind::SessionDone, &event, &record, move |_: &Shared| entry.waits()).await;
}

/// The record of the conversation a request belongs to: a subagent's is the one that started it,
/// whose dock offers the approval. Schedule carriers have none.
async fn conversation(app: &App, endpoint: &Endpoint, session: &str) -> Option<Value> {
    let mut id = session.to_owned();
    for _ in 0..16 {
        let record = session_record_with_timeout_at(app, endpoint, &id, TIMEOUT).await.ok()?;
        if record["id"] != id.as_str() || is_carrier_session(&id, &record) {
            return None;
        }
        match record["parentID"].as_str().filter(|parent| valid_id(parent)) {
            Some(parent) => id = parent.to_owned(),
            None => return Some(record),
        }
    }
    None
}

async fn read(app: &App, endpoint: &Endpoint, path: &str) -> Option<Value> {
    let response = app.native.request_at(endpoint, Method::GET, path).timeout(TIMEOUT).send().await.ok()?;
    if response.status() != Status::OK {
        return None;
    }
    let mut body = read_json(response, 2 * 1024 * 1024).await.ok()?;
    Some(body["data"].take())
}

/// The alert itself names nothing; its route, read after authentication, names the conversation.
async fn alert(
    app: &Shared,
    kind: PushAlertKind,
    event: &str,
    conversation: &Value,
    still_needed: impl Fn(&Shared) -> bool + Send + Sync + 'static,
) {
    let (Some(session), location) = (conversation["id"].as_str(), &conversation["location"]) else { return };
    let Some(directory) = location["directory"].as_str().filter(|_| location.get("workspaceID").is_none()) else {
        return;
    };
    // The app finds its tab by folder: the open project that owns this one, or the folder itself.
    let owner = crate::worktrees::ownership::resolve_session_ownership(app, directory).await;
    let in_scope = || {
        app.scope.as_os_str().is_empty()
            || crate::fs_util::paths::canonicalize(Path::new(directory))
                .is_ok_and(|path| crate::fs_util::paths::under(&app.scope, &path))
    };
    if owner.is_none() && !in_scope() {
        return;
    }
    let target = RouteTarget {
        kind,
        thread_id: None,
        workspace_id: owner.as_ref().map(|(workspace, _)| workspace.id.to_string()),
        session_id: Some(session.to_owned()),
        directory: Some(owner.map_or_else(|| directory.to_owned(), |(w, _)| w.path.to_string_lossy().into_owned())),
    };
    // One notification per conversation and kind: a later one replaces the earlier.
    let topic = topic_header(&format!("{kind:?}:{session}"));
    dispatch_alert(app, kind, event, &topic, &target, still_needed);
}
