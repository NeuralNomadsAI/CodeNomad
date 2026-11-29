//! Theme primitives for the Missions right panel, detail header, briefing card, task rows, and reader.
#[path = "missions_editor.rs"]
mod editor;
#[path = "missions_graph.rs"]
mod graph;
#[path = "missions_icons.rs"]
mod icons;

pub use crate::file_row_actions::icons::TRASH;
pub use crate::git_panel::PLUS;
pub use crate::shell::icons::{CONVERSATION, PENCIL};
pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
pub use editor::{
    compare_verdict_card, delete_confirm_card, editor_body, editor_card, editor_field_label,
    hinted_textarea, playbook_chip, playbook_role_row, playbook_section,
};
pub use graph::{
    FIRST_LANE, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, ROW_ANCHOR_Y, RailLane, RailVertical,
    RowRail, STUB_LANE, STUB_LEN, mirror_x, task_rail_gutter,
};
pub use icons::{
    ALERT_CIRCLE, ALERT_TRIANGLE, BOOK_OPEN, CHECK, CHECK_CIRCLE, CIRCLE, CIRCLE_DOT, CIRCLE_SLASH,
    CLOCK, COMPASS, FILE_TEXT, FLAG, HOURGLASS, LINK_2, LOCK, MESSAGE_CIRCLE_QUESTION, PAUSE,
    PAUSE_CIRCLE, PLAY, SLASH_CIRCLE, SQUARE, X_CIRCLE, X_MARK,
};
pub use rune::Icon as Glyph;

use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Align, Color, El, Icon, TextStyle, Tx, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use std::rc::Rc;

const EMPTY_STATE_MIN_HEIGHT: f32 = 160.0;
const EMPTY_STATE_ICON_SIZE: f32 = 24.0;
const TASK_STATUS_ICON_SIZE: f32 = 14.0;
const META_ICON_SIZE: f32 = 12.0;
const CHEVRON_SLOT_WIDTH: f32 = 20.0;
const TOOLBAR_ICON_SIZE: f32 = 14.0;
const TOOLBAR_BUTTON_SIZE: f32 = 26.0;
const SEARCH_MIN_WIDTH: f32 = 128.0;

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

fn status_colors(tone: StatusTone, is_dark: bool) -> (Color, Color) {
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

pub fn panel() -> El {
    col()
        .full_height()
        .min_w(0.0)
        .fill(tokens(dark()).color("surface-secondary"))
}

pub fn column() -> El {
    col().full_width().min_w(0.0)
}

pub fn header_band(
    title: &str,
    count_label: Option<&str>,
    create_button: El,
    refresh_button: El,
    selection_toolbar: El,
    search_field: El,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-base").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let mut title_row = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading")
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some(count) = count_label {
        title_row = title_row.child(chip(count));
    }
    title_row = title_row
        .child(row().remaining())
        .child(create_button)
        .child(refresh_button);
    let selection_line = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .flex_wrap()
        .gap(t.space(Space::Xs).px())
        .child(selection_toolbar)
        .child(
            row()
                .remaining()
                .min_w(SEARCH_MIN_WIDTH)
                .child(search_field),
        );
    col()
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Xs)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(title_row)
        .child(selection_line)
}

/// Compact square icon button for the Missions selection toolbar
/// (mirrors `.mission-control-icon-button` in `mission-action-bar.tsx`).
pub fn toolbar_icon_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    tone: ActionTone,
    disabled: bool,
    focusable_when_disabled: bool,
    active: Option<bool>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let fg = if disabled {
        t.color("text-muted")
    } else if active == Some(true) {
        t.color("accent-primary")
    } else {
        match tone {
            ActionTone::Primary => t.color("accent-primary"),
            ActionTone::Danger => t.color("status-error-fg"),
            ActionTone::Neutral | ActionTone::Ghost => t.color("text-secondary"),
        }
    };
    let mut btn = row()
        .w(TOOLBAR_BUTTON_SIZE)
        .h(TOOLBAR_BUTTON_SIZE)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .child(icon(glyph, TOOLBAR_ICON_SIZE).color(fg).a11y_hidden());
    if active == Some(true) {
        btn = btn
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else if !disabled {
        btn = btn.hover(t.color("surface-hover-overlay"));
    }
    if disabled {
        btn = btn.disabled(true).opacity(0.45);
        if focusable_when_disabled {
            btn = btn.focusable(true);
        }
        return btn;
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    btn.on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
}

/// Disabled idle selection toolbar matching `.mission-picker-idle-actions`
/// when no Mission is selected.
pub fn idle_action_bar<S: 'static>(
    toolbar_label: &str,
    start_label: &str,
    stop_label: &str,
    overview_label: &str,
    open_label: &str,
    update_label: &str,
) -> El {
    let noop = |_: &mut S, _: &mut Tx| {};
    row()
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(toolbar_label)
        .child(toolbar_icon_button(
            &PLAY,
            start_label,
            ActionTone::Neutral,
            true,
            false,
            None,
            noop,
        ))
        .child(toolbar_icon_button(
            &SQUARE,
            stop_label,
            ActionTone::Neutral,
            true,
            false,
            None,
            noop,
        ))
        .child(toolbar_icon_button(
            &EYE,
            overview_label,
            ActionTone::Neutral,
            true,
            false,
            Some(false),
            noop,
        ))
        .child(toolbar_icon_button(
            &CONVERSATION,
            open_label,
            ActionTone::Neutral,
            true,
            false,
            None,
            noop,
        ))
        .child(toolbar_icon_button(
            &REFRESH_CW,
            update_label,
            ActionTone::Neutral,
            true,
            false,
            None,
            noop,
        ))
}

/// Horizontal wrapper for the live selection toolbar in the header.
pub fn selection_toolbar(toolbar_label: &str) -> El {
    row()
        .center_y()
        .flex_wrap()
        .gap(2.0)
        .role("toolbar")
        .label(toolbar_label)
}

/// Compact expand/collapse chevron button for Mission tree rows.
pub fn row_chevron<S: 'static>(
    expanded: bool,
    label: &str,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let action = Rc::new(on_toggle);
    let press = action.clone();
    let glyph = if expanded {
        &CHEVRON_DOWN
    } else {
        &CHEVRON_RIGHT
    };
    row()
        .w(CHEVRON_SLOT_WIDTH)
        .h(TOOLBAR_BUTTON_SIZE)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .expanded(expanded)
        .hover(t.color("surface-hover-overlay"))
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            icon(glyph, META_ICON_SIZE)
                .color(t.color("text-secondary"))
                .a11y_hidden(),
        )
}

/// Centered empty state matching `.mission-control-state`.
pub fn empty_state(title: &str, detail: Option<&str>) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-medium").px())
        .lh(title_size * t.number("line-height-normal").px());
    let detail_size = t.number("font-size-xs").px();
    let detail_style = TextStyle::new(detail_size, t.number("font-weight-regular").px())
        .lh(detail_size * t.number("line-height-normal").px());
    let mut block = col()
        .full_width()
        .min_w(0.0)
        .min_h(EMPTY_STATE_MIN_HEIGHT)
        .center()
        .pad(Space::Md)
        .separate(Space::Sm)
        .role("status")
        .child(
            icon(&COMPASS, EMPTY_STATE_ICON_SIZE)
                .color(t.color("accent-primary"))
                .a11y_hidden(),
        )
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .align(Align::Center)
                .wrap_anywhere(),
        );
    if let Some(detail) = detail {
        block = block.child(
            text(detail)
                .font(detail_style)
                .color(t.color("text-secondary"))
                .align(Align::Center)
                .wrap_anywhere(),
        );
    }
    block
}

/// Compact single-line Mission tree row matching `MissionRows` in `mission-picker.tsx`:
/// chevron (or leaf spacer), semantic status flag, truncated title, optional compact status
/// pill (on selected row), and optional trailing action.
#[allow(clippy::too_many_arguments)]
pub fn mission_row<S: 'static>(
    container_key: String,
    select_key: String,
    selected: bool,
    chevron: Option<El>,
    flag_glyph: &'static Icon,
    title: &str,
    status_label: &str,
    description: &str,
    help_text: &str,
    status_tone: StatusTone,
    show_status_badge: bool,
    eye_button: Option<El>,
    on_select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(
        title_size,
        if selected {
            t.number("font-weight-semibold").px()
        } else {
            t.number("font-weight-regular").px()
        },
    )
    .lh(title_size * t.number("line-height-normal").px());
    let action = Rc::new(on_select);
    let press = action.clone();
    let leading = chevron.unwrap_or_else(|| row().w(CHEVRON_SLOT_WIDTH).h(TOOLBAR_BUTTON_SIZE));
    let select_btn = row()
        .remaining()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .role("button")
        .label(title)
        .description(description)
        .help(help_text)
        .focus_selected(selected)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .key(select_key)
        .child(status_icon(flag_glyph, status_tone))
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .truncate()
                .remaining()
                .min_w(0.0),
        );
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .min_h(34.0)
        .center_y()
        .px(t.space(Space::Xs).px())
        .py(2.0)
        .gap(t.space(Space::Xxs).px())
        .hover(t.color("surface-hover-overlay"))
        .key(container_key)
        .child(leading)
        .child(select_btn);
    if show_status_badge {
        line = line.child(status_badge(status_label, status_tone));
    }
    if let Some(eye) = eye_button {
        line = line.child(eye);
    }
    if selected {
        line = line
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else {
        line = line.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"));
    }
    line
}

pub fn action_bar() -> El {
    let t = tokens(dark());
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Xs).px())
}

/// Compact icon+label Mission lifecycle / briefing action button.
pub fn action_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    tone: ActionTone,
    disabled: bool,
    focusable_when_disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let variant = match tone {
        ActionTone::Primary => ButtonVariant::Submit,
        ActionTone::Neutral => ButtonVariant::Neutral,
        ActionTone::Danger => ButtonVariant::Danger,
        ActionTone::Ghost => ButtonVariant::Ghost,
    };
    let k = kit(dark());
    if disabled && focusable_when_disabled {
        let btn = Button::new(label)
            .variant(variant)
            .control_size(ControlSize::Small)
            .icon(glyph)
            .disabled(true)
            .build(&k);
        return btn.focusable(true);
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    let btn = Button::new(label)
        .variant(variant)
        .control_size(ControlSize::Small)
        .icon(glyph)
        .disabled(disabled)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k);
    if disabled {
        btn
    } else {
        btn.on_key(layout::enter_action(action))
    }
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

pub fn section_band() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
}

/// Inline unfolded container rendered directly beneath the selected mission row
/// (mirrors `.mission-row-children` in `mission-picker.css`).
pub fn selected_detail_shell() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pl(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 2.0], t.color("list-item-highlight-border"))
}

pub fn inset_box() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Xs)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-muted"))
}

/// Compact inline detail bar sitting at the top of the unfolded mission children:
/// top row holds the playbook template chip and overview eye trigger; lifecycle/briefing
/// action icons sit directly beneath with minimal vertical gap.
pub fn detail_bar(template_chip: El, actions: El, overview_button: Option<El>) -> El {
    let t = tokens(dark());
    let mut top = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(template_chip);
    if let Some(overview) = overview_button {
        top = top.child(row().remaining()).child(overview);
    }
    col()
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .gap(2.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(top)
        .child(actions)
}

/// Structured Briefing card on `--surface-inset`.
pub fn briefing_card(heading: &str, stale_note: Option<&str>, sections: Vec<El>) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-semibold").px())
        .lh(size * t.number("line-height-tight").px());
    let header = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(
            icon(&FILE_TEXT, TASK_STATUS_ICON_SIZE)
                .color(t.color("accent-primary"))
                .a11y_hidden(),
        )
        .child(
            text(heading)
                .font(style)
                .color(t.color("text-primary"))
                .role("heading")
                .wrap_anywhere()
                .remaining()
                .min_w(0.0),
        );
    let mut card = col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Sm)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .child(header);
    if let Some(stale) = stale_note {
        card = card.child(callout(stale, CalloutTone::Warning, "status"));
    }
    for section in sections {
        card = card.child(section);
    }
    card
}

pub fn briefing_group(title: &str, glyph: &'static Icon, tone: StatusTone, body: El) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let (_, accent) = status_colors(tone, is_dark);
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-semibold").px())
        .lh(size * t.number("line-height-tight").px());
    let heading = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(icon(glyph, META_ICON_SIZE).color(accent).a11y_hidden())
        .child(
            text(title)
                .font(style)
                .color(t.color("text-primary"))
                .wrap_anywhere()
                .remaining()
                .min_w(0.0),
        );
    col()
        .full_width()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(heading)
        .child(body)
}

/// Compact Solid-parity Mission task tree row with status glyph, title, inline status/role
/// cues, dependencies, and optional expandable inline report summary.
#[allow(clippy::too_many_arguments)]
pub fn task_card(
    active: bool,
    retired: bool,
    status_glyph: &'static Icon,
    mark_tone: StatusTone,
    status_tone: StatusTone,
    title: &str,
    status_label: &str,
    description: &str,
    role_label: Option<&str>,
    extra_chip: Option<&str>,
    actions: Vec<El>,
    blocked_by: Option<&str>,
    expanded_body: Option<El>,
    rail: Option<El>,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-xs").px();
    let title_style = TextStyle::new(
        title_size,
        if active {
            t.number("font-weight-semibold").px()
        } else {
            t.number("font-weight-regular").px()
        },
    )
    .lh(title_size * t.number("line-height-normal").px());
    let title_color = if retired {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let mut header = row()
        .full_width()
        .min_w(0.0)
        .min_h(30.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(status_icon(status_glyph, mark_tone))
        .child(
            text(title)
                .font(title_style)
                .color(title_color)
                .truncate()
                .remaining()
                .min_w(0.0),
        );
    if !matches!(status_tone, StatusTone::Completed) {
        header = header.child(status_badge(status_label, status_tone));
    }
    if let Some(role) = role_label {
        header = header.child(chip(role));
    }
    if let Some(extra) = extra_chip {
        header = header.child(chip(extra));
    }
    for act in actions {
        header = header.child(act);
    }
    let has_rail = rail.is_some();
    let mut card = col().min_w(0.0).py(2.0).separate(Space::Xxs).child(header);
    card = if has_rail {
        card.remaining().pr(t.space(Space::Xs).px())
    } else {
        card.full_width().px(t.space(Space::Xs).px())
    };
    if let Some(deps) = blocked_by {
        card = card.child(
            row()
                .full_width()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Xs).px())
                .child(
                    icon(&LINK_2, META_ICON_SIZE)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                )
                .child(
                    text(deps)
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .wrap_anywhere()
                        .remaining()
                        .min_w(0.0),
                ),
        );
    }
    if let Some(body) = expanded_body {
        card = card.child(body);
    }
    let mut outer = if let Some(gutter) = rail {
        row().full_width().min_w(0.0).child(gutter).child(card)
    } else {
        card
    };
    outer = outer.role("listitem").label(title).description(description);
    if active {
        outer = outer
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else {
        outer = outer.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"));
    }
    outer
}

/// Mission Reader top toolbar with heading, semantic status pill, optional subtitle, and close button.
pub fn reader_header(
    title: &str,
    status_label: &str,
    status_tone: StatusTone,
    subtitle: Option<&str>,
    close_button: El,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-base").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let mut left = col().remaining().min_w(0.0).separate(Space::Xxs).child(
        row()
            .full_width()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(t.space(Space::Xs).px())
            .child(
                text(title)
                    .font(title_style)
                    .color(t.color("text-primary"))
                    .role("heading")
                    .help(title)
                    .wrap_anywhere()
                    .shrink()
                    .min_w(0.0),
            )
            .child(status_badge(status_label, status_tone)),
    );
    if let Some(sub) = subtitle {
        left = left.child(
            text(sub)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .help(sub)
                .truncate(),
        );
    }
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(left)
        .child(close_button)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mission_status_tones_resolve_in_both_appearances() {
        let tones = [
            StatusTone::Running,
            StatusTone::Prepared,
            StatusTone::Paused,
            StatusTone::Completed,
            StatusTone::Failed,
            StatusTone::Blocked,
            StatusTone::Stopped,
            StatusTone::Neutral,
            StatusTone::Idle,
        ];
        for is_dark in [false, true] {
            layout::with_appearance(is_dark, || {
                for tone in tones {
                    let (bg, fg) = status_colors(tone, is_dark);
                    assert!(bg.a > 0.0);
                    assert!(fg.a > 0.0);
                    let _ = status_badge("Active", tone);
                }
                let _ = callout("Status", CalloutTone::Info, "status");
                let _ = callout("Warn", CalloutTone::Warning, "status");
                let _ = callout("Err", CalloutTone::Danger, "alert");
                let _ = empty_state("No missions yet", Some("Detail"));
            });
        }
    }
}
