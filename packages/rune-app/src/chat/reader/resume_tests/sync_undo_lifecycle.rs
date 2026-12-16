use super::super::*;
use crate::{Phase, init};
use codenomad_client::recovery::demand::Target;
use rune::{Env, Runtime};
use std::sync::atomic::Ordering::SeqCst;

#[test]
fn live_text_delta_after_trimmed_reader_sync_clears_sync_undo() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("delta-{i:02}"),
                    role: "assistant".into(),
                    completed: i != 20,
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
    s.phase = Phase::Streaming;
    s.messages = make_rows("Full", 0..40);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("delta-20", 0.0);
    });
    for _ in 0..25 {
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
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Send trimmed ReaderSync [16..26] (which records sync_undo), then a live Text delta
    // on delta-20 in the same consumption frame before the wheel handler runs.
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim", 16..26),
                    older: Some(serde_json::json!("older-delta")),
                    newer: Some(serde_json::json!("newer-delta")),
                    running: true,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    lane.events
        .try_send((
            g,
            0,
            Event::Text(
                "delta-20".into(),
                crate::content::TextEvent::Start { ordinal: Some(0) },
            ),
        ))
        .unwrap();
    lane.events
        .try_send((
            g,
            0,
            Event::Text(
                "delta-20".into(),
                crate::content::TextEvent::Delta {
                    ordinal: Some(0),
                    text: "STREAMED_TOKEN".into(),
                },
            ),
        ))
        .unwrap();
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let row20 = rt
        .state
        .messages
        .iter()
        .find(|r| r.id == "delta-20")
        .expect("delta-20 must stay mounted in trimmed window");
    let has_token = row20
        .parts
        .iter()
        .any(|p| matches!(p, crate::content::Part::Text(t) if t.text.contains("STREAMED_TOKEN")));
    assert!(
        has_token,
        "live Text delta after trimmed ReaderSync must clear sync_undo and never be dropped by wheel rollback: parts={:?}",
        row20.parts
    );
}

#[test]
fn manual_probe_wait_survives_same_frame_follow_up_poll() {
    let (mut reader, _lane) = Reader::open();
    reader.awaiting_manual_probe = ManualProbeWait::Armed;
    assert!(reader.take_manual_probe_wait(1.0, 5, 1, false));
    assert!(
        reader.take_manual_probe_wait(1.0, 5, 1, false),
        "same-frame follow-up poll at identical clock and scroll_seq must keep waiting"
    );
    assert!(
        !reader.take_manual_probe_wait(1.0, 6, 1, false),
        "advancing scroll_seq releases the wait immediately"
    );
    assert!(
        !reader.awaiting_manual_probe(),
        "released wait resets to Idle"
    );
    // Once released to Idle while layout still defers renderer_ready, a new wheel can re-arm.
    assert!(
        reader.take_manual_probe_wait(1.0, 6, 2, true),
        "a subsequent wheel after release must re-arm the wait"
    );
    assert!(!reader.take_manual_probe_wait(1.016, 7, 2, false));

    reader.awaiting_manual_probe = ManualProbeWait::Armed;
    assert!(reader.take_manual_probe_wait(2.0, 10, 3, false));
    assert!(
        !reader.take_manual_probe_wait(2.016, 10, 3, false),
        "next-frame clock releases the wait even when scroll_seq did not change"
    );

    // Post-reconcile wheel while pending_scroll is still deferred starts from Idle.
    reader.awaiting_manual_probe = ManualProbeWait::Idle;
    assert!(
        reader.take_manual_probe_wait(3.0, 12, 4, true),
        "pending manual scroll commit from Idle must defer renderer_ready in the same frame"
    );
    assert!(
        reader.take_manual_probe_wait(3.0, 12, 4, true),
        "repeated same-frame follow-up poll must keep waiting"
    );
    assert!(
        !reader.take_manual_probe_wait(3.016, 12, 4, true),
        "wait must stay bounded to one frame even if on_scroll_offset never arrives"
    );
    assert!(
        !reader.awaiting_manual_probe(),
        "settled wait no longer reports awaiting_manual_probe"
    );
    assert!(
        !reader.take_manual_probe_wait(3.032, 12, 4, true),
        "same manual_seq must not re-arm across subsequent frames"
    );
    // A newer wheel while layout still defers renderer_ready arms a fresh bounded wait.
    assert!(
        reader.take_manual_probe_wait(3.032, 12, 5, true),
        "a new wheel after a settled wait must re-arm for the new manual_seq"
    );
    assert!(!reader.take_manual_probe_wait(3.048, 12, 5, true));

    // Full reconcile_bookmark (including Latest fallback when bookmark vanished from page)
    // keeps resume_manual_seq so a post-reconcile wheel while pending_scroll is deferred
    // still arms take_manual_probe_wait.
    let mut s = crate::init();
    let (mut reader, _lane) = Reader::open();
    reader.resume_watching(
        Bookmark::Message {
            id: "missing-row".into(),
            offset: 0.0,
        },
        s.transcript_display.reading(),
    );
    let page = crate::history::Page {
        rows: vec![],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    s.reader = Some(reader);
    assert!(!reconcile_bookmark(&mut s, &page));
    assert_eq!(s.reader.as_ref().unwrap().bookmark, Bookmark::Latest);
    s.reader.as_mut().unwrap().install(false);
    assert!(s.reader.as_ref().unwrap().has_pending_scroll());
    // Wheel arrives after Latest-fallback reconcile_bookmark before renderer_ready runs.
    s.transcript_display.reading().note_pending_manual_scroll();
    let scroll_seq = s.transcript_display.reading().scroll_seq();
    let manual_seq = s.transcript_display.reading().manual_scroll_seq();
    let pending = s.transcript_display.reading().pending_scroll_commit()
        && s.reader
            .as_ref()
            .unwrap()
            .user_scrolled_while_resuming(s.transcript_display.reading());
    assert!(pending);
    assert!(
        s.reader
            .as_mut()
            .unwrap()
            .take_manual_probe_wait(4.0, scroll_seq, manual_seq, pending)
    );
    assert!(
        !s.reader
            .as_mut()
            .unwrap()
            .take_manual_probe_wait(4.016, scroll_seq, manual_seq, pending)
    );
}

#[test]
fn deferred_sync_and_sync_undo_survive_same_frame_follow_up_poll() {
    let mut s = crate::init();
    let (mut reader, lane) = Reader::open();
    reader.resume(Bookmark::Latest);
    let generation = reader.generation;
    let conn = reader.connection.load(SeqCst);
    let msg = |id: &str| {
        crate::Message {
            usage: None,
            id: id.into(),
            role: "assistant".into(),
            completed: true,
            body: id.into(),
            parts: vec![],
        }
        .into()
    };
    let page = crate::history::Page {
        rows: vec![msg("m-1")],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    lane.events
        .try_send((
            generation,
            conn,
            Event::ReaderSync {
                page: page.clone(),
                version: 1,
            },
        ))
        .unwrap();
    let reading = s.transcript_display.reading();
    // Initial poll defers ReaderSync on frame clock 1.0.
    assert!(
        reader
            .take_next(true, reading, [0.0; 4], false, Some(1.0))
            .is_none()
    );
    assert!(reader.has_deferred_sync());
    // Same-frame follow-up poll at clock 1.0 with unchanged scroll_seq must NOT consume or age
    // even when `reading` is already fresh.
    assert!(
        reader
            .take_next(true, reading, [0.0; 4], false, Some(1.0))
            .is_none()
    );
    assert_eq!(reader.deferred_sync.as_ref().unwrap().stage, 0);
    // Next frame at clock 1.016 releases the deferred ReaderSync.
    assert!(matches!(
        reader.take_next(true, reading, [0.0; 4], false, Some(1.016)),
        Some(Event::ReaderSync { .. })
    ));
    assert!(!reader.has_deferred_sync());

    // SyncUndo saved on frame clock 1.0 must survive a same-frame follow-up poll at 1.0
    // and only age once per distinct frame clock.
    reader.last_taken = Some((generation, conn));
    reader.save_sync_undo(
        page.clone(),
        1,
        vec![msg("m-0")],
        false,
        false,
        true,
        false,
        None,
        (0, 0.0, 0.0),
        Some(1.0),
    );
    s.messages = vec![msg("m-0"), msg("m-1")];
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.frame(0.02);
    let s = &mut rt.state;
    assert!(s.transcript_display.reading().scroll_seq() > 0);
    s.reader = Some(reader);
    s.transcript_display
        .reading_mut()
        .arm_frame_restore_for(&Bookmark::Latest, false, false);
    assert!(s.transcript_display.reading().has_pending_restore_probe());
    expire_sync_undo(s, 1.0);
    assert_eq!(
        s.reader.as_ref().unwrap().sync_undo.as_ref().unwrap().age,
        0,
        "same-frame follow-up poll must not age or clear SyncUndo"
    );
    expire_sync_undo(s, 1.016);
    assert_eq!(
        s.reader.as_ref().unwrap().sync_undo.as_ref().unwrap().age,
        1,
        "first distinct frame ages SyncUndo from 0 to 1 while probe is pending"
    );
    expire_sync_undo(s, 1.016);
    assert_eq!(
        s.reader.as_ref().unwrap().sync_undo.as_ref().unwrap().age,
        1,
        "follow-up poll on frame 2 must not expire SyncUndo before frame 2 probes run"
    );
    expire_sync_undo(s, 1.032);
    assert!(
        s.reader.as_ref().unwrap().sync_undo.is_none(),
        "third distinct frame expires SyncUndo"
    );

    // Without a pending restore probe, SyncUndo still survives the same frame clock and clears
    // on the next distinct frame (or immediately when saved without a clock).
    s.transcript_display.reading_mut().reset_to_latest(1);
    assert!(!s.transcript_display.reading().has_pending_restore_probe());
    s.reader.as_mut().unwrap().last_taken = Some((generation, conn));
    s.reader.as_mut().unwrap().save_sync_undo(
        page.clone(),
        2,
        vec![msg("m-0")],
        false,
        false,
        true,
        false,
        None,
        (0, 0.0, 0.0),
        Some(2.0),
    );
    expire_sync_undo(s, 2.0);
    assert!(
        s.reader.as_ref().unwrap().sync_undo.is_some(),
        "same-frame poll keeps SyncUndo even without a pending restore probe"
    );
    expire_sync_undo(s, 2.016);
    assert!(
        s.reader.as_ref().unwrap().sync_undo.is_none(),
        "next distinct frame clears SyncUndo when no restore probe is pending"
    );
    s.reader.as_mut().unwrap().last_taken = Some((generation, conn));
    s.reader.as_mut().unwrap().save_sync_undo(
        page,
        3,
        vec![msg("m-0")],
        false,
        false,
        true,
        false,
        None,
        (0, 0.0, 0.0),
        None,
    );
    expire_sync_undo(s, 3.0);
    assert!(
        s.reader.as_ref().unwrap().sync_undo.is_none(),
        "SyncUndo saved without a frame clock clears on the first frame without a probe"
    );
}

#[test]
fn sync_undo_survives_deferred_renderer_ready_until_probe_settles() {
    let msg = |id: &str| -> crate::history::Row {
        crate::Message {
            usage: None,
            id: id.into(),
            role: "assistant".into(),
            completed: true,
            body: format!("Row {id}"),
            parts: vec![],
        }
        .into()
    };
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = vec![msg("m-0"), msg("m-1")];
    let (mut reader, _lane) = Reader::open();
    let generation = reader.generation;
    let conn = reader.connection.load(SeqCst);
    let page = crate::history::Page {
        rows: vec![msg("m-1")],
        older: Some(serde_json::json!("older")),
        newer: None,
        running: false,
        user_file_references: false,
    };
    reader.last_taken = Some((generation, conn));
    reader.save_sync_undo(
        page,
        1,
        vec![msg("m-0"), msg("m-1")],
        false,
        false,
        true,
        false,
        None,
        (0, 0.0, 0.0),
        Some(1.0),
    );
    reader.pending_scroll = true;
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (844.0, 390.0), Env::new(false, 1.0));
    rt.frame(0.02);
    let s = &mut rt.state;
    assert!(!s.transcript_display.reading().has_pending_restore_probe());

    // While renderer_ready is legitimately deferred (pending_scroll == true), distinct frames
    // must keep SyncUndo alive indefinitely (even past 4 frames) until renderer_ready runs.
    for step in 1..=6 {
        let clock = 1.0 + f64::from(step) * 0.016;
        expire_sync_undo(s, clock);
        assert!(
            s.reader.as_ref().unwrap().sync_undo.is_some(),
            "deferred frame {step} while pending_scroll is true must keep SyncUndo"
        );
    }

    // Once renderer_ready consumes pending_scroll and arms frame_restore, SyncUndo ages once
    // across the probe frame and clears on the following frame.
    s.reader.as_mut().unwrap().pending_scroll = false;
    s.transcript_display
        .reading_mut()
        .arm_frame_restore_for(&Bookmark::Latest, false, false);
    expire_sync_undo(s, 1.096);
    assert_eq!(
        s.reader.as_ref().unwrap().sync_undo.as_ref().unwrap().age,
        0,
        "same-frame poll after renderer_ready must not age SyncUndo"
    );
    expire_sync_undo(s, 1.112);
    assert_eq!(
        s.reader.as_ref().unwrap().sync_undo.as_ref().unwrap().age,
        1,
        "probe frame must keep SyncUndo alive at age 1"
    );
    expire_sync_undo(s, 1.128);
    assert!(
        s.reader.as_ref().unwrap().sync_undo.is_none(),
        "frame after probe must clear SyncUndo"
    );

    // Exercise the deferred pending_scroll fallback AFTER the trimmed page has already laid out
    // with zero overflow (cur.max == 0.0) while rail_layout_pending still defers renderer_ready.
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("defer-{i:02}"),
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
    let run_deferred_trimmed_wheel = |deltas: &[f32]| -> (usize, Option<Target>) {
        let mut s2 = init();
        s2.phase = Phase::Ready;
        s2.messages = make_rows("Full40", 0..40);
        let (reader2, lane2) = Reader::open();
        s2.reader = Some(reader2);
        let mut rt2 = Runtime::new(s2, crate::view, (320.0, 420.0), Env::new(false, 1.0));
        rt2.poll = Some(crate::poll);
        for _ in 0..20 {
            rt2.frame(0.02);
        }
        rt2.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("defer-20", 0.0);
        });
        for _ in 0..20 {
            rt2.frame(0.02);
        }
        rt2.update(|s, tx| {
            suspend(s);
            resume(s, tx);
        });
        let g2 = rt2.state.reader.as_ref().unwrap().generation;
        for _ in 0..10 {
            rt2.frame(0.02);
        }
        let saved_seq = rt2.state.transcript_display.reading().scroll_seq();
        // Resize 320 -> 844 px on the same frame ReaderSync is first deferred so that on the
        // next frame poll installs trimmed [18..22] (4 short rows, zero overflow at 844x390)
        // while wait_rail_layout keeps pending_scroll == true and Rune renders [18..22].
        lane2
            .events
            .try_send((
                g2,
                0,
                Event::ReaderSync {
                    page: crate::history::Page {
                        rows: make_rows("Trim20", 20..21),
                        older: Some(serde_json::json!("older-defer")),
                        newer: Some(serde_json::json!("newer-defer")),
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
        rt2.set_viewport((844.0, 390.0), 1.0);
        rt2.frame(0.02);
        assert!(rt2.state.reader.as_ref().unwrap().has_deferred_sync());
        // Next frame consumes ReaderSync, installs [20..21], defers renderer_ready on rail
        // layout, and lays out the trimmed page (cur.seq > saved_seq, cur.max == 0.0).
        rt2.frame(super::SYNC_DELIVERY_FRAME);
        assert!(
            rt2.state.reader.as_ref().unwrap().has_pending_scroll(),
            "rail layout must still defer renderer_ready after trimmed page installs"
        );
        assert!(
            rt2.state.reader.as_ref().unwrap().has_sync_undo(),
            "SyncUndo must remain armed while renderer_ready is deferred"
        );
        let (cur_seq, _cur_off, cur_max) = rt2.state.transcript_display.reading().scroll_snapshot();
        assert!(
            cur_seq > saved_seq,
            "trimmed page must have laid out before wheeling (cur_seq={cur_seq}, saved_seq={saved_seq})"
        );
        assert!(
            cur_max <= 0.5,
            "trimmed 1-row page at 844x390 must have no overflow (cur_max={cur_max})"
        );
        let h_rect = rt2
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
        for &dy in deltas {
            rt2.wheel_event(rune::WheelEvent::new(0.0, dy).at(wx, wy));
        }
        rt2.frame(super::SYNC_DELIVERY_FRAME);
        for _ in 0..30 {
            rt2.frame(0.02);
        }
        let hist = rt2
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        let dest = rt2
            .elements()
            .into_iter()
            .filter_map(|e| {
                let k = e.key?;
                k.starts_with("defer-").then_some((k, e.rect))
            })
            .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
            .map(|(k, _)| k)
            .expect("visible row after deferred trimmed-layout wheel");
        let dest_idx: usize = dest.strip_prefix("defer-").unwrap().parse().unwrap();
        (dest_idx, lane2.demand.current().target)
    };

    let (single_idx, single_target) = run_deferred_trimmed_wheel(&[240.0]);
    let (double_idx, double_target) = run_deferred_trimmed_wheel(&[240.0, 240.0]);
    let (top_idx, _) = run_deferred_trimmed_wheel(&[10_000.0]);
    let (rebound_idx, rebound_target) = run_deferred_trimmed_wheel(&[10_000.0, -240.0]);
    // Also verify queuing the rebound delta on the probe-delivery frame (after the first
    // frame restores the cached anchor and queues wheel_restore_probe).
    let (probe_rebound_idx, probe_rebound_target) = {
        let mut s3 = init();
        s3.phase = Phase::Ready;
        s3.messages = make_rows("Full40", 0..40);
        let (reader3, lane3) = Reader::open();
        s3.reader = Some(reader3);
        let mut rt3 = Runtime::new(s3, crate::view, (320.0, 420.0), Env::new(false, 1.0));
        rt3.poll = Some(crate::poll);
        for _ in 0..20 {
            rt3.frame(0.02);
        }
        rt3.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("defer-20", 0.0);
        });
        for _ in 0..20 {
            rt3.frame(0.02);
        }
        rt3.update(|s, tx| {
            suspend(s);
            resume(s, tx);
        });
        let g3 = rt3.state.reader.as_ref().unwrap().generation;
        for _ in 0..10 {
            rt3.frame(0.02);
        }
        lane3
            .events
            .try_send((
                g3,
                0,
                Event::ReaderSync {
                    page: crate::history::Page {
                        rows: make_rows("Trim20", 20..21),
                        older: Some(serde_json::json!("older-defer")),
                        newer: Some(serde_json::json!("newer-defer")),
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
        rt3.set_viewport((844.0, 390.0), 1.0);
        rt3.frame(0.02);
        rt3.frame(0.02);
        let h_rect = rt3
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
        rt3.wheel_event(rune::WheelEvent::new(0.0, 10_000.0).at(wx, wy));
        // Render one frame to restore cached anchor and queue wheel_restore_probe.
        rt3.frame(0.016);
        // Queue rebound delta on the probe-delivery frame.
        rt3.wheel_event(rune::WheelEvent::new(0.0, -240.0).at(wx, wy));
        rt3.frame(super::SYNC_DELIVERY_FRAME);
        for _ in 0..30 {
            rt3.frame(0.02);
        }
        let hist = rt3
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        let dest = rt3
            .elements()
            .into_iter()
            .filter_map(|e| {
                let k = e.key?;
                k.starts_with("defer-").then_some((k, e.rect))
            })
            .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
            .map(|(k, _)| k)
            .expect("visible row after probe-frame rebound");
        let dest_idx: usize = dest.strip_prefix("defer-").unwrap().parse().unwrap();
        (dest_idx, lane3.demand.current().target)
    };
    assert!(
        single_idx < 20 && single_idx > 0,
        "single upward wheel after zero-overflow trimmed layout must roll back in pre-sync bookmark coordinates: got defer-{single_idx:02}"
    );
    assert!(
        double_idx < single_idx && double_idx > 0,
        "two same-frame upward wheels must both accumulate from pre-sync bookmark without jumping to top: single=defer-{single_idx:02}, double=defer-{double_idx:02}"
    );
    assert_eq!(
        top_idx, 0,
        "overshooting upward wheel must clamp to oldest cached row defer-00: got defer-{top_idx:02}"
    );
    assert!(
        rebound_idx > top_idx && rebound_idx < 20,
        "downward reversal after hitting cached top must move back without repaying discarded overshoot: top=defer-{top_idx:02}, rebound=defer-{rebound_idx:02}"
    );
    assert!(
        probe_rebound_idx > top_idx && probe_rebound_idx < 20,
        "downward reversal on the probe-delivery frame must not be overwritten by the queued top jump: top=defer-{top_idx:02}, probe_rebound=defer-{probe_rebound_idx:02}"
    );
    assert_eq!(
        single_target,
        Some(Target::Around(format!("defer-{single_idx:02}"))),
        "single rolled-back wheel must re-request Target::Around(dest)"
    );
    assert_eq!(
        double_target,
        Some(Target::Around(format!("defer-{double_idx:02}"))),
        "accumulated rolled-back wheel must re-request Target::Around(dest)"
    );
    assert_eq!(
        rebound_target,
        Some(Target::Around(format!("defer-{rebound_idx:02}"))),
        "rebound after overshoot must re-request Target::Around(dest)"
    );
    assert_eq!(
        probe_rebound_target,
        Some(Target::Around(format!("defer-{probe_rebound_idx:02}"))),
        "probe-frame rebound must re-request Target::Around(dest)"
    );
}

#[test]
fn missing_resume_anchor_fallback_preserves_presync_bookmark_for_rollback() {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("miss-{i:02}"),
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
    let mut rt = Runtime::new(s, crate::view, (320.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("miss-20", 0.0);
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
    let saved_seq = rt.state.transcript_display.reading().scroll_seq();
    // Backend falls back to Latest [30..40] (missing miss-20) while rail layout defers restore.
    lane.events
        .try_send((
            g,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Latest30_40", 30..40),
                    older: Some(serde_json::json!("older-miss")),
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
    assert!(rt.state.transcript_display.reading().scroll_seq() > saved_seq);

    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, 240.0).at(wx, wy));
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
            k.starts_with("miss-").then_some((k, e.rect))
        })
        .find(|(_, r)| r[3] > 0.0 && r[1] <= hist[1] + 0.5 && r[1] + r[3] > hist[1] + 0.5)
        .map(|(k, _)| k)
        .expect("visible row after missing-anchor fallback wheel rollback");
    let dest_idx: usize = dest.strip_prefix("miss-").unwrap().parse().unwrap();
    assert!(
        dest_idx < 20 && dest_idx > 0,
        "missing-anchor fallback rollback must wheel upward from pre-sync miss-20, not tail Latest: got {dest}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(dest)),
        "missing-anchor rollback must re-request Target::Around(dest)"
    );
}

#[test]
fn install_page_and_anchor_clear_stale_resume_scroll_state() {
    let msg = |id: &str| -> crate::history::Row {
        crate::Message {
            usage: None,
            id: id.into(),
            role: "assistant".into(),
            completed: true,
            body: id.into(),
            parts: vec![],
        }
        .into()
    };

    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = vec![msg("m-10"), msg("m-11")];
    let (mut reader, _lane) = Reader::open();
    // Simulate a previous interrupted resume that left resume_manual_seq behind, followed by a
    // manual scroll so user_scrolled_while_resuming() would be true if not cleared.
    reader.resume_watching(
        Bookmark::Message {
            id: "m-10".into(),
            offset: 0.0,
        },
        s.transcript_display.reading(),
    );
    s.transcript_display.reading().note_pending_manual_scroll();
    assert!(reader.user_scrolled_while_resuming(s.transcript_display.reading()));
    s.reader = Some(reader);

    // Explicit Oldest page install must clear stale resume_manual_seq so renderer_ready restores
    // the oldest row bookmark instead of clobbering it with live_bookmark_fresh.
    let oldest_page = crate::history::Page {
        rows: vec![msg("m-00"), msg("m-01")],
        older: None,
        newer: Some(serde_json::json!("newer")),
        running: false,
        user_file_references: false,
    };
    install_page(
        &mut s,
        oldest_page,
        Some(crate::transport::HistoryEdge::Oldest),
    );
    let reader = s.reader.as_ref().unwrap();
    assert_eq!(
        reader.bookmark,
        Bookmark::Message {
            id: "m-00".into(),
            offset: 0.0,
        }
    );
    assert!(
        !reader.user_scrolled_while_resuming(s.transcript_display.reading()),
        "install_page must clear stale resume_manual_seq"
    );

    // install_anchor must also clear stale resume_manual_seq.
    s.reader.as_mut().unwrap().resume_watching(
        Bookmark::Message {
            id: "m-01".into(),
            offset: 0.0,
        },
        s.transcript_display.reading(),
    );
    s.transcript_display.reading().note_pending_manual_scroll();
    assert!(
        s.reader
            .as_ref()
            .unwrap()
            .user_scrolled_while_resuming(s.transcript_display.reading())
    );
    let anchor_page = crate::history::Page {
        rows: vec![msg("m-05"), msg("m-06")],
        older: Some(serde_json::json!("older")),
        newer: Some(serde_json::json!("newer")),
        running: false,
        user_file_references: false,
    };
    install_anchor(&mut s, anchor_page);
    assert!(
        !s.reader
            .as_ref()
            .unwrap()
            .user_scrolled_while_resuming(s.transcript_display.reading()),
        "install_anchor must clear stale resume_manual_seq"
    );
}
