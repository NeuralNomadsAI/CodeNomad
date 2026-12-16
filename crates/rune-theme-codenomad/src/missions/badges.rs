use super::{CHECK, TASK_STATUS_ICON_SIZE};
use crate::{
    chip::{Chip, ChipTone},
    feedback::{Feedback, FeedbackTone},
    layout::dark,
    tokens,
};
use rune::{El, Icon, Tx, icon};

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

impl StatusTone {
    fn chip_tone(self, is_dark: bool) -> ChipTone {
        let t = tokens(is_dark);
        match self {
            Self::Running => ChipTone::Working,
            Self::Prepared => ChipTone::Neutral,
            Self::Paused => ChipTone::Custom {
                bg: t.color("status-starting-bg"),
                fg: t.color("status-warning"),
                border: None,
            },
            Self::Completed => ChipTone::Success,
            Self::Failed => ChipTone::Danger,
            Self::Blocked => ChipTone::Permission,
            Self::Stopped => ChipTone::Stopped,
            Self::Neutral => ChipTone::Metadata,
            Self::Idle => ChipTone::Custom {
                bg: t.color("badge-neutral-bg"),
                fg: t.color("text-muted"),
                border: None,
            },
        }
    }
}

/// Semantic pill status badge (`--chip-radius`, `role="status"`).
pub fn status_badge(label: &str, tone: StatusTone) -> El {
    let is_dark = dark();
    Chip::new(label)
        .tone(tone.chip_tone(is_dark))
        .truncate()
        .live_status()
        .build_for(is_dark)
}

pub fn status_icon(glyph: &'static Icon, tone: StatusTone) -> El {
    let is_dark = dark();
    let (_, fg, _) = tone.chip_tone(is_dark).resolve(tokens(is_dark), is_dark);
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
