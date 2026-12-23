//! Turns stopped with every account full, waiting for the announced reset. One timer serves them all,
//! and a small file keeps them across a restart of the server.
use std::{collections::HashMap, path::Path, sync::Mutex, time::Duration};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::turn_recovery;
use crate::{Shared, shared::now_ms};

const FILE: &str = "quota-waits.json";
/// The clock is read at least this often: a timer stands still while the machine sleeps.
const CLOCK_CHECK: Duration = Duration::from_secs(60);
const MAX_WAITS: usize = 128;
/// A server started this long after the time no longer restarts the turn.
const STALE_MS: u64 = 26 * 3_600_000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Wait {
    /// Wall-clock milliseconds.
    pub at: u64,
    pub integration: String,
}

/// By conversation.
type Rows = HashMap<String, Wait>;

#[derive(Default)]
pub(crate) struct Waits {
    /// Read from the file on first use.
    rows: Mutex<Option<Rows>>,
    changed: Notify,
}

impl Waits {
    fn update<T>(&self, data: &Path, change: impl FnOnce(&mut Rows) -> T) -> T {
        let mut slot = self.rows.lock().unwrap();
        let rows = slot.get_or_insert_with(|| {
            let saved = std::fs::read(data.join(FILE)).ok();
            saved.and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
        });
        let before = rows.clone();
        let result = change(rows);
        if *rows != before {
            let bytes = serde_json::to_vec(rows).expect("waits serialise");
            if let Err(error) = crate::fs_util::private_io::write_private(&data.join(FILE), &bytes) {
                crate::host::log_file::warn("accounts", &format!("A quota wait was not saved: {error}"));
            }
            self.changed.notify_one();
        }
        result
    }

    pub(super) fn set(&self, data: &Path, session_id: &str, wait: Wait) {
        self.update(data, |rows| {
            if rows.len() < MAX_WAITS || rows.contains_key(session_id) {
                rows.insert(session_id.to_owned(), wait);
            }
        });
    }

    pub(super) fn forget(&self, data: &Path, session_id: &str) {
        self.update(data, |rows| rows.remove(session_id));
    }

    /// The user chose an account: what follows is theirs.
    pub(super) fn forget_integration(&self, data: &Path, integration: &str) {
        self.update(data, |rows| rows.retain(|_, wait| wait.integration != integration));
    }

    #[cfg(test)]
    pub(super) fn get(&self, data: &Path, session_id: &str) -> Option<Wait> {
        self.update(data, |rows| rows.get(session_id).cloned())
    }

    /// Restarts the conversations whose time has come at `now`.
    pub(super) async fn wake(&self, app: &Shared, now: u64) {
        let due: Vec<(String, Wait)> = self.update(&app.data, |rows| {
            rows.iter().filter(|(_, wait)| wait.at <= now).map(|(id, wait)| (id.clone(), wait.clone())).collect()
        });
        for (session_id, wait) in due {
            let next =
                if now - wait.at > STALE_MS { None } else { turn_recovery::resume(app, &session_id, &wait, now).await };
            // Unless it was forgotten or set anew meanwhile.
            self.update(&app.data, |rows| {
                if rows.get(&session_id) == Some(&wait) {
                    match next {
                        Some(next) => rows.insert(session_id, next),
                        None => rows.remove(&session_id),
                    };
                }
            });
        }
    }

    /// The restart of the server: the file is all that is left.
    #[cfg(test)]
    pub(super) fn reload(&self) {
        *self.rows.lock().unwrap() = None;
    }
}

pub(crate) async fn run(app: Shared, shutdown: CancellationToken) {
    let waits = &app.provider_usage.waits;
    loop {
        let next = waits.update(&app.data, |rows| rows.values().map(|wait| wait.at).min());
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
