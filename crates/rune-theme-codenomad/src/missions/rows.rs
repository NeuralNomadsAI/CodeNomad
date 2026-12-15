use super::{COMPASS, MISSION_GRAPH_WIDTH, StatusTone, status_icon};
use crate::{
    Space,
    layout::{Layout, dark},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx};

const EMPTY_STATE_MIN_HEIGHT: f32 = 160.0;
const EMPTY_STATE_ICON_SIZE: f32 = 24.0;
const MISSION_ROW_HEIGHT: f32 = 37.0;
const MISSION_ROW_PAD_X: f32 = 6.0;
const MISSION_ROW_INDENT_STEP: f32 = 14.0;
const MISSION_ROW_MAX_INDENT_DEPTH: usize = 6;

/// Centered empty state matching `.mission-control-state`.
pub fn empty_state(title: &str, detail: Option<&str>) -> El {
    let t = tokens(dark());
    let mut state = crate::feedback::EmptyState::panel(title)
        .icon(&COMPASS, EMPTY_STATE_ICON_SIZE, t.color("accent-primary"))
        .title_color(t.color("text-primary"))
        .pad(Space::Md)
        .min_height(EMPTY_STATE_MIN_HEIGHT);
    if let Some(detail) = detail {
        state = state.detail(detail);
    }
    state.build()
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
        None,
        None,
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
    expanded: Option<bool>,
    pos_in_set: Option<(usize, usize)>,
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
    let dark = dark();
    let t = tokens(dark);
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
    let leading = chevron.unwrap_or_else(crate::shell::notices::sidebar::row_expander_spacer);
    let mut select_btn = crate::list_row::ListRow::tree_item(title, selected)
        .key(select_key)
        .tree_level(depth as u32 + 1)
        .tree_expanded(expanded)
        .maybe_tree_position(pos_in_set)
        .description(description)
        .remaining()
        .gap(t.space(Space::Xs).px())
        .selection(crate::list_row::RowSelection::Transparent)
        .child(status_icon(flag_glyph, status_tone))
        .child(crate::list_row::row_title(title, title_style, title_color))
        .on_press_tx(on_select);
    if let Some(tip) = help_text {
        select_btn = select_btn.help(tip);
    }
    let indent = (depth.min(MISSION_ROW_MAX_INDENT_DEPTH) as f32) * MISSION_ROW_INDENT_STEP;
    let mut line = crate::list_row::selectable_row_shell(
        dark,
        selected,
        crate::list_row::RowSelection::Highlight,
        crate::list_row::RowDivider::BaseOverlay,
        false,
    )
    .min_h(MISSION_ROW_HEIGHT)
    .pl(MISSION_ROW_PAD_X + indent)
    .pr(MISSION_ROW_PAD_X)
    .py(4.0)
    .gap(t.space(Space::Xxs).px())
    .key(container_key)
    .child(leading)
    .child(select_btn.build_for(dark));
    if let Some(eye) = eye_button {
        line = line.child(eye);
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
    pos_in_set: Option<(usize, usize)>,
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
    let dark = dark();
    let t = tokens(dark);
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
        crate::list_row::row_title(title, title_style, title_color)
    };
    if !retired && !selected {
        title_el = title_el.group_color(t.color("text-primary"));
    }
    let leading = rail.unwrap_or_else(|| rune::el().w(MISSION_GRAPH_WIDTH).h(MISSION_ROW_HEIGHT));
    let select_btn = crate::list_row::ListRow::tree_item(title, selected)
        .key(select_key)
        .tree_level(1)
        .maybe_tree_position(pos_in_set)
        .description(description)
        .help(description)
        .remaining()
        .min_height(MISSION_ROW_HEIGHT)
        .padding_insets(
            if unseen_mark.is_some() {
                t.space(Space::Xs).px()
            } else {
                0.0
            },
            0.0,
            6.0,
            0.0,
        )
        .gap(t.space(Space::Xs).px())
        .selection(crate::list_row::RowSelection::Transparent)
        .children(
            unseen_mark
                .is_none()
                .then(|| status_icon(status_glyph, mark_tone)),
        )
        .child(title_el)
        .on_press_tx(on_select)
        .build_for(dark);
    crate::list_row::selectable_row_shell(
        dark,
        selected,
        crate::list_row::RowSelection::Highlight,
        crate::list_row::RowDivider::BaseOverlay,
        false,
    )
    .items_stretch()
    .min_h(MISSION_ROW_HEIGHT)
    .key(container_key)
    .role("group")
    .label(title)
    .description(description)
    .child(leading)
    .children(unseen_mark.map(El::self_center))
    .child(select_btn)
}
