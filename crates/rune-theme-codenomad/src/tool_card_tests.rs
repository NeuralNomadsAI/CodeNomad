use super::*;
use rune::{Env, Runtime};

#[test]
fn tool_actions_share_the_caption_area_without_moving_the_status_icon() {
    let mut rt = Runtime::new(
        0usize,
        |_, _| {
            col().w_full().children((0..=3).map(|count| {
                let (icon, label) =
                    transcript::tool_status_parts(transcript::ToolStatus::Completed, "Completed");
                let actions = (0..count)
                    .map(|i| {
                        transcript::copy_action("Copy", |s: &mut usize, _| *s += 1)
                            .key(format!("copy-{count}-{i}"))
                    })
                    .collect();
                tool_header(
                    format!("toggle-{count}"),
                    format!("actions-{count}"),
                    "read",
                    Some("a long file name that must yield space to the status"),
                    false,
                    icon.key(format!("status-{count}")),
                    timed_status(label, (count > 0).then(|| "12s".into())),
                    actions,
                    count > 0,
                    false,
                    |_: &mut usize| panic!("action toggled the row"),
                )
            }))
        },
        (400.0, 200.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let x = rt.find("status-0").unwrap().0;
    for count in 1..=3 {
        assert_eq!(rt.find(&format!("status-{count}")).unwrap().0, x);
    }
    let (button_x, y) = rt.find("copy-3-2").unwrap();
    assert_eq!(button_x, rt.find("copy-1-0").unwrap().0);
    assert!(rt.find("copy-3-0").unwrap().0 > x);
    rt.pointer_down(button_x, y);
    rt.pointer_up(button_x, y);
    rt.frame(0.02);
    assert_eq!(rt.state, 1);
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
