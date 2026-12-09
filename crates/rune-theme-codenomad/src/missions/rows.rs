use super::{COMPASS, MISSION_GRAPH_WIDTH, StatusTone, status_icon};
use crate::{
    Space,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Align, El, Icon, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

const EMPTY_STATE_MIN_HEIGHT: f32 = 160.0;
const EMPTY_STATE_ICON_SIZE: f32 = 24.0;
const MISSION_ROW_HEIGHT: f32 = 37.0;
const MISSION_ROW_PAD_X: f32 = 6.0;
const MISSION_ROW_INDENT_STEP: f32 = 14.0;
const MISSION_ROW_MAX_INDENT_DEPTH: usize = 6;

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
    mission_row_indented(
        container_key,
        select_key,
        0,
        selected,
        chevron,
        flag_glyph,
        title,
        description,
        help_text,
        status_tone,
        eye_button,
        on_select,
    )
}

/// Indented variant of [`mission_row`] for recursive sub-Mission trees.
/// Depth 0 matches `mission_row` pixel-for-pixel; deeper rows indent by `14px` per level,
/// clamped at depth 6 so narrow panels stay readable.
#[allow(clippy::too_many_arguments)]
pub fn mission_row_indented<S: 'static>(
    container_key: String,
    select_key: String,
    depth: usize,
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
    let leading = chevron.unwrap_or_else(crate::shell::notices::sidebar::row_expander_spacer);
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
    let indent = (depth.min(MISSION_ROW_MAX_INDENT_DEPTH) as f32) * MISSION_ROW_INDENT_STEP;
    let mut line = row()
        .full_width()
        .min_w(0.0)
        .min_h(MISSION_ROW_HEIGHT)
        .center_y()
        .pl(MISSION_ROW_PAD_X + indent)
        .pr(MISSION_ROW_PAD_X)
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
