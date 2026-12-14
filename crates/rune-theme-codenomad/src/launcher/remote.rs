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

/// The current device keeps its accent after the press fill clears.
#[allow(clippy::too_many_arguments)]
pub fn source_row<S: 'static>(
    key: &str,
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
    let mut primary = ListRow::button(a11y_label.unwrap_or(label))
        .key(key)
        .selection(if has_trailing || current {
            RowSelection::Transparent
        } else {
            RowSelection::Menu
        })
        .gap(gap)
        .disabled(disabled)
        .child(icon(glyph, icon_size).color(icon_color).a11y_hidden())
        .child(row_title(label, t.text(TextRole::Body), title_color))
        .on_press_tx(press);
    if has_trailing {
        primary = primary.remaining().padding_insets(pad_x, pad_y, gap, pad_y);
    } else {
        primary = primary.padding(pad_x, pad_y);
    }
    if let Some(tip) = help {
        primary = primary.help(tip);
    }
    let primary_el = primary
        .build_for(dark_mode)
        .checked(current)
        .press_fill(t.color("menu-item-selected-bg"))
        .press_motion(rune::Anim::INSTANT, rune::Anim::INSTANT);
    let Some(control) = trailing else {
        return primary_el;
    };
    selectable_row_shell(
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
    .key(format!("{key}-row"))
    .pr(t.space(Space::Sm).px())
    .gap(t.space(Space::Xs).px())
    .child(primary_el)
    .child(control)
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
    use crate::launcher::SERVER;
    use rune::{Env, Runtime};
    use serde_json::Value;

    fn node<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
        if tree["key"] == key {
            return Some(tree);
        }
        tree["children"]
            .as_array()?
            .iter()
            .find_map(|child| node(child, key))
    }

    #[test]
    fn source_button_announces_active_state_after_selection() {
        let mut rt = Runtime::new(
            false,
            |&active, cx| {
                crate::layout::render(cx, |_| {
                    source_row(
                        "studio",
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
                        "open",
                        &FOLDER,
                        "Alpha",
                        None,
                        "/alpha",
                        true,
                        None,
                        Some(badge),
                        None,
                        rune::el(),
                        "Ouvrir Alpha",
                        false,
                        |s: &mut [usize; 2], _| s[0] += 1,
                    )
                })
            },
            (360.0, 100.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let mirror: Vec<Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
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

    #[test]
    fn source_row_places_primary_and_folder_action_on_one_line() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                source_row(
                    "launcher-saved-server-studio",
                    &SERVER,
                    "Studio",
                    None,
                    Some("Studio - https://studio.local:9899".into()),
                    false,
                    Some(source_folder_action(
                        "launcher-saved-server-studio-browse",
                        "Browse for a folder",
                        "Browse for a folder".into(),
                        false,
                        |_: &mut (), _| {},
                    )),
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
        let folder = rect("launcher-saved-server-studio-browse");
        assert!(
            primary[0] + primary[2] <= folder[0] + 1.0,
            "trailing folder action must sit to the right of the primary button: primary={primary:?} folder={folder:?}"
        );
        let primary_mid = primary[1] + primary[3] * 0.5;
        let folder_mid = folder[1] + folder[3] * 0.5;
        assert!(
            (primary_mid - folder_mid).abs() <= 4.0,
            "primary row and folder button must stay vertically centered: primary={primary:?} folder={folder:?}"
        );
    }
}
