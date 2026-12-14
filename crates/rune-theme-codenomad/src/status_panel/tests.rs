use super::*;
use crate::{Length, layout, tokens};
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
fn automation_schedule_does_not_cover_touch_actions() {
    for width in [360.0, crate::shell::PANEL_MIN[1]] {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let line = automation_row::<()>(
                        "a",
                        "Active",
                        AutomationBadgeTone::Active,
                        "Check",
                        "10:00 AM · 363×",
                        "Check",
                        false,
                        false,
                        |_, _| {},
                        Some(("Run", Box::new(|_, _| {}))),
                        Some((false, "Pause", Box::new(|_, _| {}))),
                        "Delete",
                        |_, _| {},
                    );
                    status_section_item(
                        "automations",
                        rune::el(),
                        Some(automations_block("Automations", [line])),
                    )
                })
            },
            (width, 160.0),
            Env::new(true, 1.0),
        );
        rt.set_touch_controls(true);
        rt.frame(0.0);
        let title = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some("Check"))
            .unwrap()
            .rect;
        let [tx, ty, tw, th] = title;
        let meta = rt.presented("automation-meta-a").unwrap().0;
        let [x, y, w, h] = meta;
        assert!(tw > 0.0 && tx + tw <= width && w > 0.0 && x + w <= width);
        assert!(
            tx + tw <= x || ty + th <= y,
            "title={title:?}, meta={meta:?}"
        );
        for key in [
            "automation-run-a",
            "automation-toggle-a",
            "automation-delete-a",
        ] {
            let action = rt.presented(key).unwrap().0;
            let [ax, ay, aw, ah] = action;
            assert!(
                ax + aw <= width
                    && (x + w <= ax || y + h <= ay || ay + ah <= y)
                    && (tx + tw <= ax || ty + th <= ay || ay + ah <= ty),
                "width={width}, title={title:?}, meta={meta:?}, {key}={action:?}"
            );
        }
    }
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
fn activation_switch_uses_blue_for_integrations_green_for_plugins_and_toggles() {
    use crate::selection_controls::{Switch, SwitchTone};
    let mut rt = Runtime::new(
        true,
        |checked, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        Switch::new("Blender — Global", *checked)
                            .compact()
                            .tone(SwitchTone::Accent)
                            .on_toggle(|state: &mut bool| *state = !*state)
                            .build()
                            .key("integration-switch"),
                    )
                    .child(
                        Switch::new("Plugin — Global", *checked)
                            .compact()
                            .tone(SwitchTone::Success)
                            .on_toggle(|state: &mut bool| *state = !*state)
                            .build()
                            .key("plugin-switch"),
                    )
            })
        },
        (200.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let track_fill = |key: &str| {
        let sw = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .expect("switch mounted");
        let prefix = format!("{}/", sw.path);
        elements
            .iter()
            .find(|el| el.path.starts_with(&prefix) && el.key.as_deref() == Some("control"))
            .expect("switch control track")
            .fill
    };
    let accent_track = track_fill("integration-switch");
    let success_track = track_fill("plugin-switch");
    assert!(
        accent_track.b > accent_track.g && accent_track.b > accent_track.r,
        "integration switch must be blue: {accent_track:?}"
    );
    assert!(
        success_track.g > success_track.r && success_track.g > success_track.b,
        "plain plugin switch must be green: {success_track:?}"
    );
    let (x, y) = rt.find("integration-switch").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(!rt.state, "clicking activation switch must toggle state");
}

#[test]
fn status_panel_batch2_rectangular_chips_headers_and_ghost_overflow() {
    let mut rt = Runtime::new(
        (),
        |_, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(status_section_header(
                        "plugins",
                        "Plugins",
                        true,
                        None,
                        None,
                        None,
                        "Reorder Plugins",
                        false,
                        |_: &mut (), _| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _, _| {},
                    ))
                    .child(token_metric_chip("Input", "669K", "669,000").key("token-chip"))
                    .child(
                        super::plugins::compact_ghost_button(
                            &MORE_HORIZONTAL,
                            "Details",
                            false,
                            |_: &mut (), _| {},
                        )
                        .key("ghost-more"),
                    )
            })
        },
        (360.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let chip = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("token-chip"))
        .expect("token chip");
    assert_eq!(chip.radius, tokens(true).length(Length::ChipRadius).px());
    let trigger = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("trigger"))
        .expect("section header trigger");
    assert!(
        trigger.rect[3] >= 36.0,
        "section header must match Solid ~38-40px height, got {}",
        trigger.rect[3]
    );
    let ghost = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("ghost-more"))
        .expect("ghost overflow trigger");
    assert_eq!(
        ghost.border_color, None,
        "plugin overflow trigger must be borderless"
    );
}

#[test]
fn status_panel_ba36_ba26_and_mcp_empty_note_parity() {
    let mut rt = Runtime::new(
        (),
        |_, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(status_section_header(
                        "permissions",
                        "Permissions",
                        true,
                        None,
                        None,
                        None,
                        "Reorder Permissions",
                        false,
                        |_: &mut (), _| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _, _| {},
                    ))
                    .child(plugin_control_row(
                        "plugin-anti-slop".into(),
                        "anti-slop",
                        None,
                        "anti-slop plugin",
                        None,
                        None,
                        compact_icon_action(&MORE_HORIZONTAL, "Details", false, |_: &mut (), _| {}),
                        Some(
                            crate::selection_controls::Switch::new("Global", true)
                                .compact()
                                .tone(crate::selection_controls::SwitchTone::Success)
                                .on_toggle(|_: &mut ()| {})
                                .build(),
                        ),
                        Some(
                            crate::selection_controls::Switch::new("Project", false)
                                .compact()
                                .tone(crate::selection_controls::SwitchTone::Success)
                                .on_toggle(|_: &mut ()| {})
                                .build(),
                        ),
                        None,
                    ))
                    .child(empty_state_note("Aucun serveur MCP détecté.").key("mcp-empty"))
            })
        },
        (320.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let t = tokens(true);

    // Section header title is regular (400) gray (text-secondary).
    let perm_title = elements
        .iter()
        .find(|el| el.text.as_deref() == Some("Permissions"))
        .expect("Permissions section title");
    assert_eq!(
        perm_title.text_color,
        Some(t.color("text-secondary")),
        "section title must use text-secondary gray"
    );
    assert_eq!(
        perm_title.text_style.as_ref().map(|f| f.weight),
        Some(400.0),
        "section title must be regular weight (400)"
    );

    // Plugin row height is 33px and name matches Solid `text-xs font-medium` (11px, 500).
    let plugin_row = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("plugin-anti-slop"))
        .expect("plugin row");
    assert!(
        (plugin_row.rect[3] - 33.0).abs() <= 0.5,
        "single-line plugin row must measure ~33px tall, got {:?}",
        plugin_row.rect
    );
    let plugin_name = elements
        .iter()
        .find(|el| el.text.as_deref() == Some("anti-slop"))
        .expect("plugin name");
    assert_eq!(
        plugin_name.text_style.as_ref().map(|f| (f.size, f.weight)),
        Some((11.0, 500.0)),
        "plugin name must match Solid text-xs (11px) font-medium (500)"
    );

    // MCP empty state: flush-left gray italic, no card fill or border.
    let mcp_empty = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("mcp-empty"))
        .expect("mcp empty note");
    assert_eq!(mcp_empty.role, "status");
    assert_eq!(
        mcp_empty.fill.a, 0.0,
        "MCP empty note must have no card fill"
    );
    assert_eq!(
        mcp_empty.border_color, None,
        "MCP empty note must have no border"
    );
    assert_eq!(mcp_empty.rect[0], 0.0, "MCP empty note must sit flush left");
    assert_eq!(mcp_empty.text_color, Some(t.color("text-muted")));
    assert!(
        mcp_empty.opacity < 0.7,
        "MCP empty note must match muted 0.55 opacity"
    );
}

#[test]
fn customization_popover_is_modal_dialog_with_overlay_fill_escape_and_focus_return() {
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
    let t = tokens(true);
    let elements = rt.elements();
    let popover = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("right-panel-customization-popover"))
        .expect("customization popover mounted");
    assert_eq!(popover.role, "dialog");
    assert_eq!(popover.fill, t.color("surface-overlay"));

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
fn touch_controls_expand_status_panel_and_window_controls_to_touch_target() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w(360.0)
                    .h(480.0)
                    .child(
                        crate::window_control::close_button(
                            crate::window_control::CloseKind::Window,
                            "Close",
                            |_: &mut (), _| {},
                        )
                        .key("win-close"),
                    )
                    .child(
                        compact_icon_action(&PLUS, "Add", false, |_: &mut (), _| {})
                            .key("compact-add"),
                    )
                    .child(
                        super::plugins::compact_ghost_button(
                            &MORE_HORIZONTAL,
                            "More",
                            false,
                            |_: &mut (), _| {},
                        )
                        .key("compact-ghost"),
                    )
                    .child(
                        crate::selection_controls::Switch::new("Global", true)
                            .compact()
                            .tone(crate::selection_controls::SwitchTone::Accent)
                            .on_toggle(|_: &mut ()| {})
                            .build()
                            .key("touch-switch"),
                    )
                    .child(status_section_header(
                        "plugins",
                        "Plugins",
                        true,
                        None,
                        None,
                        None,
                        "Reorder",
                        false,
                        |_: &mut (), _| {},
                        |_: &mut (), _, _| {},
                        |_: &mut (), _, _| {},
                    ))
                    .child(automations_done_toggle(
                        "Done (1)",
                        false,
                        false,
                        |_: &mut (), _| {},
                    ))
                    .child(permissions_toggle(
                        "Permissions",
                        ["Auto", "Ask"],
                        Some(0),
                        false,
                        "en",
                        |_: &mut (), _| {},
                    ))
                    .child(crate::action_menu::item_row(
                        "overflow-item".into(),
                        &crate::action_menu::Item::new(
                            "overflow-item",
                            "Command",
                            |_: &mut (), _| {},
                        ),
                    ))
            })
        },
        (360.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.set_touch_controls(true);
    rt.frame(0.0);
    let min_touch = tokens(true).length(Length::TouchTarget).px();
    let elements = rt.elements();
    for key in [
        "win-close",
        "compact-add",
        "compact-ghost",
        "touch-switch",
        "trigger",
        "status-grip-plugins",
        "status-automations-done-toggle",
        "segment0",
        "overflow-item",
    ] {
        let el = elements
            .iter()
            .find(|n| n.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"));
        assert!(
            el.rect[3] >= min_touch - 0.5,
            "{key} height must meet TouchTarget ({min_touch}), got {:?}",
            el.rect
        );
    }
    for square_key in [
        "win-close",
        "compact-add",
        "compact-ghost",
        "touch-switch",
        "status-grip-plugins",
    ] {
        let el = elements
            .iter()
            .find(|n| n.key.as_deref() == Some(square_key))
            .unwrap();
        assert!(
            el.rect[2] >= min_touch - 0.5,
            "{square_key} width must meet TouchTarget ({min_touch}), got {:?}",
            el.rect
        );
    }
}

#[test]
fn permissions_toggle_single_mirrors_layout_in_rtl() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render_with_dark(cx, true, |_| {
                col()
                    .w(240.0)
                    .dir(rune::Direction::Rtl)
                    .child(permissions_toggle(
                        "Permissions",
                        ["Auto", "Ask"],
                        Some(0),
                        false,
                        "he",
                        |_: &mut (), _| {},
                    ))
            })
        },
        (240.0, 80.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let seg0 = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("segment0"))
        .expect("segment0");
    let seg1 = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("segment1"))
        .expect("segment1");
    assert!(
        seg0.rect[0] > seg1.rect[0],
        "in RTL segment0 must sit on the right of segment1: seg0={:?} seg1={:?}",
        seg0.rect,
        seg1.rect
    );
    // Outer left edge of segment1 must keep its 1px border (no double-mirroring back to 0).
    let seg1_left_inset = seg1.rect[0];
    let seg1_child = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("permission-mode-icon-1"))
        .expect("segment1 icon");
    assert!(
        seg1_child.rect[0] > seg1_left_inset,
        "segment1 content stays inside its outer left border"
    );
}

#[test]
fn customization_popover_anchors_for_floating_drawer_and_touch_controls() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render_with_dark(cx, true, |_| {
                layout::with_touch_controls(true, || {
                    col()
                        .key("host")
                        .w(360.0)
                        .h(320.0)
                        .child(right_panel_header(
                            true,
                            true,
                            true,
                            customize_trigger::<()>("Customize", true, true, |_, _| {}),
                            rune::el().size(60.0, 36.0),
                        ))
                        .child(customization_popover::<()>(
                            "Customize right panel",
                            360.0,
                            true,
                            true,
                            Vec::new(),
                            "Reset",
                            |_, _| {},
                            |_, _| {},
                            None,
                        ))
                })
            })
        },
        (360.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let sm = tokens(true).space(crate::Space::Sm).px();
    let trigger = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("right-panel-customize-toggle"))
        .expect("customize trigger");
    let popover = elements
        .iter()
        .find(|n| n.key.as_deref() == Some("right-panel-customization-popover"))
        .expect("customization popover");
    assert!(
        popover.rect[0] > sm + 1.0,
        "floating drawer popover must shift horizontally to clear leading drawer toggle: {:?}",
        popover.rect
    );
    assert!(
        popover.rect[1] >= trigger.rect[1] + trigger.rect[3],
        "touch popover must clear the taller touch customize trigger: trigger={:?} popover={:?}",
        trigger.rect,
        popover.rect
    );
}

#[test]
fn long_status_section_title_truncates_inside_narrow_header() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render_with_dark(cx, true, |_| {
                col().w(200.0).child(status_section_header(
                    "background-processes",
                    "Processus d'arrière-plan en cours d'exécution",
                    false,
                    None,
                    Some("2 actifs"),
                    None,
                    "Reorder",
                    false,
                    |_: &mut (), _| {},
                    |_: &mut (), _, _| {},
                    |_: &mut (), _, _| {},
                ))
            })
        },
        (200.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let grip = rt
        .elements()
        .into_iter()
        .find(|n| n.key.as_deref() == Some("status-grip-background-processes"))
        .expect("status grip");
    assert!(
        grip.rect[0] + grip.rect[2] <= 200.5,
        "trailing grip must remain inside narrow header when title is long: {:?}",
        grip.rect
    );
}
