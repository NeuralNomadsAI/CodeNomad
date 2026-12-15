//! Anchored quick recent-tabs popover opened from the tab-strip `+` button.
use super::popover::{PopoverElevation, PopoverTransition, mount_scrim_popover};
use crate::{
    Length, Space,
    layout::{self, Layout},
    search_field::SearchField,
    tokens,
};
use rune::{El, KeyEvent, TextStyle, Tx, row, text};
use rune_kit::Placement;

const POPOVER_MAX_WIDTH: f32 = 448.0;
const POPOVER_MIN_WIDTH: f32 = 260.0;
const LIST_MAX_HEIGHT: f32 = 448.0;
const POPOVER_GUTTER: f32 = 6.0;
const HEADER_ACTION_SIZE: f32 = 28.0;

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
        .bottom_border(crate::search_field::SearchBorder::Row)
        .build();

    let list =
        crate::popup_list::scrollable_listbox(list_key, title, list_max_height, None, true, rows);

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{FOLDER, RecentRow, open_badge_button, recent_option_row};
    use rune::{Env, Runtime, col};

    #[test]
    fn recent_list_exposes_the_highlighted_option() {
        struct State {
            selected: &'static str,
            row_clicks: usize,
            badge_clicks: usize,
        }
        let mut rt = Runtime::new(
            State {
                selected: "Alpha",
                row_clicks: 0,
                badge_clicks: 0,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    col()
                        .role("listbox")
                        .children(["Alpha", "Beta"].map(|name| {
                            let badge = (name == "Alpha").then(|| {
                                open_badge_button(
                                    "alpha-badge",
                                    "OPEN",
                                    "Switch to Alpha",
                                    "Switch to Alpha",
                                    false,
                                    |s: &mut State, _| s.badge_clicks += 1,
                                )
                            });
                            recent_option_row::<State>(
                                RecentRow {
                                    key: name,
                                    glyph: &FOLDER,
                                    display_name: name,
                                    source_prefix: Some("This computer ·"),
                                    display_path: "/tmp",
                                    literal_subtitle: true,
                                    relative_time: Some("15h ago"),
                                    open_badge: badge,
                                    open_elsewhere: (name == "Beta")
                                        .then_some("Open in another window"),
                                    a11y_label: name,
                                    disabled: false,
                                },
                                name == s.selected,
                                |_, _, _| {},
                                |_, _| {},
                                |s: &mut State, _| s.row_clicks += 1,
                            )
                        }))
                })
            },
            (400.0, 240.0),
            Env::new(false, 1.0),
        );
        for selected in ["Alpha", "Beta"] {
            rt.update(|s, _| s.selected = selected);
            rt.frame(0.016);
            let nodes: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
            for name in ["Alpha", "Beta"] {
                let matches: Vec<_> = nodes.iter().filter(|e| e["t"] == name).collect();
                assert_eq!(
                    matches.len(),
                    1,
                    "no duplicate text node for {name}: {nodes:?}"
                );
                assert_eq!(matches[0]["o"], "option");
                assert_eq!(matches[0]["se"], name == selected);
            }
            assert!(
                nodes
                    .iter()
                    .all(|e| e["t"] != "/tmp" && e["t"] != "15h ago"),
                "visual-only metadata must stay a11y-hidden: {nodes:?}"
            );
            let badge = nodes
                .iter()
                .find(|e| e["t"] == "Switch to Alpha")
                .expect("independent open badge button");
            assert_eq!(badge["k"], "button");

            // AccessKit must not emit unnamed group nodes or duplicate labels inside listbox.
            let tree = rt.accessibility_json();
            fn collect<'a>(node: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
                out.push(node);
                if let Some(children) = node["children"].as_array() {
                    for child in children {
                        collect(child, out);
                    }
                }
            }
            let mut all = Vec::new();
            collect(&tree, &mut all);
            let listbox = all
                .iter()
                .find(|n| n["role"] == "list-box")
                .expect("listbox node");
            let mut inside = Vec::new();
            collect(listbox, &mut inside);
            let roles: Vec<_> = inside
                .iter()
                .skip(1)
                .map(|n| {
                    (
                        n["role"].as_str().unwrap_or(""),
                        n["name"].as_str().unwrap_or(""),
                    )
                })
                .collect();
            assert_eq!(
                roles,
                vec![
                    ("list-box-option", "Alpha"),
                    ("button", "Switch to Alpha"),
                    ("list-box-option", "Beta"),
                ],
                "unexpected AccessKit nodes inside listbox: {listbox}"
            );
        }
        // Full-width hit target covers side padding, name, path, and the open-elsewhere dot,
        // while the inline open badge remains an independent click target.
        let alpha_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("Alpha"))
            .expect("Alpha option rect")
            .rect;
        for (x, y) in [
            (alpha_rect[0] + 4.0, alpha_rect[1] + alpha_rect[3] * 0.5),
            rt.find("Alpha-name").unwrap(),
            rt.find("Alpha-path").unwrap(),
            rt.find("Beta-open-elsewhere").unwrap(),
        ] {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
        }
        assert_eq!(rt.state.row_clicks, 4);
        assert_eq!(rt.state.badge_clicks, 0);

        let (bx, by) = rt.find("alpha-badge").unwrap();
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.016);
        assert_eq!(rt.state.row_clicks, 4);
        assert_eq!(rt.state.badge_clicks, 1);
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
