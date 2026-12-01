//! Theme primitives for the Missions right panel, detail header, briefing card, task rows, and reader.
#[path = "missions_editor.rs"]
mod editor;
#[path = "missions_graph.rs"]
mod graph;
#[path = "missions_icons.rs"]
mod icons;

pub use crate::file_row_actions::icons::TRASH;
pub use crate::git_panel::PLUS;
pub use crate::shell::icons::{CONVERSATION, MORE_HORIZONTAL, PENCIL, SETTINGS};
pub use crate::workspace_tree::icons::{CHEVRON_DOWN, CHEVRON_RIGHT, EYE, REFRESH_CW};
pub use editor::{
    compare_verdict_card, delete_confirm_card, editor_body, editor_card, editor_field_label,
    followed_source_list, hinted_textarea, playbook_chip, playbook_role_row, playbook_section,
};
pub use graph::{
    FIRST_LANE, LANE_MARGIN, LANE_STEP, MISSION_GRAPH_WIDTH, ROW_ANCHOR_Y, RailLane, RailVertical,
    RowRail, STUB_LANE, STUB_LEN, mirror_x, task_rail_gutter,
};
pub use icons::{
    ALERT_CIRCLE, ALERT_TRIANGLE, ARROW_UP_RIGHT, BOOK_OPEN, CHECK, CHECK_CIRCLE, CIRCLE,
    CIRCLE_DOT, CIRCLE_SLASH, CLOCK, COMPASS, FILE_TEXT, FLAG, HOURGLASS, LINK_2, LOCK,
    MESSAGE_CIRCLE_QUESTION, PAUSE, PAUSE_CIRCLE, PLAY, REPEAT, SQUARE, X_CIRCLE, X_MARK,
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
const MISSION_ROW_HEIGHT: f32 = 37.0;
const OVERFLOW_MENU_MIN_WIDTH: f32 = 200.0;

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
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            icon(&CHECK, TASK_STATUS_ICON_SIZE)
                .color(t.color("session-status-idle-fg"))
                .a11y_hidden(),
        )
}

pub fn panel() -> El {
    col()
        .full_height()
        .min_w(0.0)
        .fill(tokens(dark()).color("surface-secondary"))
}

pub fn panel_with_overlay(panel_el: El, overlay: Option<El>) -> El {
    match overlay {
        Some(ov) => panel_el.child(ov),
        None => panel_el,
    }
}

pub fn column() -> El {
    col().full_width().min_w(0.0)
}

/// Solid-parity Missions header (`MissionPanelHeader` in `mission-picker.tsx`):
/// row 1 is the right-aligned panel-wide toolbar (Create, Preferences, Refresh);
/// row 2 is the selected-mission toolbar + mission search field. No panel title row.
pub fn header_band(
    actions_label: &str,
    create_button: El,
    preferences_button: El,
    refresh_button: El,
    selection_toolbar: El,
    search_field: Option<El>,
) -> El {
    let t = tokens(dark());
    let panel_actions = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(actions_label)
        .child(row().remaining())
        .child(create_button)
        .child(preferences_button)
        .child(refresh_button);
    let mut selection_line = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(selection_toolbar);
    if let Some(field) = search_field {
        // BA77: keep the filter field inline to the right of the toolbar icons even when the
        // Missions panel is narrow instead of wrapping onto a second line.
        selection_line = selection_line.child(row().remaining().min_w(40.0).child(field));
    }
    col()
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Xs)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(panel_actions)
        .child(selection_line)
}

/// Compact square icon button for the Missions panel and selection toolbars
/// (mirrors `.mission-control-icon-button` in `mission-control.css` / `mission-action-bar.tsx`):
/// neutral `--text-secondary` at rest (including Delete), accent or danger on hover.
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
        t.color("text-secondary")
    };
    let hover_fg = match tone {
        ActionTone::Danger => t.color("status-error-fg"),
        ActionTone::Primary | ActionTone::Neutral | ActionTone::Ghost => t.color("accent-primary"),
    };
    let mut glyph_el = icon(glyph, TOOLBAR_ICON_SIZE).color(fg).a11y_hidden();
    if !disabled && active != Some(true) {
        glyph_el = glyph_el.group_color(hover_fg);
    }
    let mut btn = row()
        .w(TOOLBAR_BUTTON_SIZE)
        .h(TOOLBAR_BUTTON_SIZE)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .child(glyph_el);
    if active == Some(true) {
        btn = btn
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else if !disabled {
        btn = btn.hover_group().hover(t.color("surface-hover-overlay"));
    }
    if disabled {
        btn = btn.disabled(true).opacity(0.35);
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
/// when no Mission is selected (exact 6-button Solid layout).
#[allow(clippy::too_many_arguments)]
pub fn idle_action_bar<S: 'static>(
    toolbar_label: &str,
    start_label: &str,
    stop_label: &str,
    overview_label: &str,
    open_label: &str,
    delete_label: &str,
    more_label: &str,
) -> El {
    let noop = |_: &mut S, _: &mut Tx| {};
    row()
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(toolbar_label)
        .child(
            toolbar_icon_button(
                &PLAY,
                start_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-control-primary"),
        )
        .child(
            toolbar_icon_button(
                &SQUARE,
                stop_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-control-stop"),
        )
        .child(
            toolbar_icon_button(
                &EYE,
                overview_label,
                ActionTone::Neutral,
                true,
                false,
                Some(false),
                noop,
            )
            .key("mission-toolbar-overview"),
        )
        .child(
            toolbar_icon_button(
                &ARROW_UP_RIGHT,
                open_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-toolbar-open-conversation"),
        )
        .child(
            toolbar_icon_button(
                &TRASH,
                delete_label,
                ActionTone::Danger,
                true,
                false,
                None,
                noop,
            )
            .key("mission-toolbar-delete"),
        )
        .child(
            toolbar_icon_button(
                &MORE_HORIZONTAL,
                more_label,
                ActionTone::Neutral,
                true,
                false,
                None,
                noop,
            )
            .key("mission-toolbar-more"),
        )
}

/// Anchored overflow menu popover for the Missions `…` More actions button.
pub fn overflow_menu<S: 'static>(
    anchor: &str,
    bounds: &str,
    label: &str,
    items: Vec<El>,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let body = col()
        .key("mission-toolbar-more-menu")
        .role("menu")
        .label(label)
        .focus_group()
        .focusable(true)
        .tab_index(-1)
        .focus_return(anchor)
        .modal_tx(true, dismiss)
        .min_w(OVERFLOW_MENU_MIN_WIDTH)
        .py(t.space(Space::Xxs).px())
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .children(items);
    let k = kit(is_dark);
    let body = k.elevate(body, &k.elevation.floating);
    rune_kit::popover::anchored(&k, body, anchor, rune_kit::Placement::BottomEnd, 4.0)
        .anchored_in(bounds)
}

/// Single menu item inside the Missions `…` More actions popover.
pub fn overflow_menu_item<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    help: Option<&str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let fg = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let icon_fg = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-secondary")
    };
    let mut item = row()
        .key(key)
        .full_width()
        .min_h(28.0)
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .gap(t.space(Space::Xs).px())
        .role("menuitem")
        .label(label)
        .aria_disabled(disabled)
        .focusable(true)
        .child(icon(glyph, TOOLBAR_ICON_SIZE).color(icon_fg).a11y_hidden())
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(fg)
                .truncate()
                .remaining()
                .min_w(0.0),
        );
    if let Some(tip) = help {
        item = item.help(tip).description(tip);
    }
    if disabled {
        return item.opacity(0.45);
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    item.hover(t.color("menu-item-hover-bg"))
        .focus_highlight(t.color("menu-item-hover-bg"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
}

/// Horizontal wrapper for the live selection toolbar in the header.
pub fn selection_toolbar(toolbar_label: &str) -> El {
    row()
        .center_y()
        .gap(2.0)
        .role("toolbar")
        .label(toolbar_label)
}

pub struct ChevronRead<S> {
    pub key: String,
    pub label: &'static str,
    pub on_mark: Option<Rc<dyn Fn(&mut S, &mut Tx)>>,
}

/// Compact expand/collapse chevron button for Mission tree rows.
pub fn row_chevron<S: 'static>(
    expanded: bool,
    selected: bool,
    activity: Option<crate::shell::notices::sidebar::SessionBadgeKind>,
    label: &str,
    read: Option<ChevronRead<S>>,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let action = Rc::new(on_toggle);
    let press = action.clone();
    // Solid's SessionExpander uses a steady three-unit stroke for child activity.
    static ACTIVE_RIGHT: Glyph = Glyph {
        name: "mission-active-chevron-right",
        view: 24.0,
        body: r#"<path fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" d="m9 18 6-6-6-6"/>"#,
    };
    static ACTIVE_DOWN: Glyph = Glyph {
        name: "mission-active-chevron-down",
        view: 24.0,
        body: r#"<path fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" d="m6 9 6 6 6-6"/>"#,
    };
    let glyph = match (expanded, activity.is_some()) {
        (false, false) => &CHEVRON_RIGHT,
        (true, false) => &CHEVRON_DOWN,
        (false, true) => &ACTIVE_RIGHT,
        (true, true) => &ACTIVE_DOWN,
    };
    let mut glyph = icon(glyph, 14.0).a11y_hidden();
    glyph = if let Some(kind) = activity {
        glyph.color(kind.colors(t).0)
    } else {
        glyph
            .color(
                t.color(if selected {
                    "text-primary"
                } else {
                    "text-secondary"
                })
                .alpha(0.8),
            )
            .group_color(t.color("text-primary"))
    };
    let button = row()
        .w(CHEVRON_SLOT_WIDTH)
        .h(TOOLBAR_BUTTON_SIZE)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .expanded(expanded)
        .hover_group()
        .hover(t.color("surface-hover-overlay"))
        .on_press_tx(move |s, tx| press(s, tx))
        .child(glyph);
    let enter = layout::enter_action(action);
    let Some(ChevronRead {
        key,
        label,
        on_mark,
    }) = read
    else {
        return button.on_key(enter);
    };
    let menu = rune::PopupMenu::new()
        .style(layout::popup_menu_look().into_style())
        .item(rune::PopupItem::new("mark-read", label).enabled(on_mark.is_some()));
    let open = Rc::new(move |tx: &mut Tx| {
        let mark = on_mark.clone();
        tx.popup_menu(menu.clone(), key.as_str(), move |s: &mut S, picked, tx| {
            if picked == Some("mark-read")
                && let Some(mark) = &mark
            {
                mark(s, tx);
            }
        });
    });
    let secondary = open.clone();
    button
        .on_secondary_press(move |_: &mut S, _, tx| secondary(tx))
        .on_key(move |s, event, tx| {
            let context = (event.key == rune::Key::ContextMenu
                && event.mods == rune::Mods::default())
                || (event.key == rune::Key::Function(10)
                    && event.mods
                        == (rune::Mods {
                            shift: true,
                            ..rune::Mods::default()
                        }));
            if context && !tx.key_repeat() {
                open(tx);
            }
            context || enter(s, event, tx)
        })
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
/// chevron (or leaf spacer), semantic status flag, truncated title, and optional trailing action.
/// Matches Solid's 37 px row height (36 px `.session-item-base` + 1 px bottom border) and carries
/// localized state in accessible description rather than a duplicate status pill.
#[allow(clippy::too_many_arguments)]
pub fn mission_row<S: 'static>(
    container_key: String,
    select_key: String,
    selected: bool,
    chevron: Option<El>,
    flag_glyph: &'static Icon,
    title: &str,
    description: &str,
    help_text: Option<&str>,
    status_tone: StatusTone,
    eye_button: Option<El>,
    on_select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    // BA77: mission row titles stay normal weight (regular 400) even when selected/expanded,
    // matching Solid `.session-item-base`.
    let title_style = TextStyle::new(title_size, t.number("font-weight-regular").px())
        .lh(title_size * t.number("line-height-normal").px());
    let title_color = t.color(if selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let action = Rc::new(on_select);
    let press = action.clone();
    let leading = chevron.unwrap_or_else(|| row().w(CHEVRON_SLOT_WIDTH).h(TOOLBAR_BUTTON_SIZE));
    let mut select_btn = row()
        .remaining()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .role("button")
        .label(title)
        .description(description)
        .focus_selected(selected)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .key(select_key)
        .child(status_icon(flag_glyph, status_tone))
        .child(
            text(title)
                .font(title_style)
                .color(title_color)
                .truncate()
                .remaining()
                .min_w(0.0),
        );
    if let Some(tip) = help_text {
        select_btn = select_btn.help(tip);
    }
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .min_h(MISSION_ROW_HEIGHT)
        .center_y()
        .px(6.0)
        .py(4.0)
        .gap(t.space(Space::Xxs).px())
        .hover(t.color("surface-hover-overlay"))
        .key(container_key)
        .child(leading)
        .child(select_btn);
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
/// (mirrors `.mission-row-children` in `mission-picker.css`: task rows span edge-to-edge).
pub fn selected_detail_shell() -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
}

/// Recurring mission programming block rendered directly on the panel background with no inset
/// card or border (mirrors Solid `MissionProgramming` / `.mission-unified-schedule`).
pub fn programming_section(label: &str) -> El {
    let t = tokens(dark());
    col()
        .full_width()
        .min_w(0.0)
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Sm)
        .role("region")
        .label(label)
}

/// Two-column label/value grid matching Solid `.mission-schedule-facts`
/// (`grid-template-columns: minmax(0, 1fr) minmax(0, 2fr)`).
pub fn schedule_facts(rows: &[(&str, &str)]) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    let label_color = t.color("text-secondary");
    let value_color = t.color("text-primary");
    let mut grid = col().full_width().min_w(0.0).gap(t.space(Space::Xs).px());
    for (label, value) in rows {
        grid = grid.child(
            row()
                .full_width()
                .min_w(0.0)
                .items_start()
                .gap(t.space(Space::Sm).px())
                .child(
                    text(*label)
                        .font(style)
                        .color(label_color)
                        .wrap_anywhere()
                        .w(0.0)
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                )
                .child(
                    text(*value)
                        .font(style)
                        .color(value_color)
                        .wrap_anywhere()
                        .w(0.0)
                        .grow(2.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    grid
}

/// Past runs list inside `MissionProgramming`, sitting directly on the panel background
/// (mirrors `.mission-past-runs` in `mission-unified-schedule.css` and `mission-detail.css`:
/// regular-weight `font-size-sm` heading + zero-gap `font-size-sm` list rows = 18 px line stride).
pub fn past_runs_section(heading: &str, empty_label: &str, runs: &[String]) -> El {
    let t = tokens(dark());
    let text_size = t.number("font-size-sm").px();
    let regular_style = TextStyle::new(text_size, t.number("font-weight-regular").px())
        .lh(text_size * t.number("line-height-normal").px());
    let empty_size = t.number("font-size-xs").px();
    let empty_style = TextStyle::new(empty_size, t.number("font-weight-regular").px())
        .lh(empty_size * t.number("line-height-normal").px());
    let mut section = col()
        .full_width()
        .min_w(0.0)
        .key("mission-calendar-history")
        .role("region")
        .label(heading)
        .child(
            text(heading)
                .font(regular_style)
                .color(t.color("text-primary"))
                .role("heading")
                .wrap_anywhere(),
        );
    if runs.is_empty() {
        section = section.child(
            text(empty_label)
                .font(empty_style)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        );
    } else {
        let mut list = col().full_width().min_w(0.0);
        for (index, entry) in runs.iter().enumerate() {
            list = list.child(
                text(entry)
                    .key(format!("mission-calendar-history-{index}"))
                    .font(regular_style)
                    .color(t.color("text-primary"))
                    .wrap_anywhere(),
            );
        }
        section = section.child(list);
    }
    section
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

/// Compact Solid-parity child task row (`mission-task-tree.tsx` / `mission-task-tree.css`):
/// optional left dependency rail (or nesting indent), status icon, and truncated title.
/// Unseen completions have an independent acknowledgement control.
#[allow(clippy::too_many_arguments)]
pub fn task_row<S: 'static>(
    container_key: String,
    select_key: String,
    selected: bool,
    retired: bool,
    status_glyph: &'static Icon,
    mark_tone: StatusTone,
    title: &str,
    description: &str,
    rail: Option<El>,
    unseen_mark: Option<El>,
    on_select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-regular").px())
        .lh(title_size * t.number("line-height-normal").px());
    let title_color = if retired {
        t.color("text-muted")
    } else if selected {
        t.color("text-primary")
    } else {
        t.color("text-secondary")
    };
    let mut title_el = if retired {
        rune::rich(title, Vec::new())
            .strikes([(0, title.len(), Some(title_color))])
            .font(title_style)
            .color(title_color)
            .truncate()
            .remaining()
            .min_w(0.0)
    } else {
        text(title)
            .font(title_style)
            .color(title_color)
            .truncate()
            .remaining()
            .min_w(0.0)
    };
    if !retired && !selected {
        title_el = title_el.group_color(t.color("text-primary"));
    }
    let action = Rc::new(on_select);
    let press = action.clone();
    let leading = rail.unwrap_or_else(|| rune::el().w(MISSION_GRAPH_WIDTH).h(MISSION_ROW_HEIGHT));
    let select_btn = row()
        .remaining()
        .min_w(0.0)
        .min_h(MISSION_ROW_HEIGHT)
        .center_y()
        .pl(if unseen_mark.is_some() {
            t.space(Space::Xs).px()
        } else {
            0.0
        })
        .pr(6.0)
        .gap(t.space(Space::Xs).px())
        .role("button")
        .label(title)
        .description(description)
        .help(description)
        .focus_selected(selected)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .key(select_key)
        .children(
            unseen_mark
                .is_none()
                .then(|| status_icon(status_glyph, mark_tone)),
        )
        .child(title_el);
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .min_h(MISSION_ROW_HEIGHT)
        .hover(t.color("surface-hover-overlay"))
        .hover_group()
        .key(container_key)
        .role("listitem")
        .label(title)
        .description(description)
        .child(leading)
        .children(unseen_mark)
        .child(select_btn);
    if selected {
        line = line
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else {
        line = line.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"));
    }
    line
}

/// Compact Missions filter field height matching Solid `.mission-picker-search`
/// (`--control-height-sm`, rising to `--touch-target-size` on coarse pointers).
pub fn search_field_height(touch: bool) -> f32 {
    tokens(dark())
        .length(if touch {
            Length::TouchTarget
        } else {
            Length::ControlSmall
        })
        .px()
}

/// Left-aligned narrow reading column (`~640px`, matching Solid `.mission-reader article` `90ch`).
pub fn reader_column(content: El) -> El {
    let t = tokens(dark());
    row().full_width().child(
        content
            .full_width()
            .max_w(640.0)
            .pl(13.0)
            .pr(t.space(Space::Md).px())
            .py(t.space(Space::Sm).px()),
    )
}

/// Standalone info icon row rendered below the Mission Reader header band (BA49).
pub fn reader_info_row(tip: &str) -> El {
    let t = tokens(dark());
    row().full_width().center_y().child(
        row()
            .key("mission-reader-info")
            .size(20.0, 20.0)
            .center()
            .focusable(true)
            .role("button")
            .label(tip)
            .help(tip)
            .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
            .child(
                icon(&crate::timeline::icons::INFO, 14.0)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            ),
    )
}

/// Section heading inside the Mission Reader body, rendered in white body text (BA49).
pub fn reader_section_heading(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(t.text(TextRole::Body))
        .color(t.color("text-primary"))
        .role("heading")
}

/// Mission Reader top toolbar with heading, optional status pill, optional subtitle,
/// optional header action (e.g. Open conversation for a task), and close button.
pub fn reader_header(
    title: &str,
    status: Option<(&str, StatusTone)>,
    subtitle: Option<&str>,
    header_action: Option<El>,
    close_button: El,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-base").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let mut heading_row = row()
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
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some((status_label, status_tone)) = status {
        heading_row = heading_row.child(status_badge(status_label, status_tone));
    }
    let mut left = col()
        .remaining()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(heading_row);
    if let Some(sub) = subtitle {
        left = left.child(
            text(sub)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .help(sub)
                .truncate(),
        );
    }
    let mut bar = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(left);
    if let Some(act) = header_action {
        bar = bar.child(act);
    }
    bar.child(close_button)
}

/// Compact header action button in Mission Reader (`Open conversation`, matching Solid
/// `.window-action.mission-reader-open`).
pub fn reader_open_conversation_button<S: 'static>(
    label: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-tight").px());
    let action = Rc::new(on_press);
    let click = action.clone();
    row()
        .shrink()
        .min_h(TOOLBAR_BUTTON_SIZE)
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .hover(t.color("surface-hover-overlay"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .focusable(true)
        .role("button")
        .label(label)
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            icon(&ARROW_UP_RIGHT, TOOLBAR_ICON_SIZE)
                .color(t.color("text-primary"))
                .a11y_hidden(),
        )
        .child(text(label).font(style).color(t.color("text-primary")))
}

/// Native `<details><summary>` disclosure trigger inside the Mission Reader (`▸ Brief de tâche`,
/// `▸ Détails techniques`), matching Solid `mission-task-reader.tsx` / `mission-reader.css`
/// without a full-width bordered button box (`BA92`).
pub fn reader_disclosure_trigger<S: 'static>(
    label: &str,
    open: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    let glyph = if open { &CHEVRON_DOWN } else { &CHEVRON_RIGHT };
    let action = Rc::new(on_toggle);
    let click = action.clone();
    row()
        .self_start()
        .shrink()
        .min_w(0.0)
        .min_h(24.0)
        .center_y()
        .px(2.0)
        .py(2.0)
        .gap(t.space(Space::Xs).px())
        .hover(t.color("surface-hover-overlay"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .focusable(true)
        .role("button")
        .label(label)
        .expanded(open)
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action))
        .child(
            icon(glyph, META_ICON_SIZE)
                .color(t.color("text-secondary"))
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(style)
                .color(t.color("text-secondary"))
                .wrap_anywhere()
                .shrink()
                .min_w(0.0),
        )
}

/// Plain text outcome/status line in the Mission Task Reader body (no pill badge, `BA92`).
pub fn reader_status_line(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(t.text(TextRole::Body))
        .color(t.color("text-primary"))
        .wrap_anywhere()
}

/// Inline dependency / task navigation link matching Solid `.mission-task-link`.
pub fn reader_task_link<S: 'static>(
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let style = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    let mut link_text = text(label)
        .font(style)
        .color(t.color(if disabled {
            "text-muted"
        } else {
            "text-secondary"
        }))
        .wrap_anywhere()
        .shrink()
        .min_w(0.0);
    if !disabled {
        link_text = link_text.group_color(t.color("accent-primary"));
    }
    let mut btn = row()
        .self_start()
        .shrink()
        .min_w(0.0)
        .center_y()
        .py(2.0)
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .child(link_text);
    if disabled {
        return btn.opacity(0.5);
    }
    let action = Rc::new(on_press);
    let click = action.clone();
    btn = btn
        .hover(t.color("surface-hover-overlay"))
        .hover_group()
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(layout::enter_action(action));
    btn
}

/// Compact technical metadata line (`key · role · status`) inside `▸ Détails techniques`.
pub fn reader_technical_meta(task_key: &str, role: &str, status: &str) -> El {
    let t = tokens(dark());
    let mono_size = t.number("font-size-xs").px();
    let mono_style = TextStyle::new(mono_size, t.number("font-weight-regular").px())
        .family(rune::Family::Mono)
        .lh(mono_size * t.number("line-height-normal").px());
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Sm).px())
        .child(
            text(task_key)
                .font(mono_style)
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        );
    if !role.is_empty() {
        line = line.child(
            text(role)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap_anywhere(),
        );
    }
    line.child(
        text(status)
            .text_role(TextRole::Small)
            .color(t.color("text-secondary"))
            .wrap_anywhere(),
    )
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

    #[test]
    fn mission_row_measures_37px_without_duplicate_status_pill_for_short_and_long_titles() {
        use rune::{Env, Runtime};

        const LONG_TITLE: &str = "Livrer sous l'organisation complète avec validation multi-plateforme et rapport détaillé très long";
        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    column()
                        .child(mission_row::<()>(
                            "row-sel".into(),
                            "sel-btn".into(),
                            true,
                            None,
                            &HOURGLASS,
                            "Sync serveur Rust · dev",
                            "Waiting for scheduled run · next due tomorrow",
                            None,
                            StatusTone::Prepared,
                            None,
                            |_, _| {},
                        ))
                        .child(mission_row::<()>(
                            "row-long".into(),
                            "long-btn".into(),
                            false,
                            Some(row_chevron::<()>(
                                false,
                                false,
                                None,
                                "Expand",
                                None,
                                |_, _| {},
                            )),
                            &FLAG,
                            LONG_TITLE,
                            "In progress",
                            None,
                            StatusTone::Running,
                            None,
                            |_, _| {},
                        ))
                })
            },
            (320.0, 400.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        for key in ["row-sel", "row-long"] {
            let row_el = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert!(
                (row_el.rect[3] - 37.0).abs() <= 0.5,
                "{key} height must match Solid 37px, got {:?}",
                row_el.rect
            );
        }
        assert!(
            !elements.iter().any(|el| el.role == "status"),
            "selected mission row must not render a duplicate status pill"
        );
    }

    #[test]
    fn header_band_has_no_title_heading_and_danger_toolbar_icon_is_neutral_at_rest() {
        use rune::{Env, Runtime};

        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    let bar = selection_toolbar("Actions")
                        .child(
                            toolbar_icon_button::<()>(
                                &TRASH,
                                "Delete",
                                ActionTone::Danger,
                                false,
                                false,
                                None,
                                |_, _| {},
                            )
                            .key("trash-btn"),
                        )
                        .child(
                            toolbar_icon_button::<()>(
                                &MORE_HORIZONTAL,
                                "More",
                                ActionTone::Neutral,
                                false,
                                false,
                                None,
                                |_, _| {},
                            )
                            .key("more-btn"),
                        );
                    header_band(
                        "Actions",
                        toolbar_icon_button::<()>(
                            &PLUS,
                            "Create",
                            ActionTone::Neutral,
                            false,
                            false,
                            None,
                            |_, _| {},
                        )
                        .key("create-btn"),
                        toolbar_icon_button::<()>(
                            &SETTINGS,
                            "Preferences",
                            ActionTone::Neutral,
                            false,
                            false,
                            None,
                            |_, _| {},
                        )
                        .key("prefs-btn"),
                        toolbar_icon_button::<()>(
                            &REFRESH_CW,
                            "Refresh",
                            ActionTone::Neutral,
                            false,
                            false,
                            None,
                            |_, _| {},
                        )
                        .key("refresh-btn"),
                        bar,
                        None,
                    )
                })
            },
            (320.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        assert!(
            !elements.iter().any(|el| el.role == "heading"),
            "header_band must not render an extra title heading"
        );
        let create = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("create-btn"))
            .unwrap();
        let prefs = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("prefs-btn"))
            .unwrap();
        let refresh = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("refresh-btn"))
            .unwrap();
        assert!(create.rect[0] < prefs.rect[0] && prefs.rect[0] < refresh.rect[0]);
        assert!((create.rect[1] - refresh.rect[1]).abs() <= 1.0);
        assert!(
            create.rect[1] <= 12.0,
            "row 1 must sit at top of header: {:?}",
            create.rect
        );
    }

    #[test]
    fn ba57_and_ba49_mission_row_tooltip_and_reader_layout() {
        use rune::{Env, Runtime};

        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    col()
                        .w_full()
                        .h_full()
                        .child(mission_row::<()>(
                            "row-item".into(),
                            "row-btn".into(),
                            false,
                            Some(row_chevron::<()>(
                                false,
                                false,
                                None,
                                "Expand",
                                None,
                                |_, _| {},
                            )),
                            &FLAG,
                            "Mission alpha",
                            "In progress · today",
                            None,
                            StatusTone::Running,
                            None,
                            |_, _| {},
                        ))
                        .child(
                            reader_header(
                                "Overview",
                                None,
                                None,
                                None,
                                row().size(24.0, 24.0).key("close"),
                            )
                            .key("reader-hdr"),
                        )
                        .child(reader_column(
                            col()
                                .full_width()
                                .separate(Space::Lg)
                                .child(reader_info_row("Mission alpha · In progress"))
                                .child(reader_section_heading("Résumé").key("hdr-summary"))
                                .child(reader_section_heading("Objectif").key("hdr-objective")),
                        ))
                })
            },
            (1200.0, 400.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let t = tokens(true);

        // BA57: mission row has no hover tooltip while keeping accessible description.
        let row_btn = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("row-btn"))
            .expect("mission row button");
        assert_eq!(
            row_btn.help, None,
            "BA57: mission row must not expose hover tooltip"
        );

        // BA49: info icon sits alone below the header band and left-aligned near x=13px.
        let hdr = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("reader-hdr"))
            .expect("reader header");
        let info = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("mission-reader-info"))
            .expect("mission reader info icon");
        assert!(
            info.rect[1] >= hdr.rect[1] + hdr.rect[3],
            "BA49: info icon must sit below the header band: hdr={:?} info={:?}",
            hdr.rect,
            info.rect
        );
        assert!(
            (info.rect[0] - 13.0).abs() <= 2.0,
            "BA49: reader column must be left-aligned near ~13px (not centered at 1200px), got {:?}",
            info.rect
        );

        // BA49: section headings use white body text.
        let summary_hdr = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("hdr-summary"))
            .expect("summary heading");
        assert_eq!(summary_hdr.text_color, Some(t.color("text-primary")));
        assert_eq!(
            summary_hdr.text_style.as_ref().map(|f| (f.size, f.weight)),
            Some((t.text(TextRole::Body).size, t.text(TextRole::Body).weight))
        );
        assert!(
            (summary_hdr.rect[0] - 13.0).abs() <= 2.0,
            "BA49: section heading must sit at ~13px left margin, got {:?}",
            summary_hdr.rect
        );
    }

    #[test]
    fn ba77_past_runs_heading_is_regular_weight_and_rows_use_18px_stride() {
        use rune::{Env, Runtime};

        let runs = vec!["10:00 · Complete".to_owned(), "09:00 · Complete".to_owned()];
        let mut rt = Runtime::new(
            runs,
            |runs, _| {
                layout::with_appearance(true, || {
                    past_runs_section("Past runs", "No past runs yet.", runs)
                })
            },
            (320.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let heading = elements
            .iter()
            .find(|el| el.text.as_deref() == Some("Past runs"))
            .expect("past runs heading");
        assert_eq!(
            heading.text_style.as_ref().map(|f| (f.size, f.weight)),
            Some((12.0, 400.0)),
            "BA77: Past runs heading must be 12px regular weight (400)"
        );
        let row0 = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("mission-calendar-history-0"))
            .expect("first past run row");
        let row1 = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("mission-calendar-history-1"))
            .expect("second past run row");
        let stride = row1.rect[1] - row0.rect[1];
        assert!(
            (stride - 18.0).abs() <= 0.5,
            "BA77: past run rows must advance by 18px (12px * 1.5, 0 gap), got {stride} (row0={:?} row1={:?})",
            row0.rect,
            row1.rect
        );
    }
}
