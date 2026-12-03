//! Anchored quick recent-tabs popover opened from the tab-strip `+` button.
//! Mirrors `packages/ui/src/components/new-instance-launcher.tsx` and `recent-tabs-menu.tsx`.
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{Color, El, Icon, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{Placement, popover, scrim_tx};
use std::rc::Rc;

const POPOVER_MAX_WIDTH: f32 = 448.0;
const POPOVER_MIN_WIDTH: f32 = 260.0;
const LIST_MAX_HEIGHT: f32 = 448.0;
const POPOVER_GUTTER: f32 = 6.0;
const HEADER_ACTION_SIZE: f32 = 28.0;

pub use crate::icons::FOLDER;
pub use crate::settings::icons::SERVER as SIDECAR;

/// Square bordered Hourglass button in the popover header (Temporary tab).
pub fn temporary_button<S: 'static>(
    key: &'static str,
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let glyph = t.length(Length::Icon).px();
    let mut btn = el()
        .key(key)
        .size(HEADER_ACTION_SIZE, HEADER_ACTION_SIZE)
        .center()
        .radius(0.0)
        .fill(Color::TRANSPARENT)
        .border(1.0, t.color("border-base"))
        .role("button")
        .label(label)
        .help(label)
        .disabled(disabled)
        .child(
            icon(&super::icons::HOURGLASS, glyph)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-secondary")
                })
                .a11y_hidden(),
        );
    if !disabled {
        let action = Rc::new(on_press);
        let press = action.clone();
        btn = btn
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(layout::enter_action(action));
    }
    btn
}

/// Anchored popover directly under `+`: header (`Recent tabs` + optional hourglass),
/// `--surface-field` search row, and scrollable recent rows.
#[allow(clippy::too_many_arguments)]
pub fn popover<S: 'static>(
    key: &'static str,
    scrim_key: &'static str,
    anchor: &str,
    title: &str,
    description: &str,
    viewport: (f32, f32),
    header_action: Option<El>,
    search_field: El,
    list_key: &'static str,
    rows: Vec<El>,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - 16.0).clamp(POPOVER_MIN_WIDTH, POPOVER_MAX_WIDTH);
    let list_max_height = (vh - 140.0).clamp(160.0, LIST_MAX_HEIGHT);
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let glyph = t.length(Length::Icon).px();

    let title_size = t.number("font-size-sm").px();
    let title_style = TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh((title_size * t.number("line-height-normal").px()).ceil());

    let mut header = row()
        .key("new-instance-launcher-header")
        .full_width()
        .min_h(40.0)
        .px(pad_x)
        .py(pad_y)
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
        .border_layout()
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some(action) = header_action {
        header = header.child(action);
    }

    let search_row = row()
        .key("new-instance-launcher-search-row")
        .full_width()
        .px(pad_x)
        .py(pad_y)
        .center_y()
        .separate(Space::Sm)
        .fill(t.color("surface-field"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
        .border_layout()
        .child(
            icon(&super::icons::SEARCH, glyph)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(search_field.remaining());

    let list = col()
        .key(list_key)
        .role("list")
        .label(title)
        .full_width()
        .min_h(0.0)
        .max_h(list_max_height)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows);

    let surface = col()
        .key(key)
        .role("dialog")
        .label(title)
        .description(description)
        .w(width)
        .radius(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .preserve_focus_on_press(true)
        .on_press(|_: &mut S| {})
        .on_key(on_key)
        .child(header)
        .child(search_row)
        .child(list);

    layer.push(scrim_tx(scrim_key, on_dismiss));
    let elevated = k.elevate(surface, &k.elevation.md);
    layer.push(
        popover::anchored(&k, elevated, anchor, Placement::BottomStart, POPOVER_GUTTER)
            .transition(rune::Transition::none()),
    );
}

#[allow(clippy::too_many_arguments)]
pub fn recent_row<S: 'static>(
    key: String,
    glyph: &'static Icon,
    name: &str,
    source_prefix: Option<&str>,
    subtitle: &str,
    literal_subtitle: bool,
    a11y_label: &str,
    help: &str,
    selected: bool,
    disabled: bool,
    trailing: Option<El>,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_pointer_move: impl Fn(&mut S, (f32, f32)) + 'static,
    on_select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let icon_size = t.length(Length::Icon).px();

    let name_size = t.number("font-size-sm").px();
    let name_style = TextStyle::new(name_size, t.number("font-weight-semibold").px())
        .lh((name_size * t.number("line-height-normal").px()).ceil());

    let mut path_row = row().full_width().center_y().min_w(0.0);
    if let Some(prefix) = source_prefix {
        path_row = path_row.child(
            text(prefix)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate(),
        );
    }
    let mut sub = text(subtitle)
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .truncate()
        .grow(1.0)
        .shrink()
        .min_w(0.0);
    if literal_subtitle {
        sub = sub.literal_direction();
    }
    path_row = path_row.child(sub);

    let details = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(name)
                .font(name_style)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .truncate(),
        )
        .child(path_row);

    let mut primary = row()
        .key(key)
        .role("button")
        .label(a11y_label)
        .help(help)
        .disabled(disabled)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .px(pad_x)
        .py(pad_y)
        .child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(details);

    if selected {
        primary = primary.fill(t.color("menu-item-selected-bg"));
    }
    if !disabled {
        let action = Rc::new(on_select);
        let press = action.clone();
        primary = primary
            .hover(if selected {
                t.color("menu-item-selected-bg")
            } else {
                t.color("menu-item-hover-bg")
            })
            .on_hover_change(on_hover)
            .on_pointer_move(move |s, p| on_pointer_move(s, (p.x, p.y)))
            .on_press_tx(move |s, tx| press(s, tx))
            .on_key(layout::enter_action(action));
    }

    let mut line = row()
        .role("listitem")
        .full_width()
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-row"))
        .border_layout()
        .child(primary);
    if selected {
        line = line.fill(t.color("menu-item-selected-bg"));
    }
    if let Some(trailing) = trailing {
        line = line
            .child(trailing)
            .child(el().w(pad_x).h(1.0).a11y_hidden());
    }
    line
}

pub fn trailing_meta(relative_time: Option<&str>, open_elsewhere: Option<&str>) -> Option<El> {
    if relative_time.is_none() && open_elsewhere.is_none() {
        return None;
    }
    let t = tokens(layout::dark());
    let mut meta = row().center_y().separate(Space::Xs);
    if let Some(rel) = relative_time {
        meta = meta.child(
            text(rel)
                .text_role(TextRole::Small)
                .color(t.color("text-muted")),
        );
    }
    if open_elsewhere.is_some() {
        meta = meta.child(
            el().size(8.0, 8.0)
                .radius(4.0)
                .fill(t.color("status-success"))
                .a11y_hidden(),
        );
    }
    Some(meta)
}

pub fn empty_state(message: &str) -> El {
    let t = tokens(layout::dark());
    row().full_width().pad(Space::Md).child(
        text(message)
            .text_role(TextRole::Body)
            .color(t.color("text-muted")),
    )
}
