use super::{CHECK, TASK_STATUS_ICON_SIZE};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Color, El, Icon, TextStyle, Tx, icon, row, text};
use std::rc::Rc;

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
    let t = tokens(is_dark);
    let (bg, fg) = status_colors(tone, is_dark);
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-medium").px();
    row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(bg)
        .role("status")
        .child(
            text(label)
                .font(TextStyle::new(size, weight))
                .color(fg)
                .truncate(),
        )
}

/// Neutral pill chip for roles, templates, and counters (non-live metadata).
pub fn chip(label: &str) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-medium").px();
    row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("badge-neutral-bg"))
        .child(
            text(label)
                .font(TextStyle::new(size, weight))
                .color(t.color("text-secondary"))
                .truncate(),
        )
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
    let action = Rc::new(acknowledge);
    let press = action.clone();
    row()
        .key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .cursor(rune::Cursor::Pointer)
        .focus_ring(1.0, 1.0, t.color("focus-ring-color"))
        .hover(crate::kit(dark()).c.hover)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            icon(&CHECK, TASK_STATUS_ICON_SIZE)
                .color(t.color("session-status-idle-fg"))
                // Under its own hover fill, which can stack on the row's, at full strength.
                .group_color(t.color("text-primary"))
                .a11y_hidden(),
        )
}

/// Semantic status/warning/error callout banner matching `.mission-control-stale`.
pub fn callout(message: &str, tone: CalloutTone, role: &'static str) -> El {
    let t = tokens(dark());
    let (bg, border, fg) = match tone {
        CalloutTone::Info => (
            t.color("surface-inset"),
            t.color("border-muted"),
            t.color("text-secondary"),
        ),
        CalloutTone::Warning => (
            t.color("status-starting-bg"),
            t.color("status-warning"),
            t.color("status-warning"),
        ),
        CalloutTone::Danger => (
            t.color("status-error-bg"),
            t.color("border-critical"),
            t.color("status-error-fg"),
        ),
    };
    row()
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .fill(bg)
        .border(1.0, border)
        .role(role)
        .child(
            text(message)
                .text_role(TextRole::Small)
                .color(fg)
                .wrap_anywhere()
                .remaining()
                .min_w(0.0),
        )
}
