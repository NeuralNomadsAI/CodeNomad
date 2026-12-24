//! Turns stopped with every account full, waiting for the announced reset. The event stream only
//! touches memory; the task of the one timer reads and writes the file that keeps the waits across a
//! restart of the server. The clients learn them from one event holding them all, which the hub replays
//! to each new subscriber.
use std::{collections::HashMap, path::Path, sync::Mutex, time::Duration};

use axum::{
    extract::{Path as UrlPath, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Notify;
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
}

impl Wait {
    /// `model` is a conversation's, as OpenCode gives it.
    pub(super) fn is_on(&self, model: &serde_json::Value) -> bool {
        model["providerID"] == self.provider && model["id"] == self.model
    }
}

/// By conversation.
type Rows = HashMap<String, Wait>;

#[derive(Default)]
struct Held {
    rows: Rows,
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
    changed: Notify,
}

impl Waits {
    /// Noted before a decision, so that a cancellation arriving meanwhile still counts.
    pub(super) fn mark(&self) -> u64 {
        self.held.lock().unwrap().count
    }

    pub(super) fn cancelled(&self, since: u64, session_id: &str, integration: &str) -> bool {
        self.held.lock().unwrap().cancelled(since, session_id, integration)
    }

    pub(super) fn set(&self, session_id: &str, wait: Wait, since: u64) {
        let mut held = self.held.lock().unwrap();
        if !held.cancelled(since, session_id, &wait.integration)
            && (held.rows.len() < MAX_WAITS || held.rows.contains_key(session_id))
        {
            held.rows.insert(session_id.to_owned(), wait);
            self.changed.notify_one();
        }
    }

    pub(super) fn forget(&self, session_id: &str) {
        let mut held = self.held.lock().unwrap();
        let count = held.cancel();
        held.sessions.insert(session_id.to_owned(), count);
        if held.rows.remove(session_id).is_some() {
            self.changed.notify_one();
        }
    }

    /// The user chose an account: what follows is theirs.
    pub(super) fn forget_integration(&self, integration: &str) {
        let mut held = self.held.lock().unwrap();
        let count = held.cancel();
        held.integrations.insert(integration.to_owned(), count);
        held.rows.retain(|_, wait| wait.integration != integration);
        self.changed.notify_one();
    }

    #[cfg(test)]
    pub(super) fn get(&self, session_id: &str) -> Option<Wait> {
        self.held.lock().unwrap().rows.get(session_id).cloned()
    }

    /// Takes in what the file holds, less what was cancelled before it was read, and returns it.
    fn load(&self, data: &Path) -> Rows {
        let saved = std::fs::read(data.join(FILE)).ok();
        let saved: Rows = saved.and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let mut held = self.held.lock().unwrap();
        for (session_id, wait) in &saved {
            if !held.cancelled(0, session_id, &wait.integration) {
                held.rows.entry(session_id.clone()).or_insert_with(|| wait.clone());
            }
        }
        saved
    }

    fn save(&self, data: &Path, saved: &mut Rows) {
        let rows = self.held.lock().unwrap().rows.clone();
        if rows == *saved {
            return;
        }
        let bytes = serde_json::to_vec(&rows).expect("waits serialise");
        match crate::fs_util::private_io::write_private(&data.join(FILE), &bytes) {
            Ok(()) => *saved = rows,
            Err(error) => {
                crate::host::log_file::warn("accounts", &format!("A quota wait was not saved: {error}"));
            }
        }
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
        // Unless it was forgotten or set anew meanwhile.
        let mut held = self.held.lock().unwrap();
        if held.rows.get(&session_id) == Some(&wait) {
            match next {
                Some(next) => held.rows.insert(session_id, next),
                None => held.rows.remove(&session_id),
            };
        }
    }

    /// The server restarts: what the file holds is all that is left.
    #[cfg(test)]
    pub(super) fn restart_server(&self, data: &Path) {
        self.save(data, &mut Rows::default());
        *self.held.lock().unwrap() = Held::default();
        self.load(data);
    }
}

/// The user does not want the conversation restarted.
pub(super) async fn cancel(State(app): State<Shared>, UrlPath(session_id): UrlPath<String>) -> StatusCode {
    app.provider_usage.waits.forget(&session_id);
    StatusCode::NO_CONTENT
}

pub(crate) async fn run(app: Shared, shutdown: CancellationToken) {
    let waits = &app.provider_usage.waits;
    let mut saved = waits.load(&app.data);
    let mut shown = None;
    loop {
        waits.save(&app.data, &mut saved);
        let rows = waits.held.lock().unwrap().rows.clone();
        let next = rows.values().map(|wait| wait.at).min();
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
