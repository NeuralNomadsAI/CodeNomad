//! Theme primitives for the DirectoryBrowserDialog (single-line address bar with integrated Go
//! button, compact aligned toolbar, and icon-bearing folder rows).
pub use crate::launcher::{ARROW_RIGHT, ARROW_UP, FOLDER};
use crate::{
    Length, Space, TextRole,
    icon_button::IconButton,
    layout::{self, Layout},
    list_row::{ListRow, RowActivation, RowFocusRing, RowSelection},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx, col, icon, row, text};

const GO_ICON_SIZE: f32 = 16.0;

/// Single-line square `--surface-field` address bar with an integrated Go (`→`) icon button.
#[allow(clippy::too_many_arguments)]
pub fn address_row<S: 'static>(
    input: rune_kit::TextInput,
    input_key: &str,
    input_focused: bool,
    go_key: &str,
    go_label: &str,
    go_disabled: bool,
    on_go: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = layout::dark();
    let t = tokens(dark_mode);
    let field = input
        .plain()
        .width(None)
        .build(&crate::field_kit(dark_mode))
        .key(input_key)
        .literal_direction();
    let btn_size = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        t.length(Length::Control).px()
    };
    let go_btn = IconButton::action(&ARROW_RIGHT, go_label)
        .key(go_key)
        .help(go_label)
        .mirror_in_rtl(true)
        .size(btn_size)
        .icon_size(GO_ICON_SIZE)
        .disabled(go_disabled)
        .activate_on_space(true)
        .on_press_tx(on_go)
        .build();
    let border_color = if input_focused {
        t.color("focus-ring-color")
    } else {
        t.color("border-base")
    };
    row()
        .key("directory-browser-address-row")
        .full_width()
        .center_y()
        .pl(t.space(Space::Sm).px())
        .gap(t.space(Space::Xs).px())
        .min_w(0.0)
        .fill(t.color("surface-field"))
        .border(1.0, border_color)
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(field))
        .child(go_btn)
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
    let mut row_el = ListRow::option(accessible, selected)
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
        .build_for(dark_mode);
    if literal {
        row_el = row_el.literal_direction();
    }
    row_el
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
                    false,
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
        let rect = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"))
                .rect
        };
        let input = rect("directory-browser-path");
        let go = rect("directory-browser-go");
        assert!(
            input[0] + input[2] <= go[0] + 1.0,
            "path input must precede Go button: input={input:?} go={go:?}"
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
}
