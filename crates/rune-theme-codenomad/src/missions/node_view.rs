//! Node view of a Mission inside the Mission Reader: fixed-size task cards joined by dependency
//! curves, at natural size in a viewport that scrolls both ways.
use super::{StatusTone, mirror_x, status_icon};
use crate::{
    Space, TextRole,
    layout::{Layout, dark},
    list_row::{ListRow, RowActivation, RowSelection},
    primitives::enter_or_space_action,
    segmented::{SegmentedActivation, kit_fit},
    tokens,
};
use rune::{El, Icon, LineCap, Path, Shape, Tx, canvas, col, row, text};
use std::rc::Rc;

const NODE_WIDTH: f32 = 224.0;
const NODE_HEIGHT: f32 = 64.0;
const COLUMN_GAP: f32 = 20.0;
const ROW_GAP: f32 = 44.0;
const LINK_WIDTH: f32 = 1.5;
const LINK_OPACITY: f32 = 0.6;
const ARROW: f32 = 4.0;

/// Column (fractional when a row is centered) and row of a card.
pub type NodePlace = [f32; 2];

/// Pick between the written summary and the node view.
pub fn reader_mode_switch<S: 'static>(
    label: &str,
    options: [&str; 2],
    selected: usize,
    locale: &str,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    kit_fit(
        Some("mission-reader-mode"),
        label,
        &options,
        Some(selected),
        false,
        SegmentedActivation::ExplicitCommit,
        Some(locale),
        choose,
    )
    .shrink()
}

#[allow(clippy::too_many_arguments)]
pub fn task_node<S: 'static>(
    key: String,
    glyph: &'static Icon,
    tone: StatusTone,
    retired: bool,
    title: &str,
    detail: &str,
    description: &str,
    help: &str,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let ink = t.color(if retired {
        "text-muted"
    } else {
        "text-primary"
    });
    let name = if retired {
        rune::rich(title, Vec::new()).strikes([(0, title.len(), Some(ink))])
    } else {
        text(title)
    };
    let words = col()
        .remaining()
        .min_w(0.0)
        .child(
            name.font(t.text_tight(TextRole::Small))
                .color(ink)
                .max_lines(2),
        )
        .child(
            text(detail)
                .font(t.text_tight(TextRole::Caption))
                .color(t.color("text-muted"))
                .truncate(),
        );
    let on_press = Rc::new(on_press);
    let on_key = enter_or_space_action(on_press.clone());
    let press = ListRow::button(title)
        .key(key)
        .description(description)
        .help(help)
        .selection(RowSelection::None)
        .min_height(NODE_HEIGHT)
        .padding(t.space(Space::Sm).px(), t.space(Space::Xs).px())
        .gap(t.space(Space::Sm).px())
        .child(status_icon(glyph, tone))
        .child(words)
        .activation(RowActivation::None)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build_for(dark)
        .on_key(on_key);
    row()
        .w(NODE_WIDTH)
        .h(NODE_HEIGHT)
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .child(press)
}

/// Cards at their places, over one curve per `(from, to)` pair of card indices.
pub fn node_view(
    label: &str,
    nodes: Vec<(NodePlace, El)>,
    links: &[(usize, usize)],
    size: [usize; 2],
    rtl: bool,
) -> El {
    let t = tokens(dark());
    let margin = t.space(Space::Md).px();
    let extent = |count: usize, side: f32, gap: f32| {
        2.0 * margin + count as f32 * (side + gap) - if count > 0 { gap } else { 0.0 }
    };
    let width = extent(size[0], NODE_WIDTH, COLUMN_GAP);
    let height = extent(size[1], NODE_HEIGHT, ROW_GAP);
    let corner = |[column, line]: NodePlace| {
        let x = margin + column * (NODE_WIDTH + COLUMN_GAP);
        [
            mirror_x(width, x, NODE_WIDTH, rtl),
            margin + line * (NODE_HEIGHT + ROW_GAP),
        ]
    };
    let ink = t.color("text-muted").alpha(LINK_OPACITY);
    let mut lines = Shape::new();
    for &(from, to) in links {
        let ([x1, y1], [x2, y2]) = (corner(nodes[from].0), corner(nodes[to].0));
        let start = [x1 + NODE_WIDTH / 2.0, y1 + NODE_HEIGHT];
        let tip = [x2 + NODE_WIDTH / 2.0, y2];
        let end = [tip[0], tip[1] - ARROW];
        let bend = ((end[1] - start[1]) / 2.0).max(ROW_GAP / 2.0);
        let path = Path::new().move_to(start).cubic_to(
            [start[0], start[1] + bend],
            [end[0], end[1] - bend],
            end,
        );
        lines = lines
            .stroke_path(&path, LINK_WIDTH, LineCap::Butt, ink)
            .fill(
                vec![
                    [tip[0] - ARROW, end[1] - ARROW],
                    [tip[0] + ARROW, end[1] - ARROW],
                    tip,
                ],
                ink,
            );
    }
    let mut board = col().w(width).h(height).min_w(width).min_h(height).child(
        canvas(lines)
            .absolute(0.0, 0.0)
            .unmirrored()
            .size(width, height)
            .a11y_hidden(),
    );
    for (place, node) in nodes {
        let [x, y] = corner(place);
        // `corner` already mirrors `x` to match the physical `canvas(lines)` coordinates.
        // `.unmirrored()` prevents RTL layout from mirroring the card's inset a second time
        // while keeping the card's own subtree in RTL.
        board = board.child(node.absolute(x, y).unmirrored());
    }
    col()
        .key("mission-node-view")
        .role("group")
        .label(label)
        .full_width()
        .remaining()
        .scroll_xy()
        .child(board)
        .hover_scrollbars_xy()
}
