//! Live desktop automation bridge for CodeNomad Rune (`developer.targets`, `developer.status`,
//! `developer.execute`, `developer.restartScope`, `developer.reconnect`), cohabiting cleanly with
//! Tauri/Electron bridges via `automation-bridges/`.
mod actions;
#[cfg(test)]
mod driver_tests;
mod keys;
#[cfg(test)]
mod offscreen_tests;
pub(crate) mod restart;
mod snapshot;
#[cfg(test)]
mod tests;
// Secondary desktop windows are gated off Android; window_status remains shared.
#[allow(dead_code)]
mod windows;

#[cfg(not(mobile))]
pub(crate) use windows::{SETTINGS_WINDOW_ID, close_secondary, secondary};

use crate::State;
use rune::{Runtime, Tx};
use rune_theme_codenomad::{
    automation::{
        AutomationCompositor, LiveChannel, LiveCommand, LiveJob, LiveOutcome, LivePointerAction,
        LiveTarget,
    },
    shell::{WindowApp, WindowFeed},
};
use serde_json::{Value, json};
use snapshot::{CapturedTree, RefStore, RefTarget};
use std::{
    any::Any,
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAIN_WINDOW_ID: &str = "main";
const SNAPSHOT_WAIT_TIMEOUT: Duration = Duration::from_millis(600);
const COVERED_DRAW_RETRY_BUDGET: Duration = Duration::from_millis(1_500);
const MAX_STALE_FRAME_ATTEMPTS: usize = 3;
const FRESH_REDRAW_GRACE: Duration = Duration::from_millis(40);
const UI_DISPATCH_TIMEOUT: Duration = Duration::from_millis(600);
const LIVE_ACTION_TIMEOUT: Duration = Duration::from_millis(2_500);
const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_DIAGNOSTIC_LOGS: usize = 32;
const MAX_DIAGNOSTIC_TEXT: usize = 512;
const TASK_PENDING: u8 = 0;
const TASK_RUNNING: u8 = 1;
const TASK_ABANDONED: u8 = 2;

fn lock_recover<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Identity assigned by one owned `ChildHost` session (`rune:<hash>` + per-run UUID).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HostIdentity {
    pub(crate) native_identity: String,
    pub(crate) run_id: String,
}

/// Active window incarnation metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveWindow {
    pub(crate) window_id: String,
    pub(crate) window_instance: String,
    pub(crate) document_id: String,
    pub(crate) focused: bool,
}

/// Visible window/tab/session context returned by `action: "context"` and `action: "inspect"`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowContext {
    pub(crate) window_id: String,
    pub(crate) window_instance: String,
    pub(crate) tab_id: Option<String>,
    pub(crate) instance_id: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) session_open: bool,
}

impl WindowContext {
    pub(crate) fn minimal(window_id: &str, window_instance: &str) -> Self {
        Self {
            window_id: window_id.to_owned(),
            window_instance: window_instance.to_owned(),
            ..Self::default()
        }
    }

    pub(crate) fn to_json(&self, include_session_open: bool) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert("windowId".into(), json!(self.window_id));
        obj.insert("windowInstance".into(), json!(self.window_instance));
        if let Some(ref tab_id) = self.tab_id {
            obj.insert("tabId".into(), json!(tab_id));
        }
        if let Some(ref instance_id) = self.instance_id {
            obj.insert("instanceId".into(), json!(instance_id));
        }
        if let Some(ref session_id) = self.session_id {
            obj.insert("sessionId".into(), json!(session_id));
        }
        if include_session_open {
            obj.insert("sessionOpen".into(), json!(self.session_open));
        }
        Value::Object(obj)
    }
}

/// Pointer/selection gesture routed to the live Rune desktop runtime.
#[derive(Clone, Debug)]
pub(crate) enum PointerAction {
    Click {
        target: RefTarget,
        right_button: bool,
    },
    Hover {
        target: RefTarget,
    },
    Drag {
        from: RefTarget,
        to: RefTarget,
    },
    #[allow(dead_code)] // Retained for custom test drivers inspecting select actions directly.
    Select {
        target: RefTarget,
        values: Vec<String>,
    },
}

/// Live window runtime driver supporting pointer/wheel/popup injection and offscreen PNG capture.
pub(crate) trait LiveDriver: Send + Sync {
    fn inject_keys(
        &self,
        _keys: &[rune::KeyEvent],
        _expires: Instant,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        Ok(false)
    }

    fn inject_pointer(
        &self,
        action: &PointerAction,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String>;

    fn inject_wheel(
        &self,
        target: Option<&RefTarget>,
        fallback_point: Option<[f32; 2]>,
        dx: f32,
        dy: f32,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        let _ = (target, fallback_point, dx, dy, expires, cancelled);
        Ok(false)
    }

    fn resolve_popup(
        &self,
        wanted: &[String],
        dismiss_on_miss: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Vec<String>>, String> {
        let _ = (wanted, dismiss_on_miss, expires, cancelled);
        Ok(None)
    }

    fn capture_png(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String>;
}

struct UnattachedLiveDriver;

impl LiveDriver for UnattachedLiveDriver {
    fn inject_pointer(
        &self,
        _action: &PointerAction,
        _expires: Instant,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String> {
        Err("CodeNomad Rune live window driver is not attached".to_owned())
    }

    fn capture_png(
        &self,
        _expires: Instant,
        _cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        Err("CodeNomad Rune live window driver is not attached".to_owned())
    }
}

/// Hands jobs to the compositor on the live window's UI thread.
struct RuneLiveDriver {
    bridge: Weak<AutomationBridge>,
}

impl RuneLiveDriver {
    fn bridge(&self) -> Result<Arc<AutomationBridge>, String> {
        self.bridge
            .upgrade()
            .ok_or_else(|| "CodeNomad window is unavailable; inspect again".to_owned())
    }
}

pub(super) fn to_live_target(target: &RefTarget) -> LiveTarget {
    let scoped_header = target
        .identity
        .starts_with(rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX);
    LiveTarget {
        ref_id: target.ref_id.clone(),
        role: target.role.clone(),
        key: if scoped_header {
            Some(target.identity.clone())
        } else {
            target.key.clone()
        },
        slot_name: (!scoped_header && (target.key.is_none() || target.key_ambiguous))
            .then(|| target.name.clone()),
        disabled: target.disabled,
        bounds: target.bounds,
        in_modal: target.in_modal,
    }
}

pub(super) fn to_live_pointer(action: &PointerAction) -> Result<LivePointerAction, String> {
    match action {
        PointerAction::Click {
            target,
            right_button,
        } => Ok(LivePointerAction::Click {
            target: to_live_target(target),
            right_button: *right_button,
        }),
        PointerAction::Hover { target } => Ok(LivePointerAction::Hover {
            target: to_live_target(target),
        }),
        PointerAction::Drag { from, to } => Ok(LivePointerAction::Drag {
            from: to_live_target(from),
            to: to_live_target(to),
        }),
        PointerAction::Select { .. } => {
            Err("Select action is orchestrated by automation::actions".to_owned())
        }
    }
}

pub(super) fn wait_live_reply<T>(
    rx: &mpsc::Receiver<Result<T, String>>,
    deadline: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
    timeout_message: &str,
) -> Result<T, String> {
    match wait_channel(rx, deadline, cancelled) {
        Some(result) => result,
        None if cancelled() || Instant::now() >= deadline => Err(timeout_message.to_owned()),
        None => Err("CodeNomad window closed before completing automation action".to_owned()),
    }
}

impl LiveDriver for RuneLiveDriver {
    fn inject_keys(
        &self,
        keys: &[rune::KeyEvent],
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        self.bridge()?
            .run_live_command(LiveCommand::Keys(keys.to_vec()), expires, cancelled)?;
        Ok(true)
    }

    fn inject_pointer(
        &self,
        action: &PointerAction,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(), String> {
        let bridge = self.bridge()?;
        let live_action = to_live_pointer(action)?;
        let _ = bridge.run_live_command(LiveCommand::Pointer(live_action), expires, cancelled)?;
        Ok(())
    }

    fn inject_wheel(
        &self,
        target: Option<&RefTarget>,
        fallback_point: Option<[f32; 2]>,
        dx: f32,
        dy: f32,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<bool, String> {
        let bridge = self.bridge()?;
        let _ = bridge.run_live_command(
            LiveCommand::Wheel {
                target: target.map(to_live_target),
                fallback_point,
                dx,
                dy,
            },
            expires,
            cancelled,
        )?;
        Ok(true)
    }

    fn resolve_popup(
        &self,
        wanted: &[String],
        dismiss_on_miss: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Vec<String>>, String> {
        let bridge = self.bridge()?;
        match bridge.run_live_command(
            LiveCommand::ResolvePopup {
                wanted: wanted.to_vec(),
                dismiss_on_miss,
            },
            expires,
            cancelled,
        )? {
            LiveOutcome::PopupResolved(selected) => Ok(selected),
            LiveOutcome::Done => Ok(None),
        }
    }

    fn capture_png(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        let bridge = self.bridge()?;
        bridge.capture_live_screenshot(expires, cancelled)
    }
}

type UiTask = Box<dyn FnOnce(&mut dyn Any, &mut Tx) -> bool + Send>;
type UiRead = Box<dyn FnOnce(&dyn Any) + Send>;

pub(crate) trait WindowDispatcher: Send + Sync {
    fn dispatch(&self, f: UiTask) -> bool;
    fn read_layout(&self, f: UiRead) -> bool {
        self.dispatch(Box::new(move |s, _| {
            f(s);
            true
        }))
    }
    fn quit(&self) {}
}

struct AppHandleDispatcher<S: 'static>(WindowFeed<S>);

impl<S: 'static> WindowDispatcher for AppHandleDispatcher<S> {
    fn dispatch(&self, f: UiTask) -> bool {
        self.0.update_if(move |s, tx| f(s, tx));
        true
    }

    fn read_layout(&self, f: UiRead) -> bool {
        self.0.update_if(move |s, _| {
            f(s);
            false
        });
        true
    }

    fn quit(&self) {
        self.0.quit();
    }
}

pub(super) struct FreshSnapshot {
    pub(super) tree: Arc<CapturedTree>,
    pub(super) context: WindowContext,
    pub(super) document_id: String,
}

#[derive(Debug)]
pub(super) enum SnapshotRequestError {
    Unavailable,
    Expired,
    NoFrame,
    Stale,
}

struct FrameState {
    generation: u64,
    tree: Option<Arc<CapturedTree>>,
    focused_key: Option<String>,
    stale: bool,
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
            live_driver: Arc::new(UnattachedLiveDriver),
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
    title: &'static str,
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
    fn new(window_id: String, title: &'static str) -> Self {
        Self {
            window_id,
            title,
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
        crate::shell::notifications::record_focus(s, focused);
        global().set_focused(focused);
        super::close_reason::record_focus(focused);
        #[cfg(not(mobile))]
        super::window_restore::focus_changed(focused);
    })
}

fn attach_compositor<S: 'static>(
    app: WindowApp<S>,
    bridge: &Arc<AutomationBridge>,
) -> WindowApp<S> {
    let handle = app.handle();
    bridge.set_dispatcher(Arc::new(AppHandleDispatcher(handle.clone())));
    bridge.install_compositor_driver();
    let frame_bridge = bridge.clone();
    app.on_frame_drawn(move |rt| frame_bridge.on_frame_drawn(rt))
        .compositor(automation_compositor(bridge.clone(), move || {
            handle.update_if(|_, _| false);
        }))
}

fn automation_compositor<S: 'static>(
    bridge: Arc<AutomationBridge>,
    wake: impl Fn() + 'static,
) -> AutomationCompositor<S> {
    let capture = bridge.clone();
    AutomationCompositor::new(
        bridge.live_channel.clone(),
        move || bridge.inspect_demand.load(Ordering::Acquire) > 0,
        move |rt| capture.on_frame_drawn(rt),
        wake,
    )
}

/// Called from `platform/titlebar.rs` inside the main window's `.on_ready(...)` callback.
pub(crate) fn on_ready() {
    global().mark_ready(new_instance_token("win"), new_instance_token("doc"));
}

/// Called from `main.rs` when the main desktop window closes or quits.
pub(crate) fn on_close() {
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
    windows::handle_native_request(&global(), method, params, identity, expires, cancelled)
}

impl AutomationBridge {
    pub(crate) fn install_compositor_driver(self: &Arc<Self>) {
        let mut guard = lock_recover(&self.window);
        guard.live_driver = Arc::new(RuneLiveDriver {
            bridge: Arc::downgrade(self),
        });
        if self.window_id == MAIN_WINDOW_ID && guard.relaunch_scheduler.is_none() {
            guard.relaunch_scheduler = Some(restart::default_scheduler(Arc::clone(self)));
        }
    }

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

    fn fail_pending_live_work(&self, message: &str) {
        self.live_channel.abort_all(message);
    }

    fn wake_compositor(&self) -> Result<(), String> {
        let dispatcher = self
            .dispatcher()
            .ok_or_else(|| "CodeNomad window is unavailable; inspect again".to_owned())?;
        if !dispatcher.read_layout(Box::new(|_| {})) {
            return Err("CodeNomad window is unavailable; inspect again".to_owned());
        }
        Ok(())
    }

    pub(super) fn run_live_command(
        &self,
        command: LiveCommand,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<LiveOutcome, String> {
        if cancelled() || Instant::now() >= expires {
            return Err("Native request expired before execution".to_owned());
        }
        let _demand = self.hold_inspect_demand();
        let (tx, rx) = mpsc::sync_channel(1);
        let job = LiveJob::new(command, tx);
        let cancel = {
            let window = lock_recover(&self.window);
            if !window.available() {
                return Err("CodeNomad window is unavailable; inspect again".to_owned());
            }
            self.live_channel.install_job(job)?
        };
        if let Err(err) = self.wake_compositor() {
            self.live_channel.cancel_job(&cancel);
            return Err(err);
        }
        let deadline = expires.min(Instant::now() + LIVE_ACTION_TIMEOUT);
        let result = wait_live_reply(
            &rx,
            deadline,
            cancelled,
            "Timed out waiting for CodeNomad window to complete live pointer action",
        );
        if result.is_err() {
            self.live_channel.cancel_job(&cancel);
        }
        result
    }

    pub(super) fn capture_live_screenshot(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<u8>, String> {
        if cancelled() || Instant::now() >= expires {
            return Err("Native request expired before execution".to_owned());
        }
        // Screenshot capture reads GPU pixels via `AutomationCompositor` and never reads the
        // accessibility tree, so do not hold `inspect_demand` (avoids serializing a large tree
        // on the UI thread before the readback completes).
        let (tx, rx) = mpsc::sync_channel(1);
        {
            let window = lock_recover(&self.window);
            if !window.available() {
                return Err("CodeNomad window is unavailable; inspect again".to_owned());
            }
            self.live_channel.install_screenshot(tx)?;
        }
        if let Err(err) = self.wake_compositor() {
            self.live_channel.clear_pending_screenshot();
            return Err(err);
        }
        let deadline = expires.min(Instant::now() + SCREENSHOT_TIMEOUT);
        let result = wait_live_reply(
            &rx,
            deadline,
            cancelled,
            "Timed out waiting for CodeNomad window to capture screenshot",
        );
        if result.is_err() {
            self.live_channel.clear_pending_screenshot();
        }
        result
    }

    /// Publish a committed layout only while a caller is waiting for the accessibility tree.
    pub(crate) fn on_frame_drawn<S: 'static>(&self, rt: &Runtime<S>) {
        if self.inspect_demand.load(Ordering::Acquire) > 0 {
            let focused_key = rt.presented_focus_key().map(str::to_owned);
            self.publish_accessibility_frame(&rt.accessibility_json(), focused_key);
        } else {
            self.mark_frame_stale();
        }
    }

    pub(crate) fn mark_frame_stale(&self) {
        if self.frame_stale.load(Ordering::Acquire) {
            return;
        }
        let mut guard = lock_recover(&self.frame);
        guard.stale = true;
        self.frame_stale.store(true, Ordering::Release);
        self.frame_ready.notify_all();
    }

    #[cfg(test)]
    pub(crate) fn publish_accessibility_json(&self, a11y_json: &Value) {
        self.publish_accessibility_frame(a11y_json, None);
    }

    pub(crate) fn publish_accessibility_frame(
        &self,
        a11y_json: &Value,
        focused_key: Option<String>,
    ) {
        let Some(tree) = CapturedTree::from_accessibility_json(a11y_json) else {
            return;
        };
        let resolved_focus = if focused_key.as_deref() == Some("trigger") {
            tree.focused_key().or(focused_key)
        } else {
            focused_key.or_else(|| tree.focused_key())
        };
        let mut guard = lock_recover(&self.frame);
        let next_gen = guard.generation.wrapping_add(1).max(1);
        guard.generation = next_gen;
        self.frame_gen.store(next_gen, Ordering::Release);
        guard.focused_key = resolved_focus;
        guard.tree = Some(Arc::new(tree));
        guard.stale = false;
        self.frame_stale.store(false, Ordering::Release);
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

    pub(crate) fn handle_protocol_request(
        &self,
        method: &str,
        params: &Value,
        identity: &HostIdentity,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Value, String> {
        match method {
            "developer.restartScope" => {
                restart::handle_restart_scope(self, identity, params, expires, cancelled)
            }
            "developer.reconnect" => {
                restart::handle_reconnect(self, identity, params, Instant::now())
            }
            _ => Ok(self.handle_request(method, params, identity, expires, cancelled)),
        }
    }

    pub(crate) fn handle_request(
        &self,
        method: &str,
        params: &Value,
        identity: &HostIdentity,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Value {
        match method {
            "developer.status" => self.handle_status(identity, params),
            "developer.execute" => {
                let Some(_operation) = self.acquire_operation(expires, cancelled) else {
                    return actions::action_error("Native request expired before execution");
                };
                actions::execute(self, identity, params, expires, cancelled)
            }
            _ => actions::action_error("Native capability is not implemented by this Rune host"),
        }
    }

    /// Serialize `developer.execute` operations on this window (matching Tauri's per-window
    /// `operation` mutex and TypeScript's `exclusive()` queue) while honoring request deadlines
    /// and cancellation. Outermost lock: never acquired from UI callbacks or status/target reads.
    fn acquire_operation(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<OperationGuard<'_>> {
        let mut busy = lock_recover(&self.operation_busy);
        while *busy {
            if cancelled() || Instant::now() >= expires {
                return None;
            }
            let remaining = expires.saturating_duration_since(Instant::now());
            let slice = remaining.min(Duration::from_millis(25));
            let (next, _) = self
                .operation_done
                .wait_timeout(busy, slice)
                .unwrap_or_else(|poison| poison.into_inner());
            busy = next;
        }
        if cancelled() || Instant::now() >= expires {
            return None;
        }
        *busy = true;
        Some(OperationGuard { bridge: self })
    }

    fn handle_status(&self, identity: &HostIdentity, params: &Value) -> Value {
        let active = self.active_window();
        let matched = active
            .as_ref()
            .filter(|window| matches_selector(identity, window, params));

        json!({
            "status": windows::window_status(identity, matched),
            "logs": self.diagnostics_logs(),
        })
    }

    pub(super) fn verify_target(
        &self,
        identity: &HostIdentity,
        params: &Value,
    ) -> Result<(), Value> {
        let Some(window) = self.active_window() else {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        };
        if !matches_selector(identity, &window, params) {
            return Err(actions::target_error(
                "The selected window is unavailable; choose a window in inspect({targets:true})",
            ));
        }
        Ok(())
    }

    pub(super) fn verify_document(&self, expected: &str) -> Result<(), Value> {
        let Some(window) = self.active_window() else {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        };
        if window.document_id != expected {
            return Err(actions::document_error(
                "The selected window document changed; inspect again",
            ));
        }
        Ok(())
    }

    pub(super) fn live_driver(&self) -> Arc<dyn LiveDriver> {
        lock_recover(&self.window).live_driver.clone()
    }

    pub(super) fn frame_generation(&self) -> u64 {
        lock_recover(&self.frame).generation
    }

    pub(super) fn frame_focus_snapshot(&self) -> (u64, Option<String>, bool) {
        let guard = lock_recover(&self.frame);
        (guard.generation, guard.focused_key.clone(), guard.stale)
    }

    pub(super) fn hold_inspect_demand(&self) -> DemandGuard<'_> {
        DemandGuard::new(self)
    }

    pub(super) fn ensure_fresh_tree(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Arc<CapturedTree>, SnapshotRequestError> {
        if self.active_window().is_none() {
            return Err(SnapshotRequestError::Unavailable);
        }
        if cancelled() || Instant::now() >= expires {
            return Err(SnapshotRequestError::Expired);
        }
        {
            let guard = lock_recover(&self.frame);
            if !guard.stale
                && let Some(ref tree) = guard.tree
            {
                return Ok(Arc::clone(tree));
            }
        }
        let _demand = DemandGuard::new(self);
        let has_dispatcher = self.dispatcher().is_some();
        let before_gen = self
            .sync_ui_turn(expires, cancelled)
            .unwrap_or_else(|| self.frame_generation());
        let (tree, stale, _retried) =
            self.wait_for_fresh_frame_with_retry(before_gen, has_dispatcher, expires, cancelled);
        if stale {
            return Err(if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::Stale
            });
        }
        tree.ok_or_else(|| {
            if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::NoFrame
            }
        })
    }

    fn wait_for_fresh_frame_with_retry(
        &self,
        mut before_gen: u64,
        has_dispatcher: bool,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> (Option<Arc<CapturedTree>>, bool, bool) {
        let max_attempts = if has_dispatcher {
            MAX_STALE_FRAME_ATTEMPTS
        } else {
            1
        };
        let budget = expires.min(Instant::now() + COVERED_DRAW_RETRY_BUDGET);
        let mut retried = false;
        for attempt in 0..max_attempts {
            if attempt > 0 {
                if cancelled() || Instant::now() >= budget {
                    break;
                }
                retried = true;
                before_gen = self
                    .sync_ui_turn(budget, cancelled)
                    .unwrap_or_else(|| self.frame_generation());
            }
            let wait_limit = budget
                .min(Instant::now() + SNAPSHOT_WAIT_TIMEOUT)
                .saturating_duration_since(Instant::now());
            if !wait_limit.is_zero() {
                let _ = self.wait_for_frame_change(before_gen, wait_limit, cancelled);
            }
            let (tree, stale) = {
                let guard = lock_recover(&self.frame);
                (guard.tree.clone(), guard.stale)
            };
            if !stale && tree.is_some() {
                return (tree, false, retried);
            }
            if !has_dispatcher || cancelled() || Instant::now() >= budget {
                return (tree, stale, retried);
            }
        }
        let guard = lock_recover(&self.frame);
        (guard.tree.clone(), guard.stale, retried)
    }

    pub(super) fn lookup_live_ref(
        &self,
        ref_id: &str,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<RefTarget, Value> {
        let identity = lock_recover(&self.refs)
            .get(ref_id)
            .map(|target| target.identity.clone())
            .ok_or_else(|| {
                actions::action_error(&format!("{ref_id} is no longer in the page; inspect again"))
            })?;
        let tree = self
            .ensure_fresh_tree(expires, cancelled)
            .map_err(actions::snapshot_error)?;
        tree.resolve_ref_target(ref_id, &identity).ok_or_else(|| {
            actions::action_error(&format!("{ref_id} is no longer in the page; inspect again"))
        })
    }

    pub(super) fn current_ref_target(&self, ref_id: &str) -> Option<RefTarget> {
        let identity = lock_recover(&self.refs)
            .get(ref_id)
            .map(|target| target.identity.clone())?;
        let guard = lock_recover(&self.frame);
        if guard.stale {
            return None;
        }
        guard.tree.as_ref()?.resolve_ref_target(ref_id, &identity)
    }

    pub(super) fn describe_focused(&self) -> Option<String> {
        let guard = lock_recover(&self.frame);
        if guard.stale {
            return None;
        }
        let tree = guard.tree.as_ref()?;
        Some(
            tree.describe_focused()
                .or_else(|| guard.focused_key.clone())
                .unwrap_or_else(|| "window".to_owned()),
        )
    }

    pub(super) fn with_refs<R>(&self, f: impl FnOnce(&mut RefStore) -> R) -> R {
        let mut guard = lock_recover(&self.refs);
        f(&mut guard)
    }

    pub(super) fn first_scrollable_key(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<(String, [f32; 3])>, Value> {
        let tree = self
            .ensure_fresh_tree(expires, cancelled)
            .map_err(actions::snapshot_error)?;
        Ok(tree.first_scrollable_key())
    }

    pub(super) fn first_scrollable_center(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<[f32; 2]>, Value> {
        let tree = self
            .ensure_fresh_tree(expires, cancelled)
            .map_err(actions::snapshot_error)?;
        Ok(tree.first_scrollable_center())
    }

    pub(super) fn read_context(
        &self,
        session_id: Option<&str>,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<WindowContext> {
        let window = self.active_window()?;
        if window.window_id != MAIN_WINDOW_ID {
            return Some(WindowContext::minimal(
                &window.window_id,
                &window.window_instance,
            ));
        }
        let dispatcher = self.dispatcher()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let session_owned = session_id.map(str::to_owned);
        if !dispatcher.read_layout(Box::new(move |s| {
            let ctx = dispatched_context(
                s,
                &window.window_id,
                &window.window_instance,
                session_owned.as_deref(),
            );
            let _ = tx.try_send(ctx);
        })) {
            return None;
        }
        wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        )
    }

    pub(super) fn sync_ui_turn(
        &self,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<u64> {
        let dispatcher = self.dispatcher()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(TASK_PENDING));
        let task_state = state.clone();
        let frame_gen = self.frame_gen.clone();
        if !dispatcher.read_layout(Box::new(move |_| {
            if task_state
                .compare_exchange(
                    TASK_PENDING,
                    TASK_RUNNING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return;
            }
            let _ = tx.try_send(frame_gen.load(Ordering::Acquire));
        })) {
            return None;
        }
        if let Some(gen_at_turn) = wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        ) {
            return Some(gen_at_turn);
        }
        if state
            .compare_exchange(
                TASK_PENDING,
                TASK_ABANDONED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return None;
        }
        rx.recv_timeout(Duration::from_millis(50)).ok()
    }

    pub(super) fn dispatch_tx(
        &self,
        f: impl FnOnce(&mut Tx) -> bool + Send + 'static,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<u64, Value> {
        if cancelled() || Instant::now() >= expires {
            return Err(actions::action_error(
                "Native request expired before execution",
            ));
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(TASK_PENDING));
        let task_state = state.clone();
        let frame_gen = self.frame_gen.clone();
        let window = Arc::downgrade(&self.window);
        let task: UiTask = Box::new(move |_, ui_tx| {
            if task_state
                .compare_exchange(
                    TASK_PENDING,
                    TASK_RUNNING,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_err()
            {
                return false;
            }
            let applied = window.upgrade().and_then(|window| {
                let window = lock_recover(&window);
                window
                    .available()
                    .then(|| (f(ui_tx), frame_gen.load(Ordering::Acquire)))
            });
            let (changed, result) = match applied {
                Some((changed, generation)) => (changed, Ok(generation)),
                None => (
                    false,
                    Err(actions::target_error(
                        "CodeNomad window is unavailable; inspect again",
                    )),
                ),
            };
            let _ = tx.try_send(result);
            changed
        });
        let queued = {
            let window = lock_recover(&self.window);
            window.available()
                && window
                    .dispatcher
                    .as_ref()
                    .is_some_and(|dispatcher| dispatcher.dispatch(task))
        };
        if !queued {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        }
        if let Some(result) = wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        ) {
            return result;
        }
        if state
            .compare_exchange(
                TASK_PENDING,
                TASK_ABANDONED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            return Err(actions::action_error(
                "Timed out waiting for CodeNomad window to apply action",
            ));
        }
        // The UI thread already entered `f` right as the waiter timed out; finish waiting briefly
        // so we never report an executed action as failed.
        if let Ok(result) = rx.recv_timeout(Duration::from_millis(50)) {
            return result;
        }
        Err(actions::action_error(
            "Timed out waiting for CodeNomad window to apply action",
        ))
    }

    pub(super) fn capture_fresh_snapshot(
        &self,
        session_id: Option<&str>,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<FreshSnapshot, SnapshotRequestError> {
        let Some(window) = self.active_window() else {
            return Err(SnapshotRequestError::Unavailable);
        };
        if cancelled() || Instant::now() >= expires {
            return Err(SnapshotRequestError::Expired);
        }
        let _demand = DemandGuard::new(self);
        let fallback_gen = self.frame_generation();

        // Clone the dispatcher before branching so `self.window` is never held across the UI wait.
        let dispatcher = self.dispatcher();
        let has_dispatcher = dispatcher.is_some();
        let (context, before_gen) = if let Some(dispatcher) = dispatcher {
            let (tx, rx) = mpsc::sync_channel(1);
            let state = Arc::new(AtomicU8::new(TASK_PENDING));
            let task_state = state.clone();
            let frame_gen = self.frame_gen.clone();
            let session_owned = session_id.map(str::to_owned);
            let wid = window.window_id.clone();
            let winst = window.window_instance.clone();
            if dispatcher.read_layout(Box::new(move |s| {
                if task_state
                    .compare_exchange(
                        TASK_PENDING,
                        TASK_RUNNING,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    )
                    .is_err()
                {
                    return;
                }
                let ctx = dispatched_context(s, &wid, &winst, session_owned.as_deref());
                let _ = tx.try_send((ctx, frame_gen.load(Ordering::Acquire)));
            })) {
                wait_channel(
                    &rx,
                    expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
                    cancelled,
                )
                .or_else(|| {
                    if state
                        .compare_exchange(
                            TASK_PENDING,
                            TASK_ABANDONED,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_err()
                    {
                        rx.recv_timeout(Duration::from_millis(50)).ok()
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| {
                    (
                        WindowContext::minimal(&window.window_id, &window.window_instance),
                        fallback_gen,
                    )
                })
            } else {
                (
                    WindowContext::minimal(&window.window_id, &window.window_instance),
                    fallback_gen,
                )
            }
        } else {
            (
                WindowContext::minimal(&window.window_id, &window.window_instance),
                fallback_gen,
            )
        };

        let needs_fresh_draw = {
            let guard = lock_recover(&self.frame);
            guard.stale || guard.tree.is_none()
        };
        let (tree, stale, retried) = if needs_fresh_draw {
            self.wait_for_fresh_frame_with_retry(before_gen, has_dispatcher, expires, cancelled)
        } else {
            let wait_limit = expires
                .min(Instant::now() + FRESH_REDRAW_GRACE)
                .saturating_duration_since(Instant::now());
            if !wait_limit.is_zero() {
                let _ = self.wait_for_frame_change(before_gen, wait_limit, cancelled);
            }
            let (tree, stale) = {
                let guard = lock_recover(&self.frame);
                (guard.tree.clone(), guard.stale)
            };
            if stale || tree.is_none() {
                self.wait_for_fresh_frame_with_retry(
                    self.frame_generation(),
                    has_dispatcher,
                    expires,
                    cancelled,
                )
            } else {
                (tree, stale, false)
            }
        };
        if stale {
            return Err(if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::Stale
            });
        }
        let Some(tree) = tree else {
            return Err(if cancelled() || Instant::now() >= expires {
                SnapshotRequestError::Expired
            } else {
                SnapshotRequestError::NoFrame
            });
        };
        let context = if retried {
            self.read_context(session_id, expires, cancelled)
                .unwrap_or(context)
        } else {
            context
        };

        Ok(FreshSnapshot {
            tree,
            context,
            document_id: window.document_id,
        })
    }

    pub(super) fn read_fresh_tree_for_wait(
        &self,
        observed_gen: u64,
        checked_once: bool,
        wait_deadline: Instant,
        request_expires: Instant,
        timeout_zero: bool,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<(u64, Arc<CapturedTree>), SnapshotRequestError> {
        if self.active_window().is_none() {
            return Err(SnapshotRequestError::Unavailable);
        }
        if cancelled() || Instant::now() >= request_expires {
            return Err(SnapshotRequestError::Expired);
        }
        {
            let guard = lock_recover(&self.frame);
            if !guard.stale
                && let Some(ref tree) = guard.tree
                && guard.generation != observed_gen
            {
                return Ok((guard.generation, Arc::clone(tree)));
            }
        }
        let effective_deadline = if !checked_once && timeout_zero {
            request_expires.min(Instant::now() + SNAPSHOT_WAIT_TIMEOUT)
        } else {
            wait_deadline.min(request_expires)
        };
        if Instant::now() >= effective_deadline {
            return Err(SnapshotRequestError::Expired);
        }
        if let Some(dispatcher) = self.dispatcher() {
            let _ = dispatcher.read_layout(Box::new(|_| {}));
        }
        let step_cap = if !checked_once {
            SNAPSHOT_WAIT_TIMEOUT
        } else {
            Duration::from_millis(80)
        };
        let wait_limit = effective_deadline
            .min(Instant::now() + step_cap)
            .saturating_duration_since(Instant::now());
        let _ = self.wait_for_frame_change(observed_gen, wait_limit, cancelled);
        let guard = lock_recover(&self.frame);
        if guard.stale {
            return Err(SnapshotRequestError::Stale);
        }
        if guard.generation == observed_gen {
            return Err(SnapshotRequestError::NoFrame);
        }
        match guard.tree.clone() {
            Some(tree) => Ok((guard.generation, tree)),
            None => Err(SnapshotRequestError::NoFrame),
        }
    }

    pub(super) fn wait_for_frame_change(
        &self,
        since_generation: u64,
        timeout: Duration,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = lock_recover(&self.frame);
        while guard.generation == since_generation || guard.stale {
            if cancelled() || self.closed.load(Ordering::SeqCst) {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let slice = remaining.min(Duration::from_millis(25));
            let (next, _) = self
                .frame_ready
                .wait_timeout(guard, slice)
                .unwrap_or_else(|poison| poison.into_inner());
            guard = next;
        }
        true
    }
}

struct OperationGuard<'a> {
    bridge: &'a AutomationBridge,
}

impl Drop for OperationGuard<'_> {
    fn drop(&mut self) {
        let mut busy = lock_recover(&self.bridge.operation_busy);
        *busy = false;
        self.bridge.operation_done.notify_all();
    }
}

pub(super) struct DemandGuard<'a> {
    bridge: &'a AutomationBridge,
}

impl<'a> DemandGuard<'a> {
    fn new(bridge: &'a AutomationBridge) -> Self {
        bridge.inspect_demand.fetch_add(1, Ordering::AcqRel);
        Self { bridge }
    }
}

impl Drop for DemandGuard<'_> {
    fn drop(&mut self) {
        if self.bridge.inspect_demand.fetch_sub(1, Ordering::AcqRel) == 1 {
            let mut guard = lock_recover(&self.bridge.frame);
            // Re-check under the frame lock so a concurrent request that started after
            // `fetch_sub` cannot have its freshly captured frame clobbered.
            if self.bridge.inspect_demand.load(Ordering::Acquire) == 0 {
                guard.stale = true;
                self.bridge.frame_stale.store(true, Ordering::Release);
                self.bridge.frame_ready.notify_all();
            }
        }
    }
}

fn matches_selector(identity: &HostIdentity, window: &ActiveWindow, params: &Value) -> bool {
    [
        ("runId", identity.run_id.as_str()),
        ("windowId", window.window_id.as_str()),
        ("windowInstance", window.window_instance.as_str()),
    ]
    .into_iter()
    .all(|(key, expected)| {
        params
            .get(key)
            .is_none_or(|value| value.as_str() == Some(expected))
    })
}

pub(super) fn wait_channel<T>(
    rx: &mpsc::Receiver<T>,
    deadline: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<T> {
    loop {
        if cancelled() {
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return rx.try_recv().ok();
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(25))) {
            Ok(value) => return Some(value),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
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

fn dispatched_context(
    state: &dyn Any,
    window_id: &str,
    window_instance: &str,
    session_id: Option<&str>,
) -> WindowContext {
    if window_id == MAIN_WINDOW_ID
        && let Some(state) = state.downcast_ref::<State>()
    {
        return extract_context(state, window_id, window_instance, session_id);
    }
    WindowContext::minimal(window_id, window_instance)
}

/// Extract live window/tab/workspace/session context from `crate::State` without touching
/// `workspace/` or `launcher/` internals.
pub(crate) fn extract_context(
    s: &State,
    window_id: &str,
    window_instance: &str,
    invoking_session: Option<&str>,
) -> WindowContext {
    let mut ctx = WindowContext::minimal(window_id, window_instance);

    let mut active_is_local = true;
    if let Some((tab_key, saved)) = crate::workspace::active_workspace(s) {
        ctx.tab_id = Some(tab_key.to_owned());
        if let Some(ref backend_id) = saved.backend_id {
            active_is_local = false;
            let ws = saved.workspace_id.as_deref().unwrap_or("");
            ctx.instance_id = Some(format!("{backend_id}~{ws}"));
        } else {
            ctx.instance_id = saved.workspace_id.clone().or_else(|| {
                s.screen
                    .launcher()
                    .and_then(|l| l.project.as_ref())
                    .map(|p| p.id.clone())
            });
        }
        if !s.screen.is_launcher() {
            ctx.session_id = saved.active_session_id.clone();
        }
    } else if let Some(launcher) = s.screen.launcher() {
        ctx.instance_id = launcher.project.as_ref().map(|p| p.id.clone());
    }

    if let Some(target_session) = invoking_session.filter(|id| !id.is_empty()) {
        let visible_local = active_is_local && ctx.session_id.as_deref() == Some(target_session);
        let open_in_other_tab = s
            .screen
            .launcher()
            .and_then(|l| l.connection.as_ref())
            .is_some_and(|conn| {
                crate::workspace::open_session_tab_target(s, conn, target_session).is_some()
            });
        let listed_in_local_launcher = active_is_local
            && s.screen.launcher().is_some_and(|l| {
                l.listed_sessions.contains(target_session)
                    || l.sessions.iter().any(|row| row.id == target_session)
            });
        ctx.session_open = visible_local || open_in_other_tab || listed_in_local_launcher;
    }

    ctx
}
