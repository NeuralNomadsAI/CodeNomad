//! Workspace row geometry from the Solid tree; its owner supplies actions and input policy.
use crate::{Space, layout::Layout, tokens};
use rune::{El, Icon, TextStyle, icon};
#[path = "workspace_tree_icons.rs"]
pub mod icons;
#[path = "workspace_tree_search.rs"]
pub mod search;

pub use rune_kit::headless::tree::{TreeNavAction, TreeNodeState, decode_tree_key};

pub struct Row<'a> {
    pub label: &'a str,
    pub depth: u32,
    pub selected: bool,
    pub expanded: Option<bool>,
    pub pos_in_set: Option<(usize, usize)>,
    pub icon: &'static Icon,
    pub busy: bool,
    pub actions: Option<El>,
}

pub fn entry_icon(name: &str, expanded: Option<bool>) -> &'static Icon {
    if let Some(expanded) = expanded {
        return if expanded {
            &icons::FOLDER_OPEN
        } else {
            &icons::FOLDER
        };
    }
    let Some((_, ext)) = name.rsplit_once('.') else {
        return &icons::FILE;
    };
    let bytes = ext.as_bytes();
    if bytes.len() > 4 {
        return &icons::FILE;
    }
    let mut buf = [0u8; 4];
    for (dst, &src) in buf.iter_mut().zip(bytes) {
        *dst = src.to_ascii_lowercase();
    }
    match &buf[..bytes.len()] {
        b"png" | b"jpg" | b"jpeg" | b"gif" | b"webp" | b"svg" | b"ico" | b"bmp" | b"avif" => {
            &icons::IMAGE
        }
        b"md" | b"mdx" | b"txt" | b"rst" => &icons::FILE_TEXT,
        b"ts" | b"tsx" | b"js" | b"jsx" | b"json" | b"yaml" | b"yml" | b"css" | b"html" | b"py"
        | b"rs" | b"sh" => &icons::FILE_CODE,
        _ => &icons::FILE,
    }
}

pub fn root(name: &str, directory: &str) -> El {
    let t = tokens(crate::layout::dark());
    let size = t.number("font-size-sm").px();
    rune::row()
        .w_full()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .help(directory)
        .child(icon(&icons::FOLDER_OPEN, t.metric("workspaceRoot", "glyph").px()).a11y_hidden())
        .child(crate::layout::own_direction(
            rune::text(name).truncate().font(
                TextStyle::new(size, t.number("font-weight-medium").px())
                    .lh(size * t.number("line-height-normal").px()),
            ),
            name,
        ))
}

pub fn workspace_body(header: El, tree: El, status: Vec<El>) -> El {
    rune::col()
        .py(tokens(crate::layout::dark()).space(Space::Sm).px())
        .full_width()
        .child(header)
        .child(tree)
        .children(status)
}

fn row_label_style(t: &crate::Tokens) -> TextStyle {
    let m = |name| t.metric("workspaceRow", name).px();
    TextStyle::new(m("fontSize"), m("fontWeight")).lh(m("lineHeight"))
}

const INDENT_LANE_FRACTION: f32 = 1.0 / 3.0;

pub fn action_budget(label: &str, depth: usize, busy: bool, actions: f32, rtl: bool) -> f32 {
    let t = tokens(crate::layout::dark());
    let m = |name| t.metric("workspaceRow", name).px();
    let direction = if rtl {
        rune::Direction::Rtl
    } else {
        rune::Direction::Ltr
    };
    let label_width = rune::text::measure_with(
        label,
        &[],
        row_label_style(t),
        None,
        rune::text::RichLayoutOptions::new().direction(direction),
    )
    .0;
    let content = m("icon")
        + (3.0 + f32::from(u8::from(busy))) * m("columnGap")
        + if busy { m("busy") } else { 0.0 }
        + label_width
        + actions;
    // At the fit threshold the lane takes its fraction of (content + lane),
    // subject to the same chevron minimum and depth maximum as the row.
    let lane = (content * INDENT_LANE_FRACTION / (1.0 - INDENT_LANE_FRACTION))
        .clamp(m("chevron"), m("chevron") + depth as f32 * m("step"));
    m("base") + m("paddingInlineEnd") + lane + content
}

pub fn action_glyph(glyph: &'static Icon) -> El {
    icon(
        glyph,
        tokens(crate::layout::dark())
            .metric("fileRowActionGlyph", "width")
            .px(),
    )
}

pub type ActionGlyph = &'static Icon;

/// Virtualized workspace tree rows with scroll anchoring disabled (`no_scroll_anchor`),
/// so expanding/collapsing folders or updating row states never shifts the scroll position.
pub fn rows<S: 'static>(
    count: usize,
    key: impl for<'a> Fn(&'a S, usize) -> std::borrow::Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
) -> El {
    let overrides = crate::theme_context::capture_overrides();
    let estimated_height = tokens(crate::layout::dark())
        .metric("workspaceRow", "minHeight")
        .px();
    rune::col()
        .w_full()
        .growth(rune::GrowthSpec::default())
        .no_scroll_anchor()
        .instant_changes()
        .virtual_rows(count, estimated_height, key, move |state, index| {
            crate::theme_context::with_captured_overrides(overrides.as_ref(), || {
                build(state, index)
            })
        })
}

pub fn row(rtl: bool, row: Row<'_>) -> El {
    let dark = crate::layout::dark();
    let t = tokens(dark);
    let m = |name| t.metric("workspaceRow", name).px();
    let indent = row.depth as f32 * m("step");
    let end = m("paddingInlineEnd");
    let ink = t.color(if row.selected {
        "text-primary"
    } else {
        "text-secondary"
    });
    let muted = t.color("text-muted");
    let mut e = crate::list_row::apply_focus_ring(
        crate::list_row::tree_item_aria(
            rune::row(),
            Some(row.label),
            row.depth.max(1),
            row.expanded,
            row.selected,
            row.pos_in_set,
        )
        .dir(if rtl {
            rune::Direction::Rtl
        } else {
            rune::Direction::Ltr
        })
        .busy(row.busy)
        .w_full()
        .min_h(m("minHeight"))
        .pt(m("paddingTop"))
        .pb(m("paddingBottom"))
        .pl(m("base"))
        .pr(end)
        .gap(m("columnGap"))
        .center_y()
        .focusable(true)
        .hover_group(),
        dark,
        crate::list_row::RowFocusRing::Accent,
    );
    if row.selected {
        e = e.fill(t.color("selection-neutral-strong-bg"));
    }
    let lane = match row.expanded {
        Some(open) => crate::disclosure::chevron(open, m("chevron")).color(muted),
        None => rune::el().w(m("chevron")),
    };
    let label = crate::layout::own_direction(
        crate::list_row::row_title(row.label, row_label_style(t), ink),
        row.label,
    );
    e = e
        .children((!row.selected).then(|| {
            rune::el()
                .key("rollover")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .fill(t.color("surface-hover-overlay"))
                .group_opacity(0.0, 1.0)
                .a11y_hidden()
        }))
        // Bound the visual indent by the panel width while retaining the full tree level.
        .child(
            rune::row()
                .w_frac(INDENT_LANE_FRACTION)
                .min_w(m("chevron"))
                .max_w(indent + m("chevron"))
                .justify_end()
                .child(lane.key("chevron").a11y_hidden()),
        )
        .child(
            icon(row.icon, m("icon"))
                .key("icon")
                .color(muted)
                .a11y_hidden(),
        )
        .child(label.key("label").a11y_hidden());
    if row.busy {
        e = e.child(
            crate::loading::LoadingIndicator::spinner()
                .size(crate::loading::LoaderSize::Custom(m("busy")))
                .seconds(m("spinSeconds") as f64)
                .color(muted)
                .key("busy")
                .build_for(dark),
        );
    }
    e.children(row.actions)
}

#[cfg(test)]
#[path = "workspace_tree_tests.rs"]
mod tests;
