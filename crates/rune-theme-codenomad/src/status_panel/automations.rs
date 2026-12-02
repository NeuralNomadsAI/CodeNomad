use super::{PAUSE, PLAY, TRASH_2, compact_ghost_button, overlays};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{El, TextStyle, Tx, col, row, text};
use std::rc::Rc;

/// Automations badge tone matching Solid `.session-automation-badge`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationBadgeTone {
    Active,
    Paused,
    Done,
    Failed,
}

impl AutomationBadgeTone {
    pub(super) fn colors(self) -> (&'static str, &'static str) {
        match self {
            Self::Active => ("badge-neutral-bg", "badge-neutral-text"),
            Self::Failed => ("status-error-bg", "status-error-fg"),
            Self::Paused => ("status-starting-bg", "status-starting-fg"),
            Self::Done => ("status-ready-bg", "status-ready-fg"),
        }
    }
}

/// Container block above the Status sections (matching `status-automations.css`).
pub fn automations_block(label: &str, children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .key("status-automations-block")
        .full_width()
        .role("group")
        .label(label)
        .fill(t.color("surface-canvas"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .children(children)
}

/// Single automation row with status badge, title, schedule/run count, pause/resume, delete.
#[allow(clippy::too_many_arguments)]
pub fn automation_row<S: 'static>(
    id: &str,
    status_label: &str,
    tone: AutomationBadgeTone,
    name: &str,
    meta: &str,
    tooltip: &str,
    show_divider: bool,
    busy: bool,
    on_detail: impl Fn(&mut S, &mut Tx) + 'static,
    pause_action: Option<(bool, &str, Box<dyn Fn(&mut S, &mut Tx)>)>,
    delete_label: &str,
    on_delete: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (badge_bg, badge_fg) = tone.colors();
    let badge_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    let badge = row()
        .key(format!("automation-badge-{id}"))
        .center()
        .px(t.space(Space::Xs).px() + 2.0)
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color(badge_bg))
        .child(text(status_label).font(badge_font).color(t.color(badge_fg)));

    let detail_action = Rc::new(on_detail);
    let detail_press = detail_action.clone();
    let summary_label = if meta.is_empty() {
        format!("{status_label} · {name}")
    } else {
        format!("{status_label} · {name} · {meta}")
    };
    let summary_min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        24.0
    };
    let summary_key = format!("automation-summary-{id}");
    let summary_btn = row()
        .key(&summary_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(summary_min_h)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("button")
        .label(&summary_label)
        .description(tooltip)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .on_press_tx(move |s, tx| detail_press(s, tx))
        .child(badge)
        .child(
            text(name)
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children((!meta.is_empty()).then(|| {
            text(meta)
                .key(format!("automation-meta-{id}"))
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
        }));
    let (heading, details) = tooltip.split_once('\n').unwrap_or((tooltip, ""));
    let summary_btn = overlays::row_hint(
        &summary_key,
        summary_btn,
        heading,
        details,
        detail_action,
        overlays::HintKind::Summary,
    );

    let mut line = row()
        .key(format!("automation-row-{id}"))
        .full_width()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .child(summary_btn);

    if let Some((paused, toggle_label, on_toggle)) = pause_action {
        let glyph = if paused { &PLAY } else { &PAUSE };
        let on_toggle = Rc::new(on_toggle);
        line = line.child(
            compact_ghost_button(glyph, toggle_label, busy, move |s, tx| on_toggle(s, tx))
                .key(format!("automation-toggle-{id}")),
        );
    }

    line = line.child(
        compact_ghost_button(&TRASH_2, delete_label, busy, on_delete)
            .key(format!("automation-delete-{id}")),
    );

    if show_divider {
        line = line
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    line
}

/// Collapsible completed-automations toggle row matching `.session-automations-done-toggle`.
pub fn automations_done_toggle<S: 'static>(
    label: &str,
    expanded: bool,
    show_divider: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let chev = crate::disclosure::chevron_rtl(expanded, 12.0).color(t.color("text-muted"));
    let action = Rc::new(press);
    let on_press = action.clone();
    let toggle_min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        26.0
    };
    let mut btn = row()
        .key("status-automations-done-toggle")
        .full_width()
        .min_h(toggle_min_h)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
        .hover(t.color("surface-hover-overlay"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(chev)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if show_divider {
        btn = btn
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    btn
}
