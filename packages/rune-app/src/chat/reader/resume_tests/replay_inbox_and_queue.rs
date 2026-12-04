use super::super::*;
use crate::{Phase, init};
use rune::{Env, Runtime};

#[test]
fn shortening_viewport_on_replay_delivery_frame_preserves_queued_prompt_anchor() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rqan-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let tall_queued_text = (0..32)
        .map(|i| format!("Queued prompt line {i:02} kept attached at bottom of transcript"))
        .collect::<Vec<_>>()
        .join("\n");
    let queued_item = codenomad_client::inbox::QueuedPrompt {
        id: "rqan-queued".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: tall_queued_text,
        parts: vec![],
        created: Some(1),
        editable: true,
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full25", 0..25);
    s.transcript_display
        .queue
        .fixture_set(None, vec![queued_item]);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 460.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let (_, _, old_max) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(old_max > 200.0);
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_y("history", old_max - 40.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, _| suspend(s));
    assert!(
        matches!(
            &rt.state.reader.as_ref().unwrap().bookmark,
            Bookmark::Message { id, .. } if id == "rqan-queued"
        ),
        "expected queued prompt bookmark before resume, got {:?}",
        rt.state.reader.as_ref().unwrap().bookmark
    );

    rt.set_viewport((320.0, 460.0), 1.0);
    for _ in 0..5 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| resume(s, tx));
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
                    rows: make_rows("Trim15_25", 15..25),
                    older: Some(serde_json::json!("older-rqan")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 460.0), 1.0);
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
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // 60 px downward hits old max (40 px left at 460 px), then shortening by 100 px should
    // re-replay from the queued prompt anchor and land 80 px above the new bottom (not 100 px).
    rt.wheel_event(rune::WheelEvent::new(0.0, -60.0).at(wx, wy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    rt.set_viewport((844.0, 360.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    let distance_from_bottom = final_max - final_offset;
    assert!(
        (distance_from_bottom - 80.0).abs() <= 3.0,
        "queued-prompt replay after shortening viewport must land 80 px above new bottom (not 100 px), got {distance_from_bottom} (offset={final_offset}, max={final_max})"
    );
    rt.update(|s, _| suspend(s));
    assert!(
        matches!(
            &rt.state.reader.as_ref().unwrap().bookmark,
            Bookmark::Message { id, .. } if id == "rqan-queued"
        ),
        "switching away after queued-prompt replay must keep queued prompt bookmark, got {:?}",
        rt.state.reader.as_ref().unwrap().bookmark
    );
}

#[test]
fn inbox_removal_on_replay_delivery_frame_replays_against_updated_layout() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rq2-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let queued_a = codenomad_client::inbox::QueuedPrompt {
        id: "rq2-a".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..18)
            .map(|i| format!("Queued prompt A line {i:02} above anchor B"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(1),
        editable: true,
    };
    let queued_b = codenomad_client::inbox::QueuedPrompt {
        id: "rq2-b".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..32)
            .map(|i| format!("Queued prompt B line {i:02} holding saved reading anchor"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(2),
        editable: true,
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full20", 0..20);
    s.transcript_display
        .queue
        .fixture_set(None, vec![queued_a, queued_b]);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 460.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let (_, _, old_max) = rt.state.transcript_display.reading().scroll_snapshot();
    assert!(old_max > 300.0);
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_y("history", old_max - 100.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, _| suspend(s));
    let saved_offset = match &rt.state.reader.as_ref().unwrap().bookmark {
        Bookmark::Message { id, offset } if id == "rq2-b" => *offset,
        other => panic!("expected queued prompt B bookmark before resume, got {other:?}"),
    };

    rt.set_viewport((320.0, 460.0), 1.0);
    for _ in 0..5 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| resume(s, tx));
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
                    rows: make_rows("Trim10_20", 10..20),
                    older: Some(serde_json::json!("older-rq2")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 460.0), 1.0);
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
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Frame A: 40 px downward wheel arms ReplayDeltas from queued prompt B (100 px above bottom).
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(wx, wy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Before Frame B: remove tall queued prompt A above B without changing viewport size.
    lane.events
        .try_send((
            g,
            0,
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed("rq2-a".into())),
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.transcript_display.queue.items().len(),
        1,
        "queued prompt A must be removed"
    );
    let (_, final_offset, final_max) = rt.state.transcript_display.reading().scroll_snapshot();
    let distance_from_bottom = final_max - final_offset;
    assert!(
        (distance_from_bottom - 60.0).abs() <= 3.0,
        "removing queued prompt A on replay frame must replay 40 px down from B (60 px above bottom), got {distance_from_bottom} (offset={final_offset}, max={final_max})"
    );
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let row_b = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rq2-b"))
        .expect("queued prompt B must remain visible at saved_offset - 40");
    let rel_y = row_b.rect[1] - hist[1];
    assert!(
        (rel_y - (saved_offset - 40.0)).abs() <= 3.0,
        "queued prompt B must land at saved_offset - 40 ({}), got {rel_y}",
        saved_offset - 40.0
    );
}

#[test]
fn removing_anchored_queued_prompt_replays_accepted_wheel_from_surviving_neighbor() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rqvan-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let queued_a = codenomad_client::inbox::QueuedPrompt {
        id: "rqvan-a".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..18)
            .map(|i| format!("Queued prompt A line {i:02} at the reading line"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(1),
        editable: true,
    };
    let queued_b = codenomad_client::inbox::QueuedPrompt {
        id: "rqvan-b".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..36)
            .map(|i| format!("Queued prompt B line {i:02} long surviving neighbor below A"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(2),
        editable: true,
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full20", 0..20);
    s.transcript_display
        .queue
        .fixture_set(None, vec![queued_a, queued_b]);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 460.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rqvan-a", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, _| suspend(s));
    assert!(
        matches!(
            &rt.state.reader.as_ref().unwrap().bookmark,
            Bookmark::Message { id, .. } if id == "rqvan-a"
        ),
        "expected queued prompt A bookmark before resume, got {:?}",
        rt.state.reader.as_ref().unwrap().bookmark
    );

    rt.set_viewport((320.0, 460.0), 1.0);
    for _ in 0..5 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| resume(s, tx));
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
                    rows: make_rows("Trim10_20", 10..20),
                    older: Some(serde_json::json!("older-rqvan")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 460.0), 1.0);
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
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Frame A: wheel down 40 px to arm replay from queued prompt A.
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(wx, wy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Before Frame B: remove anchored queued prompt A remotely.
    lane.events
        .try_send((
            g,
            0,
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed(
                "rqvan-a".into(),
            )),
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.state.transcript_display.queue.items().len(), 1);
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let row_b = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rqvan-b"))
        .expect("surviving neighbor queued prompt B must be visible");
    let rel_y = row_b.rect[1] - hist[1];
    assert!(
        (rel_y - (-40.0)).abs() <= 3.0,
        "removing anchored queued prompt A must replay accepted 40 px downward wheel onto surviving neighbor B (-40 px), got {rel_y}"
    );
}

#[test]
fn appending_queued_prompt_on_replay_frame_replays_full_downward_wheel_past_old_bottom() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rqapp-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let queued_a = codenomad_client::inbox::QueuedPrompt {
        id: "rqapp-a".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..32)
            .map(|i| format!("Queued prompt A line {i:02} holding saved anchor"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(1),
        editable: true,
    };
    let queued_b = codenomad_client::inbox::QueuedPrompt {
        id: "rqapp-b".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..24)
            .map(|i| format!("Queued prompt B line {i:02} appended on replay frame"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(2),
        editable: true,
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full25", 0..25);
    s.transcript_display.queue.fixture_set(None, vec![queued_a]);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 460.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let (_, _, old_max) = rt.state.transcript_display.reading().scroll_snapshot();
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_y("history", old_max - 40.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, _| suspend(s));
    let saved_offset = match &rt.state.reader.as_ref().unwrap().bookmark {
        Bookmark::Message { id, offset } if id == "rqapp-a" => *offset,
        other => panic!("expected queued prompt A bookmark before resume, got {other:?}"),
    };

    rt.set_viewport((320.0, 460.0), 1.0);
    for _ in 0..5 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| resume(s, tx));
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
                    rows: make_rows("Trim15_25", 15..25),
                    older: Some(serde_json::json!("older-rqapp")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 460.0), 1.0);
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
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Frame A: wheel down 100 px (exceeds the 40 px remaining above old bottom).
    rt.wheel_event(rune::WheelEvent::new(0.0, -100.0).at(wx, wy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Before Frame B: append tall queued prompt B below A so all 100 px fit.
    lane.events
        .try_send((
            g,
            0,
            Event::InboxDelta(codenomad_client::inbox::InboxDelta::Upsert(queued_b)),
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.state.transcript_display.queue.items().len(), 2);
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let row_a = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rqapp-a"))
        .expect("queued prompt A must remain visible at saved_offset - 100");
    let rel_y = row_a.rect[1] - hist[1];
    assert!(
        (rel_y - (saved_offset - 100.0)).abs() <= 3.0,
        "appending queued prompt B on replay frame must replay full 100 px (saved_offset - 100 = {}), got {rel_y}",
        saved_offset - 100.0
    );
}

#[test]
fn local_queue_removal_settling_on_replay_frame_retargets_accepted_wheel_to_neighbor() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rqloc-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!("{prefix} {i:02} line one\nline two\nline three"),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let queued_a = codenomad_client::inbox::QueuedPrompt {
        id: "rqloc-a".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..18)
            .map(|i| format!("Queued prompt A line {i:02} canceled locally"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(1),
        editable: true,
    };
    let queued_b = codenomad_client::inbox::QueuedPrompt {
        id: "rqloc-b".into(),
        delivery: codenomad_client::prompt::Delivery::Queue,
        text: (0..36)
            .map(|i| format!("Queued prompt B line {i:02} surviving neighbor below A"))
            .collect::<Vec<_>>()
            .join("\n"),
        parts: vec![],
        created: Some(2),
        editable: true,
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full20", 0..20);
    s.transcript_display
        .queue
        .fixture_set(None, vec![queued_a, queued_b]);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 460.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rqloc-a", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, _| suspend(s));
    assert!(
        matches!(
            &rt.state.reader.as_ref().unwrap().bookmark,
            Bookmark::Message { id, .. } if id == "rqloc-a"
        ),
        "expected queued prompt A bookmark before resume, got {:?}",
        rt.state.reader.as_ref().unwrap().bookmark
    );

    rt.set_viewport((320.0, 460.0), 1.0);
    for _ in 0..5 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| resume(s, tx));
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
                    rows: make_rows("Trim10_20", 10..20),
                    older: Some(serde_json::json!("older-rqloc")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((844.0, 460.0), 1.0);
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
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Frame A: wheel down 40 px to arm replay from queued prompt A.
    rt.wheel_event(rune::WheelEvent::new(0.0, -40.0).at(wx, wy));
    rt.frame(0.016);
    assert!(
        rt.state
            .transcript_display
            .reading()
            .has_pending_restore_probe()
    );

    // Before Frame B: settle local cancellation of A via chat::queue::poll (before any inbox delta).
    rt.state
        .transcript_display
        .queue
        .fixture_settle_remove("rqloc-a".into());
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.state.transcript_display.queue.items().len(), 1);
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let row_b = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("rqloc-b"))
        .expect("surviving neighbor queued prompt B must be visible");
    let rel_y = row_b.rect[1] - hist[1];
    assert!(
        (rel_y - (-40.0)).abs() <= 3.0,
        "local queue removal settling on replay frame must replay accepted 40 px downward wheel onto B (-40 px), got {rel_y}"
    );
}
