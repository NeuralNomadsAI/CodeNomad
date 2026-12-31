use super::*;
use rune::{Env, Runtime};

struct Counters {
    locale: &'static str,
    toggles: usize,
    actions: usize,
    pinned: usize,
}

fn click<S: 'static>(rt: &mut Runtime<S>, x: f32, y: f32) {
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

#[test]
fn tool_actions_replace_full_status_slot_without_overlap_across_locales() {
    for locale in ["en", "ja", "de", "he"] {
        let rtl = locale == "he";
        let mut rt = Runtime::new(
            Counters {
                locale,
                toggles: 0,
                actions: 0,
                pinned: 0,
            },
            |s: &Counters, _| {
                let rtl = s.locale == "he";
                crate::catalogue::with_locale(s.locale, || {
                    col()
                        .w_full()
                        .dir(if rtl {
                            rune::Direction::Rtl
                        } else {
                            rune::Direction::Ltr
                        })
                        .children((0..=4).map(|count| {
                            let status = transcript::tool_status(
                                transcript::ToolStatus::Completed,
                                "Completed",
                            )
                            .key(format!("status-{count}"));
                            let actions = (0..count)
                                .map(|i| {
                                    transcript::copy_action("Copy", |s: &mut Counters, _| {
                                        s.actions += 1;
                                    })
                                    .key(format!("copy-{count}-{i}"))
                                })
                                .collect();
                            tool_header(
                                format!("toggle-{count}"),
                                format!("actions-{count}"),
                                "read",
                                Some("a long file name that must yield space to the status"),
                                false,
                                timed_status(status, (count > 0).then(|| "12s".into())),
                                Vec::new(),
                                actions,
                                count > 0,
                                false,
                                |s: &mut Counters| s.toggles += 1,
                            )
                        }))
                        .child(tool_header(
                            "toggle-rest".into(),
                            "actions-rest".into(),
                            "read",
                            Some("rest row with hidden action"),
                            false,
                            timed_status(
                                transcript::tool_status(
                                    transcript::ToolStatus::Completed,
                                    "Completed",
                                )
                                .key("status-rest"),
                                Some("12s".into()),
                            ),
                            Vec::new(),
                            vec![
                                transcript::copy_action("Copy", |s: &mut Counters, _| {
                                    s.actions += 1;
                                })
                                .key("copy-rest-0"),
                            ],
                            false,
                            false,
                            |s: &mut Counters| s.toggles += 1,
                        ))
                        .child(tool_header(
                            "toggle-run".into(),
                            "actions-run".into(),
                            "bash",
                            Some("cargo test --workspace"),
                            false,
                            timed_status(
                                transcript::tool_status(transcript::ToolStatus::Running, "Running")
                                    .key("status-run"),
                                Some("19s".into()),
                            ),
                            vec![
                                transcript::background_button("Background", |s: &mut Counters| {
                                    s.pinned += 1;
                                })
                                .key("pinned-bg"),
                            ],
                            (0..3)
                                .map(|i| {
                                    transcript::copy_action("Copy", |s: &mut Counters, _| {
                                        s.actions += 1;
                                    })
                                    .key(format!("copy-run-{i}"))
                                })
                                .collect(),
                            true,
                            false,
                            |s: &mut Counters| s.toggles += 1,
                        ))
                })
            },
            (480.0, 300.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let rect_of = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{locale}: missing {key}"))
                .rect
        };
        let inline_start = |r: [f32; 4]| if rtl { r[0] + r[2] } else { r[0] };
        let inline_end = |r: [f32; 4]| if rtl { r[0] } else { r[0] + r[2] };

        let status0 = rect_of("status-0");
        let start0 = inline_start(status0);
        for key in [
            "status-1",
            "status-2",
            "status-3",
            "status-rest",
            "status-run",
        ] {
            let start = inline_start(rect_of(key));
            assert!(
                (start - start0).abs() < 0.5,
                "{locale}: {key} inline-start={start} drifted from status-0={start0}"
            );
        }

        let toggle3 = rect_of("toggle-3");
        let copy3_0 = rect_of("copy-3-0");
        let copy3_2 = rect_of("copy-3-2");
        let status3 = rect_of("status-3");
        assert!(
            (inline_end(copy3_2) - inline_end(toggle3)).abs() < 0.5,
            "{locale}: copy-3-2 {copy3_2:?} not aligned to toggle-3 inline-end {toggle3:?}"
        );

        let toggle4 = rect_of("toggle-4");
        let copy4_0 = rect_of("copy-4-0");
        let copy4_3 = rect_of("copy-4-3");
        let status4 = rect_of("status-4");
        assert!(
            (inline_end(copy4_3) - inline_end(toggle4)).abs() < 0.5,
            "{locale}: copy-4-3 {copy4_3:?} not aligned to toggle-4 inline-end {toggle4:?}"
        );

        let toggle_run = rect_of("toggle-run");
        let status_run = rect_of("status-run");
        let copy_run_0 = rect_of("copy-run-0");
        let pinned_bg = rect_of("pinned-bg");
        let status_rest = rect_of("status-rest");
        let status1 = rect_of("status-1");
        let copy1_0 = rect_of("copy-1-0");
        if rtl {
            assert!(
                copy3_0[0] + copy3_0[2] <= status3[0] + status3[2] + 0.5,
                "{locale}: copy-3-0 {copy3_0:?} spills past status-3 {status3:?}"
            );
            assert!(
                copy4_0[0] + copy4_0[2] <= status4[0] + status4[2] + 0.5,
                "{locale}: copy-4-0 {copy4_0:?} spills past status-4 {status4:?}"
            );
            assert!(
                pinned_bg[0] + pinned_bg[2] <= toggle_run[0] + toggle_run[2] + 0.5,
                "{locale}: pinned-bg {pinned_bg:?} escapes toggle-run {toggle_run:?}"
            );
            assert!(
                pinned_bg[0] >= status_run[0] + status_run[2] - 0.5,
                "{locale}: pinned-bg {pinned_bg:?} overlaps status-run {status_run:?}"
            );
            assert!(
                pinned_bg[0] >= copy_run_0[0] + copy_run_0[2] - 0.5,
                "{locale}: pinned-bg {pinned_bg:?} overlaps copy-run-0 {copy_run_0:?}"
            );
        } else {
            assert!(
                copy3_0[0] >= status3[0] - 0.5,
                "{locale}: copy-3-0 {copy3_0:?} spills past status-3 {status3:?}"
            );
            assert!(
                copy4_0[0] >= status4[0] - 0.5,
                "{locale}: copy-4-0 {copy4_0:?} spills past status-4 {status4:?}"
            );
            assert!(
                pinned_bg[0] >= toggle_run[0] - 0.5,
                "{locale}: pinned-bg {pinned_bg:?} escapes toggle-run {toggle_run:?}"
            );
            assert!(
                pinned_bg[0] + pinned_bg[2] <= status_run[0] + 0.5,
                "{locale}: pinned-bg {pinned_bg:?} overlaps status-run {status_run:?}"
            );
            assert!(
                pinned_bg[0] + pinned_bg[2] <= copy_run_0[0] + 0.5,
                "{locale}: pinned-bg {pinned_bg:?} overlaps copy-run-0 {copy_run_0:?}"
            );
        }

        let tree = rt.accessibility_json();
        let toggle1_a11y = crate::test_ui::find_node(&tree, "toggle-1")
            .unwrap_or_else(|| panic!("{locale}: missing toggle-1 a11y node"));
        let name = toggle1_a11y["name"].as_str().unwrap_or("");
        assert!(
            name.contains("12s"),
            "{locale}: toggle-1 accessible name {name:?} missing duration"
        );
        let status1_a11y =
            crate::test_ui::find_node(toggle1_a11y, "status-1").unwrap_or_else(|| {
                panic!("{locale}: status-1 missing inside toggle-1 a11y subtree: {toggle1_a11y}")
            });
        assert_eq!(status1_a11y["role"], "status");
        assert!(
            status1_a11y.to_string().contains("Completed"),
            "{locale}: status-1 inside toggle-1 missing status label: {status1_a11y}"
        );
        let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        assert!(
            mirror.iter().any(|e| {
                e["k"] == "button"
                    && e["t"]
                        .as_str()
                        .is_some_and(|t| t.contains("Completed") && t.contains("12s"))
            }),
            "{locale}: web a11y mirror missing button with status and duration: {}",
            rt.a11y_json()
        );

        let (s0x, s0y) = rt.find("status-0").unwrap();
        click(&mut rt, s0x, s0y);
        assert_eq!(
            (rt.state.toggles, rt.state.actions, rt.state.pinned),
            (1, 0, 0),
            "{locale}: status-0 click should toggle"
        );

        let rest_x = if rtl {
            inline_start(status_rest) - 4.0
        } else {
            inline_start(status_rest) + 4.0
        };
        click(&mut rt, rest_x, status_rest[1] + status_rest[3] * 0.5);
        assert_eq!(
            (rt.state.toggles, rt.state.actions, rt.state.pinned),
            (2, 0, 0),
            "{locale}: status-rest click should toggle"
        );

        let empty1_x = if rtl {
            inline_start(status1) - 4.0
        } else {
            inline_start(status1) + 4.0
        };
        assert!(
            empty1_x < copy1_0[0] || empty1_x > copy1_0[0] + copy1_0[2],
            "{locale}: empty1_x={empty1_x} unexpectedly inside copy-1-0 {copy1_0:?}"
        );
        click(&mut rt, empty1_x, status1[1] + status1[3] * 0.5);
        assert_eq!(
            (rt.state.toggles, rt.state.actions, rt.state.pinned),
            (3, 0, 0),
            "{locale}: empty space in status-1 should toggle"
        );

        let (button_x, button_y) = rt.find("copy-3-2").unwrap();
        click(&mut rt, button_x, button_y);
        assert_eq!(
            (rt.state.toggles, rt.state.actions, rt.state.pinned),
            (3, 1, 0),
            "{locale}: action click failed or toggled row"
        );

        let (bg_x, bg_y) = rt.find("pinned-bg").unwrap();
        click(&mut rt, bg_x, bg_y);
        assert_eq!(
            (rt.state.toggles, rt.state.actions, rt.state.pinned),
            (3, 1, 1),
            "{locale}: pinned background click failed or toggled row"
        );
    }
}

#[test]
fn persistent_actions_sizes_status_naturally_without_desktop_slot_width() {
    let mut rt = Runtime::new(
        0usize,
        |_, _| {
            crate::catalogue::with_locale("en", || {
                let status = timed_status(
                    transcript::tool_status(transcript::ToolStatus::Completed, "Completed"),
                    Some("2s".into()),
                )
                .key("narrow-status");
                tool_header(
                    "toggle-narrow".into(),
                    "actions-narrow".into(),
                    "read",
                    Some("src/demo.rs"),
                    false,
                    status,
                    Vec::new(),
                    vec![transcript::copy_action("Copy", |_: &mut usize, _| {}).key("copy-narrow")],
                    true,
                    true,
                    |_: &mut usize| {},
                )
            })
        },
        (390.0, 120.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let narrow_w = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("narrow-status"))
        .unwrap()
        .rect[2];
    let desktop_w = crate::catalogue::with_locale("en", transcript::tool_status_width);
    assert!(
        narrow_w < desktop_w,
        "narrow status width {narrow_w} should be smaller than desktop slot {desktop_w}"
    );
}

#[test]
fn compact_tool_status_hides_only_completed_and_running_labels_while_keeping_a11y_names() {
    const CASES: [(transcript::ToolStatus, &str, bool); 5] = [
        (transcript::ToolStatus::Completed, "Completed", true),
        (transcript::ToolStatus::Running, "Running", true),
        (transcript::ToolStatus::Error, "Error", false),
        (transcript::ToolStatus::Pending, "Pending", false),
        (transcript::ToolStatus::Unknown, "Unknown", false),
    ];
    for locale in ["en", "he"] {
        let mut rt = Runtime::new(
            locale,
            |loc: &&'static str, _| {
                let rtl = *loc == "he";
                crate::catalogue::with_locale(loc, || {
                    col()
                        .w_full()
                        .dir(if rtl {
                            rune::Direction::Rtl
                        } else {
                            rune::Direction::Ltr
                        })
                        .children(CASES.iter().map(|&(status, label, _)| {
                            transcript::tool_status_compact(status, label, true)
                                .key(format!("compact-{label}"))
                        }))
                })
            },
            (390.0, 200.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let a11y = rt.accessibility_json();
        for (_, label, icon_only) in CASES {
            let has_text = rt
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some(label) && el.visible[2] > 0.0);
            assert_eq!(
                has_text, !icon_only,
                "{locale}: label={label} expected visible_text={} got {has_text}",
                !icon_only
            );
            let node = crate::test_ui::find_node(&a11y, &format!("compact-{label}"))
                .unwrap_or_else(|| panic!("{locale}: missing a11y node for {label}"));
            assert_eq!(node["role"], "status");
            if icon_only {
                assert_eq!(node["name"], label);
                assert!(node["children"].is_null());
            } else {
                let has_name = node["name"] == label
                    || node["children"]
                        .as_array()
                        .is_some_and(|children| children.iter().any(|c| c["name"] == label));
                assert!(
                    has_name,
                    "{locale}: missing accessible label {label} in {node}"
                );
            }
        }
    }
}

#[test]
fn io_section_header_keeps_toggle_and_copy_distinct_and_formats_language() {
    #[derive(Default)]
    struct State {
        expanded: bool,
        copies: usize,
    }

    let mut rt = Runtime::new(
        State::default(),
        |state: &State, _| {
            col()
                .w_full()
                .child(io_section_header(
                    "toggle-input".into(),
                    "Tool Input",
                    Some(" json "),
                    state.expanded,
                    Some(
                        transcript::copy_action("Copy tool input", |s: &mut State, _| {
                            s.copies += 1;
                        })
                        .key("copy-input"),
                    ),
                    |s: &mut State| s.expanded = !s.expanded,
                ))
                .child(io_section_header(
                    "toggle-output".into(),
                    "Tool Output",
                    None,
                    true,
                    None,
                    |_: &mut State| {},
                ))
        },
        (520.0, 160.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Tool Input"), "{tree}");
    assert!(tree.contains("\"JSON\""), "{tree}");
    assert!(tree.contains("Tool Output"), "{tree}");
    assert!(rt.find("toggle-output").is_some());

    let (cx, cy) = rt.find("copy-input").expect("copy button");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.016);
    assert_eq!(rt.state.copies, 1);
    assert!(!rt.state.expanded, "copy must not expand collapsed section");

    let (tx, ty) = rt.find("toggle-input").expect("input toggle");
    rt.pointer_move(tx, ty);
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.016);
    assert!(rt.state.expanded, "toggle press must expand section");
    assert_eq!(rt.state.copies, 1);

    let (cx, cy) = rt.find("copy-input").expect("copy button");
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.016);
    assert_eq!(rt.state.copies, 2);
    assert!(rt.state.expanded, "copy must not collapse expanded section");

    rt.update(|_, tx| tx.focus("toggle-input", true));
    rt.frame(0.016);
    rt.key(rune::Key::Enter.into());
    rt.frame(0.016);
    assert!(!rt.state.expanded, "Enter on toggle must collapse section");
    assert_eq!(rt.state.copies, 2);
}

#[test]
fn copy_footer_unifies_copy_expand_aria_feedback_and_disabled_state() {
    #[derive(Default)]
    struct FooterState {
        copies: usize,
        disabled_copies: usize,
        expands: usize,
        disabled_expands: usize,
        copied: bool,
        failed: bool,
    }

    assert!(CopyFooter::<FooterState>::new().build().is_none());

    let mut rt = Runtime::new(
        FooterState::default(),
        |state: &FooterState, cx| {
            layout::render(cx, |_| {
                let feedback = if state.failed {
                    Some(CopyFeedback::Failed("Copy failed"))
                } else if state.copied {
                    Some(CopyFeedback::Copied("Copied"))
                } else {
                    None
                };
                let mut root = col().w_full().separate(Space::Sm);
                if let Some(el) = CopyFooter::new()
                    .key("footer-copy")
                    .copy_action(
                        "copy-steps",
                        "Copy tool output",
                        false,
                        |s: &mut FooterState, _| {
                            s.copies += 1;
                            s.copied = true;
                        },
                    )
                    .maybe_feedback(feedback)
                    .build()
                {
                    root = root.child(el);
                }
                if let Some(el) = CopyFooter::new()
                    .key("footer-copy-disabled")
                    .copy_action(
                        "copy-disabled",
                        "Copy unavailable",
                        true,
                        |s: &mut FooterState, _| {
                            s.disabled_copies += 1;
                        },
                    )
                    .build()
                {
                    root = root.child(el);
                }
                if let Some(el) = CopyFooter::new()
                    .key("footer-expand")
                    .notice("Output too large")
                    .expand_action("expand-out", "Show all", false, |s: &mut FooterState| {
                        s.expands += 1;
                    })
                    .expand_error("Load failed, retry")
                    .build()
                {
                    root = root.child(el);
                }
                if let Some(el) = CopyFooter::new()
                    .key("footer-expand-disabled")
                    .expand_action(
                        "expand-off",
                        "Show all unavailable",
                        true,
                        |s: &mut FooterState| {
                            s.disabled_expands += 1;
                        },
                    )
                    .build()
                {
                    root = root.child(el);
                }
                root
            })
        },
        (480.0, 320.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let els = rt.elements();
    let copy_btn = els
        .iter()
        .find(|e| e.key.as_deref() == Some("copy-steps"))
        .expect("copy button present");
    assert_eq!(copy_btn.role, "button");
    assert_eq!(copy_btn.label.as_deref(), Some("Copy tool output"));
    assert!(copy_btn.focusable);

    let copy_off = els
        .iter()
        .find(|e| e.key.as_deref() == Some("copy-disabled"))
        .expect("disabled copy button present");
    assert_eq!(copy_off.role, "button");
    assert_eq!(copy_off.label.as_deref(), Some("Copy unavailable"));
    assert!(!copy_off.focusable);
    assert!(
        rt.accessibility_tree()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Copy unavailable") && node.is_disabled()),
        "disabled copy button must expose disabled accessibility state"
    );

    let expand_off = els
        .iter()
        .find(|e| e.key.as_deref() == Some("expand-off"))
        .expect("disabled expand button present");
    assert!(!expand_off.focusable);
    assert!(
        rt.accessibility_tree().nodes.iter().any(|(_, node)| {
            node.label() == Some("Show all unavailable") && node.is_disabled()
        }),
        "disabled expand button must expose disabled accessibility state"
    );

    assert!(
        els.iter()
            .any(|e| e.role == "status" && e.text.as_deref() == Some("Output too large")),
        "truncation notice must expose status role"
    );
    assert!(
        els.iter()
            .any(|e| e.role == "status" && e.text.as_deref() == Some("Load failed, retry")),
        "expand error must expose status role"
    );

    let click = |rt: &mut Runtime<FooterState>, key: &str, t: f64| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(t);
    };

    click(&mut rt, "copy-steps", 0.02);
    assert_eq!(rt.state.copies, 1);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.role == "status" && e.text.as_deref() == Some("Copied")),
        "copied feedback must announce status text"
    );

    rt.update(|_, tx| tx.focus("copy-steps", true));
    rt.frame(0.04);
    rt.key(rune::Key::Enter.into());
    rt.key(rune::Key::Text(" ".into()).into());
    rt.frame(0.06);
    assert_eq!(rt.state.copies, 3);

    click(&mut rt, "copy-disabled", 0.08);
    assert_eq!(rt.state.disabled_copies, 0);

    click(&mut rt, "expand-out", 0.10);
    rt.update(|_, tx| tx.focus("expand-out", true));
    rt.frame(0.12);
    rt.key(rune::Key::Enter.into());
    rt.frame(0.14);
    assert_eq!(rt.state.expands, 2);

    click(&mut rt, "expand-off", 0.16);
    assert_eq!(rt.state.disabled_expands, 0);

    rt.update(|s, _| s.failed = true);
    rt.frame(0.18);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.role == "status" && e.text.as_deref() == Some("Copy failed")),
        "failed copy feedback must announce status text"
    );
}
