use super::{PAUSE, PLAY, TRASH_2, compact_ghost_button, compact_ghost_danger_button, overlays};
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

/// Compact rounded status pill shared by automations rows and collapsed Goal/Automations headers.
pub fn status_badge_pill(status_label: &str, tone: AutomationBadgeTone) -> El {
    let t = tokens(layout::dark());
    let (badge_bg, badge_fg) = tone.colors();
    let badge_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    crate::chip::Chip::new(status_label)
        .tone(crate::chip::ChipTone::Custom {
            bg: t.color(badge_bg),
            fg: t.color(badge_fg),
            border: None,
        })
        .padding(t.space(Space::Xs).px() + 2.0, 2.0)
        .font(badge_font)
        .build()
}

/// Container block inside the Automations Status section (uses `--surface-secondary`, never black canvas).
pub fn automations_block(label: &str, children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .key("status-automations-block")
        .full_width()
        .role("group")
        .label(label)
        .fill(t.color("surface-secondary"))
        .children(children)
}

/// Single automation row with status badge, title, schedule/run count, optional run now, pause/resume, delete.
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
    run_action: Option<(&str, Box<dyn Fn(&mut S, &mut Tx)>)>,
    pause_action: Option<(bool, &str, Box<dyn Fn(&mut S, &mut Tx)>)>,
    delete_label: &str,
    on_delete: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let badge = status_badge_pill(status_label, tone).key(format!("automation-badge-{id}"));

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
    // Reserve room for the badge and title before fitting the schedule and action strip.
    let summary_btn = row()
        .key(&summary_key)
        .grow(1.0)
        .shrink()
        .min_w(160.0)
        .min_h(summary_min_h)
        .flex_wrap()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("button")
        .label(&summary_label)
        .description(tooltip)
        .focusable(true)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
        .hover(t.color("message-part-hover"))
        .on_press(move |s: &mut S, tx: &mut rune::Tx| detail_press(s, tx))
        .child(badge)
        .child(
            text(name)
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(48.0),
        )
        .children((!meta.is_empty()).then(|| {
            text(meta)
                .key(format!("automation-meta-{id}"))
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0)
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

    let gap = t.space(Space::Xs).px();
    let mut actions = row().items_center().gap(gap);

    if let Some((run_label, on_run)) = run_action {
        let on_run = Rc::new(on_run);
        actions = actions.child(
            compact_ghost_button(&PLAY, run_label, busy, move |s, tx| on_run(s, tx))
                .key(format!("automation-run-{id}")),
        );
    }

    if let Some((paused, toggle_label, on_toggle)) = pause_action {
        let glyph = if paused { &PLAY } else { &PAUSE };
        let on_toggle = Rc::new(on_toggle);
        actions = actions.child(
            compact_ghost_button(glyph, toggle_label, busy, move |s, tx| on_toggle(s, tx))
                .key(format!("automation-toggle-{id}")),
        );
    }

    actions = actions.child(
        compact_ghost_danger_button(&TRASH_2, delete_label, busy, on_delete)
            .key(format!("automation-delete-{id}")),
    );

    let mut line = row()
        .key(format!("automation-row-{id}"))
        .full_width()
        .flex_wrap()
        .justify_end()
        .items_center()
        .gap(gap)
        .py(gap)
        .child(summary_btn)
        .child(actions);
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
    automations_done_toggle_with_clear(label, expanded, show_divider, press, None)
}

/// Collapsible completed-automations toggle row with an optional trailing trash button
/// to delete all finished automations at once.
pub fn automations_done_toggle_with_clear<S: 'static>(
    label: &str,
    expanded: bool,
    show_divider: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
    clear_done: Option<(&str, bool, Box<dyn Fn(&mut S, &mut Tx)>)>,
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
    let toggle_btn = row()
        .key("status-automations-done-toggle")
        .grow(1.0)
        .min_w(0.0)
        .min_h(toggle_min_h)
        .items_center()
        .gap(t.space(Space::Xs).px())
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
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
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
    let mut bar = row()
        .key("status-automations-done-row")
        .full_width()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(toggle_btn);
    if let Some((clear_label, busy, on_clear)) = clear_done {
        let on_clear = Rc::new(on_clear);
        bar = bar.child(
            compact_ghost_danger_button(&TRASH_2, clear_label, busy, move |s, tx| on_clear(s, tx))
                .key("status-automations-clear-done"),
        );
    }
    if show_divider {
        bar = bar
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    bar
}
