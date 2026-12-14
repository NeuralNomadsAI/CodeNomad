use super::{messages::SCROLL_BUTTON_RADIUS, *};
use crate::{
    layout::{self, dark},
    tokens,
};
use rune::{Env, Runtime, TextStyle, col, text};

#[test]
fn tool_header_and_scroll_controls_pin_bottom_center() {
    fn build(locale: &'static str) -> Runtime<&'static str> {
        Runtime::new(
            locale,
            |locale, _| {
                let controls = scroll_controls(
                    locale,
                    Some(scroll_button(
                        "oldest",
                        "First",
                        true,
                        false,
                        |_: &mut &'static str, _| {},
                    )),
                    Some(scroll_button(
                        "latest",
                        "Latest",
                        false,
                        false,
                        |_: &mut &'static str, _| {},
                    )),
                );
                let card = tool_card(
                    tool_header(
                        "toggle-tool-1".into(),
                        "Read",
                        Some("src/lib.rs"),
                        true,
                        tool_status(ToolStatus::Completed, "Completed"),
                        vec![
                            arguments_button(
                                "Show arguments",
                                Some(false),
                                |_: &mut &'static str| {},
                            )
                            .key("toggle-tool-1-tool_input"),
                        ],
                        false,
                        |_: &mut &'static str| {},
                    ),
                    Some(code_block_frame(
                        Some("RUST"),
                        vec![
                            wrap_button("Wrap", false, false, |_: &mut &'static str| {})
                                .key("wrap-1"),
                        ],
                        text("fn main() {}"),
                    )),
                    None,
                );
                crate::timeline::transcript_lane_with_controls(
                    col().w_full().grow(1.0).child(card),
                    controls,
                )
                .w(600.0)
                .h(400.0)
            },
            (600.0, 400.0),
            Env::new(true, 1.0),
        )
    }

    let mut ltr = build("en");
    ltr.frame(0.016);
    let (x_ltr, y_ltr) = ltr.find("transcript-scroll-controls").unwrap();
    assert!(
        (x_ltr - 300.0).abs() < 20.0,
        "LTR controls horizontally centered (x={x_ltr})"
    );
    assert!(y_ltr > 300.0, "LTR controls near bottom (y={y_ltr})");
    assert!(ltr.find("toggle-tool-1-tool_input").is_some());

    let mut rtl = build("he");
    rtl.frame(0.016);
    let (x_rtl, y_rtl) = rtl.find("transcript-scroll-controls").unwrap();
    assert!(
        (x_rtl - 300.0).abs() < 20.0,
        "RTL controls horizontally centered (x={x_rtl})"
    );
    assert!(y_rtl > 300.0, "RTL controls near bottom (y={y_rtl})");

    // Floating scroll buttons keep a transparent rest fill so transcript prose shows
    // through them, matching Solid `.message-scroll-button`.
    for is_dark in [false, true] {
        let mut rt = Runtime::new(
            "en",
            |locale, _| {
                let controls = scroll_controls(
                    locale,
                    Some(scroll_button(
                        "oldest",
                        "First",
                        true,
                        false,
                        |_: &mut &'static str, _| {},
                    )),
                    Some(scroll_button(
                        "latest",
                        "Latest",
                        false,
                        false,
                        |_: &mut &'static str, _| {},
                    )),
                );
                crate::timeline::transcript_lane_with_controls(col().w_full().grow(1.0), controls)
                    .w(400.0)
                    .h(300.0)
            },
            (400.0, 300.0),
            Env::new(is_dark, 1.0),
        );
        rt.frame(0.016);
        for key in ["oldest", "latest"] {
            let btn = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} scroll button mounted"));
            assert_eq!(
                btn.fill.a, 0.0,
                "{key} scroll button must be translucent/transparent (dark={is_dark}): {:?}",
                btn.fill
            );
            assert!(
                btn.border_color.is_some(),
                "{key} scroll button keeps its outline border (dark={is_dark})"
            );
            assert_eq!(
                btn.radius, SCROLL_BUTTON_RADIUS,
                "{key} scroll button stays circular"
            );
        }
    }
}

#[test]
fn overlay_receives_clicks_over_floating_scroll_controls() {
    #[derive(Default)]
    struct State {
        overlay_open: bool,
        clicked: &'static str,
    }

    let mut rt = Runtime::new(
        State::default(),
        |state, _| {
            let latest = scroll_button("latest", "Latest", false, false, |state: &mut State, _| {
                state.clicked = "latest";
            });
            let transcript = crate::timeline::transcript_lane_with_controls(
                col().w_full().grow(1.0),
                scroll_controls("en", None, Some(latest)),
            );
            let overlay = state.overlay_open.then(|| {
                rune::el()
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .on_press(|state: &mut State| state.clicked = "overlay")
            });
            layout::with_overlays(transcript, overlay.into_iter().collect())
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    let (x, y) = rt.find("latest").expect("floating Latest button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.clicked, "latest");

    rt.update(|state, _| state.overlay_open = true);
    rt.frame(0.016);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state.clicked, "overlay");
}

#[test]
fn reasoning_typography_is_mono_xs_and_header_actions_reveal_on_hover() {
    let style = reasoning_text_style();
    let t = tokens(dark());
    let expected_size = t.number("font-size-xs").px();
    let expected_lh = (expected_size * t.number("line-height-tight").px()).ceil();
    let expected = TextStyle::new(expected_size, t.number("font-weight-regular").px())
        .lh(expected_lh)
        .mono();
    assert_eq!(style.size, expected_size);
    assert_eq!(style.line_height, expected_lh);
    assert_eq!(style.family, expected.family);
    assert_ne!(
        style.family,
        TextStyle::new(expected_size, t.number("font-weight-regular").px()).family
    );

    let mut rt = Runtime::new(
        false,
        |reveal, _| {
            reasoning_card(
                reasoning_header(
                    "toggle-r1".into(),
                    "Thinking",
                    part_header_title(text("Thoughts")),
                    Some("Build • Fable 5.2 • high"),
                    vec![
                        copy_action("Copy", |_: &mut bool, _| {}).key("copy-r1"),
                        delete_button("Delete", false, false, |_: &mut bool| {}).key("delete-r1"),
                    ],
                    *reveal,
                    false,
                    false,
                    |_: &mut bool| {},
                ),
                None,
            )
        },
        (720.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.pointer_move(710.0, 110.0);
    rt.frame(0.016);
    let actions_opacity = |rt: &Runtime<bool>| {
        let elements = rt.elements();
        let copy = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("copy-r1"))
            .expect("copy action mounted");
        let parent_path = copy.path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        elements
            .iter()
            .find(|el| el.path == parent_path)
            .expect("actions wrapper")
            .opacity
    };
    assert_eq!(
        actions_opacity(&rt),
        0.0,
        "reasoning actions hidden at rest"
    );

    let toggle = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("toggle-r1"))
        .expect("reasoning toggle");
    assert!(
        toggle.rect[3] <= 40.0,
        "single reasoning line must stay compact: {:?}",
        toggle.rect
    );
    rt.pointer_move(toggle.rect[0] + 16.0, toggle.rect[1] + toggle.rect[3] / 2.0);
    rt.frame(0.016);
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "hovering reasoning header must reveal actions"
    );
    rt.update(|reveal, _| *reveal = true);
    rt.pointer_move(710.0, 110.0);
    rt.frame(0.016);
    assert_eq!(
        actions_opacity(&rt),
        1.0,
        "reveal_actions=true keeps actions visible without hover"
    );
}

#[test]
fn consecutive_assistant_blocks_and_user_cards_draw_horizontal_separators() {
    for dark in [false, true] {
        let mut rt = Runtime::new(
            dark,
            |&dark, _| {
                layout::with_appearance(dark, || {
                    col()
                        .w_full()
                        .child(message_card(
                            "msg-user".into(),
                            true,
                            message_header(true, "You", None, Vec::new(), false),
                        ))
                        .child(
                            message_block("msg-a1".into()).child(
                                assistant_content_card(Some(message_header(
                                    false,
                                    "Assistant",
                                    None,
                                    Vec::new(),
                                    false,
                                )))
                                .child(text("First assistant reply")),
                            ),
                        )
                        .child(
                            message_block("msg-a2".into()).child(
                                assistant_content_card(Some(message_header(
                                    false,
                                    "Assistant",
                                    None,
                                    Vec::new(),
                                    false,
                                )))
                                .child(text("Second consecutive assistant reply")),
                            ),
                        )
                })
            },
            (640.0, 320.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let t = tokens(dark);
        for key in ["msg-a1", "msg-a2"] {
            let block = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(
                block.border_color,
                Some(t.color("border-base")),
                "assistant block {key} must draw horizontal separator border (dark={dark})"
            );
        }
        let user = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("msg-user"))
            .expect("user card");
        assert_eq!(
            user.border_color,
            Some(t.color("message-user-border")),
            "user message card must preserve left accent border (dark={dark})"
        );
        assert!(
            rt.instances.iter().any(|inst| inst.params[1] == 3.0),
            "user message card must emit inset bottom separator hairline shadow (dark={dark})"
        );
    }
}

#[test]
fn reasoning_group_fills_assistant_surface_and_system_text_uses_secondary_mono() {
    for dark in [false, true] {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    technical_group(
                        Some(reasoning_header(
                            "toggle-r-group".into(),
                            "Thinking",
                            part_header_title(text("Thoughts")),
                            None,
                            Vec::new(),
                            false,
                            true,
                            false,
                            |_: &mut ()| {},
                        )),
                        Some(reasoning_group_parts(false).child(reasoning_card(
                            reasoning_header(
                                "toggle-r-border".into(),
                                "Thinking",
                                part_header_title(text("Step 1")),
                                None,
                                Vec::new(),
                                false,
                                true,
                                false,
                                |_: &mut ()| {},
                            ),
                            Some(reasoning_text(text("Body 1"))),
                        ))),
                    )
                    .key("tech-group")
                })
            },
            (640.0, 240.0),
            Env::new(dark, 1.0),
        );
        rt.frame(0.0);
        let t = tokens(dark);
        let elements = rt.elements();
        let group = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("tech-group"))
            .expect("technical group container");
        assert_eq!(
            group.fill,
            t.color("message-assistant-bg"),
            "technical group must fill assistant surface to avoid dark canvas gutters (dark={dark})"
        );
        let body_box = elements
            .iter()
            .find(|el| el.fill == t.color("surface-code"))
            .expect("expanded reasoning body box");
        assert_eq!(
            body_box.border_color,
            Some(t.color("border-strong")),
            "expanded reasoning body must match Solid border-strong (dark={dark})"
        );
        let mut sys_rt = Runtime::new(
            (),
            |_, cx| layout::render(cx, |_| system_text(text("Policy line"))),
            (400.0, 100.0),
            Env::new(dark, 1.0),
        );
        sys_rt.frame(0.0);
        let sys_node = sys_rt
            .elements()
            .into_iter()
            .find(|el| el.text.as_deref() == Some("Policy line"))
            .expect("system text element");
        assert_eq!(sys_node.text_color, Some(t.color("text-secondary")));
    }
}

#[test]
fn error_dialog_renders_alertdialog_and_dismisses_on_ok_enter_and_escape() {
    for mode in ["click", "enter", "escape"] {
        let mut rt = Runtime::new(
            true,
            |open, cx| {
                layout::render(cx, |_| {
                    if *open {
                        error_dialog(
                            "Removal failed",
                            "Failed to remove tools and reasoning",
                            "OK",
                            |open: &mut bool, _| *open = false,
                        )
                    } else {
                        col()
                    }
                })
            },
            (640.0, 480.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        assert!(elements.iter().any(|el| el.role == "alertdialog"));
        assert!(elements.iter().any(|el| {
            el.role == "alert" && el.text.as_deref() == Some("Failed to remove tools and reasoning")
        }));
        match mode {
            "click" => {
                let (x, y) = rt.find("message-action-error-ok").expect("OK button");
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
            }
            "enter" => {
                rt.key(rune::Key::Enter.into());
            }
            "escape" => {
                rt.key(rune::Key::Escape.into());
            }
            _ => unreachable!(),
        }
        rt.frame(0.016);
        assert!(!rt.state, "error_dialog must dismiss on {mode}");
    }
}

#[test]
fn queued_copy_icon_and_four_inline_actions_fit_at_threshold() {
    assert!(queued_inline_actions_fit(0.0));
    assert!(!queued_inline_actions_fit(447.0));
    assert!(queued_inline_actions_fit(448.0));

    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                let actions = vec![
                    QueuedActionIcon::Copy
                        .button("Copy", false, |_: &mut (), _| {})
                        .key("queued-copy-q1"),
                    QueuedActionIcon::Steer
                        .button("Steer now", false, |_: &mut (), _| {})
                        .key("queued-delivery-q1"),
                    QueuedActionIcon::Edit
                        .button("Edit queued prompt", false, |_: &mut (), _| {})
                        .key("queued-edit-q1"),
                    QueuedActionIcon::Remove
                        .button("Remove queued prompt", false, |_: &mut (), _| {})
                        .key("queued-remove-q1"),
                ];
                let _menu_icon = QueuedActionIcon::Copy.menu_icon();
                message_card(
                    "q1".into(),
                    true,
                    message_header_with_status(
                        true,
                        "You",
                        Some("12/02/2026, 07:46 PM"),
                        Some(queued_badge("QUEUED").key("queued-badge-q1")),
                        actions,
                        true,
                    ),
                )
            })
        },
        (448.0, 96.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    let elements = rt.elements();
    let rect = |key: &str| {
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };
    let badge = rect("queued-badge-q1");
    let copy = rect("queued-copy-q1");
    let delivery = rect("queued-delivery-q1");
    let edit = rect("queued-edit-q1");
    let remove = rect("queued-remove-q1");
    assert!(
        badge[0] + badge[2] <= copy[0] + 0.5,
        "badge must not overlap inline Copy button at threshold: badge={badge:?}, copy={copy:?}"
    );
    assert!(copy[0] < delivery[0] && delivery[0] < edit[0] && edit[0] < remove[0]);
    assert!(
        remove[0] + remove[2] <= 448.0,
        "all four inline queued actions must fit within 448px: remove={remove:?}"
    );
}

#[test]
fn rtl_reasoning_and_technical_group_parts_single_mirror_to_inline_start() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w(400.0)
                    .dir(rune::Direction::Rtl)
                    .child(
                        reasoning_group_parts(true)
                            .key("reasoning-parts")
                            .child(rune::el().key("reasoning-child").w_full().h(20.0)),
                    )
                    .child(
                        technical_group_parts(true)
                            .key("technical-parts")
                            .child(rune::el().key("technical-child").w_full().h(20.0)),
                    )
            })
        },
        (400.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let find = |key: &str| {
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    };

    let r_group = find("reasoning-parts");
    let r_child = find("reasoning-child");
    let r_left_gap = r_child[0] - r_group[0];
    let r_right_gap = (r_group[0] + r_group[2]) - (r_child[0] + r_child[2]);
    assert!(
        r_right_gap > 8.0 && r_left_gap < 1.0,
        "RTL reasoning_group_parts must indent from right edge, not left: group={r_group:?} child={r_child:?}"
    );

    let t_group = find("technical-parts");
    let t_child = find("technical-child");
    let t_left_gap = t_child[0] - t_group[0];
    let t_right_gap = (t_group[0] + t_group[2]) - (t_child[0] + t_child[2]);
    assert!(
        t_right_gap >= 20.0 && t_left_gap < 1.0,
        "RTL technical_group_parts must indent from right edge, not left: group={t_group:?} child={t_child:?}"
    );
}

#[test]
fn grouped_reasoning_cards_align_trailing_margin_with_standalone_card() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w(400.0)
                    .child(reasoning_card(
                        rune::el().w_full().h(20.0),
                        Some(reasoning_text(text("Standalone")).key("standalone-body")),
                    ))
                    .child(technical_group(
                        None,
                        Some(reasoning_group_parts(false).child(reasoning_card(
                            rune::el().w_full().h(20.0),
                            Some(reasoning_text(text("Grouped")).key("grouped-body")),
                        ))),
                    ))
            })
        },
        (400.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();
    let right_of = |key: &str| {
        let r = elements
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect;
        r[0] + r[2]
    };
    let standalone_right = right_of("standalone-body");
    let grouped_right = right_of("grouped-body");
    assert!(
        (standalone_right - grouped_right).abs() <= 0.5,
        "grouped reasoning body right edge ({grouped_right}) must align with standalone ({standalone_right})"
    );
}

#[test]
fn running_tool_groups_use_distinct_spinner_keys() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w(400.0)
                    .child(group_header_with_actions(
                        "toggle-group-1".into(),
                        None,
                        "Exploring",
                        None,
                        Vec::new(),
                        Vec::new(),
                        false,
                        true,
                        false,
                        false,
                        |_: &mut ()| {},
                    ))
                    .child(group_header_with_actions(
                        "toggle-group-2".into(),
                        None,
                        "Running commands",
                        None,
                        Vec::new(),
                        Vec::new(),
                        false,
                        true,
                        false,
                        false,
                        |_: &mut ()| {},
                    ))
            })
        },
        (400.0, 160.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    assert!(rt.find("toggle-group-1-spinner").is_some());
    assert!(rt.find("toggle-group-2-spinner").is_some());
    assert!(rt.find("tool-group-spinner").is_none());
}

#[test]
fn patch_file_card_toggle_scales_in_touch_mode_and_diff_frame_mounts_literal_path() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w(400.0)
                    .dir(rune::Direction::Rtl)
                    .child(patch_file_card(
                        "patch-card-1".into(),
                        Some((
                            "patch-toggle-1".into(),
                            "Toggle patch".into(),
                            true,
                            Box::new(|_: &mut ()| {}) as Box<dyn Fn(&mut ())>,
                        )),
                        text("src/lib.rs"),
                        Some((3, 1)),
                        Some(diff_frame(
                            "Diff",
                            Some("packages/rune-app/src/lib.rs"),
                            Vec::new(),
                            rune::el().h(16.0),
                        )),
                        None,
                    ))
            })
        },
        (400.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.016);
    let desktop = rt.presented("patch-toggle-1").expect("desktop toggle").0;
    assert_eq!(desktop[2], 20.0);
    assert_eq!(desktop[3], 20.0);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("packages/rune-app/src/lib.rs")),
        "diff_frame must render the file path title"
    );

    let touch_target = tokens(true).length(crate::Length::TouchTarget).px();
    rt.set_touch_controls(true);
    // Let the presented bounds settle after the touch-mode transition.
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let touch = rt.presented("patch-toggle-1").expect("touch toggle").0;
    assert_eq!(touch[2], touch_target);
    assert_eq!(touch[3], touch_target);
}
