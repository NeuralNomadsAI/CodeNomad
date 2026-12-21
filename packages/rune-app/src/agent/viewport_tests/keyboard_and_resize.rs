use super::{element_rect, resize, reveal_element, seed_passages, settle, state, visible};
use crate::{
    Phase,
    agent_api::{Form, Permission},
    agent_forms, view,
};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::json;

#[test]
fn keyboard_viewport_matrix_preserves_reading_draft_and_actions() {
    let cases = [
        ((320.0, 720.0), (320.0, 420.0)),
        ((360.0, 760.0), (360.0, 440.0)),
        ((390.0, 844.0), (390.0, 514.0)),
        ((390.0, 844.0), (390.0, 393.0)),
        ((720.0, 320.0), (720.0, 175.0)),
        ((760.0, 360.0), (760.0, 200.0)),
        ((844.0, 390.0), (844.0, 220.0)),
    ];
    for permission in [true, false] {
        for (original, short) in cases {
            let mut s = state();
            seed_passages(&mut s, 36);
            s.draft = TextEdit::new("Draft before keyboard");
            let ui = s.agent.as_mut().unwrap();
            if permission {
                ui.selected = "perm-1".into();
                ui.permissions.push(Permission {
                    session_id: String::new(),
                    tool: None,
                    diff: None,
                    id: "perm-1".into(),
                    action: "edit".into(),
                    resources: (0..18).map(|i| format!("/synthetic/file-{i}.rs")).collect(),
                    message: "Approve synthetic edit".into(),
                    supported: true,
                    save: vec!["*".into()],
                    can_save: true,
                    detail: None,
                    review_v2: false,
                });
                ui.reasons
                    .insert("perm-1".into(), TextEdit::new("Partial reason"));
            } else {
                ui.selected = "form-1".into();
                ui.forms.push(Form {
                    tool: None,
                    kind: None,
                    infer_websearch: false,
                    owner: Default::default(),
                    id: "form-1".into(),
                    title: "Choose a target".into(),
                    fields: (0..12)
                        .map(|i| {
                            json!({
                                "key": format!("q{i}"),
                                "type": "string",
                                "title": format!("Question field {i}")
                            })
                        })
                        .collect(),
                });
                agent_forms::seed(&ui.forms, &mut ui.drafts);
                ui.drafts
                    .get_mut(&("form-1".into(), "q0".into()))
                    .unwrap()
                    .edit = TextEdit::new("Partial answer");
            }
            let mut rt = Runtime::new(s, view, original, Env::new(false, 1.0));
            settle(&mut rt);
            assert!(
                rt.find("pending-navigation").is_none(),
                "single pending request hides prev/next navigation"
            );
            rt.update(|_, tx| {
                tx.scroll_key_to("passage-18", -12.0);
                tx.instant();
            });
            settle(&mut rt);
            let before_history = element_rect(&rt, "history");
            let before_row = element_rect(&rt, "passage-18");
            let before_offset = before_row[1] - before_history[1];
            assert!(
                (before_offset + 12.0).abs() <= 2.0,
                "{original:?} ({permission}): expected anchor near -12, got {before_offset}"
            );
            reveal_element(&mut rt, "composer");
            let (cx, cy) = rt.find("composer").unwrap();
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
            settle(&mut rt);
            assert!(
                rt.state.draft.focused,
                "{original:?} ({permission}): composer must accept focus before resize"
            );

            resize(&mut rt, short);
            assert!(
                rt.state.draft.focused,
                "{short:?} ({permission}): composer must keep focus after shrink"
            );
            let region = if permission {
                "pending-content-perm-1"
            } else {
                "pending-content-form-1"
            };
            let actions: &[&str] = if permission {
                &["allow_once", "allow_always", "reject"]
            } else {
                &["answer-question", "cancel-question"]
            };
            for key in actions {
                reveal_element(&mut rt, key);
            }
            let input_key = if permission {
                "reason-perm-1"
            } else {
                "field-q0"
            };
            rt.update(|_, tx| {
                tx.scroll_into_view(region.to_owned());
                tx.instant();
            });
            settle(&mut rt);
            reveal_element(&mut rt, input_key);
            reveal_element(&mut rt, "composer");
            reveal_element(&mut rt, "send");
            reveal_element(&mut rt, "history");
            let stack_h = element_rect(&rt, "session-stack")[3];
            let history_h = element_rect(&rt, "history")[3];
            // The outer stack keeps a 28 px touch handle before reserving up to 64 px for reading.
            let expected_min = (stack_h - 28.0).clamp(0.0, 64.0);
            assert!(
                history_h >= expected_min - 0.5,
                "{short:?}: history must keep its readable reserve (stack={stack_h}, history={history_h}, minimum={expected_min})"
            );
            assert_eq!(rt.state.draft.text, "Draft before keyboard");
            let ui = rt.state.agent.as_ref().unwrap();
            if permission {
                assert_eq!(ui.reasons["perm-1"].text, "Partial reason");
            } else {
                assert_eq!(
                    ui.drafts[&("form-1".into(), "q0".into())].edit.text,
                    "Partial answer"
                );
            }

            resize(&mut rt, original);
            assert!(
                rt.state.draft.focused,
                "{original:?} ({permission}): composer must keep focus after restore"
            );
            reveal_element(&mut rt, "history");
            let after_history = element_rect(&rt, "history");
            let after_row = element_rect(&rt, "passage-18");
            let after_offset = after_row[1] - after_history[1];
            assert!(
                (after_offset - before_offset).abs() <= 2.0,
                "{original:?}->{short:?} ({permission}): passage-18 drifted from {before_offset} to {after_offset}"
            );
        }
    }
}

#[test]
fn resize_bottom_bounce_height_only_latest_and_reader_reconciliation() {
    let mut s = state();
    seed_passages(&mut s, 36);
    let mut rt = Runtime::new(s, view, (390.0, 420.0), Env::new(false, 1.0));
    settle(&mut rt);

    // Scrolled up near the bottom so growing the viewport clamps offset to st.max and queues
    // AtBottom(true) before Layout("history"): shrinking back must restore passage-28 at -6.0.
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-28", -6.0);
        tx.instant();
    });
    settle(&mut rt);
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    let before_history = element_rect(&rt, "history");
    let before_offset = element_rect(&rt, "passage-28")[1] - before_history[1];
    assert!((before_offset + 6.0).abs() <= 2.0);
    resize(&mut rt, (390.0, 844.0));
    resize(&mut rt, (390.0, 420.0));
    let after_history = element_rect(&rt, "history");
    let after_offset = element_rect(&rt, "passage-28")[1] - after_history[1];
    assert!(
        (after_offset - before_offset).abs() <= 2.0,
        "clamped grow/shrink round-trip must restore passage-28 at {before_offset}, got {after_offset}"
    );
    resize(&mut rt, (390.0, 844.0));

    // Same-frame scroll_key_to + Latest: Latest must win over an earlier same-frame scroll_key_to.
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-18", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        crate::chat::reading::Reading::restore(
            &crate::chat::reading::Bookmark::Message {
                id: "passage-18".into(),
                offset: -12.0,
            },
            tx,
        );
        crate::chat::reader::latest(s, tx);
    });
    settle(&mut rt);
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "Latest in the same transaction must override an earlier scroll_key_to"
    );

    // Production workspace::poll with a cached second tab must not wipe history_size.
    rt.update(|s, tx| {
        crate::workspace::new_tab(s, tx);
        tx.instant();
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        // Restore chat messages on active tab and poll cached background tab before resize.
        s.phase = Phase::Ready;
        seed_passages(s, 36);
        s.show_chat();
        tx.instant();
    });
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-18", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    let poll_before = element_rect(&rt, "passage-18")[1] - element_rect(&rt, "history")[1];
    rt.update(|s, tx| {
        let _ = crate::workspace::poll(s, 1.0, tx);
    });
    resize(&mut rt, (760.0, 360.0));
    resize(&mut rt, (390.0, 844.0));
    let poll_after = element_rect(&rt, "passage-18")[1] - element_rect(&rt, "history")[1];
    assert!(
        (poll_after - poll_before).abs() <= 2.0,
        "workspace::poll must not break resize bookmark restore: {poll_before} -> {poll_after}"
    );

    // Height-only resize with unchanged width/row rects must not wedge manual bottom follow or Latest.
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-18", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    resize(&mut rt, (390.0, 514.0));
    rt.update(|_, tx| {
        tx.scroll_to_bottom_instant("history");
        tx.instant();
    });
    settle(&mut rt);
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    resize(&mut rt, (390.0, 844.0));
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "scrolling to bottom after a height-only resize must stay at bottom on the next resize"
    );

    // Latest after a height-only resize also returns to and stays at bottom.
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-18", -12.0);
        tx.instant();
    });
    settle(&mut rt);
    resize(&mut rt, (390.0, 514.0));
    rt.update(|s, tx| crate::chat::reader::latest(s, tx));
    settle(&mut rt);
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "Latest must jump to bottom after a height-only resize"
    );
    resize(&mut rt, (390.0, 844.0));
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "subsequent resize after Latest must stay at bottom"
    );
}

#[test]
fn rotation_clamps_shortened_long_message_and_attachment_error_keeps_send_reachable() {
    let mut s = state();
    seed_passages(&mut s, 12);
    s.messages.push(
        crate::Message {
            usage: None,
            id: "long-anchor".into(),
            role: "assistant".into(),
            completed: true,
            body: "Long wrapping paragraph for rotation clamp verification. ".repeat(8),
            parts: vec![],
        }
        .into(),
    );
    for i in 12..30 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} to keep scroll slack below long-anchor."),
                parts: vec![],
            }
            .into(),
        );
    }
    let mut rt = Runtime::new(s, view, (320.0, 720.0), Env::new(false, 1.0));
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.scroll_key_to("long-anchor", 0.0);
        tx.instant();
    });
    settle(&mut rt);
    let narrow = element_rect(&rt, "long-anchor");
    assert!(
        narrow[3] > 220.0,
        "expected tall wrapped message in 320px portrait, got {}",
        narrow[3]
    );
    let deep_offset = -(narrow[3] - 40.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("long-anchor", deep_offset);
        tx.instant();
    });
    settle(&mut rt);
    resize(&mut rt, (844.0, 390.0));
    let history = element_rect(&rt, "history");
    let wide = element_rect(&rt, "long-anchor");
    assert!(
        wide[3] < -deep_offset - 20.0,
        "expected message to shorten below deep_offset ({deep_offset}) in 844px landscape, got {}",
        wide[3]
    );
    assert!(
        wide[1] + wide[3] > history[1] + 4.0 && wide[1] < history[1] + history[3],
        "rotation must clamp offset so shortened long-anchor stays visible: wide={wide:?}, history={history:?}"
    );

    // Attachment error alert height is accounted for in session_layout at the exact fieldSpace=44 threshold.
    let long_draft = (0..30)
        .map(|i| format!("Draft {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    rt.update(|s, tx| {
        s.draft = TextEdit::new(&long_draft);
        s.attachments.error = false;
        tx.instant();
    });
    resize(&mut rt, (720.0, 360.0));
    let header_a = 360.0 - element_rect(&rt, "session-stack")[3];
    let controls_a = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("transcript-controls"))
        .map_or(0.0, |el| el.rect[3]);
    let comp_chrome_a = element_rect(&rt, "session-composer")[3] - element_rect(&rt, "composer")[3];
    rt.update(|s, tx| {
        s.attachments.error = true;
        tx.instant();
    });
    settle(&mut rt);
    let err_h = element_rect(&rt, "attachment-error")[3];
    assert!(
        err_h > 10.0,
        "expected visible attachment error row, got {err_h}"
    );
    let threshold_h = header_a + controls_a + comp_chrome_a + 44.0 + err_h * 0.5;
    rt.update(|s, tx| {
        s.attachments.error = false;
        tx.instant();
    });
    resize(&mut rt, (720.0, threshold_h));
    assert!(
        rt.scroll_at_bottom("session-stack").is_none(),
        "without attachment-error, fieldSpace >= 44 must keep outer stack non-scrolling"
    );
    rt.update(|s, tx| {
        s.attachments.error = true;
        tx.instant();
    });
    settle(&mut rt);
    assert!(
        rt.scroll_at_bottom("session-stack").is_some(),
        "enabling attachment-error at threshold height must push fieldSpace < 44 and enable outer stack scroll"
    );
    for size in [(760.0, 360.0), (720.0, 320.0), (320.0, 380.0)] {
        resize(&mut rt, size);
        reveal_element(&mut rt, "send");
        visible(&rt, "send");
    }
}
