use super::*;
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

fn fast_timing() -> Timing {
    Timing {
        check_interval: Duration::from_millis(25),
        acquire_timeout: Duration::from_millis(80),
        gnome_backoff_initial: Duration::from_millis(25),
        gnome_backoff_max: Duration::from_millis(100),
        stop_timeout: Duration::from_millis(500),
    }
}

fn wait_until(timeout: Duration, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cond(), "condition not met within {timeout:?}");
}

struct FakeState {
    held: AtomicUsize,
    acquires: AtomicUsize,
    gnome_tries: AtomicUsize,
    releases: AtomicUsize,
    aborted: AtomicUsize,
    timed_out: AtomicUsize,
    fail: AtomicBool,
    hang: AtomicBool,
    ignore_abort: AtomicBool,
    fallback: AtomicBool,
    gnome_available: AtomicBool,
    alive_handles: Mutex<Vec<Arc<AtomicBool>>>,
}

impl FakeState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            held: AtomicUsize::new(0),
            acquires: AtomicUsize::new(0),
            gnome_tries: AtomicUsize::new(0),
            releases: AtomicUsize::new(0),
            aborted: AtomicUsize::new(0),
            timed_out: AtomicUsize::new(0),
            fail: AtomicBool::new(false),
            hang: AtomicBool::new(false),
            ignore_abort: AtomicBool::new(false),
            fallback: AtomicBool::new(false),
            gnome_available: AtomicBool::new(false),
            alive_handles: Mutex::new(Vec::new()),
        })
    }

    fn kill_current(&self) {
        for h in self.alive_handles.lock().unwrap().iter() {
            h.store(false, Ordering::SeqCst);
        }
    }
}

struct FakeBackend(Arc<FakeState>);

struct FakeGuard {
    state: Arc<FakeState>,
    alive: Arc<AtomicBool>,
    name: &'static str,
}

impl WakeGuard for FakeGuard {
    fn is_alive(&mut self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn backend_name(&self) -> &'static str {
        self.name
    }
}

impl Drop for FakeGuard {
    fn drop(&mut self) {
        self.state.held.fetch_sub(1, Ordering::SeqCst);
        self.state.releases.fetch_add(1, Ordering::SeqCst);
    }
}

impl WakeBackend for FakeBackend {
    type Guard = FakeGuard;

    fn acquire(&self, timeout: Duration, abort: &dyn Fn() -> bool) -> Option<Acquired<Self::Guard>> {
        self.0.acquires.fetch_add(1, Ordering::SeqCst);
        if self.0.hang.load(Ordering::SeqCst) {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if !self.0.ignore_abort.load(Ordering::SeqCst) && abort() {
                    self.0.aborted.fetch_add(1, Ordering::SeqCst);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.0.timed_out.fetch_add(1, Ordering::SeqCst);
            return None;
        }
        if self.0.fail.load(Ordering::SeqCst) {
            return None;
        }
        let alive = Arc::new(AtomicBool::new(true));
        self.0.alive_handles.lock().unwrap().push(Arc::clone(&alive));
        self.0.held.fetch_add(1, Ordering::SeqCst);
        let retry_gnome = self.0.fallback.load(Ordering::SeqCst);
        Some(Acquired { guard: FakeGuard { state: Arc::clone(&self.0), alive, name: "fake" }, retry_gnome })
    }

    fn try_gnome(&self, _timeout: Duration, _abort: &dyn Fn() -> bool) -> Option<Self::Guard> {
        self.0.gnome_tries.fetch_add(1, Ordering::SeqCst);
        if !self.0.gnome_available.load(Ordering::SeqCst) {
            return None;
        }
        let alive = Arc::new(AtomicBool::new(true));
        self.0.alive_handles.lock().unwrap().push(Arc::clone(&alive));
        self.0.held.fetch_add(1, Ordering::SeqCst);
        Some(FakeGuard { state: Arc::clone(&self.0), alive, name: "gnome-session" })
    }
}

#[test]
fn hung_helper_times_out_without_delaying_callers() {
    let state = FakeState::new();
    state.hang.store(true, Ordering::SeqCst);
    let lock = WakeController::start(true, false, FakeBackend(Arc::clone(&state)), fast_timing());

    let start = Instant::now();
    lock.set_keep_awake(true);
    assert!(start.elapsed() < Duration::from_millis(40), "caller must not block on helper");

    wait_until(Duration::from_secs(1), || state.timed_out.load(Ordering::SeqCst) >= 1);
    assert_eq!(state.aborted.load(Ordering::SeqCst), 0);
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
    drop(lock);
}

#[test]
fn turning_off_or_stopping_aborts_stuck_acquisition_early() {
    let state = FakeState::new();
    state.hang.store(true, Ordering::SeqCst);
    let timing =
        Timing { acquire_timeout: Duration::from_secs(2), stop_timeout: Duration::from_secs(1), ..fast_timing() };
    let lock = WakeController::start(true, false, FakeBackend(Arc::clone(&state)), timing);

    // Turning the setting off aborts the in-flight acquisition well before acquire_timeout.
    lock.set_keep_awake(true);
    wait_until(Duration::from_secs(1), || state.acquires.load(Ordering::SeqCst) == 1);
    let off_start = Instant::now();
    lock.set_keep_awake(false);
    wait_until(Duration::from_secs(1), || state.aborted.load(Ordering::SeqCst) == 1);
    assert!(off_start.elapsed() < Duration::from_millis(300), "off abort took {:?}", off_start.elapsed());
    assert_eq!(state.timed_out.load(Ordering::SeqCst), 0);

    // Stopping also aborts an in-flight acquisition well before acquire_timeout.
    lock.set_keep_awake(true);
    wait_until(Duration::from_secs(1), || state.acquires.load(Ordering::SeqCst) == 2);
    let stop_start = Instant::now();
    drop(lock);
    assert!(stop_start.elapsed() < Duration::from_millis(300), "stop abort took {:?}", stop_start.elapsed());
    assert_eq!(state.aborted.load(Ordering::SeqCst), 2);
    assert_eq!(state.timed_out.load(Ordering::SeqCst), 0);
}

#[test]
fn clear_all_signals_first_waits_once_then_returns_immediately() {
    let state = FakeState::new();
    state.hang.store(true, Ordering::SeqCst);
    state.ignore_abort.store(true, Ordering::SeqCst);
    let timing = Timing {
        acquire_timeout: Duration::from_millis(350),
        stop_timeout: Duration::from_millis(80),
        ..fast_timing()
    };
    let lock = WakeController::start(true, true, FakeBackend(Arc::clone(&state)), timing);
    wait_until(Duration::from_secs(1), || state.acquires.load(Ordering::SeqCst) == 1);

    // First call only signals stop without blocking.
    let t1 = Instant::now();
    lock.clear_all();
    assert!(t1.elapsed() < Duration::from_millis(30), "first clear_all blocked for {:?}", t1.elapsed());

    // Second call performs the single bounded wait.
    let t2 = Instant::now();
    lock.clear_all();
    assert!(t2.elapsed() >= Duration::from_millis(50), "second clear_all returned too early: {:?}", t2.elapsed());
    assert!(t2.elapsed() < Duration::from_millis(250), "second clear_all exceeded stop_timeout: {:?}", t2.elapsed());

    // Further calls and Drop return at once without waiting again.
    let t3 = Instant::now();
    lock.clear_all();
    drop(lock);
    assert!(t3.elapsed() < Duration::from_millis(30), "subsequent clear_all/drop waited {:?}", t3.elapsed());
}

#[test]
fn repeated_deltas_cause_no_new_attempt() {
    let state = FakeState::new();
    state.fail.store(true, Ordering::SeqCst);
    let lock = WakeController::start(
        true,
        false,
        FakeBackend(Arc::clone(&state)),
        Timing { check_interval: Duration::from_secs(60), ..fast_timing() },
    );
    lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}));
    wait_until(Duration::from_secs(1), || state.acquires.load(Ordering::SeqCst) == 1);

    for _ in 0..100 {
        lock.observe_event("session.part.delta", &json!({"sessionID": "ses_1", "delta": "x"}));
        lock.observe_event("session.step.started", &json!({"sessionID": "ses_1"}));
    }
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(state.acquires.load(Ordering::SeqCst), 1);
    drop(lock);
}

#[test]
fn dead_helper_at_rest_is_replaced() {
    let state = FakeState::new();
    let lock = WakeController::start(true, true, FakeBackend(Arc::clone(&state)), fast_timing());
    wait_until(Duration::from_secs(1), || state.held.load(Ordering::SeqCst) == 1);

    state.kill_current();
    wait_until(Duration::from_secs(1), || {
        state.acquires.load(Ordering::SeqCst) >= 2
            && state.releases.load(Ordering::SeqCst) >= 1
            && state.held.load(Ordering::SeqCst) == 1
    });
    drop(lock);
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
}

#[test]
fn quick_off_on_off_ends_released() {
    let state = FakeState::new();
    let lock = WakeController::start(true, false, FakeBackend(Arc::clone(&state)), fast_timing());

    lock.set_keep_awake(false);
    lock.set_keep_awake(true);
    lock.set_keep_awake(false);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
    drop(lock);
}

#[test]
fn failure_recovers_and_fallback_upgrades_to_gnome() {
    let state = FakeState::new();
    state.fail.store(true, Ordering::SeqCst);
    state.fallback.store(true, Ordering::SeqCst);
    let lock = WakeController::start(true, true, FakeBackend(Arc::clone(&state)), fast_timing());

    wait_until(Duration::from_secs(1), || state.acquires.load(Ordering::SeqCst) >= 2);
    assert_eq!(state.held.load(Ordering::SeqCst), 0);

    // Recover into fallback, then make GNOME appear.
    state.fail.store(false, Ordering::SeqCst);
    wait_until(Duration::from_secs(1), || state.held.load(Ordering::SeqCst) == 1);
    wait_until(Duration::from_secs(1), || state.gnome_tries.load(Ordering::SeqCst) >= 1);

    state.gnome_available.store(true, Ordering::SeqCst);
    wait_until(Duration::from_secs(1), || state.releases.load(Ordering::SeqCst) >= 1);
    assert_eq!(state.held.load(Ordering::SeqCst), 1);

    // Work ending while setting is on keeps the lock; dropping releases it.
    lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}));
    lock.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"}));
    lock.clear_work();
    assert_eq!(state.held.load(Ordering::SeqCst), 1);

    drop(lock);
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
}

#[test]
fn fallback_death_with_failing_acquire_does_not_spin() {
    let state = FakeState::new();
    state.fallback.store(true, Ordering::SeqCst);
    let timing = Timing {
        check_interval: Duration::from_millis(40),
        gnome_backoff_initial: Duration::from_millis(20),
        gnome_backoff_max: Duration::from_millis(80),
        ..fast_timing()
    };
    let lock = WakeController::start(true, true, FakeBackend(Arc::clone(&state)), timing);
    wait_until(Duration::from_secs(1), || state.held.load(Ordering::SeqCst) == 1);

    state.fail.store(true, Ordering::SeqCst);
    state.kill_current();
    wait_until(Duration::from_secs(1), || state.releases.load(Ordering::SeqCst) >= 1);

    let before = state.acquires.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(120));
    let added = state.acquires.load(Ordering::SeqCst) - before;
    assert!(added <= 6, "expected bounded retries after fallback death, got {added} acquires in 120ms");
    drop(lock);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn spawn_with_ready_pipe_handles_hung_aborted_and_exiting_helpers() {
    let pid_file = std::env::temp_dir().join(format!("cn-wake-pipe-test-{}.pid", std::process::id()));
    let pid_arg = pid_file.to_string_lossy().into_owned();
    let assert_reaped = |path: &std::path::Path| {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(pid) = text.trim().parse::<libc::pid_t>()
        {
            // SAFETY: signal 0 only checks whether the process entry still exists (including zombies).
            let rc = unsafe { libc::kill(pid, 0) };
            assert_eq!(rc, -1, "helper pid {pid} still exists after cleanup");
            assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        }
        let _ = std::fs::remove_file(path);
    };

    // Immediate exit returns None promptly without waiting for the full timeout.
    let exit_start = Instant::now();
    assert!(platform::spawn_ready_for_test("/bin/sh", &["-c", "exit 1"], Duration::from_secs(2), &|| false).is_none());
    assert!(exit_start.elapsed() < Duration::from_millis(400));

    // Silent hung helper times out, is killed, and is reaped.
    let _ = std::fs::remove_file(&pid_file);
    let hang_start = Instant::now();
    assert!(
        platform::spawn_ready_for_test(
            "/bin/sh",
            &["-c", "printf %d \"$$\" > \"$1\"; exec sleep 60", "_", &pid_arg],
            Duration::from_millis(120),
            &|| false,
        )
        .is_none()
    );
    assert!(hang_start.elapsed() < Duration::from_millis(500));
    assert_reaped(&pid_file);

    // Silent hung helper aborts early when abort flips before timeout.
    let _ = std::fs::remove_file(&pid_file);
    let abort_flag = Arc::new(AtomicBool::new(false));
    let trigger = Arc::clone(&abort_flag);
    let flipper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        trigger.store(true, Ordering::SeqCst);
    });
    let abort_start = Instant::now();
    assert!(
        platform::spawn_ready_for_test(
            "/bin/sh",
            &["-c", "printf %d \"$$\" > \"$1\"; exec sleep 60", "_", &pid_arg],
            Duration::from_secs(2),
            &|| abort_flag.load(Ordering::SeqCst),
        )
        .is_none()
    );
    let _ = flipper.join();
    assert!(abort_start.elapsed() < Duration::from_millis(400));
    assert_reaped(&pid_file);

    // Ready helper acquires cleanly and drops promptly.
    let mut guard =
        platform::spawn_ready_for_test("/bin/sh", &["-c", "printf x; exec cat"], Duration::from_secs(1), &|| false)
            .expect("ready helper should acquire");
    assert!(guard.is_alive());
    drop(guard);
}

#[test]
fn standalone_never_acquires_or_starts_thread() {
    let state = FakeState::new();
    let lock = WakeController::start(false, true, FakeBackend(Arc::clone(&state)), fast_timing());
    lock.set_keep_awake(true);
    lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}));
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(state.acquires.load(Ordering::SeqCst), 0);
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
    lock.clear_all();
}

#[tokio::test]
async fn patch_config_ui_updates_wake_lock_for_bool_null_and_invalid_values() {
    use crate::{
        App,
        settings::{Settings, document::Location, routes},
    };
    use axum::http::StatusCode;

    let dir = crate::shared::test_dir("wake-lock-http-patch");
    let settings = Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(App::new(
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
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/storage/config/ui", listener.local_addr().unwrap());
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let server = tokio::spawn({
        let app = Arc::clone(&app);
        async move {
            axum::serve(listener, routes().with_state(app))
                .with_graceful_shutdown(async move {
                    let _ = shutdown.await;
                })
                .await
                .unwrap()
        }
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    for (val, expected) in
        [(json!(true), true), (json!(false), false), (json!(true), true), (json!(null), false), (json!("yes"), false)]
    {
        let resp = client.patch(&url).json(&json!({"settings": {"keepComputerAwake": val}})).send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(app.wake_lock.keep_awake_for_test(), expected, "value={val}");
    }

    let _ = stop.send(());
    server.await.unwrap();
}
