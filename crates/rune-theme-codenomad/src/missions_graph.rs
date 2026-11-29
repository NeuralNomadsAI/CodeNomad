//! Theme primitives for the Missions topological task dependency graph (`mission-graph.tsx` parity).
use super::{
    ARROW_RIGHT, GIT_BRANCH, LINK_2, LIST, StatusTone, chip, status_badge, status_colors,
    status_icon,
};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{Color, El, Icon, TextStyle, Tx, col, icon, row, text};
use std::rc::Rc;

const TOGGLE_ICON_SIZE: f32 = 13.0;
const TOGGLE_HEIGHT: f32 = 26.0;
const GRAPH_COLUMN_WIDTH: f32 = 224.0;
const CONNECTOR_WIDTH: f32 = 26.0;
const CONNECTOR_LINE_WIDTH: f32 = 14.0;
const EDGE_ICON_SIZE: f32 = 11.0;
const STAGE_BADGE_HEIGHT: f32 = 18.0;

/// Visual emphasis for inter-stage dependency rails.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectorTone {
    /// All edges leaving the previous stage are satisfied (source completed).
    Satisfied,
    /// Edges lead into an actionable frontier stage.
    Frontier,
    /// Neutral pending/waiting edges.
    Pending,
    /// Cycle fallback edge indicator.
    Cycle,
}

/// Compact square segmented List / Graph mode switch rendered above Mission tasks.
pub fn task_view_toggle<S: 'static>(
    group_label: &str,
    list_label: &str,
    graph_label: &str,
    graph_active: bool,
    on_list: impl Fn(&mut S, &mut Tx) + 'static,
    on_graph: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let list_action = Rc::new(on_list);
    let graph_action = Rc::new(on_graph);
    let list_btn = segment_button(
        "mission-tasks-mode-list",
        &LIST,
        list_label,
        !graph_active,
        list_action,
    );
    let graph_btn = segment_button(
        "mission-tasks-mode-graph",
        &GIT_BRANCH,
        graph_label,
        graph_active,
        graph_action,
    );
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .gap(t.space(Space::Xs).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(
            row()
                .shrink()
                .min_w(0.0)
                .role("group")
                .label(group_label)
                .border(1.0, t.color("border-base"))
                .fill(t.color("surface-control"))
                .child(list_btn)
                .child(graph_btn),
        )
}

fn segment_button<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    active: bool,
    action: Rc<dyn Fn(&mut S, &mut Tx)>,
) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = if active {
        t.number("font-weight-semibold").px()
    } else {
        t.number("font-weight-medium").px()
    };
    let fg = if active {
        t.color("text-primary")
    } else {
        t.color("text-secondary")
    };
    let glyph_color = if active {
        t.color("accent-primary")
    } else {
        t.color("text-secondary")
    };
    let press = action.clone();
    let key_action = Rc::new(move |s: &mut S, tx: &mut Tx| action(s, tx));
    let mut btn = row()
        .key(key)
        .h(TOGGLE_HEIGHT)
        .center_y()
        .px(t.space(Space::Sm).px())
        .gap(t.space(Space::Xxs).px())
        .role("button")
        .label(label)
        .help(label)
        .checked(active)
        .focusable(true)
        .child(
            icon(glyph, TOGGLE_ICON_SIZE)
                .color(glyph_color)
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(TextStyle::new(size, weight))
                .color(fg)
                .truncate()
                .a11y_hidden(),
        )
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(key_action));
    if active {
        btn = btn
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else {
        btn = btn.hover(t.color("surface-hover-overlay"));
    }
    btn
}

/// Horizontally scrollable viewport holding topological stage columns and connectors.
pub fn graph_viewport(label: &str, columns: Vec<El>) -> El {
    let t = tokens(dark());
    let mut track = row()
        .min_w(0.0)
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Xxs).px());
    for column in columns {
        track = track.child(column);
    }
    col()
        .key("mission-tasks-graph")
        .full_width()
        .min_w(0.0)
        .role("region")
        .label(label)
        .scroll_x()
        .child(track)
}

/// Single topological stage column (rank/round) containing parallel task nodes.
pub fn graph_stage_column(
    key: String,
    region_label: &str,
    stage_number: &str,
    count_label: &str,
    frontier_highlight: bool,
    cycle_warning: bool,
    nodes: Vec<El>,
) -> El {
    let t = tokens(dark());
    let accent_top = if cycle_warning {
        t.color("status-warning")
    } else if frontier_highlight {
        t.color("accent-primary")
    } else {
        t.color("border-base")
    };
    let badge_bg = if cycle_warning {
        t.color("status-starting-bg")
    } else if frontier_highlight {
        t.color("list-item-highlight-bg")
    } else {
        t.color("badge-neutral-bg")
    };
    let badge_fg = if cycle_warning {
        t.color("status-warning")
    } else if frontier_highlight {
        t.color("accent-primary")
    } else {
        t.color("text-secondary")
    };
    let size = t.number("font-size-xs").px();
    let stage_badge = row()
        .h(STAGE_BADGE_HEIGHT)
        .center_y()
        .px(t.space(Space::Xs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(badge_bg)
        .child(
            text(stage_number)
                .font(TextStyle::new(size, t.number("font-weight-semibold").px()))
                .color(badge_fg),
        );
    let header = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(stage_badge)
        .child(row().remaining())
        .child(chip(count_label));
    let mut stack = col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Xs)
        .separate(Space::Xs);
    for node in nodes {
        stack = stack.child(node);
    }
    let mut card = col()
        .key(key)
        .w(GRAPH_COLUMN_WIDTH)
        .min_w(GRAPH_COLUMN_WIDTH)
        .max_w(GRAPH_COLUMN_WIDTH)
        .role("region")
        .label(region_label)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-muted"));
    if frontier_highlight || cycle_warning {
        card = card.child(row().full_width().h(2.0).fill(accent_top).a11y_hidden());
    }
    card.child(header).child(stack)
}

/// Directional flow connector placed between adjacent topological stages.
pub fn graph_stage_connector(edge_count: usize, tone: ConnectorTone) -> El {
    let t = tokens(dark());
    let color: Color = match tone {
        ConnectorTone::Satisfied => t.color("status-ready-fg"),
        ConnectorTone::Frontier => t.color("accent-primary"),
        ConnectorTone::Cycle => t.color("status-warning"),
        ConnectorTone::Pending => t.color("text-muted"),
    };
    let mut rail = col()
        .w(CONNECTOR_WIDTH)
        .min_w(CONNECTOR_WIDTH)
        .max_w(CONNECTOR_WIDTH)
        .center()
        .py(t.space(Space::Md).px())
        .separate(Space::Xxs)
        .a11y_hidden()
        .child(
            row()
                .w(CONNECTOR_LINE_WIDTH)
                .h(1.0)
                .fill(color)
                .opacity(0.65),
        )
        .child(icon(&ARROW_RIGHT, TOGGLE_ICON_SIZE).color(color));
    if edge_count > 0 {
        let count_text = edge_count.to_string();
        let size = t.number("font-size-xs").px();
        rail = rail.child(
            text(&count_text)
                .font(TextStyle::new(size, t.number("font-weight-medium").px()))
                .color(color),
        );
    }
    rail
}

/// Interactive task node card inside a topological stage column.
#[allow(clippy::too_many_arguments)]
pub fn graph_node_card<S: 'static>(
    key: String,
    selected: bool,
    frontier: bool,
    retired: bool,
    in_cycle: bool,
    status_glyph: &'static Icon,
    status_tone: StatusTone,
    title: &str,
    status_label: &str,
    role_label: Option<&str>,
    depends_on: Option<&str>,
    unblocks: Option<&str>,
    omitted_note: Option<&str>,
    description: &str,
    help_text: &str,
    conversation_button: Option<El>,
    on_select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let is_dark = dark();
    let t = tokens(is_dark);
    let (_, status_accent) = status_colors(status_tone, is_dark);
    let left_bar = if in_cycle {
        t.color("status-warning")
    } else if frontier {
        t.color("accent-primary")
    } else {
        status_accent
    };
    let title_size = t.number("font-size-xs").px();
    let title_weight = if selected || frontier {
        t.number("font-weight-semibold").px()
    } else {
        t.number("font-weight-medium").px()
    };
    let title_style = TextStyle::new(title_size, title_weight)
        .lh(title_size * t.number("line-height-tight").px());
    let title_color = if retired {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let top_row = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(status_icon(status_glyph, status_tone))
        .child(
            text(title)
                .font(title_style)
                .color(title_color)
                .wrap_anywhere()
                .remaining()
                .min_w(0.0),
        );
    let mut badges = row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Xxs).px())
        .child(status_badge(status_label, status_tone));
    if let Some(role) = role_label {
        badges = badges.child(chip(role));
    }
    let action = Rc::new(on_select);
    let press = action.clone();
    let mut select_body = col()
        .full_width()
        .min_w(0.0)
        .pad(Space::Xs)
        .separate(Space::Xxs)
        .role("button")
        .label(title)
        .description(description)
        .help(help_text)
        .focusable(true)
        .focus_selected(selected)
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(action))
        .key(key)
        .child(top_row)
        .child(badges);
    if let Some(deps) = depends_on {
        select_body = select_body.child(edge_line(&LINK_2, deps, t.color("text-muted")));
    }
    if let Some(out) = unblocks {
        select_body = select_body.child(edge_line(&ARROW_RIGHT, out, t.color("text-secondary")));
    }
    if let Some(omitted) = omitted_note {
        select_body = select_body.child(
            text(omitted)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .wrap_anywhere(),
        );
    }
    let mut inner = col().remaining().min_w(0.0).child(select_body);
    if let Some(conv) = conversation_button {
        inner = inner.child(
            row()
                .full_width()
                .min_w(0.0)
                .px(t.space(Space::Xs).px())
                .pb(t.space(Space::Xxs).px())
                .child(row().remaining())
                .child(conv),
        );
    }
    let mut shell = row()
        .full_width()
        .min_w(0.0)
        .hover(t.color("surface-hover-overlay"))
        .child(col().w(3.0).fill(left_bar).a11y_hidden())
        .child(inner);
    if selected {
        shell = shell
            .fill(t.color("list-item-highlight-bg"))
            .border(1.0, t.color("list-item-highlight-border"));
    } else if frontier {
        shell = shell
            .fill(t.color("surface-canvas"))
            .border(1.0, t.color("border-base"));
    } else {
        shell = shell
            .fill(t.color("surface-canvas"))
            .border(1.0, t.color("border-muted"));
    }
    if retired {
        shell = shell.opacity(0.72);
    }
    shell
}

fn edge_line(glyph: &'static Icon, label: &str, color: Color) -> El {
    let t = tokens(dark());
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xxs).px())
        .child(icon(glyph, EDGE_ICON_SIZE).color(color).a11y_hidden())
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(color)
                .wrap_anywhere()
                .remaining()
                .min_w(0.0),
        )
}
