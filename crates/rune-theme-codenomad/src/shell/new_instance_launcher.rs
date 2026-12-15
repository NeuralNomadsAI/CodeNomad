//! Anchored quick recent-tabs popover opened from the tab-strip `+` button.
//! Mirrors `packages/ui/src/components/new-instance-launcher.tsx` and `recent-tabs-menu.tsx`.
use super::popover::{PopoverElevation, PopoverTransition, mount_scrim_popover};
use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    list_row::{ListRow, RowDivider, RowSelection, apply_divider},
    search_field::SearchField,
    tokens,
};
use rune::{El, Icon, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::Placement;

const POPOVER_MAX_WIDTH: f32 = 448.0;
const POPOVER_MIN_WIDTH: f32 = 260.0;
const LIST_MAX_HEIGHT: f32 = 448.0;
const POPOVER_GUTTER: f32 = 6.0;
const HEADER_ACTION_SIZE: f32 = 28.0;

pub use crate::icons::FOLDER;
pub use crate::icons::GLOBE as SIDECAR;

/// Square bordered Hourglass button in the popover header (Temporary tab).
pub fn temporary_button<S: 'static>(
    key: &'static str,
    label: &str,
    disabled: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    crate::icon_button::IconButton::action(&super::icons::HOURGLASS, label)
        .key(key)
        .size(HEADER_ACTION_SIZE)
        .icon_size(t.length(Length::Icon).px())
        .surface(crate::icon_button::IconButtonSurface::Bordered {
            fill_role: "surface-control",
            border_width: 1.0,
        })
        .disabled(disabled)
        .activate_on_space(false)
        .on_press_tx(on_press)
        .build_for(dark)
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
    search_field: rune_kit::TextInput,
    search_key: &str,
    clear_label: Option<&str>,
    on_clear: impl Fn(&mut S, &mut Tx) + 'static,
    list_key: &'static str,
    rows: Vec<El>,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let vw = if viewport.0 > 0.0 { viewport.0 } else { 1400.0 };
    let vh = if viewport.1 > 0.0 { viewport.1 } else { 900.0 };
    let width = (vw - 16.0).clamp(POPOVER_MIN_WIDTH, POPOVER_MAX_WIDTH);
    let list_max_height = (vh - 140.0).clamp(160.0, LIST_MAX_HEIGHT);
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();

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

    let search_row = SearchField::row(search_field, search_key)
        .row_key("new-instance-launcher-search-row")
        .clear_button(
            clear_label.is_some(),
            clear_label.unwrap_or_default(),
            on_clear,
        )
        .bottom_border("border-row")
        .build();

    let list = col()
        .key(list_key)
        .role("listbox")
        .label(title)
        .full_width()
        .min_h(0.0)
        .max_h(list_max_height)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .hover_scrollbar();

    let surface = crate::window_frame::WindowFrame::new(title)
        .key(key)
        .description(description)
        .width_px(width)
        .header(header)
        .child(search_row)
        .child(list)
        .build_surface()
        .preserve_focus_on_press(true)
        .on_press(|_: &mut S| {})
        .on_key(on_key);

    mount_scrim_popover(
        surface,
        scrim_key,
        anchor,
        Placement::BottomStart,
        POPOVER_GUTTER,
        None,
        PopoverElevation::Panel,
        PopoverTransition::None,
        on_dismiss,
        layer,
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

    let primary = ListRow::option(a11y_label, selected)
        .key(key)
        .selection(RowSelection::Transparent)
        .help(help)
        .disabled(disabled)
        .remaining()
        .gap(t.space(Space::Sm).px())
        .padding(pad_x, pad_y)
        .child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(details)
        .on_press_tx(on_select)
        .build_for(dark);

    // The option and its trailing action share one full-width highlight.
    let mut line = apply_divider(
        row().full_width().center_y().child(primary),
        dark,
        RowDivider::Subtle,
    );
    if selected {
        line = line.fill(t.color("menu-item-selected-bg"));
    }
    if !disabled {
        line = line
            .hover_tracks_bounds()
            .on_hover_change(on_hover)
            .on_pointer_move(move |s, p| on_pointer_move(s, (p.x, p.y)));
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
        meta = meta
            .child(crate::status_dot::StatusDot::new(crate::status_dot::DotTone::Success).build());
    }
    Some(meta)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn recent_list_exposes_the_highlighted_option() {
        let mut rt = Runtime::new(
            "Alpha",
            |s, cx| {
                layout::render(cx, |_| {
                    col()
                        .role("listbox")
                        .children(["Alpha", "Beta"].map(|name| {
                            recent_row::<&str>(
                                name.into(),
                                &FOLDER,
                                name,
                                None,
                                "/tmp",
                                true,
                                name,
                                name,
                                name == *s,
                                false,
                                None,
                                |_, _, _| {},
                                |_, _| {},
                                |_, _| {},
                            )
                        }))
                })
            },
            (800.0, 600.0),
            Env::new(false, 1.0),
        );
        for selected in ["Alpha", "Beta"] {
            rt.update(|s, _| *s = selected);
            rt.frame(0.016);
            let nodes: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
            for name in ["Alpha", "Beta"] {
                let item = nodes.iter().find(|e| e["t"] == name).unwrap();
                assert_eq!(item["o"], "option");
                assert_eq!(item["se"], name == selected);
            }
        }
    }

    #[test]
    fn popover_uses_anchored_scrim_and_returns_focus_on_unmount() {
        struct State {
            open: bool,
            anchor_mounted: bool,
            query: rune::TextEdit,
            outside_hits: usize,
        }

        let mut rt = Runtime::new(
            State {
                open: true,
                anchor_mounted: true,
                query: rune::TextEdit::new(""),
                outside_hits: 0,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    if s.open {
                        let search = layout::hinted_field(&s.query, "Filter")
                            .label("Filter recents")
                            .on_edit(|s: &mut State| &mut s.query);
                        popover(
                            "launcher-dialog",
                            "launcher-scrim",
                            "new-tab-btn",
                            "Recent tabs",
                            "Open a recent workspace",
                            (640.0, 480.0),
                            None,
                            search,
                            "launcher-search",
                            None,
                            |_: &mut State, _| {},
                            "launcher-list",
                            Vec::new(),
                            |_: &mut State, _, _| false,
                            |s: &mut State, _| s.open = false,
                            &mut layers,
                        );
                    }
                    let root = col()
                        .size(640.0, 480.0)
                        .children(s.anchor_mounted.then(|| {
                            layout::button("New tab", false, |s: &mut State| s.open = !s.open)
                                .key("new-tab-btn")
                        }))
                        .child(
                            layout::button("Outside", false, |s: &mut State| s.outside_hits += 1)
                                .key("outside")
                                .absolute(520.0, 420.0),
                        );
                    layout::with_overlays(root, layers)
                })
            },
            (640.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(0.02);

        // Blocking scrim dismisses without letting the outside button fire.
        let (ox, oy) = rt.find("outside").expect("outside");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(0.02);
        assert!(!rt.state.open);
        assert_eq!(rt.state.outside_hits, 0);

        // Unmounting while search input is focused returns focus to the anchor button.
        rt.update(|s, _| s.open = true);
        rt.frame(0.02);
        rt.update(|_, tx| tx.focus("launcher-search", true));
        rt.frame(0.02);
        rt.update(|s, _| s.open = false);
        rt.frame(0.02);
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("new-tab-btn"));

        // If the anchor disappears while open, the anchored scrim does not trap outside clicks.
        rt.update(|s, _| s.open = true);
        rt.frame(0.04);
        rt.update(|s, _| s.anchor_mounted = false);
        rt.frame(0.06);
        rt.frame(1.0);
        let (ox, oy) = rt.find("outside").expect("outside");
        rt.pointer_down(ox, oy);
        rt.pointer_up(ox, oy);
        rt.frame(1.02);
        assert_eq!(rt.state.outside_hits, 1);
    }
}
