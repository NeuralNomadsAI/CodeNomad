//! Server-side OS system sleep prevention in `--desktop-daemon` mode. Holds a system-sleep lock
//! (display may still sleep) whenever `ui.settings.keepComputerAwake` is enabled or an agent
//! session or Mission is actively working, releasing it when neither applies or the server stops.

mod platform;
#[cfg(test)]
mod tests;

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use serde_json::Value;

use platform::{OsWakeGuard, SessionWatcher, WakeGuard};

const MAX_TRACKED_WORK: usize = 1024;

#[derive(Default)]
struct WorkTracker {
    sessions: HashSet<String>,
}

impl WorkTracker {
    fn is_active(&self) -> bool {
        !self.sessions.is_empty()
    }

    fn observe_event(&mut self, kind: &str, data: &Value) -> bool {
        match kind {
            "session.execution.started"
            | "session.step.started"
            | "session.compaction.started"
            | "session.retry.scheduled" => {
                if let Some(id) = data["sessionID"].as_str().filter(|s| !s.is_empty())
                    && self.sessions.len() < MAX_TRACKED_WORK
                {
                    self.sessions.insert(id.to_owned());
                }
            }
            "session.execution.succeeded"
            | "session.execution.failed"
            | "session.execution.interrupted"
            | "session.compaction.ended"
            | "session.compaction.failed" => {
                if let Some(id) = data["sessionID"].as_str() {
                    self.sessions.remove(id);
                }
            }
            "session.deleted" => {
                if let Some(id) = data["sessionID"].as_str().or_else(|| data["info"]["id"].as_str()) {
                    self.sessions.remove(id);
                }
            }
            _ => {}
        }
        self.is_active()
    }

    fn clear(&mut self) {
        self.sessions.clear();
    }
}

struct WakeState<G> {
    tracker: WorkTracker,
    keep_awake: bool,
    stopped: bool,
    guard: Option<G>,
}

impl<G> Default for WakeState<G> {
    fn default() -> Self {
        Self { tracker: WorkTracker::default(), keep_awake: false, stopped: false, guard: None }
    }
}

impl<G> WakeState<G> {
    fn wants_lock(&self) -> bool {
        !self.stopped && (self.keep_awake || self.tracker.is_active())
    }

    fn reason_label(&self) -> &'static str {
        match (self.keep_awake, self.tracker.is_active()) {
            (true, true) => "setting+work",
            (true, false) => "setting",
            (false, true) => "work",
            (false, false) => "idle",
        }
    }
}

fn runtime_enabled() -> bool {
    !cfg!(test) && crate::config::desktop_daemon() && !crate::bench::isolated_opencode()
}

struct WakeLockCore<G> {
    enabled: bool,
    inner: Mutex<WakeState<G>>,
}

impl<G: WakeGuard> WakeLockCore<G> {
    fn new(enabled: bool, keep_awake: bool, acquire: impl FnOnce() -> Option<G>) -> Self {
        let lock = Self { enabled, inner: Mutex::new(WakeState { keep_awake, ..WakeState::default() }) };
        lock.reconcile(acquire);
        lock
    }

    fn set_keep_awake(&self, keep_awake: bool, acquire: impl FnOnce() -> Option<G>) {
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.keep_awake = keep_awake;
        }
        self.reconcile(acquire);
    }

    fn observe_event(&self, kind: &str, data: &Value, acquire: impl FnOnce() -> Option<G>) {
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.tracker.observe_event(kind, data);
        }
        self.reconcile(acquire);
    }

    fn clear_work(&self, acquire: impl FnOnce() -> Option<G>) {
        {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.tracker.clear();
        }
        self.reconcile(acquire);
    }

    fn clear_all(&self) {
        let dropped_guard = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            state.stopped = true;
            state.keep_awake = false;
            state.tracker.clear();
            state.guard.take()
        };
        if dropped_guard.is_some() {
            drop(dropped_guard);
            crate::host::log_file::info("wake_lock", "Released system wake lock");
        }
    }

    fn needs_session_watch(&self) -> bool {
        if !self.enabled {
            return false;
        }
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !state.wants_lock() {
            return false;
        }
        match state.guard.as_mut() {
            None => true,
            Some(guard) => !guard.is_alive() || guard.can_upgrade(),
        }
    }

    fn reconcile(&self, acquire: impl FnOnce() -> Option<G>) {
        let (should_acquire, dropped_guard, dropped_dead) = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !self.enabled || !state.wants_lock() {
                (false, state.guard.take(), false)
            } else if state.guard.as_mut().is_some_and(|g| !g.is_alive()) {
                (true, state.guard.take(), true)
            } else {
                (state.guard.is_none(), None, false)
            }
        };
        if dropped_guard.is_some() {
            drop(dropped_guard);
            if !dropped_dead {
                crate::host::log_file::info("wake_lock", "Released system wake lock");
            }
        }
        if !should_acquire {
            return;
        }
        let Some(guard) = acquire() else {
            crate::host::log_file::warn("wake_lock", "Failed to acquire system wake lock");
            return;
        };
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if self.enabled && state.wants_lock() && state.guard.is_none() {
            let reason = state.reason_label();
            let backend = guard.backend_name();
            state.guard = Some(guard);
            drop(state);
            crate::host::log_file::info("wake_lock", &format!("Acquired system wake lock ({reason}, {backend})"));
        } else {
            drop(state);
            drop(guard);
        }
    }

    /// Retries acquisition when the desktop session becomes reachable (e.g. GNOME starting after a
    /// login-launched server). Returns `true` when watching is no longer needed.
    fn retry_upgrade(&self, acquire: impl FnOnce() -> Option<G>, acquire_primary: impl FnOnce() -> Option<G>) -> bool {
        enum Action {
            Done,
            AcquireAny,
            UpgradePrimary,
        }
        let (action, dropped_dead) = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !self.enabled || !state.wants_lock() {
                (Action::Done, None)
            } else if let Some(guard) = state.guard.as_mut() {
                if !guard.is_alive() {
                    (Action::AcquireAny, state.guard.take())
                } else if guard.can_upgrade() {
                    (Action::UpgradePrimary, None)
                } else {
                    (Action::Done, None)
                }
            } else {
                (Action::AcquireAny, None)
            }
        };
        drop(dropped_dead);
        let new_guard = match action {
            Action::Done => return true,
            Action::AcquireAny => acquire(),
            Action::UpgradePrimary => acquire_primary(),
        };
        let Some(guard) = new_guard else {
            return false;
        };
        let done = !guard.can_upgrade();
        let backend = guard.backend_name();
        let (stored, replaced, reason) = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !self.enabled || !state.wants_lock() {
                (false, Some(guard), "idle")
            } else if state.guard.as_mut().is_some_and(|g| g.is_alive() && !g.can_upgrade()) {
                (false, Some(guard), "idle")
            } else {
                let reason = state.reason_label();
                let old = state.guard.replace(guard);
                (true, old, reason)
            }
        };
        if stored {
            let upgraded = replaced.is_some();
            drop(replaced);
            let verb = if upgraded { "Upgraded" } else { "Acquired" };
            crate::host::log_file::info("wake_lock", &format!("{verb} system wake lock ({reason}, {backend})"));
            done
        } else {
            drop(replaced);
            true
        }
    }
}

/// Holds an OS system-sleep assertion (display may still sleep) whenever `--desktop-daemon`
/// has `ui.settings.keepComputerAwake` enabled or observes active agent sessions (including
/// Mission turns), releasing it when neither applies or the server stops.
pub struct ActivityWakeLock {
    core: Arc<WakeLockCore<OsWakeGuard>>,
    watcher: Mutex<Option<SessionWatcher>>,
}

impl Default for ActivityWakeLock {
    fn default() -> Self {
        Self::new(false)
    }
}

impl ActivityWakeLock {
    pub fn new(keep_awake: bool) -> Self {
        let lock = Self {
            core: Arc::new(WakeLockCore::new(runtime_enabled(), keep_awake, OsWakeGuard::acquire)),
            watcher: Mutex::new(None),
        };
        lock.sync_watcher();
        lock
    }

    pub fn set_keep_awake(&self, keep_awake: bool) {
        self.core.set_keep_awake(keep_awake, OsWakeGuard::acquire);
        self.sync_watcher();
    }

    pub fn observe_event(&self, kind: &str, data: &Value) {
        self.core.observe_event(kind, data, OsWakeGuard::acquire);
        self.sync_watcher();
    }

    pub fn clear_work(&self) {
        self.core.clear_work(OsWakeGuard::acquire);
        self.sync_watcher();
    }

    pub fn clear_all(&self) {
        self.core.clear_all();
        self.sync_watcher();
    }

    fn sync_watcher(&self) {
        let need_watch = self.core.needs_session_watch();
        let dropped = {
            let mut slot = self.watcher.lock().unwrap_or_else(|e| e.into_inner());
            if !need_watch {
                slot.take()
            } else if slot.as_ref().is_none_or(|w| !w.is_alive()) {
                let old = slot.take();
                let weak = Arc::downgrade(&self.core);
                *slot = SessionWatcher::start(move || {
                    let Some(core) = weak.upgrade() else {
                        return true;
                    };
                    core.retry_upgrade(OsWakeGuard::acquire, OsWakeGuard::acquire_primary)
                });
                old
            } else {
                None
            }
        };
        drop(dropped);
    }

    #[cfg(test)]
    pub(crate) fn keep_awake_for_test(&self) -> bool {
        self.core.inner.lock().unwrap_or_else(|e| e.into_inner()).keep_awake
    }
}

impl Drop for ActivityWakeLock {
    fn drop(&mut self) {
        self.clear_all();
    }
}
