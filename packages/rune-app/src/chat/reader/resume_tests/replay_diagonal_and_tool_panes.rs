use super::super::*;
use crate::{Phase, init};
use rune::{Env, Runtime};

#[test]
fn diagonal_wheel_over_plain_text_on_replay_frame_preserves_vertical_fallback_delta() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rdiag-{i:02}"),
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
        tx.scroll_key_to("rdiag-16", 0.0);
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
                    rows: make_rows("Trim10_30", 10..30),
                    older: Some(serde_json::json!("older-rdiag")),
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
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);

    // Frame A: unphased (0, -40) over plain text arms ReplayDeltas.
    rt.pointer_move(px, py);
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );
    let (_, offset_at_anchor, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Frame B (probe-delivery frame): diagonal unphased (60, -20) over plain text (no horizontal scroller).
    rt.wheel_event(rune::WheelEvent::new(60.0, -20.0).at(px, py));
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        ((final_offset - offset_at_anchor) - 60.0).abs() <= 3.0,
        "diagonal wheel fallback over plain text on replay frame must preserve both 40 px + 20 px: anchor={offset_at_anchor}, final={final_offset}"
    );
}

#[test]
fn diagonal_reversal_at_bottom_edge_over_plain_text_is_preserved_in_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rdedge-{i:02}"),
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
                    rows: make_rows("Trim10_30", 10..30),
                    older: Some(serde_json::json!("older-rdedge")),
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
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);

    // Frame A: at Latest (bottom), wheel up +80 px to arm an upward ReplayDeltas.
    rt.pointer_move(px, py);
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Frame B: unphased diagonal (60, -30) downward over plain text while old viewport is at bottom.
    rt.wheel_event(rune::WheelEvent::new(60.0, -30.0).at(px, py));
    rt.frame(super::SYNC_DELIVERY_FRAME);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    let from_bottom = final_max - final_offset;
    assert!(
        (from_bottom - 50.0).abs() <= 3.0,
        "diagonal reversal (60, -30) at bottom edge over plain text must land 50 px above bottom (80 - 30): from_bottom={from_bottom}, offset={final_offset}, max={final_max}"
    );
}

#[test]
fn diagonal_and_vertical_wheel_preserve_chronological_order_at_bottom_edge() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rord-{i:02}"),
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
                    rows: make_rows("Trim10_30", 10..30),
                    older: Some(serde_json::json!("older-rord")),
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
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);

    // Frame A: at Latest (bottom), wheel up +80 px to arm ReplayDeltas.
    rt.pointer_move(px, py);
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Frame B: diagonal (150, -120) hits bottom clamp, then vertical (0, +30) scrolls back up.
    // Chronological order [+80, -120, +30] lands 30 px above bottom, not 0 px.
    rt.wheel_event(rune::WheelEvent::new(150.0, -120.0).at(px, py));
    rt.wheel_event(rune::WheelEvent::new(0.0, 30.0).at(px, py));
    rt.frame(super::SYNC_DELIVERY_FRAME);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    let from_bottom = final_max - final_offset;
    assert!(
        (from_bottom - 30.0).abs() <= 3.0,
        "chronological [+80, diag -120, +30] at bottom edge must land 30 px above bottom: from_bottom={from_bottom}, offset={final_offset}, max={final_max}"
    );
}

#[test]
fn diagonal_wheel_over_wrapped_tool_pane_does_not_also_scroll_transcript() {
    let long_tool_output: String = (0..45)
        .map(|n| format!("Wrapped tool pane output line {n:02} with vertical overflow"))
        .collect::<Vec<_>>()
        .join("\n");
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                if i == 20 {
                    crate::history::decode_message(&serde_json::json!({
                        "type": "assistant",
                        "id": "rtpd-20",
                        "time": { "completed": 10000 },
                        "content": [{
                            "type": "tool",
                            "id": "call-wrap",
                            "name": "webfetch",
                            "time": { "created": 1000, "ran": 2000, "completed": 3000 },
                            "state": {
                                "status": "completed",
                                "input": { "url": "https://example.test/wrapped" },
                                "content": [{ "type": "text", "text": long_tool_output }]
                            }
                        }]
                    }))
                    .unwrap()
                    .into()
                } else {
                    crate::Message {
                        usage: None,
                        id: format!("rtpd-{i:02}"),
                        role: "assistant".into(),
                        completed: true,
                        body: format!("{prefix} {i:02} line one\nline two\nline three"),
                        parts: vec![],
                    }
                    .into()
                }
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
        tx.scroll_key_to("rtpd-20", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let toggle = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("toggle-") && k.contains("rtpd-20"))
        })
        .expect("tool toggle button in rtpd-20");
    let (tx_btn, ty_btn) = (
        toggle.rect[0] + toggle.rect[2] / 2.0,
        toggle.rect[1] + toggle.rect[3] / 2.0,
    );
    rt.pointer_move(tx_btn, ty_btn);
    rt.pointer_down(tx_btn, ty_btn);
    rt.pointer_up(tx_btn, ty_btn);
    for _ in 0..10 {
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
                    rows: make_rows("Trim10_30", 10..30),
                    older: Some(serde_json::json!("older-rtpd")),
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

    let tool_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.contains("Wrapped tool pane output line 00"))
                && e.visible[2] > 0.0
                && e.visible[3] > 0.0
        })
        .expect("expanded wrapped tool pane text must be visible");
    assert!(
        tool_el.rect[3] > tool_el.visible[3] + 20.0,
        "wrapped tool pane must overflow vertically: rect={:?} visible={:?}",
        tool_el.rect,
        tool_el.visible
    );
    let (tool_x, tool_y) = (
        tool_el.visible[0] + tool_el.visible[2] / 2.0,
        tool_el.visible[1] + tool_el.visible[3] / 2.0,
    );
    // Send Frame A over the tool header (inside history, outside the inner tool_pane).
    let header_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("toggle-") && k.contains("rtpd-20"))
        })
        .expect("tool toggle header in rtpd-20");
    let (hx, hy) = (
        header_el.visible[0] + header_el.visible[2] / 2.0,
        header_el.visible[1] + header_el.visible[3] / 2.0,
    );
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(hx, hy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );
    let (_, offset_at_anchor, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Frame B (probe-delivery frame): diagonal (60, -20) directly over the overflowing wrapped
    // tool pane scrolls the tool pane natively and must NOT also fold -20 into transcript replay.
    rt.wheel_event(rune::WheelEvent::new(60.0, -20.0).at(tool_x, tool_y));
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        ((final_offset - offset_at_anchor) - 40.0).abs() <= 3.0,
        "diagonal wheel over wrapped tool pane must only apply transcript's 40 px replay (not 60 px): anchor={offset_at_anchor}, final={final_offset}"
    );
}

#[test]
fn fresh_vertical_wheel_over_overflowing_tool_pane_scrolls_pane_not_transcript() {
    let long_tool_output: String = (0..45)
        .map(|n| format!("Fresh vertical tool pane output line {n:02} with vertical overflow"))
        .collect::<Vec<_>>()
        .join("\n");
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                if i == 20 {
                    crate::history::decode_message(&serde_json::json!({
                        "type": "assistant",
                        "id": "rtpdv-20",
                        "time": { "completed": 10000 },
                        "content": [{
                            "type": "tool",
                            "id": "call-wrap-v",
                            "name": "webfetch",
                            "time": { "created": 1000, "ran": 2000, "completed": 3000 },
                            "state": {
                                "status": "completed",
                                "input": { "url": "https://example.test/wrapped-v" },
                                "content": [{ "type": "text", "text": long_tool_output }]
                            }
                        }]
                    }))
                    .unwrap()
                    .into()
                } else {
                    crate::Message {
                        usage: None,
                        id: format!("rtpdv-{i:02}"),
                        role: "assistant".into(),
                        completed: true,
                        body: format!("{prefix} {i:02} line one\nline two\nline three"),
                        parts: vec![],
                    }
                    .into()
                }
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
        tx.scroll_key_to("rtpdv-20", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let toggle = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("toggle-") && k.contains("rtpdv-20"))
        })
        .expect("tool toggle button in rtpdv-20");
    let (tx_btn, ty_btn) = (
        toggle.rect[0] + toggle.rect[2] / 2.0,
        toggle.rect[1] + toggle.rect[3] / 2.0,
    );
    rt.pointer_move(tx_btn, ty_btn);
    rt.pointer_down(tx_btn, ty_btn);
    rt.pointer_up(tx_btn, ty_btn);
    for _ in 0..10 {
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
                    rows: make_rows("Trim10_30", 10..30),
                    older: Some(serde_json::json!("older-rtpdv")),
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

    let tool_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.contains("Fresh vertical tool pane output line 00"))
                && e.visible[2] > 0.0
                && e.visible[3] > 0.0
        })
        .expect("expanded overflowing wrapped tool pane text must be visible");
    let row_before = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rtpdv-20"))
        .unwrap()
        .rect;
    let tool_rel_before = tool_el.rect[1] - row_before[1];
    let (tool_x, tool_y) = (
        tool_el.visible[0] + tool_el.visible[2] / 2.0,
        tool_el.visible[1] + tool_el.visible[3] / 2.0,
    );
    let header_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("toggle-") && k.contains("rtpdv-20"))
        })
        .expect("tool toggle header in rtpdv-20");
    let (hx, hy) = (
        header_el.visible[0] + header_el.visible[2] / 2.0,
        header_el.visible[1] + header_el.visible[3] / 2.0,
    );
    // Frame A: arm a 40 px downward transcript replay over the tool header.
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(hx, hy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );
    let (_, offset_at_anchor, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Frame B: fresh Began vertical gesture (0, -20) directly over the overflowing tool pane
    // must scroll the tool pane natively without adding -20 to transcript replay.
    rt.wheel_event(
        rune::WheelEvent::new(0.0, -20.0)
            .at(tool_x, tool_y)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Began),
    );
    rt.wheel_event(
        rune::WheelEvent::new(0.0, 0.0)
            .at(tool_x, tool_y)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Ended),
    );
    rt.frame(super::SYNC_DELIVERY_FRAME);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        ((final_offset - offset_at_anchor) - 40.0).abs() <= 3.0,
        "fresh vertical wheel over overflowing tool pane must keep transcript replay at 40 px (not 60 px): anchor={offset_at_anchor}, final={final_offset}"
    );
    let tool_el_after = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.contains("Fresh vertical tool pane output line 00"))
        })
        .expect("tool output text after scroll");
    let row_after = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rtpdv-20"))
        .unwrap()
        .rect;
    let tool_rel_after = tool_el_after.rect[1] - row_after[1];
    assert!(
        tool_rel_after < tool_rel_before - 10.0,
        "overflowing tool pane must scroll vertically by ~20 px: before={tool_rel_before}, after={tool_rel_after}"
    );
}

#[test]
fn diagonal_reversal_over_short_tool_pane_at_bottom_edge_is_preserved_in_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                if i == 29 {
                    crate::history::decode_message(&serde_json::json!({
                        "type": "assistant",
                        "id": "rshrt-29",
                        "time": { "completed": 10000 },
                        "content": [{
                            "type": "tool",
                            "id": "call-short",
                            "name": "webfetch",
                            "time": { "created": 1000, "ran": 2000, "completed": 3000 },
                            "state": {
                                "status": "completed",
                                "input": { "url": "https://example.test/short" },
                                "content": [{ "type": "text", "text": "Short one-line tool output" }]
                            }
                        }]
                    }))
                    .unwrap()
                    .into()
                } else {
                    crate::Message {
                        usage: None,
                        id: format!("rshrt-{i:02}"),
                        role: "assistant".into(),
                        completed: true,
                        body: format!("{prefix} {i:02} line one\nline two\nline three"),
                        parts: vec![],
                    }
                    .into()
                }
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
    let toggle = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("toggle-") && k.contains("rshrt-29"))
        })
        .expect("tool toggle button in rshrt-29");
    let (tx_btn, ty_btn) = (
        toggle.rect[0] + toggle.rect[2] / 2.0,
        toggle.rect[1] + toggle.rect[3] / 2.0,
    );
    rt.pointer_move(tx_btn, ty_btn);
    rt.pointer_down(tx_btn, ty_btn);
    rt.pointer_up(tx_btn, ty_btn);
    for _ in 0..10 {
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
                    rows: make_rows("Trim10_30", 10..30),
                    older: Some(serde_json::json!("older-rshrt")),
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

    let short_el = rt
        .elements()
        .into_iter()
        .find(|e| {
            e.text
                .as_deref()
                .is_some_and(|t| t.contains("Short one-line tool output"))
                && e.visible[2] > 0.0
                && e.visible[3] > 0.0
        })
        .expect("short one-line wrapped tool pane text must be visible");
    assert!(
        short_el.rect[3] <= short_el.visible[3] + 1.0,
        "short one-line tool pane must not overflow vertically: rect={:?} visible={:?}",
        short_el.rect,
        short_el.visible
    );
    let (sx, sy) = (
        short_el.visible[0] + short_el.visible[2] / 2.0,
        short_el.visible[1] + short_el.visible[3] / 2.0,
    );
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);

    // Frame A: at Latest (bottom), wheel up +80 px to arm ReplayDeltas.
    rt.pointer_move(px, py);
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Frame B: diagonal (60, -30) over non-overflowing one-line tool pane must still fall
    // through to transcript replay and land 50 px above bottom (not 80 px).
    rt.wheel_event(rune::WheelEvent::new(60.0, -30.0).at(sx, sy));
    rt.frame(super::SYNC_DELIVERY_FRAME);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    let from_bottom = final_max - final_offset;
    assert!(
        (from_bottom - 50.0).abs() <= 3.0,
        "diagonal reversal (60, -30) over non-overflowing short tool pane must land 50 px above bottom: from_bottom={from_bottom}, offset={final_offset}, max={final_max}"
    );
}
