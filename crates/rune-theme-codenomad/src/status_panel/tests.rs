use super::*;
use crate::layout;
use rune::{Env, Runtime, TouchPhase, Tx, col};

#[test]
fn busy_review_freezes_trust() {
    for busy in [false, true] {
        let mut rt = Runtime::new(
            (busy, 0usize),
            |state, cx| {
                layout::render(cx, |_| {
                    extension_review(
                        "Demo",
                        "Author",
                        None,
                        |_, _| {},
                        None,
                        "Permissions",
                        &[],
                        "Warning",
                        "Trust author",
                        true,
                        "Install",
                        "Cancel",
                        state.0,
                        |s: &mut (bool, usize), _| s.1 += 1,
                        |_, _| {},
                        |_, _| {},
                    )
                })
            },
            (288.0, 400.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let key = "panel-extension-trust";
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.01);
        let expected = usize::from(!busy);
        assert_eq!(rt.state.1, expected, "click, busy={busy}");
        rt.update(|_, tx| tx.focus(key, true));
        rt.frame(0.02);
        let space: rune::KeyEvent = rune::Key::Text(" ".into()).into();
        rt.key(space.clone());
        rt.key_up(space);
        rt.frame(0.03);
        assert_eq!(rt.state.1, 2 * expected, "Space, busy={busy}");
    }
}

#[test]
fn grips_identify_the_section_they_move() {
    let mut rt = Runtime::new(
        0i8,
        |_, cx| {
            layout::render(cx, |_| {
                status_section_header(
                    "tokens",
                    "Jetons",
                    false,
                    None,
                    None,
                    None,
                    "Réordonner",
                    false,
                    |_, _| {},
                    |_, _, _| {},
                    |s: &mut i8, step, _| *s += step,
                )
            })
        },
        (320.0, 160.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let key = "status-grip-tokens";
    let grip = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap();
    let name = grip.label.unwrap();
    assert!(
        name.contains("Jetons") && name.contains("Réordonner"),
        "{name}"
    );
    rt.update(|_, tx| tx.focus(key, true));
    rt.frame(0.01);
    rt.key(rune::Key::Down.into());
    rt.frame(0.02);
    assert_eq!(rt.state, 1);
}

#[test]
fn plugin_menu_scrolls_to_actions_when_the_window_is_short() {
    let mut rt = Runtime::new(
        true,
        |open, cx| {
            layout::render(cx, |_| {
                let (body, overlays) = collect_overlays(&Hints::default(), || {
                    let items = (0..6)
                        .map(|index| {
                            plugin_action(
                                &format!("action-{index}"),
                                "Plugin action",
                                &MORE_HORIZONTAL,
                                false,
                                |open: &mut bool, _| *open = false,
                            )
                        })
                        .collect();
                    col().pt(50.0).child(plugin_actions(
                        "plugin-popup".into(),
                        "trigger",
                        "Actions for example",
                        PluginMenuTrigger::Row,
                        *open,
                        false,
                        false,
                        None,
                        items,
                        |open, _, _| {
                            *open = true;
                            true
                        },
                        |open, _| *open = false,
                    ))
                });
                layout::with_overlays(body, overlays)
            })
        },
        (360.0, 140.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let [x, y, _, h] = rt.presented("plugin-popup").unwrap().0;
    let last = |rt: &Runtime<bool>| rt.presented("action-5").unwrap().0[1];
    let before = last(&rt);
    rt.wheel(x + 20.0, y + h * 0.5, -240.0);
    rt.frame(0.2);
    rt.frame(0.4);
    assert!(rt.state, "a wheel inside the menu keeps it open");
    assert!(last(&rt) < before, "the wheel reveals later actions");
}

#[test]
fn status_panel_controls_expose_accessible_labels_and_roles() {
    let mut rt = Runtime::new(
        false,
        |checked, _| {
            layout::with_appearance(true, || {
                let trigger = customize_trigger("Customize", false, false, |_: &mut bool, _| {});
                let tabs = crate::shell::panel_tabs(
                    "Right panel",
                    &["Status", "Files"],
                    0,
                    |_: &mut bool, _, _| {},
                );
                col()
                    .w_full()
                    .h_full()
                    .child(right_panel_header(false, true, false, trigger, tabs))
                    .child(token_metrics_row(
                        "chips",
                        [token_metric_chip("Entrée", "669K", "669 000").key("chip-in")],
                    ))
                    .child(
                        crate::selection_controls::Switch::new("Plugin — Global", *checked)
                            .compact()
                            .tone(crate::selection_controls::SwitchTone::Success)
                            .on_toggle(|state: &mut bool| {
                                *state = !*state;
                            })
                            .build()
                            .key("green-switch"),
                    )
            })
        },
        (360.0, 180.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let a11y = rt.accessibility_json().to_string();
    assert!(a11y.contains("Entrée: 669 000"));
    assert!(a11y.contains("Plugin — Global"));
    assert!(a11y.contains("Customize"));

    let elements = rt.elements();
    let customize_idx = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("right-panel-customize-toggle"))
        .expect("customize trigger");
    let tab0_idx = elements
        .iter()
        .position(|e| e.key.as_deref() == Some("right-panel-tab-0"))
        .expect("tab 0");
    assert!(
        customize_idx < tab0_idx,
        "customize trigger must precede tabs in element order"
    );
}

#[test]
fn customization_popover_is_modal_dialog_with_escape_and_focus_return() {
    #[derive(Default)]
    struct App {
        open: bool,
        background_clicks: usize,
    }
    let mut rt = Runtime::new(
        App {
            open: true,
            background_clicks: 0,
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                let mut root = col()
                    .w(360.0)
                    .h(260.0)
                    .child(
                        layout::button("Background", false, |s: &mut App| {
                            s.background_clicks += 1;
                        })
                        .key("bg-btn"),
                    )
                    .child(customize_trigger(
                        "Customize",
                        s.open,
                        false,
                        |s: &mut App, _| {
                            s.open = !s.open;
                        },
                    ));
                if s.open {
                    root = root.child(customization_popover(
                        "Customize right panel",
                        320.0,
                        false,
                        false,
                        Vec::new(),
                        "Reset",
                        |_: &mut App, _| {},
                        |s: &mut App, _| s.open = false,
                        None,
                    ));
                }
                root
            })
        },
        (360.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(0.016);
    let elements = rt.elements();
    let popover = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-customization-popover"))
        .expect("customization popover mounted");
    assert_eq!(popover.role, "dialog");

    // Escape dismisses modal dialog and restores focus to customize trigger.
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(!rt.state.open, "Escape must dismiss customization popover");
    let mut focused = None;
    rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
    assert_eq!(
        focused.as_deref(),
        Some("right-panel-customize-toggle"),
        "focus must return to right-panel-customize-toggle after dismiss"
    );
}

#[test]
fn status_section_header_toggles_on_enter_and_space_and_isolates_trailing_controls() {
    #[derive(Default)]
    struct State {
        expanded: bool,
        info_clicks: usize,
        drags: usize,
        moves: i8,
    }

    fn find_a11y<'a>(
        node: &'a rune::rune_json::Value,
        key: &str,
    ) -> Option<&'a rune::rune_json::Value> {
        if node["key"].as_str() == Some(key) {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    let send_key = |rt: &mut Runtime<State>, key: rune::Key| {
        let ev = rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(1.0 / 60.0);
    };

    let mut rt = Runtime::new(
        State::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let info = layout::button("Info", false, |s: &mut State| s.info_clicks += 1)
                    .key("status-info-tokens");
                status_section_header(
                    "tokens",
                    "Tokens",
                    s.expanded,
                    None,
                    Some("12K"),
                    Some(info),
                    "Reorder",
                    false,
                    |s: &mut State, _| s.expanded = !s.expanded,
                    |s: &mut State, _, _| s.drags += 1,
                    |s: &mut State, step, _| s.moves += step,
                )
            })
        },
        (360.0, 160.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let header = find_a11y(&tree, "status-section-header-tokens").expect("section header group");
    assert_eq!(header["role"].as_str(), Some("group"));
    let trigger = find_a11y(header, "trigger").expect("section trigger inside header");
    assert_eq!(trigger["role"].as_str(), Some("button"));
    assert!(
        trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "collapsed"))
    );

    rt.update(|_, tx| tx.focus("trigger", true));
    rt.frame(0.01);
    send_key(&mut rt, rune::Key::Enter);
    assert!(rt.state.expanded, "Enter must expand section header");
    let expanded_tree = rt.accessibility_json();
    let trigger = find_a11y(&expanded_tree, "trigger").expect("section trigger after Enter");
    assert!(
        trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|v| v == "expanded"))
    );

    send_key(&mut rt, rune::Key::Text(" ".into()));
    assert!(!rt.state.expanded, "Space must collapse section header");

    let (ix, iy) = rt.find("status-info-tokens").expect("info button rect");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.02);
    assert_eq!(rt.state.info_clicks, 1);
    assert!(
        !rt.state.expanded,
        "clicking info action must not toggle section"
    );

    let (gx, gy) = rt.find("status-grip-tokens").expect("grip rect");
    rt.pointer_down(gx, gy);
    rt.frame(0.03);
    rt.pointer_move(gx, gy + 12.0);
    rt.frame(0.04);
    rt.pointer_up(gx, gy + 12.0);
    rt.frame(0.05);
    assert!(rt.state.drags > 0);
    assert!(
        !rt.state.expanded,
        "dragging reorder grip must not toggle section"
    );

    rt.update(|_, tx| tx.focus("status-grip-tokens", true));
    rt.frame(0.06);
    send_key(&mut rt, rune::Key::Down);
    assert_eq!(rt.state.moves, 1);
    assert!(
        !rt.state.expanded,
        "keyboard reorder on grip must not toggle section"
    );

    let (tx, ty) = rt.find("trigger").expect("trigger rect");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.07);
    assert!(rt.state.expanded, "clicking trigger must toggle section");
}

#[test]
fn saved_permissions_disclosure_supports_keyboard_touch_rtl_and_virtualizes_2000_rules() {
    struct App {
        open: bool,
        reloads: usize,
        rtl: bool,
        rules: Vec<(String, String, String)>,
    }

    fn row_key(s: &App, i: usize, key: &mut String) {
        use std::fmt::Write;
        if let Some((id, _, _)) = s.rules.get(i) {
            let _ = write!(key, "permission-saved-rule-{i}-{id}");
        }
    }

    fn row_fields(s: &App, i: usize) -> Option<SavedRuleRow<'_>> {
        s.rules.get(i).map(|(_, action, resource)| SavedRuleRow {
            action: action.as_str(),
            resource: resource.as_str(),
        })
    }

    let send_key = |rt: &mut Runtime<App>, key: rune::Key| {
        let ev = rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(1.0 / 60.0);
    };

    let rules: Vec<(String, String, String)> = (0..2_000)
        .map(|i| {
            (
                format!("psv_{i}"),
                "edit".into(),
                format!("src/file_{i}.rs"),
            )
        })
        .collect();
    let mut rt = Runtime::new(
        App {
            open: false,
            reloads: 0,
            rtl: false,
            rules,
        },
        |s, cx| {
            layout::render(cx, |_| {
                let body = s.open.then(|| {
                    saved_permissions_list::<App>(
                        "Always Allow rules",
                        s.rules.len(),
                        1,
                        s.rtl,
                        row_key,
                        row_fields,
                    )
                });
                let reload = s.open.then(|| {
                    (
                        "Reload saved rules",
                        false,
                        Box::new(|s: &mut App, _: &mut Tx| s.reloads += 1)
                            as Box<dyn Fn(&mut App, &mut Tx)>,
                    )
                });
                saved_permissions_disclosure(
                    "Always Allow rules",
                    s.open.then_some(s.rules.len()),
                    s.open,
                    true,
                    s.rtl,
                    reload,
                    |s: &mut App, _| s.open = !s.open,
                    body,
                )
            })
        },
        (320.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("permission-saved-list").is_none());

    // Keyboard Enter opens the disclosure and mounts bounded virtualized rows.
    rt.update(|_, tx| tx.focus("permission-saved-toggle", true));
    rt.frame(0.01);
    send_key(&mut rt, rune::Key::Enter);
    assert!(rt.state.open, "Enter must open saved rules disclosure");
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }

    let list_el = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("permission-saved-list"))
        .expect("saved rules list mounted");
    assert_eq!(list_el.role, "region");
    assert!(
        list_el.scroll_axes[1],
        "saved rules viewport must scroll vertically"
    );
    assert!(
        rt.find("permission-saved-rule-0-psv_0").is_some(),
        "first rule row must be mounted"
    );
    assert!(
        rt.find("permission-saved-rule-1999-psv_1999").is_none(),
        "2000th rule row must stay virtualized offscreen"
    );

    // Reload action stays isolated from the disclosure trigger.
    let (rx, ry) = rt.find("permission-saved-reload").expect("reload button");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.02);
    assert_eq!(rt.state.reloads, 1);
    assert!(
        rt.state.open,
        "clicking reload must not collapse saved rules disclosure"
    );

    // Touch and RTL mode preserve accessibility semantics and respond to real touch taps.
    rt.set_touch_controls(true);
    rt.update(|s, _| s.rtl = true);
    rt.frame(0.03);
    let els = rt.elements();
    let toggle = els
        .iter()
        .find(|el| el.key.as_deref() == Some("permission-saved-toggle"))
        .expect("touch disclosure trigger");
    let reload_el = els
        .iter()
        .find(|el| el.key.as_deref() == Some("permission-saved-reload"))
        .expect("touch reload button");
    assert_eq!(toggle.role, "button");
    assert_eq!(toggle.expanded, Some(true));
    assert_eq!(reload_el.role, "button");

    let (rx, ry) = rt
        .find("permission-saved-reload")
        .expect("touch reload button");
    rt.touch(1, TouchPhase::Started, rx, ry, 0.1);
    rt.touch(1, TouchPhase::Ended, rx, ry, 0.12);
    rt.frame(0.02);
    assert!(rt.touch_controls(), "touch tap must keep touch mode active");
    assert_eq!(rt.state.reloads, 2);
    assert!(
        rt.state.open,
        "tapping reload in touch RTL mode must not collapse saved rules disclosure"
    );

    // Space collapses the disclosure again, and a touch tap reopens it.
    rt.update(|_, tx| tx.focus("permission-saved-toggle", true));
    rt.frame(0.04);
    send_key(&mut rt, rune::Key::Text(" ".into()));
    assert!(!rt.state.open, "Space must collapse saved rules disclosure");
    assert!(rt.find("permission-saved-list").is_none());

    let (tx_x, tx_y) = rt
        .find("permission-saved-toggle")
        .expect("collapsed touch disclosure trigger");
    rt.touch(2, TouchPhase::Started, tx_x, tx_y, 0.2);
    rt.touch(2, TouchPhase::Ended, tx_x, tx_y, 0.22);
    rt.frame(0.02);
    assert!(
        rt.state.open,
        "touch tap must reopen saved rules disclosure"
    );
}
