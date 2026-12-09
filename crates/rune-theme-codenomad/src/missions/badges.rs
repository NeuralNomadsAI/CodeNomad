use super::{CHECK, TASK_STATUS_ICON_SIZE};
use crate::{
    chip::{Chip, ChipTone},
    feedback::{Feedback, FeedbackTone},
    layout::dark,
    tokens,
};
use rune::{Color, El, Icon, Tx, icon};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatusTone {
    Running,
    Prepared,
    Paused,
    Completed,
    Failed,
    Blocked,
    Stopped,
    Neutral,
    Idle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionTone {
    Primary,
    Neutral,
    Danger,
    Ghost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalloutTone {
    Info,
    Warning,
    Danger,
}

pub(super) fn status_colors(tone: StatusTone, is_dark: bool) -> (Color, Color) {
    let t = tokens(is_dark);
    match tone {
        StatusTone::Running => (
            t.color("session-status-working-bg"),
            t.color("session-status-working-fg"),
        ),
        StatusTone::Prepared => (t.color("badge-neutral-bg"), t.color("accent-primary")),
        StatusTone::Paused => (t.color("status-starting-bg"), t.color("status-warning")),
        StatusTone::Completed => (t.color("status-ready-bg"), t.color("status-ready-fg")),
        StatusTone::Failed => (t.color("status-error-bg"), t.color("status-error-fg")),
        StatusTone::Blocked => (
            t.color("session-status-permission-bg"),
            t.color("session-status-permission-fg"),
        ),
        StatusTone::Stopped => (t.color("status-stopped-bg"), t.color("status-stopped-fg")),
        StatusTone::Neutral => (t.color("badge-neutral-bg"), t.color("text-secondary")),
        StatusTone::Idle => (t.color("badge-neutral-bg"), t.color("text-muted")),
    }
}

/// Semantic pill status badge (`--chip-radius`, `role="status"`).
pub fn status_badge(label: &str, tone: StatusTone) -> El {
    let is_dark = dark();
    let (bg, fg) = status_colors(tone, is_dark);
    Chip::new(label)
        .tone(ChipTone::Custom {
            bg,
            fg,
            border: None,
        })
        .truncate()
        .live_status()
        .build_for(is_dark)
}

/// Neutral pill chip for roles, templates, and counters (non-live metadata).
pub fn chip(label: &str) -> El {
    Chip::new(label).tone(ChipTone::Metadata).truncate().build()
}

pub fn status_icon(glyph: &'static Icon, tone: StatusTone) -> El {
    let (_, fg) = status_colors(tone, dark());
    icon(glyph, TASK_STATUS_ICON_SIZE).color(fg).a11y_hidden()
}

pub fn unseen_task_mark<S: 'static>(
    key: String,
    label: &str,
    acknowledge: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    crate::icon_button::IconButton::action(&CHECK, label)
        .key(key)
        .size(TASK_STATUS_ICON_SIZE)
        .icon_size(TASK_STATUS_ICON_SIZE)
        .rest_ink(t.color("session-status-idle-fg"))
        .activate_on_space(false)
        .on_press_tx(acknowledge)
        .build()
        .cursor(rune::Cursor::Pointer)
}

/// Semantic status/warning/error callout banner matching `.mission-control-stale`.
pub fn callout(message: &str, tone: CalloutTone, role: &'static str) -> El {
    let feedback_tone = match tone {
        CalloutTone::Info => FeedbackTone::Info,
        CalloutTone::Warning => FeedbackTone::Warning,
        CalloutTone::Danger => FeedbackTone::Error,
    };
    Feedback::callout(feedback_tone, message).role(role).build()
}
