//! Live Rune automation: drive the owning window's runtime on app wakes, independently of
//! platform redraw and presentation.
mod offscreen;
pub use offscreen::AutomationCompositor;

use rune::{ElementInfo, Pick, Picked, PopupEntry, PopupMenu, Runtime, render::write_png};
use std::{
    collections::VecDeque,
    fs::DirBuilder,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub const SCREENSHOT_BYTES: usize = 5 * 1024 * 1024;
pub const STATUS_TRIGGER_ID_PREFIX: &str = "status-trigger:";
const DRAG_STEPS: usize = 6;
const RECT_TOLERANCE: f32 = 2.0;

/// Register a callback executed by Rune right before a normal fast exit ends the process.
pub fn register_fast_exit(last: fn()) {
    rune::fast_exit(last);
}

#[derive(Clone, Debug)]
pub struct LiveTarget {
    pub ref_id: String,
    pub role: String,
    pub key: Option<String>,
    pub key_ambiguous: bool,
    pub disabled: bool,
    pub bounds: Option<[f32; 4]>,
    pub in_modal: bool,
}

#[derive(Clone, Debug)]
pub enum LivePointerAction {
    Click {
        target: LiveTarget,
        right_button: bool,
    },
    Hover {
        target: LiveTarget,
    },
    Drag {
        from: LiveTarget,
        to: LiveTarget,
    },
}

#[derive(Clone, Debug)]
pub enum LiveCommand {
    Pointer(LivePointerAction),
    Keys(Vec<rune::KeyEvent>),
    Wheel {
        target: Option<LiveTarget>,
        fallback_point: Option<[f32; 2]>,
        dx: f32,
        dy: f32,
    },
    ResolvePopup {
        wanted: Vec<String>,
        dismiss_on_miss: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveOutcome {
    Done,
    PopupResolved(Option<Vec<String>>),
}

pub struct LiveJob {
    command: LiveCommand,
    reply: mpsc::SyncSender<Result<LiveOutcome, String>>,
    steps: VecDeque<GestureStep>,
    started: bool,
    resolved_popup: Option<Vec<String>>,
    drop_target: Option<DropTarget>,
    cancelled: Arc<AtomicBool>,
    pressed: Option<(bool, f32, f32)>,
}

impl LiveJob {
    pub fn new(command: LiveCommand, reply: mpsc::SyncSender<Result<LiveOutcome, String>>) -> Self {
        Self {
            command,
            reply,
            steps: VecDeque::new(),
            started: false,
            resolved_popup: None,
            drop_target: None,
            cancelled: Arc::new(AtomicBool::new(false)),
            pressed: None,
        }
    }

    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancelled)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn finish(self, result: Result<LiveOutcome, String>) {
        let _ = self.reply.try_send(result);
    }
}

#[derive(Clone, Copy, Debug)]
enum GestureStep {
    Move { x: f32, y: f32 },
    PrimaryDown { x: f32, y: f32 },
    PrimaryUp { x: f32, y: f32 },
    SecondaryDown { x: f32, y: f32 },
    SecondaryUp { x: f32, y: f32 },
    AimAtDrop,
    Drop,
    Wheel { x: f32, y: f32, dx: f32, dy: f32 },
    Settle,
}

struct DropTarget {
    path: String,
    role: &'static str,
    anonymous: Option<(u64, Option<String>)>,
}

fn element_name(element: &ElementInfo) -> Option<&str> {
    element.label.as_deref().or(element.text.as_deref())
}

thread_local! {
    static INPUT_REFUSAL: std::cell::Cell<Option<Option<&'static str>>> = const { std::cell::Cell::new(None) };
}

/// Refuses an application command that would activate or open a separate native window.
pub fn refuse_native_activation(message: &'static str) -> bool {
    INPUT_REFUSAL.with(|refusal| {
        if refusal.get().is_none() {
            return false;
        }
        refusal.set(Some(Some(message)));
        true
    })
}

struct PendingScreenshotRequest {
    reply: mpsc::SyncSender<Result<Vec<u8>, String>>,
    permit: ScreenshotPermit,
}

impl PendingScreenshotRequest {
    fn fail(self, message: String) {
        let Self { reply, permit } = self;
        drop(permit);
        let _ = reply.try_send(Err(message));
    }
}

struct ScreenshotPermit(Arc<AtomicBool>);

impl Drop for ScreenshotPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct ArmedReadback {
    width: u32,
    height: u32,
    format_debug: String,
    read_pixels: Box<dyn FnOnce() -> Vec<u8> + Send>,
    request: PendingScreenshotRequest,
}

impl ArmedReadback {
    fn complete(self) {
        let width = self.width;
        let height = self.height;
        let format_debug = self.format_debug;
        let read_pixels = self.read_pixels;
        let PendingScreenshotRequest { reply, permit } = self.request;
        let fallback_reply = reply.clone();
        let encode = move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read_pixels))
                .map_err(|_| "CodeNomad graphics readback failed".to_owned())
                .and_then(|raw| pixels_to_rgba8(&raw, width, height, &format_debug))
                .and_then(|rgba| encode_png_bytes(width, height, &rgba));
            drop(permit);
            let _ = reply.try_send(result);
        };
        if let Err(err) = std::thread::Builder::new()
            .name("codenomad-shot-encode".into())
            .spawn(encode)
        {
            let _ = fallback_reply.try_send(Err(format!(
                "Failed to spawn screenshot PNG encoder thread: {err}"
            )));
        }
    }
}

#[derive(Default)]
struct LiveSlot {
    active_job: Option<LiveJob>,
    completed_jobs: VecDeque<(LiveJob, Result<LiveOutcome, String>)>,
    screenshot_request: Option<PendingScreenshotRequest>,
}

/// Thread-safe channel connecting the automation bridge to `AutomationCompositor` on the main
/// Rune window thread.
#[derive(Default)]
pub struct LiveChannel {
    slot: Mutex<LiveSlot>,
    live_pending: AtomicBool,
    screenshot_pending: AtomicBool,
    screenshot_in_flight: Arc<AtomicBool>,
    settled_pending: AtomicBool,
}

impl LiveChannel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn install_job(&self, job: LiveJob) -> Result<Arc<AtomicBool>, String> {
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if self.live_pending.load(Ordering::Acquire) {
            return Err("Another live automation gesture is already running".to_owned());
        }
        let token = job.cancel_token();
        guard.active_job = Some(job);
        self.live_pending.store(true, Ordering::Release);
        Ok(token)
    }

    /// Cancel an active or in-flight job. If the pointer is currently pressed, keep the job
    /// scheduled for one cleanup frame so the runtime releases the button cleanly without
    /// executing any remaining gesture steps.
    pub fn cancel_job(&self, token: &AtomicBool) {
        token.store(true, Ordering::Release);
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(ref job) = guard.active_job
            && job.is_cancelled()
            && job.pressed.is_none()
        {
            guard.active_job = None;
            self.live_pending.store(false, Ordering::Release);
        }
    }

    pub fn install_screenshot(
        &self,
        reply: mpsc::SyncSender<Result<Vec<u8>, String>>,
    ) -> Result<(), String> {
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if self.screenshot_in_flight.swap(true, Ordering::AcqRel) {
            return Err("Another screenshot capture is already in progress".to_owned());
        }
        guard.screenshot_request = Some(PendingScreenshotRequest {
            reply,
            permit: ScreenshotPermit(self.screenshot_in_flight.clone()),
        });
        self.screenshot_pending.store(true, Ordering::Release);
        Ok(())
    }

    pub fn clear_pending_screenshot(&self) {
        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        guard.screenshot_request = None;
        self.screenshot_pending.store(false, Ordering::Release);
    }

    pub fn has_live_work(&self) -> bool {
        self.live_pending.load(Ordering::Acquire) || self.screenshot_pending.load(Ordering::Acquire)
    }

    /// Reply after publishing the post-action accessibility tree.
    fn complete_frame_settled(&self) {
        if !self.settled_pending.load(Ordering::Acquire) {
            return;
        }
        let completed_jobs = {
            let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            let jobs = std::mem::take(&mut guard.completed_jobs);
            self.settled_pending.store(false, Ordering::Release);
            jobs
        };
        for (job, result) in completed_jobs {
            job.finish(result);
        }
    }

    /// Abort any in-flight live gestures or screenshot captures (e.g. when the window closes).
    pub fn abort_all(&self, message: &str) {
        let (active, completed, shot_req) = {
            let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            self.live_pending.store(false, Ordering::Release);
            self.screenshot_pending.store(false, Ordering::Release);
            self.settled_pending.store(false, Ordering::Release);
            (
                guard.active_job.take(),
                std::mem::take(&mut guard.completed_jobs),
                guard.screenshot_request.take(),
            )
        };
        if let Some(job) = active {
            job.cancelled.store(true, Ordering::Release);
            job.finish(Err(message.to_owned()));
        }
        for (job, _) in completed {
            job.finish(Err(message.to_owned()));
        }
        if let Some(req) = shot_req {
            req.fail(message.to_owned());
        }
    }

    pub fn on_gpu_released(&self) {
        let req = {
            let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            let req = guard.screenshot_request.take();
            self.screenshot_pending.store(false, Ordering::Release);
            req
        };
        if let Some(req) = req {
            req.fail("CodeNomad graphics device reset before screenshot completed".to_owned());
        }
    }

    fn advance_pending_job<S: 'static>(&self, rt: &mut Runtime<S>) -> bool {
        let active_job = self
            .slot
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .active_job
            .take();
        if let Some(mut job) = active_job {
            // Live compositor windows never fake answers to OS/host popup menus through
            // `rt.resolve_popup` (which would leave the native menu open and desync Rune's
            // popup presenter queue).
            let was_pressed = job.pressed.is_some();
            let mut result = advance_live_job_with_mode(rt, &mut job, false);
            if matches!(result, Ok(None)) || (was_pressed && job.pressed.is_none()) {
                // Consume input before a native RedrawRequested can run its handlers with
                // the ordinary popup presenter enabled.
                INPUT_REFUSAL.with(|refusal| {
                    refusal.set(Some(None));
                    rt.frame(0.0);
                    if let Some(Some(message)) = refusal.replace(None) {
                        result = Err(message.to_owned());
                    }
                });
            }
            let popup = rt.popup_menu().is_some();
            if rt.refuse_offscreen_dialogs() || popup {
                release_pressed_pointer(rt, &mut job);
                rt.frame(0.0);
                result = Err(if popup {
                    "Automation cannot open a native popup menu; use an in-window control"
                } else {
                    "Automation cannot open a native file dialog or system menu"
                }
                .into());
            }
            if result.is_err() && job.pressed.is_some() {
                release_pressed_pointer(rt, &mut job);
                rt.frame(0.0);
            }
            match result {
                Ok(None) => {
                    if job.is_cancelled() {
                        release_pressed_pointer(rt, &mut job);
                        rt.frame(0.0);
                        let guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
                        if guard.active_job.is_none() {
                            self.live_pending.store(false, Ordering::Release);
                        }
                    } else {
                        let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
                        guard.active_job = Some(job);
                        self.live_pending.store(true, Ordering::Release);
                    }
                }
                Ok(Some(outcome)) => {
                    let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
                    if !job.is_cancelled() {
                        guard.completed_jobs.push_back((job, Ok(outcome)));
                        self.settled_pending.store(true, Ordering::Release);
                    }
                    if guard.active_job.is_none() {
                        self.live_pending.store(false, Ordering::Release);
                    }
                }
                Err(err) => {
                    let mut guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
                    if !job.is_cancelled() {
                        guard.completed_jobs.push_back((job, Err(err)));
                        self.settled_pending.store(true, Ordering::Release);
                    }
                    if guard.active_job.is_none() {
                        self.live_pending.store(false, Ordering::Release);
                    }
                }
            }
            true
        } else {
            let guard = self.slot.lock().unwrap_or_else(|p| p.into_inner());
            if guard.active_job.is_none() {
                self.live_pending.store(false, Ordering::Release);
            }
            false
        }
    }
}

fn release_pressed_pointer<S: 'static>(rt: &mut Runtime<S>, job: &mut LiveJob) {
    if job.pressed.take().is_some() {
        // Use Rune's built-in pointer cancel so neither a click (`on_press`) nor a mid-drag
        // drop commits when a gesture is cancelled or times out.
        rt.cancel_pointer();
    }
    job.steps.clear();
}

/// Advance one step of `job` against any live `rune::Runtime<S>` (headless test mode, where
/// no native OS popup menu presenter owns `rt.popup_menu()`).
pub fn advance_live_job<S: 'static>(
    rt: &mut Runtime<S>,
    job: &mut LiveJob,
) -> Result<Option<LiveOutcome>, String> {
    advance_live_job_with_mode(rt, job, true)
}

/// Advance one step of `job` against `rt`. When `allow_headless_popup` is `false` (all live
/// desktop compositor windows), an open `rt.popup_menu()` is refused instead of calling
/// `rt.resolve_popup`, preventing desynchronization with native OS or fallback popup presenters.
pub fn advance_live_job_with_mode<S: 'static>(
    rt: &mut Runtime<S>,
    job: &mut LiveJob,
    allow_headless_popup: bool,
) -> Result<Option<LiveOutcome>, String> {
    if job.is_cancelled() {
        release_pressed_pointer(rt, job);
        return Ok(Some(LiveOutcome::Done));
    }

    if !job.started {
        job.started = true;
        match &job.command {
            LiveCommand::ResolvePopup {
                wanted,
                dismiss_on_miss,
            } => {
                let Some(menu) = rt.popup_menu() else {
                    return Ok(Some(LiveOutcome::PopupResolved(None)));
                };
                if !allow_headless_popup {
                    return Err(
                        "Select cannot drive a host popup menu; use an in-window select listbox instead"
                            .to_owned(),
                    );
                }
                if wanted.len() > 1 {
                    if *dismiss_on_miss {
                        let _ = rt.resolve_popup(None);
                    }
                    return Err("Select does not support choosing multiple options".to_owned());
                }
                let target_label = wanted
                    .first()
                    .ok_or_else(|| "select requires values".to_owned())?;
                match find_popup_item(menu, target_label) {
                    PopupMatch::Found {
                        id,
                        title,
                        enabled: true,
                    } => {
                        rt.resolve_popup(Some(&id))
                            .map_err(|err| format!("Failed to select popup option: {err:?}"))?;
                        job.resolved_popup = Some(vec![title]);
                        job.steps.push_back(GestureStep::Settle);
                        return Ok(None);
                    }
                    PopupMatch::Found {
                        title,
                        enabled: false,
                        ..
                    } => {
                        if *dismiss_on_miss {
                            let _ = rt.resolve_popup(None);
                        }
                        return Err(format!(
                            "Option {} is disabled",
                            serde_json::Value::from(title)
                        ));
                    }
                    PopupMatch::Missing => {
                        let mut items = Vec::new();
                        collect_popup_items(menu, &mut items);
                        let message = missing_option_error(
                            target_label,
                            "menu",
                            items
                                .iter()
                                .map(|item| (item.title(), item.id(), !item.is_enabled())),
                        );
                        if *dismiss_on_miss {
                            let _ = rt.resolve_popup(None);
                        }
                        return Err(message);
                    }
                }
            }
            LiveCommand::Pointer(action) => {
                plan_pointer_steps(rt, action, &mut job.steps)?;
                if let LivePointerAction::Drag { to, .. } = action {
                    let elements = rt.elements();
                    let target = find_live_element(&elements, to).ok_or_else(|| {
                        format!("{} has no live drop target; inspect again", to.ref_id)
                    })?;
                    if !live_key_matches(&elements, target, to) {
                        return Err(format!(
                            "{} has no live drop target; inspect again",
                            to.ref_id
                        ));
                    }
                    // An anonymous path identifies a slot, not an element, across a view commit.
                    let anonymous = if to.key.is_none() || to.key_ambiguous {
                        let name = element_name(target).filter(|name| {
                            !name.is_empty()
                                && elements
                                    .iter()
                                    .filter(|el| {
                                        !el.exiting
                                            && el.key == to.key
                                            && el.role == target.role
                                            && element_name(el) == Some(*name)
                                    })
                                    .take(2)
                                    .count()
                                    == 1
                        });
                        Some((rt.stats.commits, name.map(str::to_owned)))
                    } else {
                        None
                    };
                    job.drop_target = Some(DropTarget {
                        path: target.path.clone(),
                        role: target.role,
                        anonymous,
                    });
                }
            }
            LiveCommand::Keys(keys) => {
                rt.update_if(|_, tx| {
                    for key in keys {
                        tx.send_key(key.clone());
                    }
                    false
                });
                job.steps.push_back(GestureStep::Settle);
                return Ok(None);
            }
            LiveCommand::Wheel {
                target,
                fallback_point,
                dx,
                dy,
            } => {
                let (x, y) = resolve_wheel_point(rt, target.as_ref(), *fallback_point)?;
                job.steps.push_back(GestureStep::Wheel {
                    x,
                    y,
                    dx: *dx,
                    dy: *dy,
                });
                job.steps.push_back(GestureStep::Settle);
            }
        }
    }

    let Some(step) = job.steps.pop_front() else {
        return Ok(Some(LiveOutcome::Done));
    };

    match step {
        GestureStep::Move { x, y } => {
            rt.pointer_move(x, y);
            if let Some((right_button, _, _)) = job.pressed {
                job.pressed = Some((right_button, x, y));
            }
        }
        GestureStep::PrimaryDown { x, y } => {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            job.pressed = Some((false, x, y));
        }
        GestureStep::PrimaryUp { x, y } => {
            rt.pointer_up(x, y);
            job.pressed = None;
        }
        GestureStep::SecondaryDown { x, y } => {
            rt.pointer_move(x, y);
            rt.secondary_down(x, y);
            job.pressed = Some((true, x, y));
        }
        GestureStep::SecondaryUp { x, y } => {
            rt.secondary_up(x, y);
            job.pressed = None;
        }
        GestureStep::AimAtDrop | GestureStep::Drop => {
            let LiveCommand::Pointer(LivePointerAction::Drag { to, .. }) = &job.command else {
                unreachable!("only a drag gesture plans a drop")
            };
            let point = job
                .drop_target
                .as_ref()
                .ok_or_else(|| format!("{} is no longer in the page; inspect again", to.ref_id))
                .and_then(|target| resolve_point(rt, to, "drop", Some(target)));
            let (x, y) = match point {
                Ok(point) => point,
                Err(error) => {
                    release_pressed_pointer(rt, job);
                    return Err(error);
                }
            };
            rt.pointer_move(x, y);
            if matches!(step, GestureStep::Drop) {
                rt.pointer_up(x, y);
                job.pressed = None;
            }
        }
        GestureStep::Wheel { x, y, dx, dy } => {
            rt.pointer_move(x, y);
            rt.wheel_began();
            rt.wheel_xy(x, y, dx, dy);
            rt.wheel_ended();
        }
        GestureStep::Settle => {
            // One full post-input frame has already stepped and painted before this step runs.
            return Ok(Some(match job.resolved_popup.take() {
                Some(selected) => LiveOutcome::PopupResolved(Some(selected)),
                None => LiveOutcome::Done,
            }));
        }
    }

    if job.steps.is_empty() {
        Ok(Some(LiveOutcome::Done))
    } else {
        Ok(None)
    }
}

fn plan_pointer_steps<S: 'static>(
    rt: &Runtime<S>,
    action: &LivePointerAction,
    steps: &mut VecDeque<GestureStep>,
) -> Result<(), String> {
    let source = match action {
        LivePointerAction::Click { target, .. } => Some(target),
        LivePointerAction::Drag { from, .. } => Some(from),
        LivePointerAction::Hover { .. } => None,
    };
    if source.is_some_and(|target| {
        matches!(
            target.key.as_deref(),
            Some("rune-caption-minimize" | "rune-caption-maximize" | "rune-caption-close")
        )
    }) {
        return Err("Automation cannot change window state through the native caption".into());
    }
    match action {
        LivePointerAction::Click {
            target,
            right_button,
        } => {
            if target.disabled {
                return Err(format!("{} is disabled", target.ref_id));
            }
            let (x, y) = resolve_visible_unoccluded_point(rt, target, "click")?;
            if *right_button {
                steps.push_back(GestureStep::SecondaryDown { x, y });
                steps.push_back(GestureStep::SecondaryUp { x, y });
            } else {
                steps.push_back(GestureStep::PrimaryDown { x, y });
                steps.push_back(GestureStep::PrimaryUp { x, y });
            }
            steps.push_back(GestureStep::Settle);
            Ok(())
        }
        LivePointerAction::Hover { target } => {
            let (x, y) = resolve_visible_unoccluded_point(rt, target, "hover")?;
            steps.push_back(GestureStep::Move { x, y });
            steps.push_back(GestureStep::Settle);
            Ok(())
        }
        LivePointerAction::Drag { from, to } => {
            if from.disabled {
                return Err(format!("{} is disabled", from.ref_id));
            }
            let (fx, fy) = resolve_visible_unoccluded_point(rt, from, "drag from")?;
            let (tx, ty) = resolve_visible_unoccluded_point(rt, to, "drag to")?;
            steps.push_back(GestureStep::PrimaryDown { x: fx, y: fy });
            for step in 1..DRAG_STEPS {
                let frac = step as f32 / DRAG_STEPS as f32;
                steps.push_back(GestureStep::Move {
                    x: fx + (tx - fx) * frac,
                    y: fy + (ty - fy) * frac,
                });
            }
            steps.push_back(GestureStep::AimAtDrop);
            steps.push_back(GestureStep::Drop);
            steps.push_back(GestureStep::Settle);
            Ok(())
        }
    }
}

fn resolve_wheel_point<S: 'static>(
    rt: &Runtime<S>,
    target: Option<&LiveTarget>,
    fallback_point: Option<[f32; 2]>,
) -> Result<(f32, f32), String> {
    if let Some(target) = target {
        return resolve_visible_unoccluded_point(rt, target, "scroll");
    }
    let (vw, vh) = rt.viewport;
    if vw <= 0.0 || vh <= 0.0 {
        return Err("CodeNomad window viewport has zero size".to_owned());
    }
    if let Some([x, y]) = fallback_point
        && x >= 0.0
        && x < vw
        && y >= 0.0
        && y < vh
    {
        return Ok((x, y));
    }
    Ok((vw * 0.5, vh * 0.5))
}

/// Resolve the visible centre of `target` in view points and verify it is neither clipped off
/// screen, hidden/inert, nor covered by another element or modal.
fn resolve_visible_unoccluded_point<S: 'static>(
    rt: &Runtime<S>,
    target: &LiveTarget,
    verb: &str,
) -> Result<(f32, f32), String> {
    resolve_point(rt, target, verb, None)
}

fn resolve_point<S: 'static>(
    rt: &Runtime<S>,
    target: &LiveTarget,
    verb: &str,
    drop_target: Option<&DropTarget>,
) -> Result<(f32, f32), String> {
    let elements = rt.elements();
    let matched = if let Some(drop_target) = drop_target {
        let matches = |element: &&ElementInfo| {
            !element.exiting
                && live_key_matches(&elements, element, target)
                && element.role == drop_target.role
        };
        let error = || format!("{} is no longer in the page; inspect again", target.ref_id);
        let mut candidates = elements.iter().filter(matches);
        let element = if drop_target.anonymous.is_some() {
            candidates.find(|element| element.path == drop_target.path)
        } else {
            candidates.next().filter(|_| candidates.next().is_none())
        }
        .ok_or_else(error)?;
        if let Some((commit, name)) = &drop_target.anonymous
            && *commit != rt.stats.commits
        {
            let name = name
                .as_deref()
                .filter(|name| !name.is_empty())
                .ok_or_else(error)?;
            let has_name = |element: &&ElementInfo| element_name(element) == Some(name);
            if !has_name(&element)
                || elements
                    .iter()
                    .filter(matches)
                    .filter(has_name)
                    .take(2)
                    .count()
                    != 1
            {
                return Err(error());
            }
        }
        Some(element)
    } else {
        find_live_element(&elements, target)
    };
    let (vw, vh) = rt.viewport;

    let (raw_rect, visible_rect, target_path) = if let Some(el) = matched {
        if el.exiting {
            return Err(format!(
                "{} is no longer in the page; inspect again",
                target.ref_id
            ));
        }
        if el.opacity <= 0.0 || el.layer_opacity <= 0.0 {
            return Err(format!("{} is not visible", target.ref_id));
        }
        if el.inert {
            return Err(format!(
                "{} is covered or inert; close any open dialog or overlay first, then inspect again",
                target.ref_id
            ));
        }
        (el.rect, el.visible, Some(el.path.as_str()))
    } else if status_header_key(target).is_none()
        && let Some(bounds) = target.bounds
    {
        (bounds, bounds, None)
    } else {
        return Err(format!("{} has no visible box to {verb}", target.ref_id));
    };

    if raw_rect[2] <= 0.0 || raw_rect[3] <= 0.0 {
        return Err(format!("{} has no visible box to {verb}", target.ref_id));
    }

    let x0 = visible_rect[0].max(0.0);
    let y0 = visible_rect[1].max(0.0);
    let x1 = (visible_rect[0] + visible_rect[2]).min(vw);
    let y1 = (visible_rect[1] + visible_rect[3]).min(vh);
    if x1 <= x0 || y1 <= y0 {
        return Err(format!(
            "{} is outside the visible viewport; scroll it into view first",
            target.ref_id
        ));
    }

    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;

    check_not_covered(rt, &elements, target, target_path, raw_rect, cx, cy)?;
    Ok((cx, cy))
}

fn check_not_covered<S: 'static>(
    rt: &Runtime<S>,
    elements: &[ElementInfo],
    target: &LiveTarget,
    target_path: Option<&str>,
    target_rect: [f32; 4],
    cx: f32,
    cy: f32,
) -> Result<(), String> {
    let interactive_hit = rt.element_at_with(cx, cy, Pick::new().interactive(true));
    if let Some(hit) = interactive_hit.as_ref() {
        let same_family = match target_path {
            Some(path) => paths_related(hit.path(), path),
            None => rects_nested(hit.rect(), target_rect),
        };
        if !same_family {
            let blocker = describe_picked(hit, elements);
            return Err(format!(
                "{} is covered by {blocker}; close or move it first, then inspect again",
                target.ref_id
            ));
        }
    }

    // Also catch opaque non-interactive overlays painted above the target (e.g. a filled cover
    // card or modal surface without a press handler), while ignoring transparent layout wrappers.
    if let Some(visual_hit) = rt.element_at(cx, cy) {
        let same_family = match target_path {
            Some(path) => paths_related(visual_hit.path(), path),
            None => rects_nested(visual_hit.rect(), target_rect),
        };
        if !same_family
            && let Some(vis_el) = elements.iter().find(|e| e.path == visual_hit.path())
            && is_opaque_cover(vis_el)
        {
            let blocker = describe_element(vis_el);
            return Err(format!(
                "{} is covered by {blocker}; close or move it first, then inspect again",
                target.ref_id
            ));
        }
    }

    // If an active modal sits elsewhere in the tree and blocked `interactive_hit` from reaching
    // our target, refuse instead of clicking behind a modal dialog/listbox.
    if interactive_hit.is_none() && has_blocking_modal(rt, target) {
        return Err(format!(
            "{} is covered by an active modal; close or move it first, then inspect again",
            target.ref_id
        ));
    }

    Ok(())
}

fn has_blocking_modal<S: 'static>(rt: &Runtime<S>, target: &LiveTarget) -> bool {
    if target.in_modal {
        return false;
    }
    fn tree_has_modal(node: &serde_json::Value) -> bool {
        if node
            .get("states")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s.as_str() == Some("modal")))
        {
            return true;
        }
        node.get("children")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|children| children.iter().any(tree_has_modal))
    }
    tree_has_modal(&rt.accessibility_json())
}

fn is_opaque_cover(el: &ElementInfo) -> bool {
    el.fill.a > 0.05 || el.text.is_some() || el.border_color.is_some_and(|c| c.a > 0.05)
}

fn paths_related(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('/'))
        || b.strip_prefix(a).is_some_and(|rest| rest.starts_with('/'))
}

fn rects_nested(a: [f32; 4], b: [f32; 4]) -> bool {
    rect_contains(a, b, RECT_TOLERANCE) || rect_contains(b, a, RECT_TOLERANCE)
}

fn rect_contains(outer: [f32; 4], inner: [f32; 4], tol: f32) -> bool {
    inner[0] >= outer[0] - tol
        && inner[1] >= outer[1] - tol
        && inner[0] + inner[2] <= outer[0] + outer[2] + tol
        && inner[1] + inner[3] <= outer[1] + outer[3] + tol
}

fn find_live_element<'a>(
    elements: &'a [ElementInfo],
    target: &LiveTarget,
) -> Option<&'a ElementInfo> {
    if status_header_key(target).is_some() {
        let mut matches = elements
            .iter()
            .filter(|el| !el.exiting && live_key_matches(elements, el, target));
        return matches.next().filter(|_| matches.next().is_none());
    }
    if let Some(ref key) = target.key
        && !target.key_ambiguous
        && let Some(found) = elements
            .iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(key.as_str()))
    {
        return Some(found);
    }

    let bounds = target.bounds?;
    let mut best: Option<(&ElementInfo, f32)> = None;
    for el in elements {
        if el.exiting {
            continue;
        }
        if let Some(ref key) = target.key
            && el.key.as_deref() != Some(key.as_str())
        {
            continue;
        }
        let delta = (el.rect[0] - bounds[0]).abs()
            + (el.rect[1] - bounds[1]).abs()
            + (el.rect[2] - bounds[2]).abs()
            + (el.rect[3] - bounds[3]).abs();
        if delta > RECT_TOLERANCE * 4.0 {
            continue;
        }
        let role_penalty = if el.role == target.role || target.role == "text" && el.text.is_some() {
            0.0
        } else {
            1.0
        };
        let score = delta + role_penalty;
        if best.is_none_or(|(_, best_score)| score < best_score) {
            best = Some((el, score));
        }
    }
    best.map(|(el, _)| el)
}

fn status_header_key(target: &LiveTarget) -> Option<&str> {
    target
        .key
        .as_deref()?
        .strip_prefix(STATUS_TRIGGER_ID_PREFIX)
}

fn live_key_matches(elements: &[ElementInfo], element: &ElementInfo, target: &LiveTarget) -> bool {
    if let Some(header) = status_header_key(target) {
        return element.key.as_deref() == Some("trigger")
            && element.path.rsplit_once('/').is_some_and(|(parent, _)| {
                elements
                    .iter()
                    .any(|el| !el.exiting && el.path == parent && el.key.as_deref() == Some(header))
            });
    }
    element.key == target.key
}

fn describe_picked(picked: &Picked, elements: &[ElementInfo]) -> String {
    if let Some(el) = elements.iter().find(|e| e.path == picked.path()) {
        return describe_element(el);
    }
    if let Some(key) = picked.key() {
        return format!("element {}", serde_json::Value::from(key));
    }
    "another element".to_owned()
}

fn describe_element(el: &ElementInfo) -> String {
    let role = if el.role.is_empty() {
        "element"
    } else {
        el.role
    };
    let name = el
        .label
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| el.text.as_deref().filter(|s| !s.trim().is_empty()))
        .or(el.key.as_deref());
    match name {
        Some(name) => format!("{role} {}", serde_json::Value::from(name)),
        None => role.to_owned(),
    }
}

fn normalize_label(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

enum PopupMatch {
    Found {
        id: String,
        title: String,
        enabled: bool,
    },
    Missing,
}

fn find_popup_item(menu: &PopupMenu, wanted: &str) -> PopupMatch {
    let mut items = Vec::new();
    collect_popup_items(menu, &mut items);
    if let Some(item) = items
        .iter()
        .find(|item| item.title() == wanted || item.id() == wanted)
    {
        return PopupMatch::Found {
            id: item.id().to_owned(),
            title: item.title().to_owned(),
            enabled: item.is_enabled(),
        };
    }
    let needle = normalize_label(wanted);
    if let Some(item) = items.iter().find(|item| {
        normalize_label(item.title()) == needle || normalize_label(item.id()) == needle
    }) {
        return PopupMatch::Found {
            id: item.id().to_owned(),
            title: item.title().to_owned(),
            enabled: item.is_enabled(),
        };
    }
    PopupMatch::Missing
}

fn collect_popup_items<'a>(menu: &'a PopupMenu, out: &mut Vec<&'a rune::PopupItem>) {
    for entry in menu.entries() {
        match entry {
            PopupEntry::Item(item) => out.push(item),
            PopupEntry::Submenu { menu, enabled, .. } if *enabled => {
                collect_popup_items(menu, out);
            }
            _ => {}
        }
    }
}

pub fn missing_option_error<'a>(
    wanted: &str,
    target: &str,
    options: impl IntoIterator<Item = (&'a str, &'a str, bool)>,
) -> String {
    const MAX_OPTIONS: usize = 12;
    const MAX_LABEL_CHARS: usize = 80;
    let quote = |raw: &str| {
        let mut chars = raw.char_indices();
        let bounded = match chars.nth(MAX_LABEL_CHARS - 1) {
            Some((end, _)) if chars.next().is_some() => format!("{}…", &raw[..end]),
            _ => raw.to_owned(),
        };
        serde_json::Value::from(bounded).to_string()
    };
    let mut options = options.into_iter().take(MAX_OPTIONS + 1);
    let mut available = options
        .by_ref()
        .take(MAX_OPTIONS)
        .map(|(label, value, disabled)| {
            let label = if label.is_empty() { value } else { label };
            let mut option = quote(label);
            if !value.is_empty() && value != label {
                option.push_str(&format!(" ({})", quote(value)));
            }
            if disabled {
                option.push_str(" [disabled]");
            }
            option
        })
        .collect::<Vec<_>>();
    if options.next().is_some() {
        available.push("…".to_owned());
    }
    format!(
        "No option matching {} in {target}. Available options: {}",
        quote(wanted),
        available.join(", ")
    )
}

/// Convert raw GPU offscreen pixels (`Rgba8Unorm*`, `Bgra8Unorm*`, `Rgba16Float`, `Rgb10a2Unorm`)
/// into tightly packed 8-bit sRGB RGBA bytes for PNG encoding.
pub fn pixels_to_rgba8(
    raw: &[u8],
    width: u32,
    height: u32,
    format_debug: &str,
) -> Result<Vec<u8>, String> {
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .filter(|&n| n > 0)
        .ok_or_else(|| "Screenshot dimensions are invalid".to_owned())?;

    if format_debug.starts_with("Rgba8") {
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected RGBA8 size".to_owned());
        }
        return Ok(raw[..expected].to_vec());
    }

    if format_debug.starts_with("Bgra8") {
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected BGRA8 size".to_owned());
        }
        let mut out = raw[..expected].to_vec();
        for px in out.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        return Ok(out);
    }

    if format_debug == "Rgba16Float" {
        let expected = pixel_count
            .checked_mul(8)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected Rgba16Float size".to_owned());
        }
        let mut out = Vec::with_capacity(pixel_count * 4);
        for px in raw[..expected].as_chunks::<8>().0 {
            let r = linear_to_srgb_u8(f16_to_f32(u16::from_le_bytes([px[0], px[1]])));
            let g = linear_to_srgb_u8(f16_to_f32(u16::from_le_bytes([px[2], px[3]])));
            let b = linear_to_srgb_u8(f16_to_f32(u16::from_le_bytes([px[4], px[5]])));
            let a = (f16_to_f32(u16::from_le_bytes([px[6], px[7]])).clamp(0.0, 1.0) * 255.0).round()
                as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
        return Ok(out);
    }

    if format_debug == "Rgb10a2Unorm" {
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| "Screenshot size overflow".to_owned())?;
        if raw.len() < expected {
            return Err("Screenshot buffer shorter than expected Rgb10a2Unorm size".to_owned());
        }
        let mut out = Vec::with_capacity(pixel_count * 4);
        for px in raw[..expected].as_chunks::<4>().0 {
            let word = u32::from_le_bytes(*px);
            let r = ((word & 0x3ff) * 255 / 1023) as u8;
            let g = (((word >> 10) & 0x3ff) * 255 / 1023) as u8;
            let b = (((word >> 20) & 0x3ff) * 255 / 1023) as u8;
            let a = (((word >> 30) & 0x3) * 85) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
        return Ok(out);
    }

    Err(format!(
        "Unsupported window surface format for screenshot: {format_debug}"
    ))
}

fn f16_to_f32(bits: u16) -> f32 {
    let sign = u32::from((bits >> 15) & 1) << 31;
    let exp = u32::from((bits >> 10) & 0x1f);
    let frac = u32::from(bits & 0x3ff);
    let f32_bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            let mut m = frac;
            let mut e: i32 = -14;
            while (m & 0x400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | (0xff << 23) | (frac << 13)
    } else {
        sign | ((exp + 112) << 23) | (frac << 13)
    };
    f32::from_bits(f32_bits)
}

fn linear_to_srgb_u8(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
}

struct PrivateShotDir {
    dir: PathBuf,
    file: PathBuf,
}

impl PrivateShotDir {
    fn create() -> Result<Self, String> {
        static SEQ: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..8 {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = root.join(format!("codenomad-rune-shot-{pid}-{nanos:x}-{seq}"));
            let builder = DirBuilder::new();
            #[cfg(unix)]
            let builder = {
                use std::os::unix::fs::DirBuilderExt;
                let mut builder = builder;
                builder.mode(0o700);
                builder
            };
            match builder.create(&dir) {
                Ok(()) => {
                    let file = dir.join("frame.png");
                    return Ok(Self { dir, file });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(format!(
                        "Failed to create private screenshot directory: {err}"
                    ));
                }
            }
        }
        Err("Failed to allocate unique private screenshot directory".to_owned())
    }
}

impl Drop for PrivateShotDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// Encode tightly packed RGBA8 pixels as a compressed PNG using Rune's built-in PNG encoder
/// inside a freshly created private directory (never following a pre-existing symlink), enforcing
/// the 5 MiB screenshot payload ceiling.
pub fn encode_png_bytes(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let private = PrivateShotDir::create()?;
    write_png(&private.file, width, height, rgba)
        .map_err(|err| format!("Failed to encode screenshot PNG: {err}"))?;
    let bytes = std::fs::read(&private.file)
        .map_err(|err| format!("Failed to read screenshot PNG: {err}"))?;
    if bytes.len() > SCREENSHOT_BYTES {
        return Err(format!("Screenshot exceeds {SCREENSHOT_BYTES} byte limit"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Color, Compositor, Cx, El, Env, el};

    #[test]
    fn a_drag_can_aim_past_the_unzoomed_edge_when_zoomed_out() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                cx.zoom(0.8);
                rune::row()
                    .child(el().key("source").size(30.0, 30.0).role("button"))
                    .child(el().w(180.0))
                    .child(el().key("destination").size(30.0, 30.0).role("button"))
            },
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let target = |key: &str| LiveTarget {
            ref_id: key.into(),
            role: "button".into(),
            key: Some(key.into()),
            key_ambiguous: false,
            disabled: false,
            bounds: None,
            in_modal: false,
        };
        let action = LivePointerAction::Drag {
            from: target("source"),
            to: target("destination"),
        };
        assert!(rt.find("destination").unwrap().0 > rt.window_viewport().0);
        assert!(plan_pointer_steps(&rt, &action, &mut VecDeque::new()).is_ok());
    }

    #[test]
    fn click_and_self_drag_cannot_activate_a_window_by_its_caption() {
        let rt = Runtime::new((), |_, _| el(), (200.0, 100.0), Env::new(true, 1.0));
        for key in [
            "rune-caption-minimize",
            "rune-caption-maximize",
            "rune-caption-close",
        ] {
            let target = LiveTarget {
                ref_id: "e1".into(),
                role: "button".into(),
                key: Some(key.into()),
                key_ambiguous: false,
                disabled: false,
                bounds: None,
                in_modal: false,
            };
            for action in [
                LivePointerAction::Click {
                    target: target.clone(),
                    right_button: false,
                },
                LivePointerAction::Drag {
                    from: target.clone(),
                    to: target.clone(),
                },
            ] {
                let mut steps = VecDeque::new();
                assert!(
                    plan_pointer_steps(&rt, &action, &mut steps)
                        .unwrap_err()
                        .contains("native caption")
                );
                assert!(steps.is_empty());
            }
        }
    }

    #[test]
    fn drag_follows_a_target_that_reflows_and_cancels_if_it_disappears() {
        #[derive(Default)]
        struct State {
            shift: f32,
            target_visible: bool,
            anonymous: bool,
            drop: Option<[f32; 2]>,
            cancelled: bool,
        }
        fn view(state: &State, _: &mut Cx<State>) -> El {
            let mut root = rune::col()
                .child(el().key("source").size(50.0, 25.0).role("button").on_drag(
                    |s: &mut State, drag, _| {
                        if drag.phase == rune::Phase::Up {
                            s.cancelled = drag.cancelled();
                            if !s.cancelled {
                                s.drop = Some(drag.window_point());
                            }
                        }
                    },
                ))
                .child(el().h(state.shift));
            if state.target_visible {
                let target = el().label("Destination").size(50.0, 25.0).role("button");
                root = root.child(if state.anonymous {
                    target
                } else {
                    target.key("target")
                });
            }
            root
        }
        let target = |key: &str| LiveTarget {
            ref_id: key.into(),
            role: "button".into(),
            key: Some(key.into()),
            key_ambiguous: false,
            disabled: false,
            bounds: None,
            in_modal: false,
        };
        for (remove, anonymous) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut rt = Runtime::new(
                State {
                    shift: 25.0,
                    target_visible: true,
                    anonymous,
                    ..State::default()
                },
                view,
                (400.0, 300.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            let (tx, rx) = mpsc::sync_channel(1);
            let channel = Arc::new(LiveChannel::new());
            let mut compositor =
                AutomationCompositor::new(channel.clone(), || false, |_| {}, || {});
            let mut to = target("target");
            let destination = |rt: &Runtime<State>| {
                let rect = rt
                    .elements()
                    .into_iter()
                    .find(|el| el.label.as_deref() == Some("Destination") && !el.exiting)
                    .unwrap()
                    .rect;
                rect
            };
            if anonymous {
                to.key = None;
                to.bounds = Some(destination(&rt));
            }
            channel
                .install_job(LiveJob::new(
                    LiveCommand::Pointer(LivePointerAction::Drag {
                        from: target("source"),
                        to,
                    }),
                    tx,
                ))
                .unwrap();
            let mut wake = |rt: &mut Runtime<State>| {
                compositor.offscreen_wake(rt, None).unwrap();
                compositor.offscreen_wake_finished(rt);
            };
            wake(&mut rt);
            if !anonymous || remove {
                rt.update(|state, tx| {
                    state.shift += 100.0;
                    state.target_visible = !remove;
                    tx.instant();
                });
            }
            while channel.has_live_work() {
                wake(&mut rt);
            }
            let result = rx.try_recv().unwrap();
            if remove {
                assert!(result.unwrap_err().contains("no longer in the page"));
                assert_eq!(rt.state.drop, None);
                assert!(rt.state.cancelled);
            } else {
                assert_eq!(result, Ok(LiveOutcome::Done));
                let [x, y, w, h] = destination(&rt);
                assert_eq!(rt.state.drop, Some([x + w / 2.0, y + h / 2.0]));
            }
        }
    }

    #[test]
    fn unknown_option_error_bounds_count_and_label_and_reports_disabled_options() {
        let long = "é".repeat(100);
        let message = missing_option_error(
            "Missing",
            "e2",
            [
                ("Name", "byName", false),
                ("Activity", "", true),
                (&long, "", false),
            ]
            .into_iter()
            .chain(std::iter::repeat(("Remaining", "id", false)).take(30)),
        );
        assert!(message.starts_with("No option matching \"Missing\" in e2. Available options: "));
        assert!(message.contains("\"Name\" (\"byName\"), \"Activity\" [disabled]"));
        assert!(message.contains(&format!("{}…", "é".repeat(79))));
        assert!(!message.contains(&long));
        assert_eq!(message.matches("\"Remaining\"").count(), 9);
        assert!(message.ends_with(", …"));
    }

    #[test]
    fn pixel_format_conversions_and_png_roundtrip_work() {
        let bgra = vec![0x10, 0x20, 0x30, 0xff, 0x40, 0x50, 0x60, 0x80];
        assert_eq!(
            pixels_to_rgba8(&bgra, 2, 1, "Bgra8UnormSrgb").unwrap(),
            vec![0x30, 0x20, 0x10, 0xff, 0x60, 0x50, 0x40, 0x80]
        );
        let rgba = vec![0xaa, 0xbb, 0xcc, 0xff];
        assert_eq!(
            pixels_to_rgba8(&rgba, 1, 1, "Rgba8UnormSrgb").unwrap(),
            rgba
        );
        let mut f16_buf = Vec::new();
        for bits in [0x3c00u16, 0x0000u16, 0x3800u16, 0x3c00u16] {
            f16_buf.extend_from_slice(&bits.to_le_bytes());
        }
        let converted = pixels_to_rgba8(&f16_buf, 1, 1, "Rgba16Float").unwrap();
        assert_eq!(converted[0], 255);
        assert_eq!(converted[1], 0);
        assert!(converted[2] > 180 && converted[2] < 195);
        assert_eq!(converted[3], 255);

        let word: u32 = 1023 | (512 << 10) | (3 << 30);
        assert_eq!(
            pixels_to_rgba8(&word.to_le_bytes(), 1, 1, "Rgb10a2Unorm").unwrap(),
            vec![255, 127, 0, 255]
        );
        assert!(pixels_to_rgba8(&[0; 16], 2, 2, "UnsupportedFormat").is_err());

        let png = encode_png_bytes(2, 2, &[0x11, 0x22, 0x33, 0xff].repeat(4)).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn live_channel_idle_flags_cancel_and_gpu_release_behave_safely() {
        let channel = LiveChannel::new();
        assert!(!channel.has_live_work());
        // Idle settle is a no-op fast path.
        channel.complete_frame_settled();

        // Installing a job activates flags; cancelling before it starts clears it immediately.
        let (tx, _rx) = mpsc::sync_channel(1);
        let job = LiveJob::new(
            LiveCommand::Wheel {
                target: None,
                fallback_point: None,
                dx: 0.0,
                dy: -10.0,
            },
            tx,
        );
        let cancel = channel.install_job(job).expect("install");
        assert!(channel.has_live_work());
        channel.cancel_job(&cancel);
        assert!(!channel.has_live_work());

        // GPU release fails any pending screenshot and resets flags.
        let (shot_tx, shot_rx) = mpsc::sync_channel(1);
        channel.install_screenshot(shot_tx).expect("install shot");
        assert!(channel.has_live_work());
        channel.on_gpu_released();
        assert!(!channel.has_live_work());
        assert!(shot_rx.try_recv().expect("error reply").is_err());

        // Abort wakes pending jobs cleanly.
        let (job_tx, job_rx) = mpsc::sync_channel(1);
        let job2 = LiveJob::new(
            LiveCommand::Wheel {
                target: None,
                fallback_point: None,
                dx: 0.0,
                dy: -10.0,
            },
            job_tx,
        );
        let _cancel2 = channel.install_job(job2).expect("install job2");
        channel.abort_all("window closed");
        assert!(!channel.has_live_work());
        assert_eq!(
            job_rx.try_recv().expect("abort reply"),
            Err("window closed".to_owned())
        );
    }

    #[test]
    fn cancelling_mid_click_releases_pressed_pointer_without_running_late_steps() {
        #[derive(Default)]
        struct ClickState {
            presses: usize,
        }
        fn view(_s: &ClickState, _cx: &mut Cx<ClickState>) -> El {
            el().key("btn")
                .size(100.0, 40.0)
                .role("button")
                .label("Action")
                .fill(Color {
                    r: 0.2,
                    g: 0.3,
                    b: 0.5,
                    a: 1.0,
                })
                .on_press(|s: &mut ClickState| s.presses += 1)
        }

        let mut rt = Runtime::new(
            ClickState::default(),
            view,
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let (tx, _rx) = mpsc::sync_channel(1);
        let mut job = LiveJob::new(
            LiveCommand::Pointer(LivePointerAction::Click {
                target: LiveTarget {
                    ref_id: "e1".into(),
                    role: "button".into(),
                    key: Some("btn".into()),
                    key_ambiguous: false,
                    disabled: false,
                    bounds: Some([0.0, 0.0, 100.0, 40.0]),
                    in_modal: false,
                },
                right_button: false,
            }),
            tx,
        );
        let cancel = job.cancel_token();

        // Step 1 sends PrimaryDown and records pressed state.
        assert_eq!(advance_live_job(&mut rt, &mut job).unwrap(), None);
        assert!(job.pressed.is_some());
        rt.frame(1.0 / 60.0);

        // Cancel before PrimaryUp: job releases pointer off-target without firing `on_press`.
        cancel.store(true, Ordering::Release);
        assert_eq!(
            advance_live_job(&mut rt, &mut job).unwrap(),
            Some(LiveOutcome::Done)
        );
        rt.frame(1.0 / 60.0);
        assert!(job.pressed.is_none());
        assert!(job.steps.is_empty());
        assert_eq!(
            rt.state.presses, 0,
            "cancelled mid-click must never fire on_press"
        );
    }

    #[test]
    fn cancelling_mid_drag_uses_cancel_pointer_and_live_mode_refuses_host_popup_menus() {
        use rune::{Drag, Phase, PopupItem, PopupMenu, Tx};

        #[derive(Default)]
        struct DragPopupState {
            drag_cancelled: bool,
            popup_picked: bool,
        }
        fn view(_s: &DragPopupState, _cx: &mut Cx<DragPopupState>) -> El {
            rune::row()
                .child(
                    el().key("drag")
                        .size(100.0, 40.0)
                        .role("button")
                        .label("Draggable")
                        .fill(Color {
                            r: 0.2,
                            g: 0.3,
                            b: 0.5,
                            a: 1.0,
                        })
                        .on_drag(|s: &mut DragPopupState, d: &mut Drag, _| {
                            if d.phase == Phase::Up && d.cancelled() {
                                s.drag_cancelled = true;
                            }
                        })
                        .on_press_tx(|_s: &mut DragPopupState, tx: &mut Tx| {
                            let menu = PopupMenu::new().item(PopupItem::new("a", "Alpha"));
                            tx.popup_menu(menu, "drag", |st: &mut DragPopupState, _, _| {
                                st.popup_picked = true;
                            });
                        }),
                )
                .child(el().key("drop").size(80.0, 40.0).role("region"))
        }

        let mut rt = Runtime::new(
            DragPopupState::default(),
            view,
            (300.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let from = LiveTarget {
            ref_id: "e1".into(),
            role: "button".into(),
            key: Some("drag".into()),
            key_ambiguous: false,
            disabled: false,
            bounds: Some([0.0, 0.0, 100.0, 40.0]),
            in_modal: false,
        };
        let to = LiveTarget {
            ref_id: "e2".into(),
            role: "region".into(),
            key: Some("drop".into()),
            key_ambiguous: false,
            disabled: false,
            bounds: Some([150.0, 0.0, 80.0, 40.0]),
            in_modal: false,
        };
        let (tx, _rx) = mpsc::sync_channel(1);
        let mut drag_job = LiveJob::new(
            LiveCommand::Pointer(LivePointerAction::Drag { from, to }),
            tx,
        );
        let cancel = drag_job.cancel_token();
        // Down + first Move enter an active drag.
        assert_eq!(advance_live_job(&mut rt, &mut drag_job).unwrap(), None);
        rt.frame(1.0 / 60.0);
        assert_eq!(advance_live_job(&mut rt, &mut drag_job).unwrap(), None);
        rt.frame(1.0 / 60.0);
        // Cancel mid-drag: `cancel_pointer()` emits cancelled Phase::Up without dropping offscreen.
        cancel.store(true, Ordering::Release);
        assert_eq!(
            advance_live_job(&mut rt, &mut drag_job).unwrap(),
            Some(LiveOutcome::Done)
        );
        rt.frame(1.0 / 60.0);
        assert!(rt.state.drag_cancelled);
        assert!(!rt.pressing());

        // Open a host popup menu and verify live mode (`allow_headless_popup = false`) refuses
        // without calling `rt.resolve_popup` or disturbing the popup queue.
        rt.pointer_move(20.0, 20.0);
        rt.pointer_down(20.0, 20.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(20.0, 20.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.popup_menu().is_some());

        let (ptx, _prx) = mpsc::sync_channel(1);
        let mut popup_job = LiveJob::new(
            LiveCommand::ResolvePopup {
                wanted: vec!["Alpha".into()],
                dismiss_on_miss: true,
            },
            ptx,
        );
        let err = advance_live_job_with_mode(&mut rt, &mut popup_job, false).unwrap_err();
        assert!(err.contains("host popup menu"));
        assert!(
            rt.popup_menu().is_some(),
            "live refusal must not call resolve_popup or disturb the native popup queue"
        );
        assert!(!rt.state.popup_picked);
    }
}
