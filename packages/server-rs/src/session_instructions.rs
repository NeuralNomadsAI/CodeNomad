//! The instruction entries this server writes into a conversation: the memory titles and the preview's guide. OpenCode
//! ignores a value that did not change.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{App, Shared, memory, opencode_wire, opencode_wire::Endpoint};

/// Conversations whose entries are remembered.
const REMEMBERED: usize = 512;
/// Reading and writing the entries of one conversation, before a send or as it starts working.
const BUDGET: Duration = Duration::from_secs(2);
/// Conversations written at once as they start working: after a restart, many start together.
static STARTING: Semaphore = Semaphore::const_new(4);

/// The preview's guide: the key and the short text of its entry, and the full text `help` answers.
pub(crate) struct Guide {
    key: String,
    entry: String,
    pub(crate) full: String,
}

pub(crate) static GUIDE: LazyLock<Guide> = LazyLock::new(|| {
    let source = include_str!("browser-guide.json");
    let guide: Value = serde_json::from_str(source).expect("shipped guide");
    let part = |name: &str| guide[name].as_str().expect("shipped guide").to_owned();
    Guide {
        key: part("key"),
        entry: part("entry"),
        full: ["intro", "availability", "body", "unsupported", "footer"].map(part).join("\n"),
    }
});

/// What a conversation holds as far as this server wrote it.
#[derive(Default)]
struct Held {
    /// The count of outside changes it was last written under.
    seen: u64,
    /// Whether this server holds `codenomad.memory` written (`Some(true)`) or removed (`Some(false)`).
    memory: Option<bool>,
    /// Never forgotten with the memory entry: OpenCode would give the guide again to a user who removed it.
    guide: bool,
}

/// One conversation. Its slot is never replaced while it is remembered: a write may be running under it.
#[derive(Default)]
struct Slot {
    /// Counts what may have changed the entry besides this server's writes.
    changes: AtomicU64,
    /// One writer at a time.
    held: tokio::sync::Mutex<Held>,
}

impl Slot {
    fn changed(&self) {
        self.changes.fetch_add(1, Relaxed);
    }
}

#[derive(Default)]
pub struct Written {
    slots: Mutex<Slots>,
    /// Conversations being written as they start working.
    starting: Mutex<HashSet<String>>,
}

/// A client writes the entry itself: a change before its request and after it, however it ends.
pub(crate) struct ClientWrite<'a>(&'a Written, &'a str);

impl Drop for ClientWrite<'_> {
    fn drop(&mut self) {
        self.0.changed(self.1);
    }
}

#[derive(Default)]
struct Slots {
    /// Another OpenCode can have another database.
    endpoint: Weak<Endpoint>,
    memory_enabled: Option<bool>,
    sessions: HashMap<String, Arc<Slot>>,
    order: VecDeque<String>,
}

impl Written {
    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot(&self, endpoint: &Arc<Endpoint>, session: &str, memory_enabled: bool) -> Arc<Slot> {
        let mut slots = self.lock();
        let now = Arc::downgrade(endpoint);
        if !slots.endpoint.ptr_eq(&now) {
            *slots = Slots {
                endpoint: now,
                memory_enabled: slots.memory_enabled.or(Some(memory_enabled)),
                ..Default::default()
            };
        } else {
            slots.memory_enabled.get_or_insert(memory_enabled);
        }
        if let Some(slot) = slots.sessions.get(session) {
            return slot.clone();
        }
        while slots.sessions.len() >= REMEMBERED
            && let Some(oldest) = slots.order.pop_front()
        {
            slots.sessions.remove(&oldest);
        }
        slots.order.push_back(session.to_owned());
        slots.sessions.entry(session.to_owned()).or_default().clone()
    }

    /// A `server` config write: forget held memory entries only when `memoryEnabled` actually changed.
    pub fn memory_enabled(&self, enabled: bool) {
        let mut slots = self.lock();
        if slots.memory_enabled.replace(enabled) == Some(!enabled) {
            slots.sessions.values().for_each(|slot| slot.changed());
        }
    }

    #[cfg(test)]
    /// Forget what each conversation holds.
    pub fn invalidate(&self) {
        self.lock().sessions.values().for_each(|slot| slot.changed());
    }

    /// Another writer touches the entry of `session`.
    fn changed(&self, session: &str) {
        if let Some(slot) = self.lock().sessions.get(session) {
            slot.changed();
        }
    }

    pub(crate) fn client_write<'a>(&'a self, session: &'a str) -> ClientWrite<'a> {
        self.changed(session);
        ClientWrite(self, session)
    }

    fn starting(&self) -> MutexGuard<'_, HashSet<String>> {
        self.starting.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Before a turn: writes `codenomad.memory` once per conversation while memory stays enabled, removes it while memory
/// is disabled, and writes the preview's guide while a preview can be driven. Advisory, within `BUDGET`. `owns` is
/// asked right before writing.
///
/// The guide is never removed: a removal is the user's wish, and it is not given again.
pub(crate) async fn sync<F, Check>(app: &App, endpoint: &Arc<Endpoint>, session: &str, memory_enabled: bool, owns: F)
where
    F: Fn() -> Check,
    Check: Future<Output = bool>,
{
    let work = async {
        let slot = app.instructions.slot(endpoint, session, memory_enabled);
        let mut held = slot.held.lock().await;
        if app.link_shared.load(Relaxed) && !speaks(app, endpoint, session).await {
            // What the other server writes meanwhile is unknown.
            held.memory = None;
            return;
        }
        // Read before preparing: a change that comes during the write leaves it unknown to the next one.
        let changes = slot.changes.load(Relaxed);
        if held.seen != changes {
            held.seen = changes;
            held.memory = None;
        }
        let need_memory = held.memory != Some(memory_enabled);
        let context = if memory_enabled && need_memory {
            memory::prepare_with_enabled(app, session, true).await
        } else {
            json!({ "supported": true })
        };
        let value = context["value"].as_str();
        let wanted = value.is_some();
        let rewrite = need_memory && context["supported"] == true && held.memory != Some(wanted);
        // Without the entries route, nothing is asked at each turn.
        let give =
            !held.guide && crate::automation::preview_available(app) && memory::capability(app).await == "supported";
        if !(rewrite || give) || !owns().await {
            return;
        }
        let Held { memory: remembered, guide: given, .. } = &mut *held;
        let titles = async {
            if !rewrite {
                return;
            }
            let key = memory::INSTRUCTION_KEY;
            // Cut off or unanswered, the entry is unknown.
            *remembered = None;
            if put(app, endpoint, session, key, value).await {
                *remembered = Some(wanted);
            } else if value.is_some() && owns().await && put(app, endpoint, session, key, None).await {
                // An uncertain put can leave the preceding entry installed: remove it and retry next turn.
                *remembered = Some(false);
            }
        };
        let guide = async {
            if give {
                *given = put(app, endpoint, session, &GUIDE.key, Some(&GUIDE.entry)).await;
            }
        };
        tokio::join!(titles, guide);
    };
    let _ = tokio::time::timeout(BUDGET, work).await;
}

/// With another server running: whether this one writes for `session`, only in a conversation of an open project.
async fn speaks(app: &App, endpoint: &Arc<Endpoint>, session: &str) -> bool {
    let Ok(record) = crate::opencode::session_record_with_timeout_at(app, endpoint, session, BUDGET).await else {
        return false;
    };
    let Some(directory) = record["location"]["directory"].as_str() else { return false };
    crate::tool_link::writes_for(app, directory).await
}

/// Writes the entry `key`, or removes it with `None`.
async fn put(app: &App, endpoint: &Arc<Endpoint>, session: &str, key: &str, value: Option<&str>) -> bool {
    if !app.native.current(endpoint) {
        return false;
    }
    let path =
        format!("/api/experimental/session/{}/instructions/entries/{key}", memory::identity::encode_component(session));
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
/// the entries are written now: the running turn reads them from its next request to the model.
pub(crate) fn observe(app: &Shared, endpoint: &Arc<Endpoint>, kind: &str, event: &Value) {
    if kind != "session.execution.started" {
        return;
    }
    let Some(session) = event["data"]["sessionID"].as_str().filter(|id| opencode_wire::valid_id(id)) else { return };
    if !app.instructions.starting().insert(session.to_owned()) {
        return;
    }
    let (app, endpoint, session) = (app.clone(), endpoint.clone(), session.to_owned());
    tokio::spawn(async move {
        started(&app, &endpoint, &session).await;
        app.instructions.starting().remove(&session);
    });
}

async fn started(app: &Shared, endpoint: &Arc<Endpoint>, session: &str) {
    let Ok(_turn) = STARTING.acquire().await else { return };
    // A conversation of a folder this server does not serve is left alone.
    if !matches!(tokio::time::timeout(BUDGET, memory::session_target(app, session)).await, Ok(Ok(_))) {
        return;
    }
    let reading = app.clone();
    // A configuration that cannot be read leaves the entries as they are.
    let enabled = tokio::task::spawn_blocking(move || memory::enabled(&reading).ok());
    let Ok(Some(enabled)) = enabled.await else { return };
    sync(app, endpoint, session, enabled, || async { true }).await;
}
