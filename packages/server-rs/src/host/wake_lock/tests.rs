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
    fail: AtomicBool,
    hang: AtomicBool,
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
            fail: AtomicBool::new(false),
            hang: AtomicBool::new(false),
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
                if abort() {
                    self.0.aborted.fetch_add(1, Ordering::SeqCst);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            self.0.aborted.fetch_add(1, Ordering::SeqCst);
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
fn hung_helper_does_not_delay_callers_and_is_killed() {
    let state = FakeState::new();
    state.hang.store(true, Ordering::SeqCst);
    let lock = WakeController::start(true, false, FakeBackend(Arc::clone(&state)), fast_timing());

    let start = Instant::now();
    lock.set_keep_awake(true);
    assert!(start.elapsed() < Duration::from_millis(40), "caller must not block on helper");

    wait_until(Duration::from_secs(1), || state.aborted.load(Ordering::SeqCst) >= 1);
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
    lock.clear_all();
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
    lock.clear_all();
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
    lock.clear_all();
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
    lock.clear_all();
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

    // Work ending while setting is on keeps the lock; clear_all releases it.
    lock.observe_event("session.execution.started", &json!({"sessionID": "ses_1"}));
    lock.observe_event("session.execution.succeeded", &json!({"sessionID": "ses_1"}));
    lock.clear_work();
    assert_eq!(state.held.load(Ordering::SeqCst), 1);

    lock.clear_all();
    assert_eq!(state.held.load(Ordering::SeqCst), 0);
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
