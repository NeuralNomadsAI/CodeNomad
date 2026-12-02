use super::*;
use crate::{Length, layout, tokens};
use rune::{Env, Runtime, col};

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
                        success_switch(
                            "Plugin — Global",
                            *checked,
                            false,
                            false,
                            |state: &mut bool| {
                                *state = !*state;
                            },
                        )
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
    let mut rt = Runtime::new(
        true,
        |checked, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        activation_switch(
                            "Blender — Global",
                            *checked,
                            false,
                            false,
                            SwitchTone::Accent,
                            |state: &mut bool| *state = !*state,
                        )
                        .key("integration-switch"),
                    )
                    .child(
                        activation_switch(
                            "Plugin — Global",
                            *checked,
                            false,
                            false,
                            SwitchTone::Success,
                            |state: &mut bool| *state = !*state,
                        )
                        .key("plugin-switch"),
                    )
            })
        },
        (200.0, 100.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let thumb_fill = |key: &str| {
        let sw = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .expect("switch mounted");
        let prefix = format!("{}/", sw.path);
        elements
            .iter()
            .find(|el| {
                el.path.starts_with(&prefix)
                    && (el.rect[2] - 14.0).abs() <= 0.5
                    && (el.rect[3] - 14.0).abs() <= 0.5
            })
            .expect("14px thumb")
            .fill
    };
    let accent_thumb = thumb_fill("integration-switch");
    let success_thumb = thumb_fill("plugin-switch");
    assert!(
        accent_thumb.b > accent_thumb.g && accent_thumb.b > accent_thumb.r,
        "integration switch must be blue: {accent_thumb:?}"
    );
    assert!(
        success_thumb.g > success_thumb.r && success_thumb.g > success_thumb.b,
        "plain plugin switch must be green: {success_thumb:?}"
    );
    let (x, y) = rt.find("integration-switch").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(!rt.state, "clicking activation_switch must toggle state");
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
                        compact_ghost_icon_button(
                            &MORE_HORIZONTAL,
                            "Details",
                            false,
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
                        compact_icon_button(
                            &MORE_HORIZONTAL,
                            "Details",
                            false,
                            false,
                            |_: &mut (), _| {},
                        ),
                        Some(success_switch(
                            "Global",
                            true,
                            false,
                            false,
                            |_: &mut ()| {},
                        )),
                        Some(success_switch(
                            "Project",
                            false,
                            false,
                            false,
                            |_: &mut ()| {},
                        )),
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
