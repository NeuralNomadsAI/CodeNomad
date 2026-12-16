use super::super::*;
use crate::{Phase, State, init};
use codenomad_client::recovery::demand::Target;
use rune::{Env, Runtime};

#[test]
fn shift_vertical_wheel_respects_rune_axis_turn_rules() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("shft-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!(
                        "{prefix} {i:02} line one.\nRow {i:02} line two.\nRow {i:02} line three."
                    ),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let run_case = |ctrl: bool| -> (usize, Option<Target>, bool, bool) {
        let mut s = init();
        s.phase = Phase::Ready;
        s.messages = make_rows("Full40", 0..40);
        let (reader, lane) = Reader::open();
        s.reader = Some(reader);
        let (cmd_tx, cmd_rx) = codenomad_client::bounded(8);
        s.commands = Some(cmd_tx);
        let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        for _ in 0..20 {
            rt.frame(0.02);
        }
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("shft-20", 0.0);
        });
        for _ in 0..20 {
            rt.frame(0.02);
        }
        rt.update(|s, tx| {
            suspend(s);
            resume(s, tx);
        });
        let g = rt.state.reader.as_ref().unwrap().generation;
        for _ in 0..10 {
            rt.frame(0.02);
        }
        lane.events
            .try_send((
                g,
                0,
                Event::ReaderSync {
                    page: crate::history::Page {
                        rows: make_rows("Trim18_22", 18..22),
                        older: Some(serde_json::json!("older-shft")),
                        newer: Some(serde_json::json!("newer-shft")),
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
        rt.set_viewport((844.0, 390.0), 1.0);
        rt.frame(0.02);
        rt.frame(super::SYNC_DELIVERY_FRAME);
        assert!(rt.state.reader.as_ref().unwrap().has_sync_undo());
        assert_eq!(rt.state.messages.len(), 4);
        assert!(rt.state.can_older);
        // Drain any setup commands before testing the Shift-wheel event.
        while cmd_rx.try_recv().is_ok() {}

        let h_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
        let mut ev = rune::WheelEvent::new(0.0, 360.0).at(wx, wy);
        ev.mods.shift = true;
        ev.mods.ctrl = ctrl;
        ev.precise = false;
        rt.wheel_event(ev);
        rt.frame(super::SYNC_DELIVERY_FRAME);
        for _ in 0..30 {
            rt.frame(0.02);
        }
        let sent_page = cmd_rx.try_recv().is_ok();
        (
            rt.state.messages.len(),
            lane.demand.current().target,
            rt.state.paging,
            sent_page,
        )
    };

    // Notched Shift+wheel (without Ctrl) turns horizontal in Rune and must NOT undo trim
    // or request an older vertical page via timeline::observe_history_wheel.
    let (h_len, h_target, h_paging, h_sent_page) = run_case(false);
    assert_eq!(
        h_len, 4,
        "notched Shift+wheel must not roll back trimmed rows"
    );
    assert_eq!(
        h_target,
        Some(Target::Around("shft-20".into())),
        "notched Shift+wheel must not re-request an older target"
    );
    assert!(
        !h_paging && !h_sent_page,
        "notched Shift+wheel turned horizontal must not request Page(Before)"
    );

    // Ctrl+Shift+wheel stays vertical in Rune on every platform and MUST roll back trim.
    let (v_len, v_target, _, _) = run_case(true);
    assert_eq!(
        v_len, 40,
        "Ctrl+Shift vertical wheel must still roll back trimmed rows"
    );
    assert_ne!(
        v_target,
        Some(Target::Around("shft-20".into())),
        "Ctrl+Shift vertical wheel rollback must advance target above shft-20"
    );
}

#[test]
fn window_blur_clears_vertical_wheel_lock_for_unphased_shift_wheel() {
    let wide_code = format!(
        "```text\n{}\n```",
        "blur_horizontal_segment_0123456789 ".repeat(14)
    );
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                let body = if i == 20 {
                    format!("{prefix} {i:02}\n{wide_code}")
                } else {
                    format!("{prefix} {i:02} line one\nline two")
                };
                crate::Message {
                    usage: None,
                    id: format!("rblur-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body,
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        crate::transcript_state::Display::toggle_code(s, "body-rblur-20", 0);
        tx.instant();
        tx.scroll_key_to("rblur-20", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim18_30", 18..30),
                    older: Some(serde_json::json!("older-rblur")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 390.0), 1.0);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_sync_undo());
    assert_eq!(rt.state.messages.len(), 12);

    let find_code_el = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|t| t.contains("blur_horizontal_segment_"))
                    && e.visible[2] > 0.0
                    && e.visible[3] > 0.0
            })
            .expect("visible horizontally overflowing code block in rblur-20")
    };
    let code_before = find_code_el(&rt);
    assert!(
        code_before.rect[2] > code_before.visible[2] + 20.0,
        "unwrapped code block must overflow horizontally: rect={:?} visible={:?}",
        code_before.rect,
        code_before.visible
    );
    let (cx, cy) = (
        code_before.visible[0] + code_before.visible[2] / 2.0,
        code_before.visible[1] + code_before.visible[3] / 2.0,
    );

    // Start a phased downward gesture while SyncUndo is armed, then blur BEFORE Ended.
    rt.wheel_event(
        rune::WheelEvent::new(0.0, -20.0)
            .at(cx, cy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Began),
    );
    rt.frame(0.016);
    rt.window_focus(false);
    rt.frame(0.02);
    rt.window_focus(true);
    rt.frame(0.02);

    // Re-locate the code block after the 20 px downward scroll and send an unphased (Moved)
    // Shift+wheel within 1 second.
    let code_before_shift = find_code_el(&rt);
    let (sx, sy) = (
        code_before_shift.visible[0] + code_before_shift.visible[2] / 2.0,
        code_before_shift.visible[1] + code_before_shift.visible[3] / 2.0,
    );
    let mut ev = rune::WheelEvent::new(0.0, -240.0)
        .at(sx, sy)
        .phase(rune_theme_codenomad::timeline::GesturePhase::Moved);
    ev.mods.shift = true;
    ev.precise = false;
    rt.wheel_event(ev);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.messages.len(),
        12,
        "Shift+wheel after blur must stay horizontal and not roll back trimmed rows"
    );
    let code_after = find_code_el(&rt);
    assert!(
        (code_after.rect[0] - code_before_shift.rect[0]).abs() > 10.0,
        "unphased Shift+wheel after window blur must horizontally scroll the code block: before_x={}, after_x={}",
        code_before_shift.rect[0],
        code_after.rect[0]
    );
}

#[test]
fn pointer_leave_clears_vertical_wheel_lock_for_unphased_shift_wheel() {
    let wide_code = format!(
        "```text\n{}\n```",
        "leave_horizontal_segment_0123456789 ".repeat(14)
    );
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                let body = if i == 20 {
                    format!("{prefix} {i:02}\n{wide_code}")
                } else {
                    format!("{prefix} {i:02} line one\nline two")
                };
                crate::Message {
                    usage: None,
                    id: format!("rpl-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body,
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        crate::transcript_state::Display::toggle_code(s, "body-rpl-20", 0);
        tx.instant();
        tx.scroll_key_to("rpl-20", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim18_30", 18..30),
                    older: Some(serde_json::json!("older-rpl")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 390.0), 1.0);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_sync_undo());
    assert_eq!(rt.state.messages.len(), 12);

    let find_code_el = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .find(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|t| t.contains("leave_horizontal_segment_"))
                    && e.visible[2] > 0.0
                    && e.visible[3] > 0.0
            })
            .expect("visible horizontally overflowing code block in rpl-20")
    };
    let code_before = find_code_el(&rt);
    assert!(
        code_before.rect[2] > code_before.visible[2] + 20.0,
        "unwrapped code block must overflow horizontally: rect={:?} visible={:?}",
        code_before.rect,
        code_before.visible
    );
    let (cx, cy) = (
        code_before.visible[0] + code_before.visible[2] / 2.0,
        code_before.visible[1] + code_before.visible[3] / 2.0,
    );

    // Enter the window, start a phased vertical gesture while SyncUndo is armed, then leave
    // the focused window and return WITHOUT blurring or sending Ended.
    rt.pointer_move(cx, cy);
    rt.frame(0.016);
    rt.wheel_event(
        rune::WheelEvent::new(0.0, -20.0)
            .at(cx, cy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Began),
    );
    rt.frame(0.016);
    rt.pointer_leave();
    rt.frame(0.02);

    let code_before_shift = find_code_el(&rt);
    let (sx, sy) = (
        code_before_shift.visible[0] + code_before_shift.visible[2] / 2.0,
        code_before_shift.visible[1] + code_before_shift.visible[3] / 2.0,
    );
    rt.pointer_move(sx, sy);
    rt.frame(0.02);

    // Within 1 second, send an unphased (Moved) Shift+wheel over the overflowing code block.
    let mut ev = rune::WheelEvent::new(0.0, -240.0)
        .at(sx, sy)
        .phase(rune_theme_codenomad::timeline::GesturePhase::Moved);
    ev.mods.shift = true;
    ev.precise = false;
    rt.wheel_event(ev);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.messages.len(),
        12,
        "Shift+wheel after pointer leave must stay horizontal and not roll back trimmed rows"
    );
    let code_after = find_code_el(&rt);
    assert!(
        (code_after.rect[0] - code_before_shift.rect[0]).abs() > 10.0,
        "unphased Shift+wheel after pointer leave must horizontally scroll the code block: before_x={}, after_x={}",
        code_before_shift.rect[0],
        code_after.rect[0]
    );
}

#[test]
fn touch_drag_before_replay_probe_frame_wins_over_queued_wheel_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rtch-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rtch-20", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim12_30", 12..30),
                    older: Some(serde_json::json!("older-rtch")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 390.0), 1.0);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.frame(super::SYNC_DELIVERY_FRAME);
    assert!(rt.state.reader.as_ref().unwrap().has_pending_scroll());
    assert!(rt.state.reader.as_ref().unwrap().has_sync_undo());

    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Frame A: arm a 40 px downward wheel replay from rtch-20.
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );
    let (_, offset_at_anchor, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Before Frame B: drag the transcript upward by 140 px with one finger and hold still.
    rt.touch(1, rune::TouchPhase::Started, px, py, 10.0);
    rt.touch(1, rune::TouchPhase::Moved, px, py + 140.0, 10.02);
    rt.frame(super::SYNC_DELIVERY_FRAME);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        final_offset < offset_at_anchor - 80.0,
        "touch drag before replay probe frame must win over queued downward wheel replay: anchor={offset_at_anchor}, final={final_offset}"
    );
}

#[test]
fn click_on_transcript_before_replay_probe_frame_preserves_accepted_wheel() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rclk-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rclk-20", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim12_30", 12..30),
                    older: Some(serde_json::json!("older-rclk")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 390.0), 1.0);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.frame(super::SYNC_DELIVERY_FRAME);
    assert!(rt.state.reader.as_ref().unwrap().has_pending_scroll());
    assert!(rt.state.reader.as_ref().unwrap().has_sync_undo());

    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Frame A: arm a 40 px downward wheel replay from rclk-20.
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Before Frame B: click transcript whitespace without dragging.
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    for _ in 0..15 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let row20 = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rclk-20"))
        .expect("rclk-20 must remain visible after 40 px downward replay");
    let rel_y = row20.rect[1] - hist[1];
    assert!(
        (rel_y - (-40.0)).abs() <= 3.0,
        "plain click without drag before replay probe frame must not discard accepted 40 px wheel: got {rel_y}"
    );
}
