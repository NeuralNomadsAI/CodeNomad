//! Theme primitives for inline sub-views inside the Home Browse card.
use super::{ARROW_LEFT, ARROW_RIGHT, FOLDER, GLOBE, LINK_ICON_SIZE, PLUS, SERVER};
use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{Layout, dark},
    loading::{LoaderSize, LoadingIndicator},
    tokens,
};
use rune::{El, Tx, col, icon, row};

/// Left-aligned folder row matching `browse_row`, keeping the folder name in literal LTR
/// direction so path names remain readable in RTL locales while the icon stays on the start edge.
pub fn folder_row<S: 'static>(
    key: &str,
    name: &str,
    full_path_tooltip: Option<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let mut item = crate::list_row::ListRow::button(name)
        .key(key)
        .selection(crate::list_row::RowSelection::Menu)
        .padding(pad_x, pad_y)
        .gap(t.space(Space::Sm).px())
        .disabled(disabled)
        .child(
            icon(&FOLDER, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            crate::list_row::row_title(
                name,
                t.text(TextRole::Body),
                if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                },
            )
            .literal_direction(),
        )
        .on_press_tx(press);
    if let Some(help) = full_path_tooltip {
        item = item.help(help);
    }
    item.build_for(dark)
}

/// Top navigation header for the inline remote server browser:
/// compact square Back button (`←`), muted `SERVER` icon, truncated display name, and info trigger.
pub fn remote_navigation_header<S: 'static>(
    back_key: &str,
    back_label: &str,
    back_disabled: bool,
    on_back: impl Fn(&mut S, &mut Tx) + 'static,
    server_name: &str,
    info_button: El,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let back = IconButton::action(&ARROW_LEFT, back_label)
        .profile(IconButtonProfile::Window)
        .key(back_key)
        .help(back_label)
        .mirror_in_rtl(true)
        .disabled(back_disabled)
        .activate_on_space(true)
        .on_press_tx(on_back)
        .build();
    row()
        .key("remote-server-navigation")
        .full_width()
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Sm)
        .min_w(0.0)
        .child(back)
        .child(
            icon(&SERVER, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            crate::list_row::row_title(
                server_name,
                t.text(TextRole::Body),
                t.color("text-primary"),
            )
            .key("saved-server-name")
            .help(server_name),
        )
        .child(info_button)
}

/// Top navigation header for the inline SideCars catalog inside Browse:
/// compact square Back button (`←`), muted `GLOBE` icon, truncated `SideCars` title,
/// and compact square `+` button on the trailing edge.
#[allow(clippy::too_many_arguments)]
pub fn sidecars_navigation_header<S: 'static>(
    back_key: &str,
    back_label: &str,
    back_disabled: bool,
    on_back: impl Fn(&mut S, &mut Tx) + 'static,
    title: &str,
    add_key: &str,
    add_label: &str,
    add_disabled: bool,
    on_add: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let back = IconButton::action(&ARROW_LEFT, back_label)
        .profile(IconButtonProfile::Window)
        .key(back_key)
        .help(back_label)
        .mirror_in_rtl(true)
        .disabled(back_disabled)
        .activate_on_space(true)
        .on_press_tx(on_back)
        .build();
    let add = IconButton::action(&PLUS, add_label)
        .profile(IconButtonProfile::Window)
        .key(add_key)
        .help(add_label)
        .disabled(add_disabled)
        .activate_on_space(true)
        .on_press_tx(on_add)
        .build();
    row()
        .key("sidecars-navigation")
        .full_width()
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Sm)
        .min_w(0.0)
        .child(back)
        .child(
            icon(&GLOBE, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(
            crate::list_row::row_title(title, t.text(TextRole::Body), t.color("text-primary"))
                .key("sidecars-navigation-title"),
        )
        .child(add)
}

/// Single-line remote directory address bar (`[path][→]`), matching `.remote-server-path` and
/// `.directory-browser-address-field` with `--surface-field` and square corners.
#[allow(clippy::too_many_arguments)]
pub fn remote_address_row<S: 'static>(
    input: rune_kit::TextInput,
    input_key: &str,
    input_focused: bool,
    open_key: &str,
    open_label: &str,
    open_disabled: bool,
    on_open: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let field = input
        .plain()
        .width(None)
        .build(&crate::field_kit(dark_mode))
        .key(input_key);
    let btn_size = if crate::layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        t.length(Length::Control).px()
    };
    let open_btn = IconButton::action(&ARROW_RIGHT, open_label)
        .key(open_key)
        .help(open_label)
        .mirror_in_rtl(true)
        .size(btn_size)
        .icon_size(LINK_ICON_SIZE)
        .disabled(open_disabled)
        .activate_on_space(true)
        .on_press_tx(on_open)
        .build();
    let border_color = if input_focused {
        t.color("focus-ring-color")
    } else {
        t.color("border-base")
    };
    let field_row = row()
        .key("remote-server-path")
        .full_width()
        .center_y()
        .pl(t.space(Space::Sm).px())
        .gap(t.space(Space::Xs).px())
        .min_w(0.0)
        .fill(t.color("surface-field"))
        .border(1.0, border_color)
        .child(rune::el().grow(1.0).shrink().min_w(0.0).child(field))
        .child(open_btn);
    row()
        .full_width()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .min_w(0.0)
        .child(field_row)
}

/// Compact spinner row inside the Browse card while connecting or loading folders.
pub fn remote_loading(label: &str) -> El {
    let t = tokens(dark());
    row()
        .key("remote-server-loading")
        .full_width()
        .center_y()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .child(
            LoadingIndicator::spinner()
                .size(LoaderSize::Icon)
                .color(t.color("text-muted"))
                .key("remote-server-spinner")
                .label(label)
                .build(),
        )
}

/// Compact inline error row inside the Browse card.
pub fn remote_error(message: &str) -> El {
    let t = tokens(dark());
    row()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .child(crate::feedback::inline_error(message))
}

/// Compact padded container for inline remote sign-in / approval controls inside Browse.
pub fn remote_section(content: El) -> El {
    col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .child(content)
}

/// Padded heading wrapper aligning non-remote fallback folder headings with `browse_row`.
pub fn folder_current_heading(title: El) -> El {
    let t = tokens(dark());
    row()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .child(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::literal_field;
    use rune::{Env, Runtime, TextEdit};

    #[test]
    fn remote_address_row_places_path_and_open_action_on_one_line() {
        let edit = TextEdit::new("/srv/app");
        let mut rt = Runtime::new(
            edit,
            |edit, _| {
                remote_address_row(
                    literal_field(edit).label("Current folder"),
                    "saved-server-folder",
                    false,
                    "saved-server-open-folder",
                    "Open",
                    false,
                    |_: &mut TextEdit, _| {},
                )
            },
            (420.0, 200.0),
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
        let input = rect("saved-server-folder");
        let open = rect("saved-server-open-folder");
        assert!(
            input[0] + input[2] <= open[0] + 1.0,
            "open button must sit to the right of the path field: input={input:?} open={open:?}"
        );
        assert!(
            (input[1] - open[1]).abs() <= 6.0 && (input[3] - open[3]).abs() <= 6.0,
            "path field and open button must share one horizontal row: input={input:?} open={open:?}"
        );
    }

    #[test]
    fn remote_navigation_header_places_back_name_and_info_on_one_line() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                remote_navigation_header(
                    "saved-server-back",
                    "Back to Browse",
                    false,
                    |_: &mut (), _| {},
                    "Studio",
                    crate::info_trigger::tip(
                        "Studio",
                        "Studio — https://studio.local",
                        false,
                        |_: &mut ()| {},
                    )
                    .key("saved-server-info"),
                )
            },
            (420.0, 200.0),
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
        let back = rect("saved-server-back");
        let info = rect("saved-server-info");
        assert!(
            back[0] + back[2] < info[0],
            "back button must sit on the left and info button on the right: back={back:?} info={info:?}"
        );
        assert!(
            (back[1] + back[3] * 0.5 - (info[1] + info[3] * 0.5)).abs() <= 2.0,
            "navigation controls must stay vertically centered on one row: back={back:?} info={info:?}"
        );
    }

    #[test]
    fn recent_header_right_shows_truncated_name_for_remote_and_icon_only_for_local() {
        let mut remote_rt = Runtime::new(
            (),
            |_, _| {
                super::super::card(
                    "recent-test",
                    "Recent tabs",
                    "Recent tabs",
                    Some("0 items".into()),
                    Some(super::super::recent_header_right(
                        None,
                        &SERVER,
                        "Very Long Saved Studio Server Name",
                        true,
                    )),
                    rune::el(),
                    None,
                    false,
                )
            },
            (240.0, 120.0),
            Env::new(false, 1.0),
        );
        remote_rt.frame(0.0);
        let remote_name = remote_rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("recent-source-name"))
            .expect("remote recent header must render visible server name");
        assert_eq!(
            remote_name.text.as_deref(),
            Some("Very Long Saved Studio Server Name")
        );
        assert!(
            remote_name.rect[0] + remote_name.rect[2] <= 240.0 + 1.0,
            "truncated server name must stay inside narrow card width: {:?}",
            remote_name.rect
        );

        let mut local_rt = Runtime::new(
            (),
            |_, _| {
                super::super::card(
                    "recent-test",
                    "Recent tabs",
                    "Recent tabs",
                    Some("0 items".into()),
                    Some(super::super::recent_header_right(
                        None,
                        &super::super::LAPTOP,
                        "This computer",
                        false,
                    )),
                    rune::el(),
                    None,
                    false,
                )
            },
            (240.0, 120.0),
            Env::new(false, 1.0),
        );
        local_rt.frame(0.0);
        assert!(
            local_rt
                .elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("recent-source-name")),
            "local recent header must remain icon-only"
        );
        let indicator = local_rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("recent-source-indicator"))
            .expect("local recent header must keep accessible icon indicator");
        assert_eq!(indicator.label.as_deref(), Some("This computer"));
    }

    #[test]
    fn remote_address_row_scales_open_button_to_touch_target_in_touch_mode() {
        let edit = TextEdit::new("/srv/app");
        let mut rt = Runtime::new(
            edit,
            |edit, _| {
                crate::layout::with_touch_controls(true, || {
                    remote_address_row(
                        literal_field(edit).label("Current folder"),
                        "saved-server-folder",
                        false,
                        "saved-server-open-folder",
                        "Open",
                        false,
                        |_: &mut TextEdit, _| {},
                    )
                })
            },
            (420.0, 200.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let open = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("saved-server-open-folder"))
            .expect("open button");
        let touch = tokens(dark()).length(Length::TouchTarget).px();
        assert!(
            open.rect[2] >= touch - 1.0 && open.rect[3] >= touch - 1.0,
            "open button must scale to TouchTarget ({touch}) in touch mode: {:?}",
            open.rect
        );
    }

    #[test]
    fn sidecars_navigation_header_places_back_title_and_add_on_one_line() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                sidecars_navigation_header(
                    "sidecars-back",
                    "Back to Browse",
                    false,
                    |_: &mut (), _| {},
                    "SideCars",
                    "launcher-new-sidecar",
                    "New SideCar",
                    false,
                    |_: &mut (), _| {},
                )
            },
            (420.0, 200.0),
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
        let back = rect("sidecars-back");
        let title = rect("sidecars-navigation-title");
        let add = rect("launcher-new-sidecar");
        assert!(
            back[0] + back[2] < title[0] && title[0] + title[2] <= add[0] + 1.0,
            "back, title and + must stay ordered left-to-right: back={back:?} title={title:?} add={add:?}"
        );
        assert!(
            (back[1] + back[3] * 0.5 - (add[1] + add[3] * 0.5)).abs() <= 2.0,
            "back and + controls must share one vertically centered row: back={back:?} add={add:?}"
        );
    }
}
