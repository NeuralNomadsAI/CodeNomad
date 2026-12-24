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
use rune::{El, Icon, Tx, col, icon, row};

/// Compact square folder action on a computer or server row.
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

/// The current device is marked by its icon and label.
#[allow(clippy::too_many_arguments)]
pub fn source_row<S: 'static>(
    key: &str,
    leading: Option<El>,
    glyph: &'static Icon,
    label: &str,
    a11y_label: Option<&str>,
    help: Option<String>,
    current: bool,
    trailing: Option<El>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark_mode = dark();
    let t = tokens(dark_mode);
    let icon_size = t.length(Length::Icon).px();
    let pad_x = t.space(Space::Md).px();
    let pad_y = t.space(Space::Sm).px();
    let gap = t.space(Space::Sm).px();
    let muted = t.color("text-muted");
    let (icon_color, title_color) = if current {
        let accent = t.color("accent-primary");
        (accent, accent)
    } else if disabled {
        (muted, muted)
    } else {
        (muted, t.color("text-primary"))
    };
    let has_trailing = trailing.is_some();
    let composite = has_trailing || leading.is_some();
    let mut primary = ListRow::button(a11y_label.unwrap_or(label))
        .key(key)
        .selection(if composite || current {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        })
        .gap(gap)
        .disabled(disabled)
        .child(icon(glyph, icon_size).color(icon_color).a11y_hidden())
        .child(row_title(label, t.text(TextRole::Body), title_color))
        .on_press_tx(press);
    if composite {
        let left = if leading.is_some() { gap } else { pad_x };
        let right = if has_trailing { gap } else { pad_x };
        primary = primary
            .remaining()
            .padding_insets(left, pad_y, right, pad_y);
    } else {
        primary = primary.padding(pad_x, pad_y);
    }
    if let Some(tip) = help {
        primary = primary.help(tip);
    }
    let primary_el = primary.build_for(dark_mode).checked(current);
    if !composite {
        return primary_el;
    }
    let mut shell = selectable_row_shell(
        dark_mode,
        false,
        if disabled || current {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        },
        RowDivider::None,
        false,
    )
    .key(format!("{key}-row"));
    if let Some(checkbox) = leading {
        shell = shell.pl(pad_x).child(checkbox);
    }
    shell = shell.child(primary_el);
    if let Some(control) = trailing {
        shell = shell
            .pr(t.space(Space::Sm).px())
            .gap(t.space(Space::Xs).px())
            .child(control);
    }
    shell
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
        .pad(Space::Md)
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
    use crate::{launcher::SERVER, test_ui::find_node as node};
    use rune::rune_json::Value;
    use rune::{Env, Runtime};

    #[test]
    fn source_button_announces_active_state_after_selection() {
        let mut rt = Runtime::new(
            false,
            |&active, cx| {
                crate::layout::render(cx, |_| {
                    source_row(
                        "studio",
                        None,
                        &SERVER,
                        "Studio",
                        None,
                        None,
                        active,
                        None,
                        false,
                        |s: &mut bool, _| *s = true,
                    )
                })
            },
            (320.0, 60.0),
            Env::new(false, 1.0),
        );
        let has_state = |tree: &Value, state: &str| {
            node(tree, "studio").unwrap()["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|v| v == state))
        };
        rt.frame(0.0);
        assert!(has_state(&rt.accessibility_json(), "unchecked"));
        rt.click("studio");
        rt.frame(0.02);
        assert!(has_state(&rt.accessibility_json(), "checked"));
    }

    #[test]
    fn recent_row_and_open_badge_are_independent_buttons() {
        use crate::launcher::{open_badge_button, recent_row};
        use rune::{Key, KeyEvent};
        let mut rt = Runtime::new(
            [0usize; 2],
            |_, cx| {
                crate::layout::render(cx, |_| {
                    let badge = open_badge_button(
                        "switch",
                        "OUVERT",
                        "Activer Alpha",
                        "Activer Alpha",
                        false,
                        |s: &mut [usize; 2], _| s[1] += 1,
                    );
                    recent_row(
                        crate::launcher::RecentRow {
                            key: "open",
                            glyph: &FOLDER,
                            display_name: "Alpha",
                            source_prefix: None,
                            display_path: "/alpha",
                            literal_subtitle: true,
                            relative_time: None,
                            open_badge: Some(badge),
                            open_elsewhere: None,
                            a11y_label: "Ouvrir Alpha",
                            disabled: false,
                        },
                        Some(rune::el()),
                        |s: &mut [usize; 2], _| s[0] += 1,
                    )
                })
            },
            (360.0, 100.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        for (target, name, expected) in [
            ("open", "Ouvrir Alpha", [1, 0]),
            ("switch", "Activer Alpha", [1, 1]),
        ] {
            let button = node(&tree, target).unwrap();
            assert_eq!(button["name"], name);
            assert_eq!(button["role"], "button");
            let actions = button["actions"].as_array().unwrap();
            for action in ["focus", "click"] {
                assert!(actions.iter().any(|a| a == action), "{button}");
            }
            assert!(
                mirror.iter().any(|item| {
                    item["k"] == "button" && item["t"] == name && item["dis"] != true
                }),
                "missing Web button: {name}"
            );
            for key in [Key::Tab, Key::Enter] {
                let event = KeyEvent {
                    key,
                    mods: Default::default(),
                };
                rt.key(event.clone());
                rt.key_up(event);
                rt.frame(0.02);
            }
            rt.update(|_, tx| assert_eq!(tx.focused(), Some(target)));
            assert_eq!(rt.state, expected, "{target}");
        }
        for (target, expected) in [
            ("open-name", [2, 1]),
            ("switch", [2, 2]),
            ("open-path", [3, 2]),
        ] {
            let (x, y) = rt.find(target).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            assert_eq!(rt.state, expected, "{target}");
        }
    }
}
