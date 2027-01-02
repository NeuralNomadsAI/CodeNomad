use super::*;
use crate::{layout, test_ui::find_node as node};
use rune::rune_json::Value;
use rune::{Cx, El, col, el};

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
fn disclosure_toggles_by_click_enter_space_and_keeps_inline_info_outside_toggle() {
    #[derive(Default)]
    struct State {
        open: bool,
        info_hits: usize,
    }

    let send_key = |rt: &mut rune::Runtime<State>, key: rune::Key| {
        let ev = rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(0.02);
    };

    let mut rt = rune::Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                disclosure_with_meta(
                    "Variables",
                    Some("(2 variables)"),
                    Some(
                        crate::info_trigger::tip("Variables", "Help", false, |s: &mut State| {
                            s.info_hits += 1;
                        })
                        .key("disc-info"),
                    ),
                    Some(server_scope_badge("Server setting")),
                    s.open,
                    rune::text("Body item"),
                    |s: &mut State| s.open = !s.open,
                )
                .key("vars-disclosure")
            })
        },
        (320.0, 160.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let group = node(&tree, "vars-disclosure").expect("disclosure group");
    let trigger = node(group, "trigger").expect("disclosure trigger");
    assert_eq!(trigger["role"], "button");
    assert_eq!(trigger["name"], "Variables (2 variables)");
    assert!(trigger["states"].to_string().contains("collapsed"));
    assert!(!tree.to_string().contains("Body item"));

    rt.click("disc-info");
    rt.frame(0.02);
    assert_eq!(rt.state.info_hits, 1);
    assert!(
        !rt.state.open,
        "inline info button must not toggle disclosure"
    );

    rt.click("trigger");
    rt.frame(0.02);
    assert!(rt.state.open, "click must open disclosure");
    let open_tree = rt.accessibility_json();
    let trigger = node(&open_tree, "trigger").expect("open trigger");
    assert!(trigger["states"].to_string().contains("expanded"));
    assert!(open_tree.to_string().contains("Body item"));

    rt.update(|_, tx| tx.focus("trigger", true));
    rt.frame(0.02);
    send_key(&mut rt, rune::Key::Enter);
    assert!(!rt.state.open, "Enter must close disclosure");
    assert!(!rt.accessibility_json().to_string().contains("Body item"));

    send_key(&mut rt, rune::Key::Text(" ".into()));
    assert!(rt.state.open, "Space must reopen disclosure");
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

fn collect_roles(tree: &Value, out: &mut Vec<(String, String)>) {
    if let Some(role) = tree["role"].as_str() {
        let name = tree["name"].as_str().unwrap_or_default().to_owned();
        out.push((role.to_owned(), name));
    }
    for child in tree["children"].as_array().into_iter().flatten() {
        collect_roles(child, out);
    }
}

#[test]
fn checkbox_table_preserves_aria_roles_and_checkbox_toggles_in_wide_and_stacked_layouts() {
    for stacked in [false, true] {
        #[derive(Default)]
        struct State {
            stacked: bool,
            checked: bool,
        }
        let mut rt = rune::Runtime::new(
            State {
                stacked,
                checked: false,
            },
            |s, cx| {
                layout::render(cx, |_| {
                    with_stacked(s.stacked, || {
                        checkbox_table_frame(
                            "Notification routing",
                            checkbox_table_header_with_info(
                                "Category",
                                [("Screen", el()), ("History", el()), ("System", el())],
                            ),
                            [checkbox_table_row(
                                "Needs input",
                                [
                                    crate::selection_controls::Checkbox::cell(
                                        "Needs input · Screen",
                                        s.checked,
                                    )
                                    .on_toggle(|s: &mut State| s.checked = !s.checked)
                                    .build()
                                    .key("cell-screen"),
                                    crate::selection_controls::Checkbox::cell(
                                        "Needs input · History",
                                        false,
                                    )
                                    .build()
                                    .key("cell-history"),
                                    crate::selection_controls::Checkbox::cell(
                                        "Needs input · System",
                                        false,
                                    )
                                    .build()
                                    .key("cell-system"),
                                ],
                            )],
                        )
                    })
                })
            },
            (if stacked { 320.0 } else { 640.0 }, 220.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let mut roles = Vec::new();
        collect_roles(&rt.accessibility_json(), &mut roles);
        assert!(roles.contains(&("table".into(), "Notification routing".into())));
        assert_eq!(
            roles
                .iter()
                .filter(|(r, _)| r == "column-header")
                .map(|(_, n)| n.as_str())
                .collect::<Vec<_>>(),
            vec!["Category", "Screen", "History", "System"]
        );
        assert_eq!(
            roles
                .iter()
                .filter(|(r, _)| r == "row-header")
                .map(|(_, n)| n.as_str())
                .collect::<Vec<_>>(),
            vec!["Needs input"]
        );
        assert_eq!(roles.iter().filter(|(r, _)| r == "row").count(), 2);
        assert_eq!(roles.iter().filter(|(r, _)| r == "cell").count(), 3);

        rt.click("cell-screen");
        rt.frame(0.02);
        assert!(rt.state.checked, "checkbox must toggle (stacked={stacked})");
    }
}

#[test]
fn stats_model_table_emits_table_columnheader_rowheader_and_cell_roles() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                stats::model_table(
                    "Models",
                    [
                        "Model".into(),
                        "Steps".into(),
                        "Input".into(),
                        "Output".into(),
                        "Cost".into(),
                    ],
                    [stats::model_row(
                        [
                            "openai/gpt-5".into(),
                            "12".into(),
                            "1,000".into(),
                            "500".into(),
                            "$0.05".into(),
                        ],
                        false,
                    )],
                )
            })
        },
        (560.0, 180.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let mut roles = Vec::new();
    collect_roles(&rt.accessibility_json(), &mut roles);
    assert!(roles.contains(&("table".into(), "Models".into())));
    assert_eq!(
        roles
            .iter()
            .filter(|(r, _)| r == "column-header")
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>(),
        vec!["Model", "Steps", "Input", "Output", "Cost"]
    );
    assert_eq!(
        roles
            .iter()
            .filter(|(r, _)| r == "row-header")
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>(),
        vec!["openai/gpt-5"]
    );
    assert_eq!(
        roles
            .iter()
            .filter(|(r, _)| r == "cell")
            .map(|(_, n)| n.as_str())
            .collect::<Vec<_>>(),
        vec!["12", "1,000", "500", "$0.05"]
    );
    assert_eq!(roles.iter().filter(|(r, _)| r == "row").count(), 2);
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

#[test]
fn palette_swatches_expose_pressed_state_and_activate_on_enter_and_space() {
    #[derive(Default)]
    struct SwatchState {
        selected: usize,
        picks: Vec<usize>,
    }

    fn view(s: &SwatchState, cx: &mut Cx<SwatchState>) -> El {
        layout::render(cx, |_| {
            let items = [
                palette::SwatchItem {
                    key: "accentPrimary",
                    hex: "#4D7AFE",
                    label: "Accent",
                    accessible_label: "Classic · Accent · #4D7AFE".into(),
                    selected: s.selected == 0,
                    disabled: false,
                },
                palette::SwatchItem {
                    key: "surfaceBase",
                    hex: "#111319",
                    label: "Base",
                    accessible_label: "Classic · Base · #111319".into(),
                    selected: s.selected == 1,
                    disabled: false,
                },
                palette::SwatchItem {
                    key: "locked",
                    hex: "#222222",
                    label: "Locked",
                    accessible_label: "Classic · Locked · #222222".into(),
                    selected: false,
                    disabled: true,
                },
            ];
            palette::swatch_strip(&items, false, false, |st: &mut SwatchState, idx| {
                st.selected = idx;
                st.picks.push(idx);
            })
        })
    }

    let mut rt = rune::Runtime::new(
        SwatchState::default(),
        view,
        (320.0, 80.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let accent = node(&tree, "palette-swatch-accentPrimary").expect("accent swatch");
    let base = node(&tree, "palette-swatch-surfaceBase").expect("base swatch");
    let locked = node(&tree, "palette-swatch-locked").expect("locked swatch");
    assert_eq!(accent["role"], "button");
    assert!(has_state(accent, "checked"), "{accent}");
    assert!(has_state(base, "unchecked"), "{base}");
    assert!(has_state(locked, "disabled"), "{locked}");

    // Enter activates the focused swatch button.
    rt.update(|_, tx| tx.focus("palette-swatch-surfaceBase", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.picks, [1]);
    let tree = rt.accessibility_json();
    assert!(has_state(
        node(&tree, "palette-swatch-surfaceBase").unwrap(),
        "checked"
    ));

    // Space also activates the focused swatch button (WAI-ARIA button contract).
    rt.update(|_, tx| tx.focus("palette-swatch-accentPrimary", true));
    rt.frame(0.02);
    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.picks, [1, 0]);
}

#[test]
fn palette_color_editor_marks_invalid_hex_exposes_sliders_and_closes_on_escape() {
    struct EditorState {
        hex_input: rune::TextEdit,
        rgb: [u8; 3],
        closed: bool,
    }

    fn view(s: &EditorState, cx: &mut Cx<EditorState>) -> El {
        layout::render(cx, |_| {
            palette::color_editor(
                "Accent",
                "#4D7AFE",
                s.rgb,
                &s.hex_input,
                "Close",
                |st: &mut EditorState| &mut st.hex_input,
                |_: &mut EditorState| {},
                |st: &mut EditorState, idx, val| st.rgb[idx] = val,
                |st: &mut EditorState| st.closed = true,
            )
        })
    }

    let mut rt = rune::Runtime::new(
        EditorState {
            hex_input: rune::TextEdit::new("#4D7AFE"),
            rgb: [77, 122, 254],
            closed: false,
        },
        view,
        (420.0, 360.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let hex_in = node(node(&tree, "palette-color-hex").unwrap(), "input").unwrap();
    assert!(!has_state(hex_in, "invalid"), "{hex_in}");

    let r_slider = node(&tree, "palette-channel-R").expect("R slider");
    let g_slider = node(&tree, "palette-channel-G").expect("G slider");
    let b_slider = node(&tree, "palette-channel-B").expect("B slider");
    assert_eq!(r_slider["role"], "slider");
    assert_eq!(r_slider["name"], "Accent R");
    assert_eq!(r_slider["value"], "77");
    assert_eq!(g_slider["value"], "122");
    assert_eq!(b_slider["value"], "254");

    // Partial or malformed hex marks the input invalid while preserving the typed draft.
    rt.update(|s, _| s.hex_input = rune::TextEdit::new("#ZZZ"));
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let hex_in = node(node(&tree, "palette-color-hex").unwrap(), "input").unwrap();
    assert!(has_state(hex_in, "invalid"), "{hex_in}");
    assert_eq!(rt.state.hex_input.text, "#ZZZ");

    // Escape closes the modal cleanly.
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.02);
    assert!(rt.state.closed);
}

#[test]
fn settings_number_text_field_exposes_invalid_and_preserves_partial_input() {
    struct PortState {
        port: rune::TextEdit,
    }

    fn view(s: &PortState, cx: &mut Cx<PortState>) -> El {
        let trimmed = s.port.text.trim();
        let invalid =
            !trimmed.is_empty() && trimmed.parse::<u16>().ok().filter(|p| *p > 0).is_none();
        layout::render(cx, |_| {
            number_text_field(
                &s.port,
                "port-field",
                "Port",
                "3000",
                true,
                invalid,
                false,
                |st: &mut PortState| &mut st.port,
            )
        })
    }

    let mut rt = rune::Runtime::new(
        PortState {
            port: rune::TextEdit::new("3000"),
        },
        view,
        (320.0, 80.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let input = node(node(&tree, "port-field").unwrap(), "input").unwrap();
    assert_eq!(input["name"], "Port");
    assert!(!has_state(input, "invalid"));

    rt.update(|s, _| s.port = rune::TextEdit::new("0"));
    rt.frame(0.02);
    let tree = rt.accessibility_json();
    let input = node(node(&tree, "port-field").unwrap(), "input").unwrap();
    assert!(has_state(input, "invalid"));
    assert_eq!(rt.state.port.text, "0");
}

#[test]
fn settings_nav_attaches_scroll_bar_scrolls_and_selects_in_both_themes() {
    #[derive(Default)]
    struct NavState {
        selected: Option<&'static str>,
    }

    const SECTIONS: [(&str, &str); 10] = [
        ("settings-general", "General"),
        ("settings-conversation", "Conversation"),
        ("settings-hotkeys", "Hotkeys"),
        ("settings-notifications", "Notifications"),
        ("settings-voice", "Voice"),
        ("settings-remote", "Remote"),
        ("settings-servers", "Servers"),
        ("settings-opencode", "OpenCode"),
        ("settings-providers", "Providers"),
        ("settings-missions", "Missions"),
    ];

    for dark in [false, true] {
        let mut rt = rune::Runtime::new(
            NavState::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    navigation::nav(
                        "Settings",
                        "Settings sections",
                        SECTIONS
                            .into_iter()
                            .map(|(k, label)| (k, label, s.selected == Some(k))),
                        |s: &mut NavState, key| s.selected = Some(key),
                    )
                })
            },
            (260.0, 160.0),
            rune::Env::new(dark, 1.0),
        );
        rt.frame(0.0);

        let paths: Vec<_> = rt.elements().iter().map(|el| el.path.clone()).collect();
        assert!(
            paths
                .iter()
                .any(|p| p.ends_with("/sidebar-scroll-scroll-area/scroll-bar")),
            "expected sidebar scroll bar for dark={dark}, got {paths:?}"
        );

        rt.click("settings-conversation");
        rt.frame(0.02);
        assert_eq!(rt.state.selected, Some("settings-conversation"));

        let offset_before = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("settings-general"))
            .expect("general row present")
            .rect[1];
        rt.wheel(120.0, 100.0, -160.0);
        for _ in 0..8 {
            rt.frame(0.016);
        }
        let offset_after = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("settings-general"))
            .expect("general row present after scroll")
            .rect[1];
        assert!(
            offset_after < offset_before,
            "expected sidebar-scroll to move rows upward for dark={dark}: {offset_before} -> {offset_after}"
        );
    }
}
