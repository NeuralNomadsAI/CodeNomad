use super::{
    GestureStep, LiveJob, LiveOutcome,
    gesture::{advance_live_job_with_mode, release_pressed_pointer},
    screenshot::{encode_png_bytes, pixels_to_rgba8},
};
use rune::Runtime;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub(super) struct PendingScreenshotRequest {
    reply: mpsc::SyncSender<Result<Vec<u8>, String>>,
    permit: ScreenshotPermit,
}

impl PendingScreenshotRequest {
    pub(super) fn fail(self, message: String) {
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

pub(super) struct ArmedReadback {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format_debug: String,
    pub(super) read_pixels: Box<dyn FnOnce() -> Vec<u8> + Send>,
    pub(super) request: PendingScreenshotRequest,
}

impl ArmedReadback {
    pub(super) fn complete(self) {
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
pub(super) struct LiveSlot {
    active_job: Option<LiveJob>,
    completed_jobs: VecDeque<(LiveJob, Result<LiveOutcome, String>)>,
    pub(super) screenshot_request: Option<PendingScreenshotRequest>,
}

/// Thread-safe channel connecting the automation bridge to `AutomationCompositor` on the main
/// Rune window thread.
#[derive(Default)]
pub struct LiveChannel {
    pub(super) slot: Mutex<LiveSlot>,
    pub(super) live_pending: AtomicBool,
    pub(super) screenshot_pending: AtomicBool,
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
    pub(super) fn complete_frame_settled(&self) {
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

    pub(super) fn advance_pending_job<S: 'static>(&self, rt: &mut Runtime<S>) -> bool {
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
                rt.frame(0.0);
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
            // A close handler can unregister this window during frame(), while the
            // current job is outside the slot. There is no next frame to settle it.
            if !self.live_pending.load(Ordering::Acquire) {
                let reply = match result {
                    Ok(Some(outcome)) => Ok(outcome),
                    Ok(None) if matches!(job.steps.front(), Some(GestureStep::Settle)) => {
                        Ok(LiveOutcome::Done)
                    }
                    Ok(None) => Err("Window closed during automation gesture".into()),
                    Err(error) => Err(error),
                };
                job.finish(reply);
                return true;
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
