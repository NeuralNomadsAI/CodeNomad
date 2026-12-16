//! Live Rune automation: drive the owning window's runtime on app wakes, independently of
//! platform redraw and presentation.
mod channel;
mod gesture;
mod hit_test;
mod offscreen;
mod popup;
mod screenshot;
#[cfg(test)]
mod tests;

pub use channel::LiveChannel;
use channel::{ArmedReadback, PendingScreenshotRequest};
pub use gesture::{advance_live_job, advance_live_job_with_mode};
pub use hit_test::canonical_role;
pub use offscreen::AutomationCompositor;
pub use popup::missing_option_error;
pub use screenshot::{encode_png_bytes, pixels_to_rgba8};

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

pub const SCREENSHOT_BYTES: usize = 5 * 1024 * 1024;
pub const STATUS_TRIGGER_ID_PREFIX: &str = "status-trigger:";

/// Register a callback executed by Rune right before a normal fast exit ends the process.
pub fn register_fast_exit(last: fn()) {
    rune::fast_exit(last);
}

#[derive(Clone, Debug)]
pub struct LiveTarget {
    pub ref_id: String,
    pub role: String,
    pub key: Option<String>,
    /// Full accessible name (even when empty) for anonymous or repeated keys.
    pub slot_name: Option<String>,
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
