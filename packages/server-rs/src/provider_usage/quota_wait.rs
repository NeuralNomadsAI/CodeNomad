//! Restarts still owed to turns stopped on quota: at the announced reset with every account full, or at
//! once, recorded while the account changes. Every change starts its own write, on a blocking thread:
//! whoever must know it is on disk awaits it, the event loop does not. One timer tries those that are due.
//! The clients learn them from one event holding them all, which the hub replays to each new subscriber.
use std::{collections::HashMap, io, path::Path, sync::Mutex, time::Duration};

use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{sync::Notify, task::JoinHandle};
use tokio_util::sync::CancellationToken;

use super::turn_recovery;
use crate::{Shared, shared::now_ms};

const FILE: &str = "quota-waits.json";
/// The clock is read at least this often: a timer stands still while the machine sleeps.
const CLOCK_CHECK: Duration = Duration::from_secs(60);
const MAX_WAITS: usize = 128;
const MAX_CANCELS: usize = 512;
/// No try is made later than this after the planned time.
const STALE_MS: u64 = 26 * 3_600_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Wait {
    /// Wall-clock milliseconds of the next try.
    pub at: u64,
    /// The planned time, kept when a try is put off.
    pub due: u64,
    /// Times the try was put off since then, which spaces the next one.
    pub tries: u32,
    /// The accounts' integration, else the provider: the notice names it.
    pub integration: String,
    /// No account to choose from: the provider's Usage reading alone tells when the quota is back.
    #[serde(default)]
    pub usage_only: bool,
    /// A conversation on another model by then is left alone.
    pub provider: String,
    pub model: String,
    /// Owed at once, not at a reset: announced only once it had to be put off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub immediate: bool,
    /// Tells a row written again from the one read before, even with the same values.
    #[serde(skip)]
    pub write: u64,
}

impl Wait {
    /// `model` is a conversation's, as OpenCode gives it.
    pub(super) fn is_on(&self, model: &serde_json::Value) -> bool {
        model["providerID"] == self.provider && model["id"] == self.model
    }

    /// Whether its restart follows a wait: a provider without accounts only ever restarts at a reset.
    pub(super) fn waited(&self) -> bool {
        self.usage_only || !self.immediate
    }
}

/// By conversation.
type Rows = HashMap<String, Wait>;

#[derive(Default)]
struct Held {
    rows: Rows,
    /// What the file holds, once read.
    saved: Option<Rows>,
    /// Numbers the rows as they are set.
    writes: u64,
    /// Counts cancellations: a decision notes the count it started at.
    count: u64,
    /// The count at the last cancellation of a conversation, and of an integration.
    sessions: HashMap<String, u64>,
    integrations: HashMap<String, u64>,
    /// Older notes count as cancelled: the two maps were emptied.
    floor: u64,
}

impl Held {
    fn cancelled(&self, since: u64, session_id: &str, integration: &str) -> bool {
        let after = |at: Option<&u64>| at.is_some_and(|&at| at > since);
        since < self.floor || after(self.sessions.get(session_id)) || after(self.integrations.get(integration))
    }

    fn cancel(&mut self) -> u64 {
        if self.sessions.len() + self.integrations.len() >= MAX_CANCELS {
            self.sessions.clear();
            self.integrations.clear();
            self.floor = self.count + 1;
        }
        self.count += 1;
        self.count
    }
}

#[derive(Default)]
pub(crate) struct Waits {
    held: Mutex<Held>,
    /// One reader or writer of the file at a time, on a blocking thread: `held` is never held over the disk.
    file: Mutex<()>,
    changed: Notify,
}

/// Whether the change reached the disk. The write goes on when nobody awaits it.
pub(super) type Saved = JoinHandle<bool>;

fn warn(message: &str) {
    crate::host::log_file::warn("accounts", message);
}

/// What the file holds. One that does not parse is set aside, so that nothing is written over it.
fn read(path: &Path) -> io::Result<Rows> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Rows::new()),
        Err(error) => return Err(error),
    };
    serde_json::from_slice(&bytes).or_else(|error| {
        let aside = path.with_extension("json.unreadable");
        std::fs::rename(path, &aside)?;
        warn(&format!("Unreadable quota waits set aside as {}: {error}", aside.display()));
        Ok(Rows::new())
    })
}

impl Waits {
    /// Noted before a decision, so that a cancellation arriving meanwhile still counts.
    pub(super) fn mark(&self) -> u64 {
        self.held.lock().unwrap().count
    }

    pub(super) fn cancelled(&self, since: u64, session_id: &str, integration: &str) -> bool {
        self.held.lock().unwrap().cancelled(since, session_id, integration)
    }

    /// Takes in what the file holds, then writes what differs.
    fn write(&self, data: &Path) -> bool {
        let _file = self.file.lock().unwrap();
        let path = data.join(FILE);
        self.load(&path) && self.store(&path)
    }

    /// Takes in the file before a row is looked up. False when it cannot be read: what is owed is then unknown.
    pub(super) async fn take_in(app: &Shared) -> bool {
        let app = app.clone();
        let read = move || {
            let waits = &app.provider_usage.waits;
            let _file = waits.file.lock().unwrap();
            waits.load(&app.data.join(FILE))
        };
        tokio::task::spawn_blocking(read).await.unwrap_or(false)
    }

    /// Once. A file that could not be read is read again at the next change or turn of the timer, and nothing
    /// is written over it before that. Under the `file` lock, as `store`.
    fn load(&self, path: &Path) -> bool {
        if self.held.lock().unwrap().saved.is_some() {
            return true;
        }
        let saved = match read(path) {
            Ok(saved) => saved,
            Err(error) => {
                warn(&format!("Quota waits were not read: {error}"));
                return false;
            }
        };
        let mut held = self.held.lock().unwrap();
        for (session_id, wait) in &saved {
            if !held.cancelled(0, session_id, &wait.integration) {
                held.rows.entry(session_id.clone()).or_insert_with(|| wait.clone());
            }
        }
        held.saved = Some(saved);
        true
    }

    fn store(&self, path: &Path) -> bool {
        let rows = {
            let held = self.held.lock().unwrap();
            if held.saved.as_ref() == Some(&held.rows) {
                return true;
            }
            held.rows.clone()
        };
        let bytes = serde_json::to_vec(&rows).expect("waits serialise");
        match crate::fs_util::private_io::write_private(path, &bytes) {
            Ok(()) => {
                self.held.lock().unwrap().saved = Some(rows);
                true
            }
            Err(error) => {
                warn(&format!("A quota wait was not saved: {error}"));
                false
            }
        }
    }

    fn save(app: &Shared) -> Saved {
        app.provider_usage.waits.changed.notify_one();
        let app = app.clone();
        tokio::task::spawn_blocking(move || app.provider_usage.waits.write(&app.data))
    }

    /// Numbers `wait` and also returns the row it replaced.
    pub(super) fn set(&self, app: &Shared, session_id: &str, wait: &mut Wait, since: u64) -> (Option<Wait>, Saved) {
        let mut previous = None;
        {
            let mut held = self.held.lock().unwrap();
            held.writes += 1;
            wait.write = held.writes;
            if !held.cancelled(since, session_id, &wait.integration)
                && (held.rows.len() < MAX_WAITS || held.rows.contains_key(session_id))
            {
                previous = held.rows.insert(session_id.to_owned(), wait.clone());
            }
        }
        (previous, Self::save(app))
    }

    /// Unless it was forgotten or set anew since `was` was read.
    pub(super) fn replace(&self, app: &Shared, session_id: &str, was: &Wait, next: Option<Wait>) -> Saved {
        {
            let mut held = self.held.lock().unwrap();
            if held.rows.get(session_id) == Some(was) {
                match next {
                    Some(next) => held.rows.insert(session_id.to_owned(), next),
                    None => held.rows.remove(session_id),
                };
            }
        }
        Self::save(app)
    }

    /// What OpenCode reports of a conversation ends its wait. Nothing is written or woken for one without.
    pub(super) fn forget(&self, app: &Shared, session_id: &str) {
        let changed = {
            let mut held = self.held.lock().unwrap();
            let count = held.cancel();
            held.sessions.insert(session_id.to_owned(), count);
            // Before the file is read, the row may be in it.
            held.rows.remove(session_id).is_some() || held.saved.is_none()
        };
        if changed {
            drop(Self::save(app));
        }
    }

    /// The user's Cancel: the wait is gone once that is on disk, else nothing changed.
    fn cancel_on_disk(&self, data: &Path, session_id: &str) -> bool {
        let _file = self.file.lock().unwrap();
        let path = data.join(FILE);
        if !self.load(&path) {
            return false;
        }
        let (removed, before, count) = {
            let mut held = self.held.lock().unwrap();
            let count = held.cancel();
            let before = held.sessions.insert(session_id.to_owned(), count);
            (held.rows.remove(session_id), before, count)
        };
        if self.store(&path) {
            return true;
        }
        let mut held = self.held.lock().unwrap();
        // Unless something else cancelled it meanwhile.
        if held.sessions.get(session_id) == Some(&count) {
            match before {
                Some(before) => held.sessions.insert(session_id.to_owned(), before),
                None => held.sessions.remove(session_id),
            };
            if let Some(wait) = removed
                && !held.cancelled(count, session_id, &wait.integration)
            {
                held.rows.entry(session_id.to_owned()).or_insert(wait);
            }
        }
        false
    }

    /// The user chose an account: what follows is theirs.
    pub(super) fn forget_integration(&self, app: &Shared, integration: &str) -> Saved {
        {
            let mut held = self.held.lock().unwrap();
            let count = held.cancel();
            held.integrations.insert(integration.to_owned(), count);
            held.rows.retain(|_, wait| wait.integration != integration);
        }
        Self::save(app)
    }

    pub(super) fn get(&self, session_id: &str) -> Option<Wait> {
        self.held.lock().unwrap().rows.get(session_id).cloned()
    }

    /// Whether the timer was woken since the last call.
    #[cfg(test)]
    pub(super) async fn woken(&self) -> bool {
        tokio::time::timeout(Duration::ZERO, self.changed.notified()).await.is_ok()
    }

    /// Restarts the conversation whose time came first, if one has at `now`. One at a call, so that
    /// each outcome is saved before the next, which gets a fresh clock.
    pub(super) async fn wake(&self, app: &Shared, now: u64) {
        let (since, session_id, wait) = {
            let held = self.held.lock().unwrap();
            let due = held.rows.iter().filter(|(_, wait)| wait.at <= now).min_by_key(|(_, wait)| wait.at);
            let Some((session_id, wait)) = due else { return };
            (held.count, session_id.clone(), wait.clone())
        };
        let next = if now.saturating_sub(wait.due) > STALE_MS {
            None
        } else {
            turn_recovery::resume(app, &session_id, &wait, now, since).await
        };
        let _ = self.replace(app, &session_id, &wait, next).await;
    }

    /// The server is killed and starts again: what the file holds is all that is left.
    #[cfg(test)]
    pub(super) fn restart_server(&self, data: &Path) {
        *self.held.lock().unwrap() = Held::default();
        self.write(data);
    }
}

/// The user does not want the conversation restarted.
pub(super) async fn cancel(State(app): State<Shared>, UrlPath(session_id): UrlPath<String>) -> StatusCode {
    let writing = app.clone();
    let cancel = move || writing.provider_usage.waits.cancel_on_disk(&writing.data, &session_id);
    let done = tokio::task::spawn_blocking(cancel).await.unwrap_or(false);
    app.provider_usage.waits.changed.notify_one();
    if done { StatusCode::NO_CONTENT } else { StatusCode::SERVICE_UNAVAILABLE }
}

pub(crate) async fn run(app: Shared, shutdown: CancellationToken) {
    let waits = &app.provider_usage.waits;
    let mut shown = None;
    loop {
        let writing = app.clone();
        let _ = tokio::task::spawn_blocking(move || writing.provider_usage.waits.write(&writing.data)).await;
        let mut rows = waits.held.lock().unwrap().rows.clone();
        let next = rows.values().map(|wait| wait.at).min();
        rows.retain(|_, wait| !wait.immediate || wait.tries > 0);
        if shown.as_ref() != Some(&rows) {
            app.emit(json!({ "type": "storage.stateChanged", "owner": "quotaWaits", "value": &rows }));
            shown = Some(rows);
        }
        let pause = next.map_or(CLOCK_CHECK, |at| Duration::from_millis(at.saturating_sub(now_ms())).min(CLOCK_CHECK));
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = waits.changed.notified() => continue,
            () = tokio::time::sleep(pause) => {}
        }
        tokio::select! {
            () = shutdown.cancelled() => return,
            () = waits.wake(&app, now_ms()) => {}
        }
    }
}
