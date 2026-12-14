//! Anchored quick recent-tabs popover opened from the tab-strip `+` button.
//! Mirrors `packages/ui/src/components/new-instance-launcher.tsx` and `recent-tabs-menu.tsx`.
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout},
    search_field::SearchField,
    tokens,
};
use rune::{El, Icon, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{Placement, popover, scrim_tx};
use std::rc::Rc;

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
    let k = kit(dark);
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

    let mut primary = crate::list_row::apply_focus_ring(
        row()
            .key(key)
            .role("option")
            .focus_selected(selected)
            .label(a11y_label)
            .help(help)
            .disabled(disabled)
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .center_y()
            .separate(Space::Sm)
            .px(pad_x)
            .py(pad_y),
        dark,
        crate::list_row::RowFocusRing::Default,
    )
    .child(
        icon(glyph, icon_size)
            .color(t.color("text-muted"))
            .a11y_hidden(),
    )
    .child(details);

    let (selected_fill, hover_fill, _) =
        crate::list_row::RowSelection::Menu.resolve(dark, selected);
    if selected_fill != rune::Color::TRANSPARENT {
        primary = primary.fill(selected_fill);
    }
    if !disabled {
        let action = Rc::new(on_select);
        let press = action.clone();
        if let Some(hover) = hover_fill {
            primary = primary.hover(hover);
        }
        primary = primary
            .on_hover_change(on_hover)
            .on_pointer_move(move |s, p| on_pointer_move(s, (p.x, p.y)))
            .on_press(move |s: &mut S, tx: &mut rune::Tx| press(s, tx))
            .on_key(layout::enter_action(action));
    }

    let mut line = crate::list_row::apply_divider(
        row().full_width().center_y().child(primary),
        dark,
        crate::list_row::RowDivider::Subtle,
    );
    if selected_fill != rune::Color::TRANSPARENT {
        line = line.fill(selected_fill);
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
    use rune::{Env, Runtime, TextEdit};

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
    fn sidecar_icon_temporary_button_surface_and_listbox_role_match_contract() {
        assert_eq!(SIDECAR.name, crate::icons::GLOBE.name);
        let mut rt = Runtime::new(
            TextEdit::new(""),
            |edit, cx| {
                layout::render_with_dark(cx, true, |_| {
                    let mut layers = Vec::new();
                    let anchor = el().key("new-tab").size(28.0, 28.0);
                    let temp =
                        temporary_button("temp-btn", "Temporary", false, |_: &mut TextEdit, _| {});
                    popover(
                        "nil-dialog",
                        "nil-scrim",
                        "new-tab",
                        "Recent tabs",
                        "Recent tabs",
                        (800.0, 600.0),
                        Some(temp),
                        layout::hinted_field(edit, "Search"),
                        "nil-search",
                        None,
                        |_: &mut TextEdit, _| {},
                        "nil-list",
                        Vec::new(),
                        |_: &mut TextEdit, _, _| false,
                        |_: &mut TextEdit, _| {},
                        &mut layers,
                    );
                    col().w_full().h_full().child(anchor).children(layers)
                })
            },
            (800.0, 600.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let t = tokens(true);
        let els = rt.elements();
        let temp_btn = els
            .iter()
            .find(|n| n.key.as_deref() == Some("temp-btn"))
            .expect("temp-btn");
        assert_eq!(
            temp_btn.fill,
            t.color("surface-control"),
            "temporary_button must use surface-control fill"
        );
        let list = els
            .iter()
            .find(|n| n.key.as_deref() == Some("nil-list"))
            .expect("nil-list");
        assert_eq!(list.role, "listbox");
    }
}
