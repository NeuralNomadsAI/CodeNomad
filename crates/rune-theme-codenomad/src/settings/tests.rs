use super::*;
use crate::layout;
use rune::{Cx, El, col, el};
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
fn collapsed_disclosure_announces_count_with_label() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                disclosure_with_meta(
                    "Variables",
                    Some("(2 variables)"),
                    None,
                    None,
                    false,
                    el(),
                    |_: &mut ()| {},
                )
            })
        },
        (320.0, 80.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let trigger = node(&tree, "trigger").unwrap();
    assert_eq!(trigger["name"], "Variables (2 variables)");
}

#[test]
fn stepping_picker_steps_while_closed_and_opens_with_alt_down() {
    #[derive(Default)]
    struct State {
        open: bool,
        selected: usize,
    }
    const OPTIONS: [&str; 3] = ["One", "Two", "Three"];
    fn view(s: &State, cx: &mut Cx<State>) -> El {
        layout::render(cx, |_| {
            let mut layers = Vec::new();
            let trigger = build_picker(
                stepping_picker("step", "Choice", &OPTIONS)
                    .current(Some(OPTIONS[s.selected]))
                    .open(s.open)
                    .on_toggle(|s: &mut State| s.open = !s.open)
                    .on_close(|s: &mut State| s.open = false)
                    .on_choose(|s: &mut State, value, _| {
                        s.open = false;
                        if let Some(index) = OPTIONS.iter().position(|&v| v == value) {
                            s.selected = index;
                        }
                    }),
                &mut layers,
            );
            col().w_full().h_full().child(trigger).children(layers)
        })
    }
    let mut rt = rune::Runtime::new(
        State::default(),
        view,
        (320.0, 240.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("step-trigger", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Down,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 1);

    rt.key(rune::KeyEvent {
        key: rune::Key::Up,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(!rt.state.open);
    assert_eq!(rt.state.selected, 0);

    rt.key(rune::KeyEvent {
        key: rune::Key::Down,
        mods: rune::Mods {
            alt: true,
            ..Default::default()
        },
    });
    rt.frame(0.02);
    assert!(rt.state.open);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("option0")));
}

#[test]
fn binary_row_item_exposes_path_to_accessibility_for_duplicate_labels() {
    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        layout::render(cx, |_| {
            binary_list([
                binary_row_item(
                    "opencode",
                    Some("/usr/local/bin/opencode"),
                    None,
                    true,
                    false,
                    "bin-1".into(),
                    |_: &mut ()| {},
                    None::<(String, &str, fn(&mut ()))>,
                ),
                binary_row_item(
                    "opencode",
                    Some("/opt/alt/bin/opencode"),
                    None,
                    false,
                    false,
                    "bin-2".into(),
                    |_: &mut ()| {},
                    None::<(String, &str, fn(&mut ()))>,
                ),
            ])
        })
    }

    let mut rt = rune::Runtime::new((), view, (480.0, 240.0), rune::Env::new(false, 1.0));
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    assert!(
        a11y.contains("/usr/local/bin/opencode") && a11y.contains("/opt/alt/bin/opencode"),
        "binary paths must remain visible in accessibility output: {a11y}"
    );
}

#[test]
fn secondary_action_responds_once_to_click_enter_and_space_and_is_inert_when_disabled() {
    #[derive(Default)]
    struct State {
        enabled_hits: usize,
        disabled_hits: usize,
    }

    fn view(_: &State, cx: &mut rune::Cx<State>) -> El {
        layout::render(cx, |_| {
            col()
                .w_full()
                .h_full()
                .child(
                    secondary_action("Refresh", false, |s: &mut State| s.enabled_hits += 1)
                        .key("sec-enabled"),
                )
                .child(
                    secondary_action("Reset", true, |s: &mut State| s.disabled_hits += 1)
                        .key("sec-disabled"),
                )
        })
    }

    let mut rt = rune::Runtime::new(
        State::default(),
        view,
        (320.0, 200.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let (x, y) = rt.find("sec-enabled").expect("enabled button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.enabled_hits, 1);

    rt.update(|_, tx| tx.focus("sec-enabled", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.enabled_hits, 2);

    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.enabled_hits, 3);

    let (dx, dy) = rt.find("sec-disabled").expect("disabled button");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    assert_eq!(rt.state.disabled_hits, 0);
}

#[test]
fn icon_label_action_maps_stop_to_stop_square_not_info() {
    assert_eq!(
        actions::icon_label_glyph("stop").name,
        icons::STOP_SQUARE.name
    );
    assert_ne!(actions::icon_label_glyph("stop").name, icons::INFO.name);
}

#[test]
fn setting_row_checkbox_toggles_by_click_space_and_enter_and_ignores_disabled() {
    #[derive(Default)]
    struct ToggleState {
        toggled: usize,
        disabled_toggled: usize,
    }
    let mut rt = rune::Runtime::new(
        ToggleState::default(),
        |s, cx| {
            layout::render(cx, |_| {
                col()
                    .w(380.0)
                    .child(
                        crate::selection_controls::Checkbox::setting_row(
                            "Enabled setting",
                            s.toggled % 2 == 0,
                        )
                        .on_toggle(|s: &mut ToggleState| s.toggled += 1)
                        .build()
                        .key("enabled-check"),
                    )
                    .child(
                        crate::selection_controls::Checkbox::setting_row("Disabled setting", false)
                            .disabled(true)
                            .on_toggle(|s: &mut ToggleState| s.disabled_toggled += 1)
                            .build()
                            .key("disabled-check"),
                    )
            })
        },
        (380.0, 200.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.accessibility_json().to_string().contains("\"checked\""));

    let (x, y) = rt.find("enabled-check").expect("enabled-check");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert_eq!(rt.state.toggled, 1);

    rt.update(|_, tx| tx.focus("enabled-check", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.toggled, 2);

    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.toggled, 3);

    let (dx, dy) = rt.find("disabled-check").expect("disabled-check");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.02);
    assert_eq!(rt.state.disabled_toggled, 0);
}

#[test]
fn remote_address_disclosure_toggles_by_click_and_enter() {
    let mut rt = rune::Runtime::new(
        false,
        |expanded, cx| {
            layout::render(cx, |_| {
                remote_address_disclosure_toggle(
                    "other-addrs",
                    "Other addresses (3)",
                    *expanded,
                    |s: &mut bool| *s = !*s,
                )
            })
        },
        (400.0, 120.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(!rt.state);
    rt.click("other-addrs");
    rt.frame(0.0);
    assert!(rt.state);
    rt.update(|_, tx| tx.focus("other-addrs", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.0);
    assert!(!rt.state);
}

#[test]
fn auth_dialog_close_button_invokes_on_dismiss() {
    #[derive(Default)]
    struct Dismissed(bool);
    let mut rt = rune::Runtime::new(
        Dismissed::default(),
        |_, cx| {
            layout::render(cx, |_| {
                authentication_dialog_with_dismiss(
                    "Sign in",
                    Some("https://home.example.test"),
                    [el().h(80.0).w_full()],
                    None,
                    [primary_action("Sign in", false, |_: &mut Dismissed| {})],
                    Some(|s: &mut Dismissed| s.0 = true),
                )
            })
        },
        (360.0, 420.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt
        .find("direct-recovery-close")
        .expect("direct-recovery-close header button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(rt.state.0, "header close button must invoke on_dismiss");
}
