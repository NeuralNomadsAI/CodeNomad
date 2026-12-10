//! Theme primitives for the permanent Home Sources list and inline remote server status/auth views.
use super::FOLDER;
use crate::{
    Length, Space, TextRole,
    button::Button,
    icon_button::{IconButton, IconButtonProfile},
    layout::{Layout, dark},
    list_row::{ListRow, RowDivider, RowSelection, row_title, selectable_row_shell},
    loading::{LoaderSize, LoadingIndicator},
    tokens,
};
use rune::{El, Icon, TextStyle, Tx, col, icon, row};

/// Compact square folder icon button placed on the trailing edge of the active connected source row.
pub fn source_folder_action<S: 'static>(
    key: &str,
    label: &str,
    help: String,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(&FOLDER, label)
        .profile(IconButtonProfile::Window)
        .key(key)
        .help(help)
        .disabled(disabled)
        .activate_on_space(true)
        .on_press_tx(press)
        .build()
}

/// Source row in the permanent Home Browse Sources list (`This computer` and saved servers).
///
/// Uses `selectable_row_shell` with `RowSelection::Menu` so the active source highlight spans
/// edge-to-edge behind both the primary button and any trailing sibling icon buttons without
/// nesting interactive elements.
#[allow(clippy::too_many_arguments)]
pub fn source_row<S: 'static>(
    key: &str,
    glyph: &'static Icon,
    label: &str,
    a11y_label: Option<&str>,
    help: Option<String>,
    selected: bool,
    loading_label: Option<&str>,
    trailing: Vec<El>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let gap = t.space(Space::Sm).px();
    let title_style = if selected {
        TextStyle {
            weight: t.number("font-weight-medium").px(),
            ..t.text(TextRole::Body)
        }
    } else {
        t.text(TextRole::Body)
    };
    let icon_color = if disabled {
        t.color("text-muted")
    } else if selected {
        t.color("text-primary")
    } else {
        t.color("text-muted")
    };
    let title_color = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let has_trailing = !trailing.is_empty();
    let mut primary = ListRow::button(a11y_label.unwrap_or(label))
        .key(key)
        .selection(if has_trailing {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        })
        .selected(selected)
        .gap(gap)
        .disabled(disabled)
        .child(icon(glyph, icon_size).color(icon_color).a11y_hidden())
        .child(row_title(label, title_style, title_color))
        .on_press_tx(press);
    if has_trailing {
        primary = primary.remaining().padding_insets(pad_x, pad_y, gap, pad_y);
    } else {
        primary = primary.padding(pad_x, pad_y);
    }
    if let Some(spin_label) = loading_label {
        primary = primary.child(
            LoadingIndicator::spinner()
                .size(LoaderSize::Icon)
                .color(t.color("text-muted"))
                .key(format!("{key}-spinner"))
                .label(spin_label)
                .build(),
        );
    }
    if let Some(tip) = help {
        primary = primary.help(tip);
    }
    let primary_el = primary.build_for(dark_mode);
    if !has_trailing {
        return primary_el;
    }
    let mut line = selectable_row_shell(
        dark_mode,
        selected,
        if disabled {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        },
        RowDivider::None,
        false,
    )
    .key(format!("{key}-row"))
    .pr(t.space(Space::Sm).px())
    .gap(t.space(Space::Xs).px())
    .child(primary_el);
    for control in trailing {
        line = line.child(control);
    }
    line
}

/// Compact spinner row inside the right panel while a selected saved server connects.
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

/// Compact inline error row.
pub fn remote_error(message: &str) -> El {
    let t = tokens(dark());
    row()
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .child(crate::feedback::inline_error(message))
}

/// Compact padded container for inline remote sign-in / approval controls inside Recent tabs.
pub fn remote_section(content: El) -> El {
    col()
        .full_width()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .child(content)
}

/// Empty state for Recent tabs with an optional centered action button.
pub fn recent_empty_state(message: &str, action: Option<El>) -> El {
    let mut empty = col()
        .key("recent-empty-state")
        .full_width()
        .items_center()
        .pad(Space::Lg)
        .separate(Space::Md)
        .child(crate::feedback::EmptyState::row(message).centered().build());
    if let Some(btn) = action {
        empty = empty.child(btn);
    }
    empty
}

/// Secondary button with a folder icon used in the Recent tabs empty state to open folder browsing.
pub fn browse_folders_button<S: 'static>(
    key: &str,
    label: &str,
    help: String,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    Button::secondary(label)
        .icon(&FOLDER)
        .key(key)
        .help(help)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{LAPTOP, SERVER};
    use rune::{Env, Runtime};

    #[test]
    fn source_row_places_primary_spinner_and_folder_action_on_one_line() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                source_row(
                    "launcher-saved-server-studio",
                    &SERVER,
                    "Studio",
                    None,
                    Some("Studio — https://studio.local:9899".into()),
                    true,
                    Some("Connecting"),
                    vec![source_folder_action(
                        "launcher-saved-server-studio-browse",
                        "Browse for a folder",
                        "Browse for a folder".into(),
                        false,
                        |_: &mut (), _| {},
                    )],
                    false,
                    |_: &mut (), _| {},
                )
            },
            (420.0, 120.0),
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
        let primary = rect("launcher-saved-server-studio");
        let spinner = rect("launcher-saved-server-studio-spinner");
        let folder = rect("launcher-saved-server-studio-browse");
        assert!(
            primary[0] + primary[2] <= folder[0] + 1.0,
            "trailing folder action must sit to the right of the primary button: primary={primary:?} folder={folder:?}"
        );
        assert!(
            spinner[0] >= primary[0] && spinner[0] + spinner[2] <= primary[0] + primary[2] + 1.0,
            "spinner must stay inside the primary button: primary={primary:?} spinner={spinner:?}"
        );
        let primary_mid = primary[1] + primary[3] * 0.5;
        let folder_mid = folder[1] + folder[3] * 0.5;
        assert!(
            (primary_mid - folder_mid).abs() <= 4.0,
            "primary row and folder button must stay vertically centered: primary={primary:?} folder={folder:?}"
        );
    }

    #[test]
    fn recent_header_right_shows_truncated_name_for_remote_and_icon_only_for_local() {
        let mut remote_rt = Runtime::new(
            (),
            |_, _| {
                super::super::card(
                    "recent",
                    "Recent tabs",
                    "Recent tabs",
                    Some("0 items".into()),
                    Some(super::super::recent_header_right(
                        None,
                        &SERVER,
                        "Very Long Remote Studio Workstation Name",
                        true,
                        None,
                    )),
                    rune::el(),
                    None,
                    false,
                )
            },
            (320.0, 200.0),
            Env::new(false, 1.0),
        );
        remote_rt.frame(0.0);
        let name = remote_rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("recent-source-name"))
            .expect("remote header must show server name");
        let header = remote_rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("recent-header"))
            .expect("recent header");
        assert!(
            name.rect[0] + name.rect[2] <= header.rect[0] + header.rect[2] + 1.0,
            "truncated server name must stay inside the Recent tabs header: name={:?} header={:?}",
            name.rect,
            header.rect
        );

        let mut local_rt = Runtime::new(
            (),
            |_, _| {
                super::super::card(
                    "recent",
                    "Recent tabs",
                    "Recent tabs",
                    Some("0 items".into()),
                    Some(super::super::recent_header_right(
                        None,
                        &LAPTOP,
                        "This computer",
                        false,
                        None,
                    )),
                    rune::el(),
                    None,
                    false,
                )
            },
            (320.0, 200.0),
            Env::new(false, 1.0),
        );
        local_rt.frame(0.0);
        assert!(
            local_rt
                .elements()
                .iter()
                .all(|el| el.key.as_deref() != Some("recent-source-name")),
            "local header must keep icon-only indicator"
        );
    }
}
