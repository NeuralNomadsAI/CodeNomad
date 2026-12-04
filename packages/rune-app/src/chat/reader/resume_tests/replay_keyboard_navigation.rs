use super::super::*;
use crate::{Phase, init};
use rune::{Env, Runtime};

#[test]
fn page_down_on_replay_probe_frame_wins_over_queued_wheel_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rpgdn-{i:02}"),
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
    rt.on_key = Some(crate::shell::keys);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rpgdn-16", 0.0);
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
                    older: Some(serde_json::json!("older-rpgdn")),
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

    // Frame A: arm a small 40 px downward wheel replay from rpgdn-16.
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

    // Before Frame B: press PageDown with pointer over transcript and no text field focused.
    rt.key(rune::KeyEvent {
        key: rune::Key::PageDown,
        mods: rune::Mods::default(),
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        final_offset > offset_at_anchor + 150.0,
        "PageDown on replay probe frame must not be overwritten by 40 px wheel replay: anchor={offset_at_anchor}, final={final_offset}"
    );
}

#[test]
fn end_at_bottom_cancels_queued_upward_wheel_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rend-{i:02}"),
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
    rt.on_key = Some(crate::shell::keys);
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
                    older: Some(serde_json::json!("older-rend")),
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

    // Frame A: at bottom, wheel up +80 px to arm an upward ReplayDeltas.
    rt.pointer_move(px, py);
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Frame B: press End while already at the bottom (no Direct scroll observation emitted).
    rt.key(rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods::default(),
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        (final_max - final_offset).abs() <= 1.0,
        "End at bottom must cancel older upward wheel replay: offset={final_offset}, max={final_max}"
    );
}

#[test]
fn wheel_after_page_down_on_replay_frame_applies_from_page_down_landing() {
    let run_case = |extra_wheel: Option<f32>| -> (f32, f32) {
        let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
            range
                .map(|i| {
                    crate::Message {
                        usage: None,
                        id: format!("rpgwh-{i:02}"),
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
        rt.on_key = Some(crate::shell::keys);
        for _ in 0..20 {
            rt.frame(0.02);
        }
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("rpgwh-16", 0.0);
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
                        older: Some(serde_json::json!("older-rpgwh")),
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

        // Frame A: arm a 40 px wheel replay from rpgwh-16.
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

        // Frame B: queue PageDown and optionally a subsequent downward wheel in the same frame.
        rt.key(rune::KeyEvent {
            key: rune::Key::PageDown,
            mods: rune::Mods::default(),
        });
        if let Some(dy) = extra_wheel {
            rt.wheel_event(rune::WheelEvent::new(0.0, dy).at(px, py));
        }
        for _ in 0..10 {
            rt.frame(0.02);
        }
        let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
        (offset_at_anchor, final_offset)
    };
    let (anchor_only, key_only) = run_case(None);
    let (anchor_wheel, key_plus_wheel) = run_case(Some(-60.0));
    assert!((anchor_only - anchor_wheel).abs() <= 0.5);
    assert!(
        key_only > anchor_only + 150.0,
        "control PageDown must advance by a page: anchor={anchor_only}, key_only={key_only}"
    );
    assert!(
        ((key_plus_wheel - key_only) - 60.0).abs() <= 3.0,
        "wheel delta queued after PageDown on replay frame must apply from PageDown landing: key_only={key_only}, key_plus_wheel={key_plus_wheel}"
    );
}

#[test]
fn paging_overflowing_sidebar_preserves_pending_transcript_wheel_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rsbpg-{i:02}"),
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
    crate::gallery::shell::fixture(&mut s);
    if let crate::Screen::Chat {
        launcher: Some(launcher),
    } = &mut s.screen
    {
        launcher.sessions = (0..30)
            .map(|i| crate::catalog::Session {
                id: format!("sb-ses-{i:02}"),
                title: format!("Sidebar session {i:02}"),
            })
            .collect();
    }
    s.shell.wanted = [Some([true, false]); 2];
    s.phase = Phase::Ready;
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.on_key = Some(crate::shell::keys);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rsbpg-16", 0.0);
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
                    older: Some(serde_json::json!("older-rsbpg")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((1100.0, 390.0), 1.0);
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
    let sb_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("session-list"))
        .expect("left session sidebar must be visible")
        .rect;
    let (hx, hy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    let (sx, sy) = (sb_rect[0] + sb_rect[2] / 2.0, sb_rect[1] + sb_rect[3] / 2.0);

    // Frame A: arm a 40 px downward wheel replay over history.
    rt.pointer_move(hx, hy);
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(hx, hy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );
    let (_, offset_at_anchor, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Frame B: move pointer over the overflowing sidebar and press PageDown (nothing focused).
    rt.pointer_move(sx, sy);
    rt.key(rune::KeyEvent {
        key: rune::Key::PageDown,
        mods: rune::Mods::default(),
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        ((final_offset - offset_at_anchor) - 40.0).abs() <= 3.0,
        "paging the overflowing sidebar must preserve the pending 40 px transcript wheel replay: anchor={offset_at_anchor}, final={final_offset}"
    );
}

#[test]
fn page_down_in_overflowing_composer_preserves_pending_transcript_wheel_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rcmpg-{i:02}"),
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
    s.draft = rune::TextEdit::new(
        &(0..40)
            .map(|i| format!("draft line {i:02} with enough text to overflow the composer"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.on_key = Some(crate::shell::keys);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rcmpg-16", 0.0);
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
                    older: Some(serde_json::json!("older-rcmpg")),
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
    // Focus the overflowing composer while hovering over the transcript.
    rt.update(|_, tx| tx.focus("input", false));
    rt.frame(0.016);
    assert!(
        rt.state.tool_diff_preferences.composer_scroll.get().1 > 0.5,
        "composer draft must overflow vertically for this test"
    );
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (hx, hy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    rt.pointer_move(hx, hy);
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(hx, hy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );
    let (_, offset_at_anchor, _) = rt.state.transcript_display.reading().scroll_snapshot();

    // Press PageDown while the overflowing composer is focused (pointer still over history).
    rt.key(rune::KeyEvent {
        key: rune::Key::PageDown,
        mods: rune::Mods::default(),
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, _) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        ((final_offset - offset_at_anchor) - 40.0).abs() <= 3.0,
        "PageDown in overflowing composer must preserve the pending 40 px transcript wheel replay: anchor={offset_at_anchor}, final={final_offset}"
    );
}

#[test]
fn end_at_bottom_with_toolbar_button_focused_cancels_upward_wheel_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rtbar-{i:02}"),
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
    rt.on_key = Some(crate::shell::keys);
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
                    older: Some(serde_json::json!("older-rtbar")),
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

    let toolbar_btn = "transcript-filters-trigger";
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| e.key.as_deref() == Some(toolbar_btn)),
        "header toolbar button {toolbar_btn} must be mounted"
    );
    rt.update(|_, tx| tx.focus(toolbar_btn, false));
    rt.frame(0.016);
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| e.key.as_deref() == Some(toolbar_btn) && e.focused),
        "header toolbar button {toolbar_btn} must hold focus"
    );

    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    rt.pointer_move(px, py);

    // Frame A: at Latest (bottom) with toolbar button focused and pointer over history,
    // wheel up +80 px to arm ReplayDeltas.
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Frame B: press End; Rune falls back from the non-scrollable toolbar button to hovered
    // history, so End at bottom must cancel the older upward wheel replay.
    rt.key(rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods::default(),
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        (final_max - final_offset).abs() <= 1.0,
        "End with non-scrollable toolbar button focused must cancel older upward wheel replay: offset={final_offset}, max={final_max}"
    );
}

#[test]
fn end_with_pointer_on_focused_toolbar_button_and_panels_closed_cancels_upward_replay() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rtfb-{i:02}"),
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
    crate::gallery::shell::fixture(&mut s);
    s.shell.wanted = [Some([false, false]); 2];
    s.phase = Phase::Ready;
    s.messages = make_rows("Full30", 0..30);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.on_key = Some(crate::shell::keys);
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
                    older: Some(serde_json::json!("older-rtfb")),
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

    let toolbar_btn = "transcript-filters-trigger";
    let btn_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(toolbar_btn))
        .expect("toolbar button transcript-filters-trigger must be mounted")
        .rect;
    let (bx, by) = (
        btn_rect[0] + btn_rect[2] / 2.0,
        btn_rect[1] + btn_rect[3] / 2.0,
    );
    rt.update(|_, tx| tx.focus(toolbar_btn, false));
    rt.frame(0.016);
    assert!(
        rt.elements()
            .into_iter()
            .any(|e| e.key.as_deref() == Some(toolbar_btn) && e.focused),
        "toolbar button {toolbar_btn} must hold focus"
    );

    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (px, py) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    rt.pointer_move(px, py);
    // Frame A: at Latest (bottom), wheel up +80 px to arm ReplayDeltas.
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(px, py));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Frame B: move pointer onto the focused toolbar button (off history) with side panels
    // closed, then press End. Rune falls back to history as the first scrollable view in tree
    // order, so End at bottom must cancel the pending upward wheel replay.
    rt.pointer_move(bx, by);
    rt.key(rune::KeyEvent {
        key: rune::Key::End,
        mods: rune::Mods::default(),
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(
        (final_max - final_offset).abs() <= 1.0,
        "End with side panels closed and pointer on focused toolbar button must cancel upward wheel replay: offset={final_offset}, max={final_max}"
    );
}
