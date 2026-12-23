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
    next_alive: AtomicBool,
    next_upgradable: AtomicBool,
}

struct FakeGuard {
    backend: Arc<FakeBackend>,
    alive: Arc<AtomicBool>,
    upgradable: bool,
}

impl WakeGuard for FakeGuard {
    fn is_alive(&mut self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn can_upgrade(&self) -> bool {
        self.upgradable
    }

    fn backend_name(&self) -> &'static str {
        if self.upgradable { "fallback" } else { "primary" }
    }
}

impl Drop for FakeGuard {
    fn drop(&mut self) {
        self.backend.held.fetch_sub(1, Ordering::SeqCst);
        self.backend.releases.fetch_add(1, Ordering::SeqCst);
    }
}

impl FakeBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self { next_alive: AtomicBool::new(true), ..Self::default() })
    }

    fn acquire(self: &Arc<Self>) -> Option<FakeGuard> {
        self.acquires.fetch_add(1, Ordering::SeqCst);
        if self.fail_next.swap(false, Ordering::SeqCst) {
            return None;
        }
        self.held.fetch_add(1, Ordering::SeqCst);
        let alive = Arc::new(AtomicBool::new(self.next_alive.load(Ordering::SeqCst)));
        let upgradable = self.next_upgradable.load(Ordering::SeqCst);
        Some(FakeGuard { backend: Arc::clone(self), alive, upgradable })
    }

    fn acquire_with_handle(self: &Arc<Self>, upgradable: bool) -> (Option<FakeGuard>, Arc<AtomicBool>) {
        self.acquires.fetch_add(1, Ordering::SeqCst);
        let alive = Arc::new(AtomicBool::new(true));
        self.held.fetch_add(1, Ordering::SeqCst);
        let guard = FakeGuard { backend: Arc::clone(self), alive: Arc::clone(&alive), upgradable };
        (Some(guard), alive)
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
fn exited_guard_is_replaced_on_next_change_or_work_event() {
    let backend = FakeBackend::new();
    let mut alive_handle = None;
    let lock = WakeLockCore::new(true, true, || {
        let (guard, alive) = backend.acquire_with_handle(false);
        alive_handle = Some(alive);
        guard
    });
    assert_eq!(backend.held_count(), 1);

    // Simulate child inhibitor exiting unexpectedly.
    alive_handle.as_ref().unwrap().store(false, Ordering::SeqCst);
    lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
    assert_eq!(backend.acquire_count(), 2);
    assert_eq!(backend.release_count(), 1);
    assert_eq!(backend.held_count(), 1);
}

#[test]
fn retry_upgrade_swaps_fallback_for_primary_and_keeps_fallback_on_failure() {
    let backend = FakeBackend::new();
    backend.next_upgradable.store(true, Ordering::SeqCst);
    let lock = WakeLockCore::new(true, true, || backend.acquire());
    assert!(lock.needs_session_watch());
    assert_eq!(backend.held_count(), 1);

    // Primary unavailable yet -> fallback stays held without gap.
    let done = lock.retry_upgrade(|| backend.acquire(), || None);
    assert!(!done);
    assert!(lock.needs_session_watch());
    assert_eq!(backend.held_count(), 1);
    assert_eq!(backend.release_count(), 0);

    // Primary becomes available -> fallback is replaced cleanly.
    backend.next_upgradable.store(false, Ordering::SeqCst);
    let done = lock.retry_upgrade(|| backend.acquire(), || backend.acquire());
    assert!(done);
    assert!(!lock.needs_session_watch());
    assert_eq!(backend.held_count(), 1);
    assert_eq!(backend.release_count(), 1);
}

#[test]
fn standalone_server_never_acquires() {
    let backend = FakeBackend::new();
    let lock = WakeLockCore::new(false, true, || backend.acquire());
    lock.set_keep_awake(true, || backend.acquire());
    lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}), || backend.acquire());
    assert!(!backend.is_held());
    assert_eq!(backend.acquire_count(), 0);
    assert!(!lock.needs_session_watch());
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
fn dbus_name_monitor_tracks_gnome_session_appearance_only() {
    let mut monitor = platform::DbusNameMonitor::default();
    assert!(monitor.feed_line(
        "signal time=1.0 sender=org.freedesktop.DBus -> destination=:1.0 serial=2 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameAcquired"
    ));
    assert!(!monitor.feed_line("   string \":1.0\""));
    // Second NameAcquired does not re-trigger.
    assert!(!monitor.feed_line(
        "signal time=1.1 sender=org.freedesktop.DBus -> destination=:1.0 serial=3 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameAcquired"
    ));

    // Unrelated bus name change is ignored.
    assert!(!monitor.feed_line(
        "signal time=2.0 sender=org.freedesktop.DBus -> destination=(null destination) serial=4 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameOwnerChanged"
    ));
    assert!(!monitor.feed_line("   string \"org.example.Other\""));
    assert!(!monitor.feed_line("   string \"\""));
    assert!(!monitor.feed_line("   string \":1.9\""));

    // GNOME SessionManager acquiring an owner triggers once.
    assert!(!monitor.feed_line(
        "signal time=3.0 sender=org.freedesktop.DBus -> destination=(null destination) serial=5 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameOwnerChanged"
    ));
    assert!(!monitor.feed_line("   string \"org.gnome.SessionManager\""));
    assert!(!monitor.feed_line("   string \"\""));
    assert!(monitor.feed_line("   string \":1.16\""));

    // GNOME SessionManager disappearing (empty new owner) does not trigger.
    assert!(!monitor.feed_line(
        "signal time=4.0 sender=org.freedesktop.DBus -> destination=(null destination) serial=6 path=/org/freedesktop/DBus; interface=org.freedesktop.DBus; member=NameOwnerChanged"
    ));
    assert!(!monitor.feed_line("   string \"org.gnome.SessionManager\""));
    assert!(!monitor.feed_line("   string \":1.16\""));
    assert!(!monitor.feed_line("   string \"\""));
}

#[test]
fn desktop_filter_allows_missing_or_gnome_and_skips_other_desktops() {
    assert!(platform::desktop_may_start_gnome_session(None));
    assert!(platform::desktop_may_start_gnome_session(Some("")));
    assert!(platform::desktop_may_start_gnome_session(Some("ubuntu:GNOME")));
    assert!(platform::desktop_may_start_gnome_session(Some("GNOME")));
    assert!(!platform::desktop_may_start_gnome_session(Some("KDE")));
    assert!(!platform::desktop_may_start_gnome_session(Some("sway")));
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

    settings::patch_owner(&app, Kind::Config, "ui", json!({"settings": {"keepComputerAwake": false}})).ok().unwrap();
    assert!(!app.wake_lock.keep_awake_for_test());

    settings::patch_owner(&app, Kind::Config, "ui", json!({"settings": {"keepComputerAwake": true}})).ok().unwrap();
    assert!(app.wake_lock.keep_awake_for_test());
}
