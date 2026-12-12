//! Theme primitives for the DirectoryBrowserDialog (single-line address bar with integrated Go
//! button, compact aligned toolbar, and icon-bearing folder rows).
pub use crate::launcher::{ARROW_RIGHT, ARROW_UP, FOLDER};
use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    list_row::{ListRow, RowActivation, RowFocusRing, RowSelection},
    tokens,
};
use rune::{El, Icon, ScrollSpec, TextStyle, Tx, col, icon, row, text};

const BASE_CHROME_HEIGHT: f32 = 272.0;
const CREATE_PANEL_HEIGHT: f32 = 176.0;
const MIN_LIST_HEIGHT: f32 = 96.0;
const MAX_LIST_HEIGHT: f32 = 420.0;

pub fn popup_height(viewport: f32, top: f32, row_height: f32) -> f32 {
    let below = viewport - top - row_height;
    let room = if below >= BASE_CHROME_HEIGHT + MIN_LIST_HEIGHT {
        below
    } else {
        below.max(top)
    };
    (room - tokens(layout::dark()).space(Space::Md).px()).max(MIN_LIST_HEIGHT)
}

pub fn popup<S: 'static>(
    anchor: &str,
    key: &str,
    title: &str,
    body: El,
    width: f32,
    height: f32,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = crate::kit(dark);
    let surface = super::popup_surface(anchor, dismiss)
        .key(key)
        .role("dialog")
        .label(title)
        .w(width)
        .min_h(0.0)
        .max_h(height)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .child(body);
    rune_kit::popover::anchored(
        &kit,
        kit.elevate(surface, &kit.elevation.md),
        anchor,
        rune_kit::Placement::BottomStart,
        t.popover_panel_gap(),
    )
}

/// Scrollable folder listbox bounded to keep the dialog inside short viewports even when
/// the inline "New folder" panel is open.
pub fn list(
    title: &str,
    viewport_height: f32,
    create_open: bool,
    rows: impl IntoIterator<Item = El>,
) -> El {
    let t = tokens(layout::dark());
    let vh = if viewport_height > 0.0 {
        viewport_height
    } else {
        800.0
    };
    let overhead = if create_open {
        BASE_CHROME_HEIGHT + CREATE_PANEL_HEIGHT
    } else {
        BASE_CHROME_HEIGHT
    };
    let max_height = (vh - overhead).clamp(MIN_LIST_HEIGHT, MAX_LIST_HEIGHT);
    col()
        .role("listbox")
        .label(title)
        .full_width()
        .min_h(0.0)
        .max_h(max_height)
        .py(t.space(Space::Sm).px())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .hover_scrollbar()
}

/// Single-line square `--surface-field` address bar with an integrated Go (`→`) icon button
/// inside `rune_kit::TextInput`'s native trailing slot.
pub fn address_row<S: 'static>(
    input: rune_kit::TextInput,
    input_key: &str,
    go_key: &str,
    go_label: &str,
    go_disabled: bool,
    on_go: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = layout::dark();
    let touch = layout::touch_controls();
    let t = tokens(dark_mode);
    let go_btn = IconButton::action(&ARROW_RIGHT, go_label)
        .profile(IconButtonProfile::Compact)
        .key(go_key)
        .help(go_label)
        .mirror_in_rtl(true)
        .disabled(go_disabled)
        .activate_on_space(true)
        .on_press_tx(on_go)
        .build();
    let mut input = input.width(None).trailing(go_btn);
    if touch {
        input = input
            .large()
            .height(t.length(Length::TouchTarget).px() + 2.0);
    }
    let field = input
        .build(&crate::field_kit(dark_mode))
        .key(input_key)
        .min_w(0.0)
        .literal_direction();
    rune::el()
        .key("directory-browser-address-row")
        .full_width()
        .min_w(0.0)
        .child(field)
}

/// Compact aligned toolbar for navigation & folder creation actions (`Parent`, `Home`, `New folder`).
pub fn toolbar(leading: Vec<El>, trailing: Option<El>) -> El {
    let mut left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .flex_wrap()
        .separate(Space::Sm);
    for btn in leading {
        left = left.child(btn);
    }
    let mut bar = row()
        .key("directory-browser-toolbar")
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .min_w(0.0)
        .child(left);
    if let Some(right) = trailing {
        bar = bar.child(right);
    }
    bar
}

/// Selectable folder or parent (`..`) option row inside `DirectoryBrowserDialog` with a leading icon.
#[allow(clippy::too_many_arguments)]
pub fn folder_row<S: 'static>(
    key: String,
    glyph: &'static Icon,
    label: &str,
    description: Option<&str>,
    literal: bool,
    selected: bool,
    disabled: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = layout::dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let accessible = match description.filter(|d| !d.is_empty()) {
        Some(desc) => format!("{label} · {desc}"),
        None => label.to_owned(),
    };
    let label_style = TextStyle {
        weight: t.number("font-weight-medium").px(),
        ..t.text(TextRole::Label)
    };
    let mut name = text(label)
        .font(label_style)
        .color(t.color(if disabled {
            "text-muted"
        } else {
            "text-primary"
        }))
        .truncate()
        .a11y_hidden();
    if literal {
        name = name.literal_direction();
    }
    let mut details = col().grow(1.0).min_w(0.0).gap(2.0).child(name);
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        details = details.child(
            text(desc)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap()
                .a11y_hidden(),
        );
    }
    ListRow::option(accessible, selected)
        .key(key)
        .help(label.to_owned())
        .selection(RowSelection::Palette)
        .focus_ring(RowFocusRing::None)
        .activation(RowActivation::None)
        .focusable(false)
        .padding(t.space(Space::Md).px(), t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .disabled(disabled)
        .disabled_opacity(0.5)
        .child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(details)
        .on_hover_change(on_hover)
        .on_press_tx(on_press)
        .build_for(dark_mode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::literal_field;
    use rune::{Env, Runtime, TextEdit};

    #[test]
    fn address_row_places_path_and_go_button_on_one_line() {
        let edit = TextEdit::new("/srv/app");
        let mut rt = Runtime::new(
            edit,
            |edit, _| {
                address_row(
                    literal_field(edit).label("Folder path"),
                    "directory-browser-path",
                    "directory-browser-go",
                    "Go to this folder",
                    false,
                    |_: &mut TextEdit, _| {},
                )
            },
            (520.0, 120.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let rect_by_key = |key: &str| {
            elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let field_box = rect_by_key("directory-browser-path");
        let input = elements
            .iter()
            .find(|el| el.path.ends_with("/directory-browser-path/value/input"))
            .expect("missing inner text input")
            .rect;
        let go = rect_by_key("directory-browser-go");
        assert!(
            input[0] + input[2] <= go[0] + 1.0,
            "path input must precede Go button: input={input:?} go={go:?}"
        );
        assert!(
            go[0] + go[2] <= field_box[0] + field_box[2] + 0.5,
            "Go button must stay inside field box: go={go:?} field_box={field_box:?}"
        );
        let input_mid = input[1] + input[3] * 0.5;
        let go_mid = go[1] + go[3] * 0.5;
        assert!(
            (input_mid - go_mid).abs() <= 4.0,
            "path input and Go button must align horizontally: input={input:?} go={go:?}"
        );
    }

    #[test]
    fn folder_row_renders_option_with_leading_icon_and_selection() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                col()
                    .full_width()
                    .child(folder_row(
                        "directory-browser-row-up".into(),
                        &ARROW_UP,
                        "..",
                        Some("Up one level"),
                        false,
                        true,
                        false,
                        |_: &mut (), _, _| {},
                        |_: &mut (), _| {},
                    ))
                    .child(folder_row(
                        "directory-browser-row-0".into(),
                        &FOLDER,
                        "projects",
                        None,
                        true,
                        false,
                        false,
                        |_: &mut (), _, _| {},
                        |_: &mut (), _| {},
                    ))
            },
            (480.0, 200.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let up = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-row-up"))
            .expect("up row");
        let dir = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("directory-browser-row-0"))
            .expect("folder row");
        assert!(up.rect[1] < dir.rect[1]);
        assert!((up.rect[0] - dir.rect[0]).abs() <= 1.0);
    }

    #[test]
    fn list_shrinks_budget_when_create_panel_is_open_on_short_viewport() {
        let build = |create_open: bool| {
            let mut rt = Runtime::new(
                create_open,
                |&create_open, cx| {
                    layout::render(cx, |_| {
                        let rows = (0..25).map(|i| {
                            folder_row(
                                format!("row-{i}"),
                                &FOLDER,
                                "folder",
                                None,
                                true,
                                false,
                                false,
                                |_: &mut bool, _, _| {},
                                |_: &mut bool, _| {},
                            )
                        });
                        list("Folders", 600.0, create_open, rows).key("dir-list")
                    })
                },
                (520.0, 600.0),
                Env::new(false, 1.0),
            );
            rt.frame(0.0);
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("dir-list"))
                .expect("dir-list")
                .rect[3]
        };
        let without_create = build(false);
        let with_create = build(true);
        assert!(
            with_create < without_create,
            "list max height must shrink when create_panel is open: without={without_create} with={with_create}"
        );
        assert!(
            with_create <= 200.0,
            "list height on 600px viewport with create_panel open must leave room for chrome: {with_create}"
        );
    }
}
