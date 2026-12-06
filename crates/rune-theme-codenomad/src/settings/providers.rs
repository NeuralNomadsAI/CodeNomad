use super::{
    card_title, card_title_style, checkbox_box, icons, setting_label_style, setting_row_with_info,
    stacked_controls, stacked_row,
};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, col, el, row, text};

/// Provider card header row: name + info icon on the left, optional "Manage models" button on the right.
pub fn provider_card_header(title: &str, info: El, manage_btn: Option<El>) -> El {
    let t = tokens(layout::dark());
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .separate(Space::Xs)
                .child(
                    text(title)
                        .font(card_title_style())
                        .color(t.color("text-primary"))
                        .wrap_anywhere()
                        .role("heading"),
                )
                .child(info),
        )
        .children(manage_btn)
}

/// Provider "Active account" row: label on left, dropdown + compact icon buttons inline.
pub fn account_picker_row(label: &str, picker: El, actions: impl IntoIterator<Item = El>) -> El {
    let stacked = stacked_controls();
    let mut controls = row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .separate(Space::Xs)
        .child(if stacked {
            el().grow(1.0).shrink().min_w(0.0).child(picker)
        } else {
            el().shrink().min_w(0.0).child(picker)
        })
        .children(actions);
    if stacked {
        controls = controls.full_width();
        return stacked_row(label, None, controls);
    }
    setting_row_with_info(label, None, controls)
}

/// Compact bordered icon button for provider accounts and config-file toolbars.
pub fn tool_icon_button<S: 'static>(
    icon_kind: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let glyph: &'static rune::Icon = match icon_kind {
        "plus" => &icons::PLUS,
        "pencil" => &icons::PENCIL,
        "trash" => &icons::TRASH_2,
        "lock" => &icons::LOCK,
        "save" => &icons::SAVE,
        "reload" => &crate::git_panel::REFRESH_CW,
        "back" => &icons::ARROW_LEFT,
        "mic" => &icons::MIC,
        "volume" => &icons::VOLUME_2,
        _ => &icons::INFO,
    };
    if icon_kind == "trash" {
        crate::icon_button::IconButton::danger(glyph, label)
            .size(34.0)
            .icon_size(16.0)
            .surface(crate::icon_button::IconButtonSurface::Bordered {
                fill_role: "surface-control",
                border_width: 1.0,
            })
            .disabled(disabled)
            .disabled_opacity(0.5)
            .activate_on_space(true)
            .on_press_tx(press)
            .build()
    } else if icon_kind == "back" {
        crate::primitives::control_icon_button_mirrored(
            glyph, label, 34.0, disabled, 0.5, true, press,
        )
    } else {
        crate::primitives::control_icon_button(glyph, label, 34.0, disabled, 0.5, true, press)
    }
}

/// Static lock indicator on environment-variable provider accounts.
pub fn account_env_badge(label: &str) -> El {
    let t = tokens(layout::dark());
    el().label(label)
        .help(label)
        .size(34.0, 34.0)
        .center()
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .child(
            rune::icon(&icons::LOCK, 15.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
}

/// Model visibility manager header.
pub fn model_visibility_header(back_btn: El, title: &str, info: El) -> El {
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .separate(Space::Sm)
        .child(back_btn)
        .child(
            row()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .center_y()
                .separate(Space::Xs)
                .child(card_title(title))
                .child(info),
        )
}

/// Model visibility manager toolbar: search input + visible count + Show all / Hide all.
pub fn model_visibility_toolbar(search: El, count: &str, show_all: El, hide_all: El) -> El {
    let t = tokens(layout::dark());
    row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .separate(Space::Sm)
        .child(el().grow(1.0).shrink().min_w(180.0).child(search))
        .child(
            text(count)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .role("status"),
        )
        .child(show_all)
        .child(hide_all)
}

/// Scrollable list of toggleable provider models.
pub fn model_visibility_list(label: &str, rows: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .key("provider-model-visibility-list")
        .role("list")
        .label(label)
        .full_width()
        .min_w(0.0)
        .max_h(440.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .border(1.0, t.color("border-base"))
        .fill(t.color("surface-canvas"))
        .children(rows)
}

/// Single model visibility checkbox row.
pub fn model_visibility_row<S: 'static>(
    name: &str,
    id: &str,
    checked: bool,
    disabled: bool,
    first: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let id_font = rune::TextStyle::new(12.0, t.number("font-weight-regular").px())
        .lh(16.0)
        .mono();
    let mut item = row()
        .full_width()
        .min_w(0.0)
        .px(10.0)
        .py(8.0)
        .center_y()
        .separate(Space::Sm)
        .role("checkbox")
        .label(format!("{name} ({id})"))
        .checked(checked)
        .disabled(disabled)
        .focusable(!disabled)
        .cursor(if disabled {
            rune::Cursor::Default
        } else {
            rune::Cursor::Pointer
        })
        .child(checkbox_box(checked, disabled).a11y_hidden())
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(2.0)
                .a11y_hidden()
                .child(
                    text(name)
                        .font(setting_label_style())
                        .color(t.color("text-primary"))
                        .truncate(),
                )
                .child(
                    text(id)
                        .font(id_font)
                        .color(t.color("text-muted"))
                        .literal_direction()
                        .truncate(),
                ),
        )
        .focus_ring(1.0, 0.0, kit.c.border_focus)
        .motion(rune::Spring::NONE);
    if !first {
        item = item.border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-row"));
    }
    if !disabled {
        let toggle = std::rc::Rc::new(toggle);
        let press = toggle.clone();
        item = item
            .hover(t.color("surface-hover-overlay"))
            .on_press(move |s| press(s))
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                match event.key {
                    rune::Key::Enter => {
                        if !tx.key_repeat() {
                            toggle(s);
                        }
                        true
                    }
                    rune::Key::Text(ref ch) if ch == " " => {
                        if !tx.key_repeat() {
                            toggle(s);
                        }
                        true
                    }
                    _ => false,
                }
            });
    }
    item
}
