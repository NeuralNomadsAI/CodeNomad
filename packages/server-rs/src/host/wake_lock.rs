//! Server-side OS system sleep prevention in `--desktop-daemon` mode. Holds a system-sleep lock
//! (display may still sleep) whenever `ui.settings.keepComputerAwake` is enabled or an agent
//! session or Mission is actively working, releasing it when neither applies or the server stops.
//! All OS calls run on one dedicated thread so callers on the Tokio runtime never block.

mod platform;
#[cfg(test)]
mod tests;

use std::{
    collections::HashSet,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde_json::Value;

use platform::{Acquired, OsBackend, WakeBackend, WakeGuard};

const MAX_TRACKED_WORK: usize = 1024;

#[derive(Clone, Copy)]
struct Timing {
    check_interval: Duration,
    acquire_timeout: Duration,
    gnome_backoff_initial: Duration,
    gnome_backoff_max: Duration,
    stop_timeout: Duration,
}

impl Timing {
    const PRODUCTION: Self = Self {
        check_interval: Duration::from_secs(30),
        acquire_timeout: Duration::from_secs(3),
        gnome_backoff_initial: Duration::from_secs(30),
        gnome_backoff_max: Duration::from_secs(300),
        stop_timeout: Duration::from_secs(1),
    };
}

const START_EVENTS: &[&str] =
    &["session.execution.started", "session.step.started", "session.compaction.started", "session.retry.scheduled"];
const END_EVENTS: &[&str] = &[
    "session.execution.succeeded",
    "session.execution.failed",
    "session.execution.interrupted",
    "session.compaction.ended",
    "session.compaction.failed",
];

#[derive(Default)]
struct WorkTracker {
    sessions: HashSet<String>,
}

impl WorkTracker {
    fn is_tracked_kind(kind: &str) -> bool {
        START_EVENTS.contains(&kind) || END_EVENTS.contains(&kind) || kind == "session.deleted"
    }

    fn is_active(&self) -> bool {
        !self.sessions.is_empty()
    }

    fn observe_event(&mut self, kind: &str, data: &Value) {
        if START_EVENTS.contains(&kind) {
            if let Some(id) = data["sessionID"].as_str().filter(|s| !s.is_empty())
                && self.sessions.len() < MAX_TRACKED_WORK
            {
                self.sessions.insert(id.to_owned());
            }
        } else if END_EVENTS.contains(&kind) {
            if let Some(id) = data["sessionID"].as_str() {
                self.sessions.remove(id);
            }
        } else if kind == "session.deleted"
            && let Some(id) = data["sessionID"].as_str().or_else(|| data["info"]["id"].as_str())
        {
            self.sessions.remove(id);
        }
    }

    fn clear(&mut self) {
        self.sessions.clear();
    }
}

struct SharedState {
    tracker: WorkTracker,
    keep_awake: bool,
    stopped: bool,
    waited: bool,
    exited: bool,
}

impl SharedState {
    fn wanted(&self) -> bool {
        !self.stopped && (self.keep_awake || self.tracker.is_active())
    }
}

struct Shared {
    state: Mutex<SharedState>,
    cvar: Condvar,
}

fn runtime_enabled() -> bool {
    !cfg!(test) && crate::config::desktop_daemon() && !crate::bench::isolated_opencode()
}

struct WakeController {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    stop_timeout: Duration,
}

impl WakeController {
    fn start<B: WakeBackend>(enabled: bool, keep_awake: bool, backend: B, timing: Timing) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(SharedState {
                tracker: WorkTracker::default(),
                keep_awake,
                stopped: false,
                waited: !enabled,
                exited: !enabled,
            }),
            cvar: Condvar::new(),
        });
        let worker = if enabled {
            let worker_shared = Arc::clone(&shared);
            match std::thread::Builder::new()
                .name("wake-lock".into())
                .spawn(move || run_worker(worker_shared, backend, timing))
            {
                Ok(handle) => Some(handle),
                Err(_) => {
                    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.exited = true;
                    state.waited = true;
                    None
                }
            }
        } else {
            None
        };
        Self { shared, worker: Mutex::new(worker), stop_timeout: timing.stop_timeout }
    }

    fn update(&self, mutate: impl FnOnce(&mut SharedState)) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.wanted();
        mutate(&mut state);
        if state.wanted() != before {
            self.shared.cvar.notify_one();
        }
    }

    fn set_keep_awake(&self, keep_awake: bool) {
        self.update(|s| s.keep_awake = keep_awake);
    }

    fn observe_event(&self, kind: &str, data: &Value) {
        if !WorkTracker::is_tracked_kind(kind) {
            return;
        }
        self.update(|s| s.tracker.observe_event(kind, data));
    }

    fn clear_work(&self) {
        self.update(|s| s.tracker.clear());
    }

    /// First call only signals stop (non-blocking for the runtime shutdown callback); one later
    /// call or `Drop` performs the single bounded wait; further calls return immediately.
    fn clear_all(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            state.stopped = true;
            state.keep_awake = false;
            state.tracker.clear();
            self.shared.cvar.notify_all();
            return;
        }
        self.wait_stopped_locked(state);
    }

    fn wait_stopped_locked(&self, mut state: MutexGuard<'_, SharedState>) {
        if state.waited {
            return;
        }
        state.waited = true;
        let (state, _) = self
            .shared
            .cvar
            .wait_timeout_while(state, self.stop_timeout, |s| !s.exited)
            .unwrap_or_else(|e| e.into_inner());
        let exited = state.exited;
        drop(state);
        if exited && let Some(handle) = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

impl Drop for WakeController {
    fn drop(&mut self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.stopped {
            state.stopped = true;
            state.keep_awake = false;
            state.tracker.clear();
            self.shared.cvar.notify_all();
        }
        self.wait_stopped_locked(state);
    }
}

fn next_wait(has_guard: bool, next_gnome_retry: Option<Instant>, timing: Timing, now: Instant) -> Duration {
    if !has_guard {
        return timing.check_interval;
    }
    next_gnome_retry
        .map(|at| at.saturating_duration_since(now).min(timing.check_interval))
        .unwrap_or(timing.check_interval)
}

fn run_worker<B: WakeBackend>(shared: Arc<Shared>, backend: B, timing: Timing) {
    let mut guard: Option<B::Guard> = None;
    let mut failed_logged = false;
    let mut next_gnome_retry: Option<Instant> = None;
    let mut gnome_backoff = timing.gnome_backoff_initial;

    let still_wanted = || shared.state.lock().unwrap_or_else(|e| e.into_inner()).wanted();
    let abort = || !still_wanted();

    loop {
        let wanted = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if state.stopped {
                    break None;
                }
                let wanted = state.wanted();
                if !wanted && guard.is_none() {
                    failed_logged = false;
                    next_gnome_retry = None;
                    gnome_backoff = timing.gnome_backoff_initial;
                    state = shared.cvar.wait(state).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                break Some(wanted);
            }
        };
        let Some(wanted) = wanted else { break };

        if !wanted {
            if guard.take().is_some() {
                crate::host::log_file::info("wake_lock", "Released system wake lock");
            }
            failed_logged = false;
            next_gnome_retry = None;
            gnome_backoff = timing.gnome_backoff_initial;
            continue;
        }

        if guard.as_mut().is_some_and(|g| !g.is_alive()) {
            guard = None;
            next_gnome_retry = None;
            gnome_backoff = timing.gnome_backoff_initial;
        }

        if guard.is_none() {
            match backend.acquire(timing.acquire_timeout, &abort) {
                Some(Acquired { guard: acquired, retry_gnome }) if still_wanted() => {
                    let name = acquired.backend_name();
                    let verb = if failed_logged { "Recovered" } else { "Acquired" };
                    failed_logged = false;
                    guard = Some(acquired);
                    crate::host::log_file::info("wake_lock", &format!("{verb} system wake lock ({name})"));
                    if retry_gnome {
                        gnome_backoff = timing.gnome_backoff_initial;
                        next_gnome_retry = Some(Instant::now() + gnome_backoff);
                    } else {
                        next_gnome_retry = None;
                    }
                }
                Some(_) => continue,
                None if still_wanted() => {
                    if !failed_logged {
                        failed_logged = true;
                        crate::host::log_file::warn("wake_lock", "Failed to acquire system wake lock");
                    }
                }
                None => continue,
            }
        } else if let Some(at) = next_gnome_retry
            && Instant::now() >= at
        {
            match backend.try_gnome(timing.acquire_timeout, &abort) {
                Some(gnome_guard) if still_wanted() => {
                    let name = gnome_guard.backend_name();
                    guard = Some(gnome_guard);
                    next_gnome_retry = None;
                    crate::host::log_file::info("wake_lock", &format!("Upgraded system wake lock ({name})"));
                }
                Some(_) => continue,
                None => {
                    gnome_backoff = (gnome_backoff * 2).min(timing.gnome_backoff_max);
                    next_gnome_retry = Some(Instant::now() + gnome_backoff);
                }
            }
        }

        let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopped || !state.wanted() {
            continue;
        }
        let wait_for = next_wait(guard.is_some(), next_gnome_retry, timing, Instant::now());
        let _ = shared.cvar.wait_timeout(state, wait_for);
    }

    if guard.take().is_some() {
        crate::host::log_file::info("wake_lock", "Released system wake lock");
    }
    let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
    state.exited = true;
    shared.cvar.notify_all();
}

/// Holds an OS system-sleep assertion (display may still sleep) whenever `--desktop-daemon`
/// has `ui.settings.keepComputerAwake` enabled or observes active agent sessions (including
/// Mission turns), releasing it when neither applies or the server stops.
pub struct ActivityWakeLock {
    controller: WakeController,
}

impl ActivityWakeLock {
    pub fn new(keep_awake: bool) -> Self {
        Self { controller: WakeController::start(runtime_enabled(), keep_awake, OsBackend, Timing::PRODUCTION) }
    }

    pub fn set_keep_awake(&self, keep_awake: bool) {
        self.controller.set_keep_awake(keep_awake);
    }

    pub fn observe_event(&self, kind: &str, data: &Value) {
        self.controller.observe_event(kind, data);
    }

    pub fn clear_work(&self) {
        self.controller.clear_work();
    }

    pub fn clear_all(&self) {
        self.controller.clear_all();
    }

    #[cfg(test)]
    pub(crate) fn keep_awake_for_test(&self) -> bool {
        self.controller.shared.state.lock().unwrap_or_else(|e| e.into_inner()).keep_awake
    }
}
