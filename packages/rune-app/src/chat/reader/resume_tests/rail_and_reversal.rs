use super::super::*;
use crate::{Phase, State, init};
use codenomad_client::recovery::demand::Target;
use rune::{Env, Runtime};

#[test]
fn rail_threshold_dpr2_growth_without_height_change_unblocks_pending_scroll() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("dpr2-{i:02}"),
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
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Base", 0..32);
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    // Start just below the 420 px rail threshold at DPR 2 (839 physical px -> 419.5 logical px).
    let mut rt = Runtime::new(s, crate::view, (419.5, 480.0), Env::new(false, 2.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_none(),
        "rail must stay hidden at 419.5 px"
    );
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("dpr2-18", 0.0);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let hist = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        rt.elements()
            .into_iter()
            .filter_map(|e| {
                let k = e.key?;
                k.starts_with("dpr2-").then_some((k, e.rect))
            })
            .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
            .map(|(k, _)| k)
    };
    assert_eq!(top_key(&rt).as_deref(), Some("dpr2-18"));

    // Suspend and resume while growing width 419.5 -> 420.0 px at DPR 2 with NO height change
    // (0.5 pt delta stays at Rune's on_layout MOVED deadband).
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g = rt.state.reader.as_ref().unwrap().generation;
    rt.set_viewport((420.0, 480.0), 2.0);
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows,
                    older: None,
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_some(),
        "419.5 -> 420.0 px growth at DPR 2 without height change must mount the timeline rail"
    );
    assert!(
        !rt.state.reader.as_ref().unwrap().has_pending_scroll(),
        "pending_scroll must not stay stuck blocked by rail_layout_pending after 419.5 -> 420.0 px growth"
    );
    assert!(
        !crate::timeline::rail_layout_pending(
            &rt.state,
            rt.state.tool_diff_preferences.history_width()
        ),
        "rail_layout_pending must settle once the rail mounts at 420.0 px"
    );
    assert_eq!(
        top_key(&rt).as_deref(),
        Some("dpr2-18"),
        "resumed bookmark must restore cleanly after 419.5 -> 420.0 px growth"
    );

    // Shrinking back 420.0 -> 419.5 px at DPR 2 with NO height change (and NO suspend)
    // must unmount the rail, and growing back 419.5 -> 420.0 px with NO height change and
    // NO suspend must remount it via the threshold probe.
    rt.set_viewport((419.5, 480.0), 2.0);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_none(),
        "420.0 -> 419.5 px shrink at DPR 2 without height change must unmount the timeline rail"
    );
    rt.set_viewport((420.0, 480.0), 2.0);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_some(),
        "419.5 -> 420.0 px growth at DPR 2 without height change or suspend must remount the timeline rail"
    );
}

#[test]
fn consumption_frame_off_page_wheel_with_mounted_rail_at_844px() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rail844-{i:02}"),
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
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full40", 0..40);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 390.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..25 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_some(),
        "precondition: timeline rail must be mounted at 844 px"
    );
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rail844-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let hist = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        rt.elements()
            .into_iter()
            .filter_map(|e| {
                let k = e.key?;
                k.starts_with("rail844-").then_some((k, e.rect))
            })
            .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
            .map(|(k, _)| k)
    };
    assert_eq!(top_key(&rt).as_deref(), Some("rail844-20"));

    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g_trim = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_some(),
        "rail must stay mounted after tab resume at 844 px"
    );
    lane.events
        .try_send((
            g_trim,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim16_26", 16..26),
                    older: Some(serde_json::json!("older-844")),
                    newer: Some(serde_json::json!("newer-844")),
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.frame(0.02);
    assert!(
        rt.state.reader.as_ref().unwrap().has_deferred_sync(),
        "trimmed ReaderSync must defer on first poll at 844 px"
    );
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let dest = top_key(&rt).expect("visible row after consumption-frame wheel at 844 px");
    let dest_idx: usize = dest.strip_prefix("rail844-").unwrap().parse().unwrap();
    assert!(
        dest_idx < 16,
        "consumption-frame wheel with mounted rail at 844 px must roll back trimmed [16..26] and reach < rail844-16: got {dest}"
    );
    let g_retry = rt.state.reader.as_ref().unwrap().generation;
    assert!(
        g_retry > g_trim && rt.state.reader.as_ref().unwrap().blocks_send(),
        "off-page wheel at 844 px must bump generation and re-request around {dest}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(dest.clone())),
        "reader must request Target::Around({dest})"
    );
    lane.events
        .try_send((
            g_retry,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("AroundDest844", 0..24),
                    older: None,
                    newer: Some(serde_json::json!("newer-844-2")),
                    running: false,
                    user_file_references: false,
                },
                version: 2,
            },
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        !rt.state.reader.as_ref().unwrap().resume_pending
            && rt.state.messages[0].body.starts_with("AroundDest844"),
        "re-requested page around {dest} must install cleanly at 844 px"
    );
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(dest.as_str()),
        "re-requested page must remain anchored on {dest}"
    );
}

#[test]
fn deferred_direction_reversal_gesture_still_triggers_rollback() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("rev-{i:02}"),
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
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full36", 0..36);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("rev-20", 0.0);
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
    // Older-side-only trim (newer: None) while rail mount defers renderer_ready.
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim16_36", 16..36),
                    older: Some(serde_json::json!("older-rev")),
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
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Single vertical gesture: non-trimmed downward delta first, then upward reversal past rev-16.
    rt.wheel_event(
        rune::WheelEvent::new(0.0, -80.0)
            .at(wx, wy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Began),
    );
    rt.wheel_event(
        rune::WheelEvent::new(0.0, 640.0)
            .at(wx, wy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Moved),
    );
    rt.wheel_event(
        rune::WheelEvent::new(0.0, 0.0)
            .at(wx, wy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Ended),
    );
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let dest = rt
        .elements()
        .into_iter()
        .filter_map(|e| {
            let k = e.key?;
            k.starts_with("rev-").then_some((k, e.rect))
        })
        .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
        .map(|(k, _)| k)
        .expect("visible row after direction-reversal gesture");
    let dest_idx: usize = dest.strip_prefix("rev-").unwrap().parse().unwrap();
    assert!(
        dest_idx < 16,
        "direction reversal in one vertical gesture must keep ownership and roll back < rev-16: got {dest}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(dest)),
        "direction-reversal rollback must re-request Target::Around(dest)"
    );
}

#[test]
fn widening_mounted_rail_does_not_stall_renderer_ready_or_drop_sync_undo() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("widen-{i:02}"),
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
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full40", 0..40);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (800.0, 390.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_some(),
        "rail must be mounted at 800 px"
    );
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("widen-20", 0.0);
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
                    rows: make_rows("Trim16_26", 16..26),
                    older: Some(serde_json::json!("older-widen")),
                    newer: Some(serde_json::json!("newer-widen")),
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    // Widen by > 40 px/frame across 6 consecutive frames while the rail is already mounted;
    // rail_layout_pending must stay false so renderer_ready settles immediately on consumption.
    rt.set_viewport((860.0, 390.0), 1.0);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.set_viewport((920.0, 390.0), 1.0);
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    for step in 0..6 {
        rt.set_viewport((980.0 + step as f32 * 60.0, 390.0), 1.0);
        rt.frame(0.02);
        let hw = rt.state.tool_diff_preferences.history_width();
        assert!(
            !crate::timeline::rail_layout_pending(&rt.state, hw),
            "widening an already-mounted rail must not report rail_layout_pending (step {step}, hw={hw})"
        );
    }
    for _ in 0..24 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let dest = rt
        .elements()
        .into_iter()
        .filter_map(|e| {
            let k = e.key?;
            k.starts_with("widen-").then_some((k, e.rect))
        })
        .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
        .map(|(k, _)| k)
        .expect("visible row after widening mounted rail + upward wheel");
    let dest_idx: usize = dest.strip_prefix("widen-").unwrap().parse().unwrap();
    assert!(
        dest_idx < 16,
        "widening mounted rail must keep SyncUndo working and reach < widen-16: got {dest}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(dest)),
        "rollback while widening mounted rail must re-request Target::Around(dest)"
    );
}

#[test]
fn cross_frame_direction_reversal_at_844px_keeps_rollback() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("xrev-{i:02}"),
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
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows("Full36", 0..36);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 390.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    assert!(
        rt.presented("timeline").is_some(),
        "rail must be mounted at 844 px"
    );
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("xrev-20", 0.0);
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
                    rows: make_rows("Trim16_36", 16..36),
                    older: Some(serde_json::json!("older-xrev")),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.frame(0.016);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Send non-trimmed downward Began(-80) on the consumption frame and render it first.
    rt.wheel_event(
        rune::WheelEvent::new(0.0, -80.0)
            .at(wx, wy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Began),
    );
    rt.frame(0.016);
    assert!(
        rt.state.reader.as_ref().unwrap().has_sync_undo(),
        "SyncUndo must survive across rendered frames of an active phased vertical gesture"
    );
    // A horizontal-only sample (dx=10, dy=0) on its own frame must keep handler ownership.
    rt.wheel_event(
        rune::WheelEvent::new(10.0, 0.0)
            .at(wx, wy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert!(
        rt.state.reader.as_ref().unwrap().has_sync_undo(),
        "horizontal-only sample inside claimed vertical gesture must keep SyncUndo armed"
    );
    // Now reverse upward with a nonzero Ended(0, 640) delta in the SAME gesture.
    rt.wheel_event(
        rune::WheelEvent::new(0.0, 640.0)
            .at(wx, wy)
            .phase(rune_theme_codenomad::timeline::GesturePhase::Ended),
    );
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let dest = rt
        .elements()
        .into_iter()
        .filter_map(|e| {
            let k = e.key?;
            k.starts_with("xrev-").then_some((k, e.rect))
        })
        .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
        .map(|(k, _)| k)
        .expect("visible row after cross-frame direction reversal");
    let dest_idx: usize = dest.strip_prefix("xrev-").unwrap().parse().unwrap();
    assert!(
        dest_idx < 16,
        "cross-frame reversal in one gesture must still roll back < xrev-16: got {dest}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(dest)),
        "cross-frame reversal rollback must re-request Target::Around(dest)"
    );
}
