use super::*;
use rune::{Env, Runtime};

#[test]
fn link_button_activates_on_enter_and_space_while_navigation_link_uses_enter() {
    #[derive(Default)]
    struct Hits {
        action: usize,
        nav: usize,
        disabled: usize,
    }
    fn view(_: &Hits, cx: &mut rune::Cx<Hits>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .child(
                    Button::<Hits>::link("Clear")
                        .key("act")
                        .on_press(|h| h.action += 1)
                        .build(),
                )
                .child(
                    Button::<Hits>::link("Docs")
                        .navigation_link(true)
                        .key("nav")
                        .on_press(|h| h.nav += 1)
                        .build(),
                )
                .child(
                    Button::<Hits>::link("Locked")
                        .disabled(true)
                        .key("dis")
                        .on_press(|h| h.disabled += 1)
                        .build(),
                )
        })
    }
    let mut rt = Runtime::new(Hits::default(), view, (320.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);

    rt.update(|_, tx| tx.focus("act", true));
    rt.frame(0.01);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.02);
    assert_eq!(rt.state.action, 2);

    rt.update(|_, tx| tx.focus("nav", true));
    rt.frame(0.03);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.04);
    assert_eq!(rt.state.nav, 1);

    let (dx, dy) = rt.find("dis").unwrap();
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(0.05);
    assert_eq!(rt.state.disabled, 0);
}

#[test]
fn focusable_disabled_button_stays_inert_and_still_handles_escape() {
    #[derive(Default)]
    struct EscState {
        pressed: usize,
        escaped: usize,
    }
    fn view(_: &EscState, cx: &mut rune::Cx<EscState>) -> El {
        layout::render(cx, |_| {
            Button::<EscState>::secondary("Locked")
                .key("locked")
                .disabled(true)
                .focusable_when_disabled(true)
                .on_press_tx(|s, _| s.pressed += 1)
                .on_escape_opt(Some(Rc::new(|s: &mut EscState, _| s.escaped += 1)))
                .build()
        })
    }
    let send_key = |rt: &mut Runtime<EscState>, key: Key| {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
    };
    let mut rt = Runtime::new(
        EscState::default(),
        view,
        (320.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let els = rt.elements();
    let locked = els
        .iter()
        .find(|e| e.key.as_deref() == Some("locked"))
        .unwrap();
    assert!(locked.focusable);
    assert!(
        rt.accessibility_tree()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Locked") && node.is_disabled())
    );

    let (x, y) = rt.find("locked").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.05);
    assert_eq!(rt.state.pressed, 0);

    send_key(&mut rt, Key::Tab);
    rt.frame(0.05);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("locked") && e.focused)
    );

    send_key(&mut rt, Key::Enter);
    send_key(&mut rt, Key::Text(" ".into()));
    rt.frame(0.05);
    assert_eq!(rt.state.pressed, 0);

    send_key(&mut rt, Key::Escape);
    rt.frame(0.05);
    assert_eq!(rt.state.escaped, 1);
}

fn send_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
}

fn click<S: 'static>(rt: &mut Runtime<S>, key: &str, t: f64) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("missing element {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(t);
}

fn find_a11y_node<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y_node(child, key))
}

#[test]
fn text_button_variants_and_presets_activate_and_respect_disabled() {
    #[derive(Default)]
    struct Counts {
        primary: usize,
        secondary: usize,
        ghost: usize,
        danger: usize,
        toolbar: usize,
        tertiary: usize,
        disabled: usize,
    }
    fn view(_: &Counts, cx: &mut rune::Cx<Counts>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .child(
                    Button::<Counts>::primary("Save")
                        .key("primary")
                        .on_press(|c| c.primary += 1)
                        .build(),
                )
                .child(
                    Button::<Counts>::secondary("Cancel")
                        .key("secondary")
                        .on_press(|c| c.secondary += 1)
                        .build(),
                )
                .child(
                    Button::<Counts>::ghost("Back")
                        .icon(&crate::icons::ARROW_LEFT)
                        .icon_size(14.0)
                        .mirror_icon_in_rtl(true)
                        .key("ghost")
                        .on_press(|c| c.ghost += 1)
                        .build(),
                )
                .child(
                    Button::<Counts>::danger("Delete")
                        .key("danger")
                        .on_press(|c| c.danger += 1)
                        .build(),
                )
                .child(
                    toolbar_button("Fold", false, |c: &mut Counts, _| c.toolbar += 1)
                        .key("toolbar"),
                )
                .child(
                    tertiary_button("Retry", false, |c: &mut Counts, _| c.tertiary += 1)
                        .key("tertiary"),
                )
                .child(
                    Button::<Counts>::secondary("Disabled")
                        .disabled(true)
                        .key("disabled")
                        .on_press(|c| c.disabled += 1)
                        .build(),
                )
        })
    }

    let mut rt = Runtime::new(Counts::default(), view, (360.0, 360.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let els = rt.elements();
    for key in [
        "primary",
        "secondary",
        "ghost",
        "danger",
        "toolbar",
        "tertiary",
    ] {
        let el = els
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(el.role, "button", "{key}");
        assert!(el.focusable, "{key}");
    }
    let dis = els
        .iter()
        .find(|e| e.key.as_deref() == Some("disabled"))
        .unwrap();
    assert!(!dis.focusable);
    assert!(
        rt.accessibility_tree()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Disabled") && node.is_disabled())
    );

    let mut now = 0.02;
    for key in [
        "primary",
        "secondary",
        "ghost",
        "danger",
        "toolbar",
        "tertiary",
    ] {
        click(&mut rt, key, now);
        now += 0.02;
        rt.update(move |_, tx| tx.focus(key, true));
        rt.frame(now);
        now += 0.02;
        send_key(&mut rt, Key::Enter);
        send_key(&mut rt, Key::Text(" ".into()));
        rt.frame(now);
        now += 0.02;
    }
    assert_eq!(rt.state.primary, 3);
    assert_eq!(rt.state.secondary, 3);
    assert_eq!(rt.state.ghost, 3);
    assert_eq!(rt.state.danger, 3);
    assert_eq!(rt.state.toolbar, 3);
    assert_eq!(rt.state.tertiary, 3);

    click(&mut rt, "disabled", now);
    assert_eq!(rt.state.disabled, 0);
}

#[test]
fn button_aria_states_expose_expanded_and_pressed() {
    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .child(
                    Button::<()>::secondary("Menu")
                        .expanded(true)
                        .key("menu")
                        .on_press(|_| {})
                        .build(),
                )
                .child(
                    Button::<()>::ghost("Pin")
                        .muted(true)
                        .pressed(true)
                        .key("pin")
                        .on_press(|_| {})
                        .build(),
                )
        })
    }

    let mut rt = Runtime::new((), view, (320.0, 160.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let json = rt.accessibility_json();
    let menu = find_a11y_node(&json, "menu").expect("menu node");
    assert!(
        menu["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "expanded")),
        "{menu}"
    );
    let pin = find_a11y_node(&json, "pin").expect("pin node");
    assert!(
        pin["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "checked")),
        "{pin}"
    );
}

#[test]
fn multiline_and_focusable_disabled_links_keep_role_activation_and_escape() {
    #[derive(Default)]
    struct LinkState {
        kit_locked_hits: usize,
        kit_locked_escapes: usize,
        mini_action: usize,
        mini_nav: usize,
        custom_nav: usize,
        mini_locked_hits: usize,
        mini_locked_escapes: usize,
    }
    fn view(_: &LinkState, cx: &mut rune::Cx<LinkState>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .child(
                    Button::<LinkState>::link("Locked link")
                        .disabled(true)
                        .focusable_when_disabled(true)
                        .key("kit-locked")
                        .on_press(|s| s.kit_locked_hits += 1)
                        .on_escape_opt(Some(Rc::new(|s: &mut LinkState, _| {
                            s.kit_locked_escapes += 1;
                        })))
                        .build(),
                )
                .child(
                    Button::<LinkState>::link("Open details")
                        .control_size(ControlSize::Mini)
                        .key("mini-act")
                        .on_press(|s| s.mini_action += 1)
                        .build(),
                )
                .child(
                    Button::<LinkState>::link("Release notes")
                        .control_size(ControlSize::Mini)
                        .navigation_link(true)
                        .key("mini-nav")
                        .on_press(|s| s.mini_nav += 1)
                        .build(),
                )
                .child(
                    Button::<LinkState>::link("Usage")
                        .navigation_link(true)
                        .label_with(|style, ink| text("Usage").font(style).color(ink))
                        .key("custom-nav")
                        .on_press(|s| s.custom_nav += 1)
                        .build(),
                )
                .child(
                    Button::<LinkState>::link("Unavailable")
                        .control_size(ControlSize::Mini)
                        .disabled(true)
                        .focusable_when_disabled(true)
                        .key("mini-locked")
                        .on_press(|s| s.mini_locked_hits += 1)
                        .on_escape_opt(Some(Rc::new(|s: &mut LinkState, _| {
                            s.mini_locked_escapes += 1;
                        })))
                        .build(),
                )
        })
    }

    let mut rt = Runtime::new(
        LinkState::default(),
        view,
        (360.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let els = rt.elements();
    let role_of = |key: &str| {
        els.iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .role
            .clone()
    };
    assert_eq!(role_of("mini-act"), "button");
    assert_eq!(role_of("mini-nav"), "link");
    assert_eq!(role_of("custom-nav"), "link");
    for key in ["kit-locked", "mini-locked"] {
        assert!(
            els.iter()
                .any(|e| e.key.as_deref() == Some(key) && e.focusable),
            "{key} must remain focusable"
        );
    }
    let tree = rt.accessibility_tree();
    for label in ["Locked link", "Unavailable"] {
        assert!(
            tree.nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label) && node.is_disabled()),
            "missing aria-disabled node for {label}"
        );
    }

    let mut now = 0.02;
    for key in ["kit-locked", "mini-locked"] {
        click(&mut rt, key, now);
        now += 0.02;
        rt.update(move |_, tx| tx.focus(key, true));
        rt.frame(now);
        now += 0.02;
        send_key(&mut rt, Key::Enter);
        send_key(&mut rt, Key::Text(" ".into()));
        send_key(&mut rt, Key::Escape);
        rt.frame(now);
        now += 0.02;
    }
    assert_eq!(rt.state.kit_locked_hits, 0);
    assert_eq!(rt.state.kit_locked_escapes, 1);
    assert_eq!(rt.state.mini_locked_hits, 0);
    assert_eq!(rt.state.mini_locked_escapes, 1);

    for key in ["mini-act", "mini-nav", "custom-nav"] {
        rt.update(move |_, tx| tx.focus(key, true));
        rt.frame(now);
        now += 0.02;
        send_key(&mut rt, Key::Enter);
        send_key(&mut rt, Key::Text(" ".into()));
        rt.frame(now);
        now += 0.02;
    }
    assert_eq!(rt.state.mini_action, 2);
    assert_eq!(rt.state.mini_nav, 1);
    assert_eq!(rt.state.custom_nav, 1);
}

#[test]
fn copy_buttons_and_migrated_text_buttons_preserve_role_and_keyboard_activation() {
    #[derive(Default)]
    struct ActionHits {
        copy: usize,
        copy_disabled: usize,
        doc_copy: usize,
        doc_copied: usize,
        more: usize,
        more_disabled: usize,
        stage: usize,
        manage: usize,
    }
    fn view(_: &ActionHits, cx: &mut rune::Cx<ActionHits>) -> El {
        layout::render(cx, |_| {
            rune::col()
                .w_full()
                .child(
                    crate::icon_button::copy_button(
                        "Copy patch",
                        false,
                        |s: &mut ActionHits, _| {
                            s.copy += 1;
                        },
                    )
                    .key("copy-on"),
                )
                .child(
                    crate::icon_button::copy_button(
                        "Copy disabled",
                        true,
                        |s: &mut ActionHits, _| {
                            s.copy_disabled += 1;
                        },
                    )
                    .key("copy-off"),
                )
                .child(
                    crate::document_reader::copy_button(
                        true,
                        "Copy file",
                        false,
                        |s: &mut ActionHits, _| {
                            s.doc_copy += 1;
                        },
                    )
                    .key("doc-copy-idle"),
                )
                .child(
                    crate::document_reader::copy_button(
                        true,
                        "Copied",
                        true,
                        |s: &mut ActionHits, _| {
                            s.doc_copied += 1;
                        },
                    )
                    .key("doc-copy-done"),
                )
                .child(
                    crate::git_panel::panel_more_button(
                        "Load more",
                        None,
                        false,
                        |s: &mut ActionHits, _| {
                            s.more += 1;
                        },
                    )
                    .key("git-more"),
                )
                .child(
                    crate::git_panel::panel_more_button(
                        "Load disabled",
                        None,
                        true,
                        |s: &mut ActionHits, _| {
                            s.more_disabled += 1;
                        },
                    )
                    .key("git-more-off"),
                )
                .child(
                    crate::git_panel::stage_action_button(
                        "Stage",
                        Some("src/lib.rs"),
                        None,
                        false,
                        |s: &mut ActionHits, _| {
                            s.stage += 1;
                        },
                    )
                    .key("git-stage"),
                )
                .child(crate::composer::model_picker::manage_providers_footer(
                    "Manage Providers",
                    |s: &mut ActionHits, _| {
                        s.manage += 1;
                    },
                ))
        })
    }

    let mut rt = Runtime::new(
        ActionHits::default(),
        view,
        (360.0, 420.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let els = rt.elements();
    for (key, expected_label) in [
        ("copy-on", "Copy patch"),
        ("doc-copy-idle", "Copy file"),
        ("doc-copy-done", "Copied"),
        ("git-more", "Load more"),
        ("git-stage", "Stage · src/lib.rs"),
        ("model-manage-providers", "Manage Providers"),
    ] {
        let el = els
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"));
        assert_eq!(el.role, "button", "{key}");
        assert_eq!(el.label.as_deref(), Some(expected_label), "{key}");
        assert!(el.focusable, "{key}");
    }
    for (key, label) in [
        ("copy-off", "Copy disabled"),
        ("git-more-off", "Load disabled"),
    ] {
        let el = els
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"));
        assert!(!el.focusable, "{key}");
        assert!(
            rt.accessibility_tree()
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label) && node.is_disabled()),
            "missing disabled accessibility node for {label}"
        );
    }

    let mut now = 0.02;
    for key in [
        "copy-on",
        "doc-copy-idle",
        "doc-copy-done",
        "git-more",
        "git-stage",
        "model-manage-providers",
    ] {
        click(&mut rt, key, now);
        now += 0.02;
        rt.update(move |_, tx| tx.focus(key, true));
        rt.frame(now);
        now += 0.02;
        send_key(&mut rt, Key::Enter);
        send_key(&mut rt, Key::Text(" ".into()));
        rt.frame(now);
        now += 0.02;
    }
    assert_eq!(rt.state.copy, 3);
    assert_eq!(rt.state.doc_copy, 3);
    assert_eq!(rt.state.doc_copied, 3);
    assert_eq!(rt.state.more, 3);
    assert_eq!(rt.state.stage, 3);
    assert_eq!(rt.state.manage, 3);

    click(&mut rt, "copy-off", now);
    now += 0.02;
    click(&mut rt, "git-more-off", now);
    assert_eq!(rt.state.copy_disabled, 0);
    assert_eq!(rt.state.more_disabled, 0);
}
