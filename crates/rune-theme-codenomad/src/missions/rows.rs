use super::{
    CHEVRON_RIGHT, COMPASS, Glyph, MISSION_GRAPH_WIDTH, StatusTone, TOOLBAR_BUTTON_SIZE,
    status_icon,
};
use crate::{
    Space,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Align, El, Icon, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

const EMPTY_STATE_MIN_HEIGHT: f32 = 160.0;
const EMPTY_STATE_ICON_SIZE: f32 = 24.0;
const CHEVRON_SLOT_WIDTH: f32 = 20.0;
const MISSION_ROW_HEIGHT: f32 = 37.0;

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
    let base = if activity.is_some() {
        &ACTIVE_RIGHT
    } else {
        &CHEVRON_RIGHT
    };
    let mut glyph = crate::disclosure::glyph(base, expanded, 14.0, false);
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
    // Mission row titles stay normal weight (regular 400) even when selected/expanded,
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
        .role("treeitem")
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
        .role("treeitem")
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
        .role("group")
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
