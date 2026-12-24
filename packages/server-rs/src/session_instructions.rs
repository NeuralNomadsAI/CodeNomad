//! The instruction entries this server writes into a conversation, under the keys and with the texts of the plugin, so
//! that both can write them without doubling anything: OpenCode ignores a value that did not change.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash as _, Hasher as _},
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

/// The key and the text of the preview's guide, shared with the plugin.
static GUIDE: LazyLock<(String, String)> = LazyLock::new(|| {
    let source = include_str!("../../opencode-plugins/src/opencode/automation/browser-guide.json");
    let guide: Value = serde_json::from_str(source).expect("shipped guide");
    let part = |name: &str| guide[name].as_str().expect("shipped guide").to_owned();
    (part("key"), ["intro", "availability", "body", "unsupported", "footer"].map(part).join("\n"))
});

/// What a conversation holds as far as this server wrote it.
#[derive(Default)]
struct Held {
    /// The count of outside changes it was last written under.
    seen: u64,
    /// The memory titles: `None` when unknown, `Some(None)` once removed.
    memory: Option<Option<u64>>,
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
    sessions: HashMap<String, Arc<Slot>>,
    order: VecDeque<String>,
}

impl Written {
    fn lock(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn slot(&self, endpoint: &Arc<Endpoint>, session: &str) -> Arc<Slot> {
        let mut slots = self.lock();
        let now = Arc::downgrade(endpoint);
        if !slots.endpoint.ptr_eq(&now) {
            *slots = Slots { endpoint: now, ..Default::default() };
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

    /// A setting changed what the entries hold.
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

    /// The plugin is about to write `value`: what this server wrote stays only if it is the same.
    pub(crate) fn writes(&self, session: &str, value: Option<&str>) {
        let Some(slot) = self.lock().sessions.get(session).cloned() else { return };
        if !slot.held.try_lock().is_ok_and(|held| held.memory == Some(value.map(digest))) {
            slot.changed();
        }
    }

    fn starting(&self) -> MutexGuard<'_, HashSet<String>> {
        self.starting.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn digest(value: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// Before a turn: writes into `session` what it does not hold already of the memory titles, removed while memory is
/// disabled, and of the preview's guide while a preview can be driven. Advisory, within `BUDGET`. `owns` is asked
/// right before writing.
///
/// The guide is never removed: the plugin takes a removal for the user's wish and does not give it again.
pub(crate) async fn sync<F, Check>(app: &App, endpoint: &Arc<Endpoint>, session: &str, memory_enabled: bool, owns: F)
where
    F: Fn() -> Check,
    Check: Future<Output = bool>,
{
    let work = async {
        let slot = app.instructions.slot(endpoint, session);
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
        let context = if memory_enabled {
            memory::prepare_with_enabled(app, session, true).await
        } else {
            json!({ "supported": true })
        };
        let value = context["value"].as_str();
        let wanted = value.map(digest);
        let rewrite = context["supported"] == true && held.memory != Some(wanted);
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
                // An uncertain put can leave the preceding entry installed: never replay it.
                *remembered = Some(None);
            }
        };
        let guide = async {
            if give {
                *given = put(app, endpoint, session, &GUIDE.0, Some(&GUIDE.1)).await;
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
