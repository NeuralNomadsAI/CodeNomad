//! Live desktop automation bridge for CodeNomad Rune (`developer.targets`, `developer.status`,
//! `developer.execute`, `developer.restartScope`, `developer.reconnect`), cohabiting cleanly with
//! Tauri/Electron bridges via `automation-bridges/`. A phone answers `preview.*` only.
mod actions;
mod dispatch;
mod driver;
#[cfg(test)]
mod driver_tests;
mod frames;
pub(crate) mod http_channel;
mod keys;
#[cfg(test)]
mod offscreen_tests;
mod preview;
mod protocol;
pub(crate) mod restart;
mod snapshot;
#[cfg(test)]
mod tests;
// Secondary desktop windows are gated off Android; window_status remains shared.
#[allow(dead_code)]
mod windows;

pub(crate) use dispatch::WindowDispatcher;
#[cfg(test)]
use dispatch::{UiRead, UiTask};
use driver::attach_compositor;
pub(crate) use driver::{LiveDriver, PointerAction};
#[cfg(test)]
use driver::{automation_compositor, to_live_target};
#[cfg(all(test, feature = "test-support"))]
use driver::{to_live_pointer, wait_live_reply};
use frames::{FrameState, SnapshotRequestError};
pub(crate) use preview::PreviewHooks;
pub(crate) use protocol::{ActiveWindow, HostIdentity, WindowContext};
#[cfg(not(mobile))]
pub(crate) use windows::{SETTINGS_WINDOW_ID, close_secondary, secondary};

use crate::State;
use rune_theme_codenomad::{automation::LiveChannel, shell::WindowApp};
use serde_json::{Value, json};
use snapshot::RefStore;
use std::{
    borrow::Cow,
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::Instant,
};

const MAIN_WINDOW_ID: &str = "main";
const MAX_DIAGNOSTIC_LOGS: usize = 32;
const MAX_DIAGNOSTIC_TEXT: usize = 512;

fn lock_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

struct WindowState {
    ready: bool,
    native_handle: Option<rune::WindowHandle>,
    window_instance: String,
    document_id: String,
    dispatcher: Option<Arc<dyn WindowDispatcher>>,
    live_driver: Arc<dyn LiveDriver>,
    relaunch_executable: Option<PathBuf>,
    relaunch_scheduler: Option<Arc<dyn restart::RelaunchScheduler>>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            ready: false,
            native_handle: None,
            window_instance: String::new(),
            document_id: String::new(),
            dispatcher: None,
            live_driver: Arc::new(driver::UnattachedLiveDriver),
            relaunch_executable: std::env::current_exe().ok(),
            relaunch_scheduler: None,
        }
    }
}

impl WindowState {
    fn available(&self) -> bool {
        self.ready
            && self
                .native_handle
                .as_ref()
                .is_none_or(rune::WindowHandle::is_ready)
    }
}

pub(crate) struct AutomationBridge {
    window_id: String,
    title: Cow<'static, str>,
    focused: AtomicBool,
    closed: AtomicBool,
    frame_stale: AtomicBool,
    frame_gen: Arc<AtomicU64>,
    inspect_demand: AtomicUsize,
    restart_reserved: AtomicBool,
    operation_busy: Mutex<bool>,
    operation_done: Condvar,
    window: Arc<Mutex<WindowState>>,
    frame: Mutex<FrameState>,
    frame_ready: Condvar,
    refs: Mutex<RefStore>,
    live_channel: Arc<LiveChannel>,
    previous_restart: Mutex<Option<(restart::DeveloperRestart, Instant)>>,
    pending_relaunch: Mutex<Option<restart::RelaunchPlan>>,
    diagnostics: Mutex<VecDeque<Value>>,
}

impl Default for AutomationBridge {
    fn default() -> Self {
        Self::new(
            MAIN_WINDOW_ID.into(),
            crate::platform::desktop_window_title(),
        )
    }
}

impl AutomationBridge {
    fn new(window_id: String, title: impl Into<Cow<'static, str>>) -> Self {
        Self {
            window_id,
            title: title.into(),
            focused: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            frame_stale: AtomicBool::new(true),
            frame_gen: Arc::new(AtomicU64::new(0)),
            inspect_demand: AtomicUsize::new(0),
            restart_reserved: AtomicBool::new(false),
            operation_busy: Mutex::new(false),
            operation_done: Condvar::new(),
            window: Arc::new(Mutex::new(WindowState::default())),
            frame: Mutex::new(FrameState {
                generation: 0,
                tree: None,
                focused_key: None,
                stale: true,
            }),
            frame_ready: Condvar::new(),
            refs: Mutex::new(RefStore::default()),
            live_channel: Arc::new(LiveChannel::new()),
            previous_restart: Mutex::new(None),
            pending_relaunch: Mutex::new(None),
            diagnostics: Mutex::new(VecDeque::new()),
        }
    }
}

static GLOBAL_BRIDGE: OnceLock<Arc<AutomationBridge>> = OnceLock::new();

pub(crate) fn global() -> Arc<AutomationBridge> {
    GLOBAL_BRIDGE
        .get_or_init(|| Arc::new(AutomationBridge::default()))
        .clone()
}

/// The main window's incarnation, as `developer.targets` and `preview.targets` name it.
pub(crate) fn window_instance() -> Option<String> {
    global()
        .active_window()
        .map(|window| window.window_instance)
}

/// Capture any scoped automation relaunch handoff from process arguments and environment.
/// Returns `true` only when this process was launched with a valid `developer.restartScope` handoff.
pub(crate) fn init_startup_handoff() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let raw_env = std::env::var(restart::RELAUNCH_ENV).ok();
    if let Some(handoff) = restart::parse_startup_handoff(&args, raw_env.as_deref()) {
        global().set_previous_restart(handoff, Instant::now());
        return true;
    }
    false
}

/// True only when this process started with a validated scoped automation relaunch handoff.
#[cfg(not(mobile))]
pub(crate) fn has_valid_relaunch_handoff() -> bool {
    lock_recover(&global().previous_restart).is_some()
}

/// True when a scoped automation relaunch is queued for process exit.
#[cfg(not(mobile))]
pub(crate) fn has_pending_relaunch() -> bool {
    lock_recover(&global().pending_relaunch).is_some()
}

/// Spawn any pending scoped relaunch after the desktop window and child server have released all
/// locks and exited cleanly.
pub(crate) fn finish_pending_relaunch() {
    if let Some(plan) = global().take_pending_relaunch()
        && let Err(err) = plan.spawn()
    {
        eprintln!("[rune-automation] {err}");
    }
}

/// Service automation on native app wakes, including when the platform withholds redraws.
///
/// Intentionally does not install `App::on_frame_encoded`, which in Rune activates per-frame
/// monitor refresh-rate queries (`EnumDisplaySettingsExW` on Windows) even while idle.
pub(crate) fn attach(app: WindowApp<State>) -> WindowApp<State> {
    let bridge = global();
    // The app hook runs as the window gains or loses focus, before the next frame, so a native
    // menu pick that follows reads the window's focus as it is; the shell's own window-focus
    // handler records the same state on the next frame.
    attach_compositor(app, &bridge).on_focus(|s, focused, _tx| {
        s.notifications.record_focus(focused);
        global().set_focused(focused);
        super::close_reason::record_focus(focused);
        #[cfg(not(mobile))]
        super::window_restore::focus_changed(focused);
    })
}

/// Called from `platform/titlebar.rs` inside the main window's `.on_ready(...)` callback.
pub(crate) fn on_ready() {
    global().mark_ready(new_instance_token("win"), new_instance_token("doc"));
}

/// Called from `main.rs` when the main window closes or quits.
pub(crate) fn on_close() {
    http_channel::detach();
    global().mark_closed();
}

/// Entry point invoked by `platform/host` when `codenomad-rs` sends `developer.*` requests.
/// Returns `Ok(result)` for JSON results and `Err(message)` for native protocol refusals
/// (`developer.restartScope`, `developer.reconnect`).
pub(crate) fn handle_native_request(
    method: &str,
    params: &Value,
    identity: &HostIdentity,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Value, String> {
    // A phone has no window a developer inspects or restarts.
    if cfg!(mobile) && !method.starts_with("preview.") {
        return Ok(if method == "developer.targets" {
            json!({ "status": "ok", "windows": [] })
        } else {
            actions::action_error("Developer automation is not available on phones")
        });
    }
    windows::handle_native_request(&global(), method, params, identity, expires, cancelled)
}

impl AutomationBridge {
    pub(crate) fn set_dispatcher(&self, dispatcher: Arc<dyn WindowDispatcher>) {
        let mut guard = lock_recover(&self.window);
        guard.dispatcher = Some(dispatcher);
        self.closed.store(false, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn set_live_driver(&self, driver: Arc<dyn LiveDriver>) {
        lock_recover(&self.window).live_driver = driver;
    }

    #[cfg(test)]
    pub(crate) fn set_relaunch_scheduler(&self, scheduler: Arc<dyn restart::RelaunchScheduler>) {
        lock_recover(&self.window).relaunch_scheduler = Some(scheduler);
    }

    #[cfg(test)]
    pub(crate) fn set_relaunch_executable(&self, path: Option<PathBuf>) {
        lock_recover(&self.window).relaunch_executable = path;
    }

    pub(crate) fn set_previous_restart(&self, restart: restart::DeveloperRestart, at: Instant) {
        *lock_recover(&self.previous_restart) = Some((restart, at));
    }

    pub(super) fn matching_previous_restart(
        &self,
        expected: &restart::DeveloperRestart,
    ) -> Option<Instant> {
        let guard = lock_recover(&self.previous_restart);
        guard
            .as_ref()
            .filter(|(saved, _)| saved == expected)
            .map(|(_, at)| *at)
    }

    pub(super) fn store_pending_relaunch(&self, plan: restart::RelaunchPlan) {
        *lock_recover(&self.pending_relaunch) = Some(plan);
    }

    pub(crate) fn take_pending_relaunch(&self) -> Option<restart::RelaunchPlan> {
        lock_recover(&self.pending_relaunch).take()
    }

    pub(super) fn relaunch_executable(&self) -> Option<PathBuf> {
        lock_recover(&self.window).relaunch_executable.clone()
    }

    pub(super) fn relaunch_scheduler(&self) -> Arc<dyn restart::RelaunchScheduler> {
        lock_recover(&self.window)
            .relaunch_scheduler
            .clone()
            .unwrap_or_else(|| restart::default_scheduler(global()))
    }

    pub(super) fn reserve_restart(&self) -> bool {
        self.restart_reserved
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(super) fn release_restart(&self) {
        self.restart_reserved.store(false, Ordering::Release);
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    #[allow(dead_code)] // Called by runtime error hooks and tests.
    pub(crate) fn record_diagnostic(&self, level: &str, text: &str) {
        let bounded = if text.chars().count() > MAX_DIAGNOSTIC_TEXT {
            let prefix: String = text.chars().take(MAX_DIAGNOSTIC_TEXT - 3).collect();
            format!("{prefix}...")
        } else {
            text.to_owned()
        };
        let mut logs = lock_recover(&self.diagnostics);
        if logs.len() >= MAX_DIAGNOSTIC_LOGS {
            logs.pop_front();
        }
        logs.push_back(json!({ "level": level, "text": bounded }));
    }

    pub(super) fn diagnostics_logs(&self) -> Vec<Value> {
        lock_recover(&self.diagnostics).iter().cloned().collect()
    }

    pub(crate) fn set_focused(&self, focused: bool) {
        self.focused.store(focused, Ordering::SeqCst);
    }

    pub(crate) fn mark_ready(&self, window_instance: String, document_id: String) {
        {
            let mut guard = lock_recover(&self.window);
            lock_recover(&self.refs).reset(&document_id);
            guard.ready = true;
            guard.window_instance = window_instance;
            guard.document_id = document_id;
        }
        self.closed.store(false, Ordering::SeqCst);
        // Preserve an already-captured current frame: in Rune, `on_ready` runs after the first
        // drawn frame, so clobbering `stale = true` here would discard a fresh tree on an idle
        // window. Only uncaptured `on_frame_drawn` ticks or `mark_closed` mark it stale.
    }

    pub(crate) fn mark_closed(&self) {
        {
            let mut guard = lock_recover(&self.window);
            guard.ready = false;
        }
        self.closed.store(true, Ordering::SeqCst);
        self.focused.store(false, Ordering::SeqCst);
        self.fail_pending_live_work("CodeNomad window closed before completing automation action");
        lock_recover(&self.refs).clear();
        {
            let mut frame = lock_recover(&self.frame);
            frame.tree = None;
            frame.focused_key = None;
            frame.stale = true;
            self.frame_stale.store(true, Ordering::Release);
        }
        self.frame_ready.notify_all();
    }

    pub(crate) fn active_window(&self) -> Option<ActiveWindow> {
        let guard = lock_recover(&self.window);
        if !guard.available()
            || self.closed.load(Ordering::SeqCst)
            || guard.window_instance.is_empty()
        {
            return None;
        }
        Some(ActiveWindow {
            window_id: self.window_id.clone(),
            window_instance: guard.window_instance.clone(),
            document_id: guard.document_id.clone(),
            focused: self.focused.load(Ordering::SeqCst),
        })
    }

    pub(super) fn dispatcher(&self) -> Option<Arc<dyn WindowDispatcher>> {
        lock_recover(&self.window).dispatcher.clone()
    }

    pub(super) fn live_driver(&self) -> Arc<dyn LiveDriver> {
        lock_recover(&self.window).live_driver.clone()
    }
}

fn new_instance_token(prefix: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    match codenomad_client::http::random_uuid_v4() {
        Ok(uuid) => format!("{prefix}-{seq}-{uuid}"),
        Err(_) => format!("{prefix}-{seq}-{}", std::process::id()),
    }
}
