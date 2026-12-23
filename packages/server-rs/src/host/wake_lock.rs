//! Server-side OS system sleep prevention in `--desktop-daemon` mode. Holds a system-sleep lock
//! (display may still sleep) whenever `ui.settings.keepComputerAwake` is enabled or an agent
//! session or Mission is actively working, releasing it when neither applies or the server stops.

use std::{collections::HashSet, sync::Mutex};

use serde_json::Value;

const MAX_TRACKED_WORK: usize = 1024;
#[cfg(any(windows, all(unix, not(target_os = "macos"))))]
const KEEP_AWAKE_REASON: &str = "CodeNomad keeping system awake";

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
}

fn runtime_enabled() -> bool {
    !cfg!(test) && crate::config::desktop_daemon() && !crate::bench::isolated_opencode()
}

struct WakeLockCore<G> {
    enabled: bool,
    inner: Mutex<WakeState<G>>,
}

impl<G> WakeLockCore<G> {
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

    fn reconcile(&self, acquire: impl FnOnce() -> Option<G>) {
        let (should_acquire, dropped_guard) = {
            let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !self.enabled || !state.wants_lock() {
                (false, state.guard.take())
            } else {
                (state.guard.is_none(), None)
            }
        };
        if dropped_guard.is_some() {
            drop(dropped_guard);
            crate::host::log_file::info("wake_lock", "Released system wake lock");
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
            let reason = match (state.keep_awake, state.tracker.is_active()) {
                (true, true) => "setting+work",
                (true, false) => "setting",
                (false, true) => "work",
                (false, false) => unreachable!(),
            };
            state.guard = Some(guard);
            drop(state);
            crate::host::log_file::info("wake_lock", &format!("Acquired system wake lock ({reason})"));
        } else {
            drop(state);
            drop(guard);
        }
    }
}

/// Holds an OS system-sleep assertion (display may still sleep) whenever `--desktop-daemon`
/// has `ui.settings.keepComputerAwake` enabled or observes active agent sessions (including
/// Mission turns), releasing it when neither applies or the server stops.
pub struct ActivityWakeLock {
    core: WakeLockCore<OsWakeGuard>,
}

impl Default for ActivityWakeLock {
    fn default() -> Self {
        Self::new(false)
    }
}

impl ActivityWakeLock {
    pub fn new(keep_awake: bool) -> Self {
        Self { core: WakeLockCore::new(runtime_enabled(), keep_awake, OsWakeGuard::acquire) }
    }

    pub fn set_keep_awake(&self, keep_awake: bool) {
        self.core.set_keep_awake(keep_awake, OsWakeGuard::acquire);
    }

    pub fn observe_event(&self, kind: &str, data: &Value) {
        self.core.observe_event(kind, data, OsWakeGuard::acquire);
    }

    pub fn clear_work(&self) {
        self.core.clear_work(OsWakeGuard::acquire);
    }

    pub fn clear_all(&self) {
        self.core.clear_all();
    }

    #[cfg(test)]
    pub(crate) fn keep_awake_for_test(&self) -> bool {
        self.core.inner.lock().unwrap_or_else(|e| e.into_inner()).keep_awake
    }
}

#[cfg(windows)]
struct OsWakeGuard {
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
// SAFETY: Windows PowerRequest kernel handles are process-scoped and safe to clear/close on any thread.
unsafe impl Send for OsWakeGuard {}

#[cfg(windows)]
impl OsWakeGuard {
    fn acquire() -> Option<Self> {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
            System::{
                Power::{PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest},
                Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0},
            },
        };
        let mut reason: Vec<u16> = KEEP_AWAKE_REASON.encode_utf16().chain(std::iter::once(0)).collect();
        let context = REASON_CONTEXT {
            Version: 0,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
        };
        // SAFETY: `reason` stays alive across `PowerCreateRequest`, and any returned handle is
        // checked for null / INVALID_HANDLE_VALUE before use and released in `Drop`.
        let handle = unsafe { PowerCreateRequest(&context) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return None;
        }
        let ok = unsafe { PowerSetRequest(handle, PowerRequestSystemRequired) };
        if ok == 0 {
            unsafe { CloseHandle(handle) };
            return None;
        }
        Some(Self { handle })
    }
}

#[cfg(windows)]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Power::{PowerClearRequest, PowerRequestSystemRequired},
        };
        // SAFETY: `self.handle` was created and activated in `OsWakeGuard::acquire`.
        unsafe {
            let _ = PowerClearRequest(self.handle, PowerRequestSystemRequired);
            let _ = CloseHandle(self.handle);
        }
    }
}

#[cfg(target_os = "macos")]
struct OsWakeGuard {
    child: std::process::Child,
}

#[cfg(target_os = "macos")]
impl OsWakeGuard {
    fn acquire() -> Option<Self> {
        use std::process::{Command, Stdio};
        let pid = std::process::id().to_string();
        let child = Command::new("/usr/bin/caffeinate")
            .args(["-i", "-w", &pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        Some(Self { child })
    }
}

#[cfg(target_os = "macos")]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
struct OsWakeGuard {
    stdin: Option<std::process::ChildStdin>,
    child: std::process::Child,
}

#[cfg(all(unix, not(target_os = "macos")))]
impl OsWakeGuard {
    fn acquire() -> Option<Self> {
        use std::{
            path::Path,
            process::{Command, Stdio},
        };
        const INHIBIT: &str = "/usr/bin/systemd-inhibit";
        if !Path::new(INHIBIT).is_file() {
            return None;
        }
        let why = format!("--why={KEEP_AWAKE_REASON}");
        let mut child = Command::new(INHIBIT)
            .args(["--what=idle", "--who=CodeNomad", &why, "--mode=block", "cat"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let stdin = child.stdin.take();
        Some(Self { stdin, child })
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Drop for OsWakeGuard {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    #[derive(Default)]
    struct FakeBackend {
        held: AtomicUsize,
        acquires: AtomicUsize,
        releases: AtomicUsize,
        fail_next: AtomicBool,
    }

    struct FakeGuard(Arc<FakeBackend>);

    impl Drop for FakeGuard {
        fn drop(&mut self) {
            self.0.held.fetch_sub(1, Ordering::SeqCst);
            self.0.releases.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl FakeBackend {
        fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }

        fn acquire(self: &Arc<Self>) -> Option<FakeGuard> {
            self.acquires.fetch_add(1, Ordering::SeqCst);
            if self.fail_next.swap(false, Ordering::SeqCst) {
                return None;
            }
            self.held.fetch_add(1, Ordering::SeqCst);
            Some(FakeGuard(Arc::clone(self)))
        }

        fn is_held(&self) -> bool {
            self.held.load(Ordering::SeqCst) > 0
        }

        fn held_count(&self) -> usize {
            self.held.load(Ordering::SeqCst)
        }

        fn acquire_count(&self) -> usize {
            self.acquires.load(Ordering::SeqCst)
        }

        fn release_count(&self) -> usize {
            self.releases.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn tracker_holds_while_sessions_are_working_and_releases_when_idle() {
        let mut tracker = WorkTracker::default();
        assert!(!tracker.is_active());

        assert!(tracker.observe_event("session.execution.started", &json!({"sessionID": "ses_1"})));
        assert!(tracker.observe_event("session.retry.scheduled", &json!({"sessionID": "ses_2", "attempt": 1})));
        assert!(tracker.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"})));
        assert!(tracker.is_active(), "ses_2 still retrying");
        assert!(!tracker.observe_event("session.execution.failed", &json!({"sessionID": "ses_2"})));

        assert!(tracker.observe_event("session.compaction.started", &json!({"sessionID": "ses_3"})));
        assert!(!tracker.observe_event("session.compaction.ended", &json!({"sessionID": "ses_3"})));

        assert!(tracker.observe_event("session.step.started", &json!({"sessionID": "ses_4"})));
        assert!(!tracker.observe_event("session.execution.interrupted", &json!({"sessionID": "ses_4"})));

        assert!(tracker.observe_event("session.compaction.started", &json!({"sessionID": "ses_5"})));
        assert!(!tracker.observe_event("session.compaction.failed", &json!({"sessionID": "ses_5"})));

        assert!(tracker.observe_event("session.execution.started", &json!({"sessionID": "ses_6"})));
        assert!(!tracker.observe_event("session.deleted", &json!({"sessionID": "ses_6"})));

        assert!(tracker.observe_event("session.execution.started", &json!({"sessionID": "ses_7"})));
        tracker.clear();
        assert!(!tracker.is_active());
    }

    #[test]
    fn setting_on_holds_without_work_and_releases_on_stop() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(true, true, || backend.acquire());
        assert!(backend.is_held());
        assert_eq!(backend.acquire_count(), 1);

        lock.clear_all();
        assert!(!backend.is_held());
        assert_eq!(backend.release_count(), 1);

        // Late settings updates or work events after stop must not re-acquire.
        lock.set_keep_awake(true, || backend.acquire());
        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.acquire_count(), 1);
    }

    #[test]
    fn setting_off_holds_only_while_working() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(true, false, || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.acquire_count(), 0);

        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(backend.is_held());
        assert_eq!(backend.held_count(), 1);

        lock.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.release_count(), 1);
    }

    #[test]
    fn toggling_setting_while_running_takes_effect_immediately() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(true, false, || backend.acquire());
        assert!(!backend.is_held());

        lock.set_keep_awake(true, || backend.acquire());
        assert!(backend.is_held());
        assert_eq!(backend.acquire_count(), 1);

        // Turning it off with no active work releases immediately.
        lock.set_keep_awake(false, || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.release_count(), 1);

        // Turning it off while work is active keeps the lock until work ends.
        lock.set_keep_awake(true, || backend.acquire());
        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert_eq!(backend.held_count(), 1);
        lock.set_keep_awake(false, || backend.acquire());
        assert!(backend.is_held());
        lock.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(!backend.is_held());
    }

    #[test]
    fn work_ending_while_setting_on_keeps_lock() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(true, true, || backend.acquire());
        assert_eq!(backend.held_count(), 1);

        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert_eq!(backend.acquire_count(), 1);
        lock.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(backend.is_held());
        assert_eq!(backend.release_count(), 0);

        drop(lock);
        assert!(!backend.is_held());
        assert_eq!(backend.release_count(), 1);
    }

    #[test]
    fn clear_work_preserves_setting_lock_and_releases_work_only_lock() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(true, true, || backend.acquire());
        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        lock.clear_work(|| backend.acquire());
        assert!(backend.is_held());

        lock.set_keep_awake(false, || backend.acquire());
        assert!(!backend.is_held());

        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_2"}), || backend.acquire());
        assert!(backend.is_held());
        lock.clear_work(|| backend.acquire());
        assert!(!backend.is_held());
    }

    #[test]
    fn failed_acquisition_retries_on_next_change_or_work_event() {
        let backend = FakeBackend::new();
        backend.fail_next.store(true, Ordering::SeqCst);
        let lock = WakeLockCore::new(true, true, || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.acquire_count(), 1);

        // Next settings notification retries once and succeeds.
        lock.set_keep_awake(true, || backend.acquire());
        assert!(backend.is_held());
        assert_eq!(backend.acquire_count(), 2);

        // Drop, fail again, and verify a work event also retries once.
        lock.set_keep_awake(false, || backend.acquire());
        assert!(!backend.is_held());
        backend.fail_next.store(true, Ordering::SeqCst);
        lock.set_keep_awake(true, || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.acquire_count(), 3);

        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(backend.is_held());
        assert_eq!(backend.acquire_count(), 4);
    }

    #[test]
    fn standalone_server_never_acquires() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(false, true, || backend.acquire());
        lock.set_keep_awake(true, || backend.acquire());
        lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
        assert!(!backend.is_held());
        assert_eq!(backend.acquire_count(), 0);
    }

    #[test]
    fn stop_during_in_flight_acquire_drops_guard() {
        let backend = FakeBackend::new();
        let lock = WakeLockCore::new(true, false, || backend.acquire());
        lock.set_keep_awake(true, || {
            lock.clear_all();
            backend.acquire()
        });
        assert!(!backend.is_held());
        assert_eq!(backend.acquire_count(), 1);
        assert_eq!(backend.release_count(), 1);
    }

    #[test]
    fn settings_store_initializes_and_notifies_wake_lock() {
        use crate::{
            App,
            settings::{self, Kind, Settings, document::Location},
        };

        let dir = crate::shared::test_dir("wake-lock-settings");
        let location = Location::resolve(dir.join("config.yaml").to_str().unwrap());
        let settings = Settings::new(location);
        assert!(!settings.keep_computer_awake());
        settings.patch(Kind::Config, "ui", &json!({"settings": {"keepComputerAwake": true}})).ok().unwrap();
        assert!(settings.keep_computer_awake());

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: std::time::Duration::from_secs(60),
            absolute: std::time::Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let app = App::new(
            auth,
            0,
            dir.clone(),
            dir,
            false,
            settings,
            Value::Null,
            crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        );
        assert!(app.wake_lock.keep_awake_for_test());

        settings::patch_owner(&app, Kind::Config, "ui", json!({"settings": {"keepComputerAwake": false}}))
            .ok()
            .unwrap();
        assert!(!app.wake_lock.keep_awake_for_test());

        settings::patch_owner(&app, Kind::Config, "ui", json!({"settings": {"keepComputerAwake": true}})).ok().unwrap();
        assert!(app.wake_lock.keep_awake_for_test());
    }
}
