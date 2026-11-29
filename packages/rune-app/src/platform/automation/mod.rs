//! Live desktop automation bridge for CodeNomad Rune (`developer.targets`, `developer.status`,
//! `developer.execute`), cohabiting cleanly with Tauri/Electron bridges via `automation-bridges/`.
mod actions;
mod keys;
mod snapshot;
#[cfg(test)]
mod tests;

use crate::State;
use rune::{Runtime, Tx};
use rune_theme_codenomad::shell::{WindowApp, WindowFeed};
use serde_json::{Value, json};
use snapshot::{CapturedTree, RefStore, RefTarget};
use std::{
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const MAIN_WINDOW_ID: &str = "main";
const SNAPSHOT_WAIT_TIMEOUT: Duration = Duration::from_millis(600);
const FRESH_REDRAW_GRACE: Duration = Duration::from_millis(40);
const UI_DISPATCH_TIMEOUT: Duration = Duration::from_millis(600);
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

/// Pointer/selection gesture routed to the future `anomalyco/rune` live input-injection API.
#[allow(dead_code)] // Fields are consumed by concrete `LiveDriver` implementations once Rune exposes live injection.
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
    Select {
        target: RefTarget,
        values: Vec<String>,
    },
}

/// Extension point for the two pending `anomalyco/rune` live-window primitives:
/// 1. live pointer/wheel/a11y input injection on a running desktop window,
/// 2. live framebuffer PNG readback (`anomalyco/rune#1005`).
pub(crate) trait LiveDriver: Send + Sync {
    fn inject_pointer(&self, action: &PointerAction) -> Result<(), String>;
    fn capture_png(&self) -> Result<Vec<u8>, String>;
}

struct UnsupportedLiveDriver;

impl LiveDriver for UnsupportedLiveDriver {
    fn inject_pointer(&self, action: &PointerAction) -> Result<(), String> {
        let message = match action {
            PointerAction::Select { .. } => {
                "Rune live select action requires pointer/accessibility injection from anomalyco/rune"
            }
            PointerAction::Click { .. }
            | PointerAction::Hover { .. }
            | PointerAction::Drag { .. } => {
                "Rune live pointer injection is not yet exposed by the window runtime"
            }
        };
        Err(message.to_owned())
    }

    fn capture_png(&self) -> Result<Vec<u8>, String> {
        Err("Rune live window screenshot requires anomalyco/rune#1005".to_owned())
    }
}

type UiTask = Box<dyn FnOnce(&mut State, &mut Tx) -> bool + Send>;

pub(crate) trait WindowDispatcher: Send + Sync {
    fn dispatch(&self, f: UiTask) -> bool;
}

struct AppHandleDispatcher(WindowFeed<State>);

impl WindowDispatcher for AppHandleDispatcher {
    fn dispatch(&self, f: UiTask) -> bool {
        self.0.update_if(f);
        true
    }
}

pub(super) struct FreshSnapshot {
    pub(super) tree: Arc<CapturedTree>,
    pub(super) context: WindowContext,
    pub(super) document_id: String,
}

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
    window_instance: String,
    document_id: String,
    dispatcher: Option<Arc<dyn WindowDispatcher>>,
    live_driver: Arc<dyn LiveDriver>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            ready: false,
            window_instance: String::new(),
            document_id: String::new(),
            dispatcher: None,
            live_driver: Arc::new(UnsupportedLiveDriver),
        }
    }
}

pub(crate) struct AutomationBridge {
    focused: AtomicBool,
    closed: AtomicBool,
    frame_stale: AtomicBool,
    frame_gen: Arc<AtomicU64>,
    inspect_demand: AtomicUsize,
    operation_busy: Mutex<bool>,
    operation_done: Condvar,
    window: Mutex<WindowState>,
    frame: Mutex<FrameState>,
    frame_ready: Condvar,
    refs: Mutex<RefStore>,
}

impl Default for AutomationBridge {
    fn default() -> Self {
        Self {
            focused: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            frame_stale: AtomicBool::new(true),
            frame_gen: Arc::new(AtomicU64::new(0)),
            inspect_demand: AtomicUsize::new(0),
            operation_busy: Mutex::new(false),
            operation_done: Condvar::new(),
            window: Mutex::new(WindowState::default()),
            frame: Mutex::new(FrameState {
                generation: 0,
                tree: None,
                focused_key: None,
                stale: true,
            }),
            frame_ready: Condvar::new(),
            refs: Mutex::new(RefStore::default()),
        }
    }
}

static GLOBAL_BRIDGE: OnceLock<Arc<AutomationBridge>> = OnceLock::new();

pub(crate) fn global() -> Arc<AutomationBridge> {
    GLOBAL_BRIDGE
        .get_or_init(|| Arc::new(AutomationBridge::default()))
        .clone()
}

/// Wire live focus tracking, window readiness, and on-demand accessibility frame capture onto
/// the main desktop `rune::App<State>`.
///
/// Intentionally does not install `App::on_frame_encoded`, which in Rune activates per-frame
/// monitor refresh-rate queries (`EnumDisplaySettingsExW` on Windows) even while idle.
pub(crate) fn attach(app: WindowApp<State>) -> WindowApp<State> {
    let bridge = global();
    let handle = app.handle();
    bridge.set_dispatcher(Arc::new(AppHandleDispatcher(handle)));
    let frame_bridge = bridge.clone();
    app.on_focus(|_s, focused, _tx| {
        global().set_focused(focused);
    })
    .on_frame_drawn(move |rt: &Runtime<State>| {
        frame_bridge.on_frame_drawn(rt);
    })
}

/// Called from `platform/titlebar.rs` inside the main window's `.on_ready(...)` callback.
pub(crate) fn on_ready() {
    global().mark_ready(new_instance_token("win"), new_instance_token("doc"));
}

/// Called from `main.rs` when the main desktop window closes or quits.
pub(crate) fn on_close() {
    global().mark_closed();
}

/// Entry point invoked by `platform/host` when `codenomad-rs` sends `developer.targets`,
/// `developer.status`, or `developer.execute`.
pub(crate) fn handle_native_request(
    method: &str,
    params: &Value,
    identity: &HostIdentity,
    expires: Instant,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Value {
    global().handle_request(method, params, identity, expires, cancelled)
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

    pub(crate) fn set_focused(&self, focused: bool) {
        self.focused.store(focused, Ordering::SeqCst);
    }

    pub(crate) fn mark_ready(&self, window_instance: String, document_id: String) {
        {
            let mut guard = lock_recover(&self.window);
            guard.ready = true;
            guard.window_instance = window_instance;
            guard.document_id = document_id;
        }
        self.closed.store(false, Ordering::SeqCst);
        lock_recover(&self.refs).clear();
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

    /// Capture the current frame's accessibility tree only while an automation request actively
    /// demands it; otherwise mark any previously captured tree stale via a lock-free fast path
    /// so normal desktop usage pays zero accessibility serialization cost.
    pub(crate) fn on_frame_drawn(&self, rt: &Runtime<State>) {
        if self.inspect_demand.load(Ordering::Acquire) == 0 {
            self.mark_frame_stale();
            return;
        }
        let focused_key = rt.presented_focus_key().map(str::to_owned);
        self.publish_accessibility_frame(&rt.accessibility_json(), focused_key);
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
        let resolved_focus = focused_key.or_else(|| tree.focused_key());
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
        if !guard.ready || self.closed.load(Ordering::SeqCst) || guard.window_instance.is_empty() {
            return None;
        }
        Some(ActiveWindow {
            window_id: MAIN_WINDOW_ID.to_owned(),
            window_instance: guard.window_instance.clone(),
            document_id: guard.document_id.clone(),
            focused: self.focused.load(Ordering::SeqCst),
        })
    }

    fn dispatcher(&self) -> Option<Arc<dyn WindowDispatcher>> {
        lock_recover(&self.window).dispatcher.clone()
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
            "developer.targets" => self.handle_status(identity, params, true),
            "developer.status" => self.handle_status(identity, params, false),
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

    fn handle_status(&self, identity: &HostIdentity, params: &Value, inventory: bool) -> Value {
        let active = self.active_window();
        let matched = active
            .as_ref()
            .filter(|window| matches_selector(identity, window, params));

        let mut status = json!({
            "state": if matched.is_some() { "ready" } else { "starting" },
            "nativeIdentity": identity.native_identity,
            "runId": identity.run_id,
        });
        if let Some(window) = matched {
            status["windowId"] = json!(window.window_id);
            status["windowInstance"] = json!(window.window_instance);
        }

        let mut response = json!({
            "status": status,
            "logs": [],
        });
        if inventory {
            let windows = active
                .into_iter()
                .map(|window| {
                    json!({
                        "windowId": window.window_id,
                        "windowInstance": window.window_instance,
                        "focused": window.focused,
                    })
                })
                .collect::<Vec<_>>();
            response["windows"] = Value::Array(windows);
        }
        response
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
        let before_gen = self
            .sync_ui_turn(expires, cancelled)
            .unwrap_or_else(|| self.frame_generation());
        let wait_limit = expires
            .min(Instant::now() + SNAPSHOT_WAIT_TIMEOUT)
            .saturating_duration_since(Instant::now());
        if !wait_limit.is_zero() {
            let _ = self.wait_for_frame_change(before_gen, wait_limit, cancelled);
        }
        let (tree, stale) = {
            let guard = lock_recover(&self.frame);
            (guard.tree.clone(), guard.stale)
        };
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

    pub(super) fn read_context(
        &self,
        session_id: Option<&str>,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<WindowContext> {
        let window = self.active_window()?;
        let dispatcher = self.dispatcher()?;
        let (tx, rx) = mpsc::sync_channel(1);
        let session_owned = session_id.map(str::to_owned);
        let window_id = window.window_id.clone();
        let window_instance = window.window_instance.clone();
        if !dispatcher.dispatch(Box::new(move |s, _tx| {
            let ctx = extract_context(s, &window_id, &window_instance, session_owned.as_deref());
            let _ = tx.try_send(ctx);
            false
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
        if !dispatcher.dispatch(Box::new(move |_s, ui_tx| {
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
            ui_tx.request_urgent_frame();
            let _ = tx.try_send(frame_gen.load(Ordering::Acquire));
            true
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
        f: impl FnOnce(&mut State, &mut Tx) -> bool + Send + 'static,
        expires: Instant,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Result<u64, Value> {
        if cancelled() || Instant::now() >= expires {
            return Err(actions::action_error(
                "Native request expired before execution",
            ));
        }
        let dispatcher = self.dispatcher().ok_or_else(|| {
            actions::target_error("CodeNomad window is unavailable; inspect again")
        })?;
        let (tx, rx) = mpsc::sync_channel(1);
        let state = Arc::new(AtomicU8::new(TASK_PENDING));
        let task_state = state.clone();
        let frame_gen = self.frame_gen.clone();
        if !dispatcher.dispatch(Box::new(move |s, ui_tx| {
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
            let changed = f(s, ui_tx);
            let _ = tx.try_send(frame_gen.load(Ordering::Acquire));
            changed
        })) {
            return Err(actions::target_error(
                "CodeNomad window is unavailable; inspect again",
            ));
        }
        if let Some(gen_at_apply) = wait_channel(
            &rx,
            expires.min(Instant::now() + UI_DISPATCH_TIMEOUT),
            cancelled,
        ) {
            return Ok(gen_at_apply);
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
        if let Ok(gen_at_apply) = rx.recv_timeout(Duration::from_millis(50)) {
            return Ok(gen_at_apply);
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
        let (context, before_gen) = if let Some(dispatcher) = dispatcher {
            let (tx, rx) = mpsc::sync_channel(1);
            let state = Arc::new(AtomicU8::new(TASK_PENDING));
            let task_state = state.clone();
            let frame_gen = self.frame_gen.clone();
            let session_owned = session_id.map(str::to_owned);
            let wid = window.window_id.clone();
            let winst = window.window_instance.clone();
            if dispatcher.dispatch(Box::new(move |s, ui_tx| {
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
                let ctx = extract_context(s, &wid, &winst, session_owned.as_deref());
                ui_tx.request_urgent_frame();
                let _ = tx.try_send((ctx, frame_gen.load(Ordering::Acquire)));
                true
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
        let grace = if needs_fresh_draw {
            SNAPSHOT_WAIT_TIMEOUT
        } else {
            FRESH_REDRAW_GRACE
        };
        let wait_limit = expires
            .min(Instant::now() + grace)
            .saturating_duration_since(Instant::now());
        if !wait_limit.is_zero() {
            let _ = self.wait_for_frame_change(before_gen, wait_limit, cancelled);
        }

        let (tree, stale) = {
            let guard = lock_recover(&self.frame);
            (guard.tree.clone(), guard.stale)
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
        let needs_capture = {
            let guard = lock_recover(&self.frame);
            if !guard.stale
                && let Some(ref tree) = guard.tree
                && (!checked_once || guard.generation != observed_gen)
            {
                return Ok((guard.generation, Arc::clone(tree)));
            }
            guard.stale || guard.tree.is_none()
        };
        let effective_deadline = if !checked_once && timeout_zero && needs_capture {
            request_expires.min(Instant::now() + SNAPSHOT_WAIT_TIMEOUT)
        } else {
            wait_deadline.min(request_expires)
        };
        if Instant::now() >= effective_deadline {
            return Err(SnapshotRequestError::Expired);
        }
        if needs_capture {
            let dispatcher = self.dispatcher();
            if let Some(dispatcher) = dispatcher {
                let _ = dispatcher.dispatch(Box::new(|_s, ui_tx| {
                    ui_tx.request_urgent_frame();
                    true
                }));
            }
        }
        let step_cap = if !checked_once && needs_capture {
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
    if let Some(run_id) = params.get("runId").and_then(Value::as_str)
        && run_id != identity.run_id
    {
        return false;
    }
    if let Some(window_id) = params.get("windowId").and_then(Value::as_str)
        && window_id != window.window_id
    {
        return false;
    }
    if let Some(window_instance) = params.get("windowInstance").and_then(Value::as_str)
        && window_instance != window.window_instance
    {
        return false;
    }
    true
}

fn wait_channel<T>(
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
