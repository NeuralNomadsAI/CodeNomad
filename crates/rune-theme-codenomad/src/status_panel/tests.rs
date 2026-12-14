use super::*;
use crate::layout;
use rune::{Env, Runtime, col};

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
