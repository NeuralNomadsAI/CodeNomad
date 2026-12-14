use crate::{
    chip::{Chip, ChipTone},
    layout,
    shell::icons,
    status_dot::StatusDot,
    tokens,
};
use rune::{Color, El, TextStyle, Tx};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionBadgeKind {
    Working,
    Compacting,
    Idle,
    Interrupted,
    Permission,
    Retrying,
}

impl SessionBadgeKind {
    pub(crate) fn colors(self, t: &crate::Tokens) -> (Color, Color) {
        match self {
            Self::Working => (
                t.color("session-status-working-fg"),
                t.color("session-status-working-bg"),
            ),
            Self::Compacting => (
                t.color("session-status-compacting-fg"),
                t.color("session-status-compacting-bg"),
            ),
            Self::Idle => (
                t.color("session-status-idle-fg"),
                t.color("session-status-idle-bg"),
            ),
            Self::Interrupted => {
                let fg = t.color("status-warning");
                (fg, fg.alpha(0.12))
            }
            Self::Permission => (
                t.color("session-status-permission-fg"),
                t.color("session-status-permission-bg"),
            ),
            Self::Retrying => (t.color("status-error"), t.color("status-error-bg")),
        }
    }
}

pub type ClearAction<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

/// Styled uppercase pill badge matching Solid `.status-indicator.session-status.session-status-list`.
pub fn session_status_pill<S: 'static>(
    key: &str,
    kind: SessionBadgeKind,
    label: &str,
    tooltip: Option<&str>,
    clear_aria: Option<&str>,
    on_clear: Option<ClearAction<S>>,
) -> El {
    let t = tokens(layout::dark());
    let (fg, bg) = kind.colors(t);
    let font_size = (t.number("font-size-xs").px() * 0.87).max(10.0);
    let font = TextStyle::new(font_size, t.number("font-weight-medium").px()).lh(font_size);
    let mut chip = Chip::new(label)
        .key(key)
        .tone(ChipTone::Custom {
            bg,
            fg,
            border: Some(fg.alpha(0.28)),
        })
        .min_height(19.0)
        .border_layout()
        .uppercase()
        .font(font);
    chip = if kind == SessionBadgeKind::Permission {
        chip.leading_icon(&icons::SHIELD_ALERT, 12.0)
    } else {
        chip.leading(StatusDot::color(fg).compact().build())
    };
    if let Some(tip) = tooltip {
        chip = chip.help(tip);
    }
    if let Some(clear) = on_clear {
        chip.build_button(
            clear_aria.unwrap_or(label),
            false,
            Some(fg.alpha(0.22)),
            true,
            move |s, tx| clear(s, tx),
        )
    } else {
        chip.live_status().a11y_label(label).build()
    }
}

/// Dim a clearable session status pill while a pointer sweep previews clearing it.
pub fn dim_session_status_pill(pill: El) -> El {
    pill.opacity(0.35)
}

/// Styled uppercase pill badge matching Solid `.status-indicator.session-status-list` for archived sessions.
pub fn session_archived_pill(key: &str, label: &str, selected: bool) -> El {
    let t = tokens(layout::dark());
    let fg = t.color(if selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let font_size = (t.number("font-size-xs").px() * 0.87).max(10.0);
    let font = TextStyle::new(font_size, t.number("font-weight-medium").px()).lh(font_size);
    Chip::new(label)
        .key(key)
        .tone(ChipTone::Custom {
            bg: fg.alpha(0.08),
            fg,
            border: Some(fg.alpha(0.28)),
        })
        .min_height(19.0)
        .border_layout()
        .uppercase()
        .font(font)
        .leading_icon(&icons::ARCHIVE, 12.0)
        .help(label)
        .live_status()
        .a11y_label(label)
        .build()
}
