use crate::{
    Length, Space,
    layout::{self, enter_action},
    shell::icons,
    tokens,
};
use rune::{Color, El, TextStyle, Tx, row, text};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowActionTone {
    Default,
    Toggle(bool),
    Danger,
}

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
    let leading = if kind == SessionBadgeKind::Permission {
        rune::icon(&icons::SHIELD_ALERT, 12.0)
            .color(fg)
            .a11y_hidden()
    } else {
        rune::el().size(6.0, 6.0).radius(3.0).fill(fg).a11y_hidden()
    };
    let mut pill = row()
        .key(key)
        .center_y()
        .min_h(19.0)
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(bg)
        .border(1.0, fg.alpha(0.28))
        .border_layout()
        .child(leading)
        .child(text(label.to_uppercase()).font(font).color(fg));
    if let Some(tip) = tooltip {
        pill = pill.help(tip);
    }
    if let Some(clear) = on_clear {
        let press = clear.clone();
        let enter = Rc::new(move |s: &mut S, tx: &mut Tx| clear(s, tx));
        pill = pill
            .role("button")
            .focusable(true)
            .label(clear_aria.unwrap_or(label))
            .hover(fg.alpha(0.22))
            .focus_ring(
                t.metric("windowIconFocus", "outlineWidth").px(),
                -1.0,
                t.color("accent-primary"),
            )
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(enter_action(enter));
    } else {
        pill = pill.role("status").label(label);
    }
    pill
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
    row()
        .key(key)
        .role("status")
        .label(label)
        .help(label)
        .center_y()
        .min_h(19.0)
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(fg.alpha(0.08))
        .border(1.0, fg.alpha(0.28))
        .border_layout()
        .child(rune::icon(&icons::ARCHIVE, 12.0).color(fg).a11y_hidden())
        .child(text(label.to_uppercase()).font(font).color(fg))
}
