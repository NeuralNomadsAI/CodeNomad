//! The instruction entries this server writes into a conversation, under the keys and with the texts of the plugin, so
//! that both can write them without doubling anything: OpenCode ignores a value that did not change.
use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    sync::{Arc, Mutex, MutexGuard, Weak},
    time::Duration,
};

use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};

use crate::{App, Shared, memory, opencode_wire, opencode_wire::Endpoint};

/// Conversations whose entry is remembered.
const REMEMBERED: usize = 512;
/// Reading and writing the entry of one conversation, before a send or as it starts working.
const BUDGET: Duration = Duration::from_secs(2);

/// What a conversation holds as far as this server wrote it: `None` when unknown, `Some(None)` once removed.
type Held = Option<Option<u64>>;

#[derive(Default)]
pub struct Written(Mutex<Slots>);

#[derive(Default)]
struct Slots {
    /// Another OpenCode can have another database.
    endpoint: Weak<Endpoint>,
    /// One writer at a time per conversation.
    sessions: HashMap<String, Arc<tokio::sync::Mutex<Held>>>,
    order: VecDeque<String>,
}

impl Written {
    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot(&self, endpoint: &Arc<Endpoint>, session: &str) -> Arc<tokio::sync::Mutex<Held>> {
        let mut slots = self.lock();
        let now = Arc::downgrade(endpoint);
        if !slots.endpoint.ptr_eq(&now) {
            *slots = Slots { endpoint: now, ..Default::default() };
        }
        if let Some(held) = slots.sessions.get(session) {
            return held.clone();
        }
        while slots.sessions.len() >= REMEMBERED
            && let Some(oldest) = slots.order.pop_front()
        {
            slots.sessions.remove(&oldest);
        }
        slots.order.push_back(session.to_owned());
        slots.sessions.entry(session.to_owned()).or_default().clone()
    }

    /// A setting changed what the entries hold.
    pub fn invalidate(&self) {
        *self.lock() = Slots::default();
    }

    /// Another writer touches the entry of `session`.
    pub(crate) fn forget(&self, session: &str) {
        let mut slots = self.lock();
        if slots.sessions.remove(session).is_some() {
            slots.order.retain(|other| other != session);
        }
    }

    /// The plugin is about to write `value`: what this server wrote stays only if it is the same.
    pub(crate) fn writes(&self, session: &str, value: Option<&str>) {
        let same = self
            .lock()
            .sessions
            .get(session)
            .is_some_and(|held| held.try_lock().is_ok_and(|held| *held == Some(value.map(digest))));
        if !same {
            self.forget(session);
        }
    }
}

fn digest(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Before a turn: writes the memory titles into `session`, or removes them while memory is disabled, unless it holds
/// that already. Advisory, within `BUDGET`. `owns` is asked right before writing.
pub(crate) async fn sync<F, Check>(app: &App, endpoint: &Arc<Endpoint>, session: &str, memory_enabled: bool, owns: F)
where
    F: Fn() -> Check,
    Check: Future<Output = bool>,
{
    let work = async {
        let slot = app.instructions.slot(endpoint, session);
        let mut held = slot.lock().await;
        let context = if memory_enabled {
            let context = memory::prepare_with_enabled(app, session, true).await;
            if context["supported"] != true {
                return;
            }
            context
        } else {
            Value::Null
        };
        let value = context["value"].as_str();
        let wanted = value.map(digest);
        if *held == Some(wanted) || !owns().await {
            return;
        }
        // Cut off or unanswered, the entry is unknown.
        *held = None;
        if put(app, endpoint, session, value).await {
            *held = Some(wanted);
        } else if value.is_some() && owns().await && put(app, endpoint, session, None).await {
            // An uncertain put can leave the preceding entry installed: never replay it.
            *held = Some(None);
        }
    };
    let _ = tokio::time::timeout(BUDGET, work).await;
}

/// Writes the entry, or removes it with `None`.
async fn put(app: &App, endpoint: &Arc<Endpoint>, session: &str, value: Option<&str>) -> bool {
    if !app.native.current(endpoint) {
        return false;
    }
    let path = format!(
        "/api/experimental/session/{}/instructions/entries/{}",
        memory::identity::encode_component(session),
        memory::INSTRUCTION_KEY
    );
    let Ok(url) = endpoint.url.join(&path) else { return false };
    let request = app
        .native
        .client
        .request(if value.is_some() { Method::PUT } else { Method::DELETE }, url)
        .basic_auth("opencode", Some(&endpoint.password));
    let request = if let Some(value) = value { request.json(&json!({"value": value})) } else { request };
    request
        .timeout(BUDGET)
        .send()
        .await
        .is_ok_and(|r| r.status().is_success() || (value.is_none() && r.status() == Status::NOT_FOUND))
        && app.native.current(endpoint)
}

/// A conversation starts working. Its turn may not come from this server (OpenCode's TUI, a subagent, a schedule), so
/// the entry is written now: the running turn reads it from its next request to the model.
pub(crate) fn observe(app: &Shared, endpoint: &Arc<Endpoint>, kind: &str, event: &Value) {
    if kind != "session.execution.started" {
        return;
    }
    let Some(session) = event["data"]["sessionID"].as_str().filter(|id| opencode_wire::valid_id(id)) else { return };
    let (app, endpoint, session) = (app.clone(), endpoint.clone(), session.to_owned());
    tokio::spawn(async move {
        let reading = app.clone();
        // With another server running, only the plugin finds which one owns a conversation.
        let enabled = tokio::task::spawn_blocking(move || {
            crate::automation::alone().then(|| memory::enabled(&reading).unwrap_or(false))
        });
        let Ok(Some(enabled)) = enabled.await else { return };
        // A conversation of a folder this server does not serve is left alone.
        let owns = || async { memory::session_target(&app, &session).await.is_ok() };
        sync(&app, &endpoint, &session, enabled, owns).await;
    });
}
