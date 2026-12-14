use super::super::*;
use crate::{Phase, State, init};
use codenomad_client::recovery::demand::Target;
use rune::{Env, Runtime};
use std::sync::atomic::Ordering::SeqCst;

#[test]
fn same_frame_reader_sync_preserves_pan_trimmed_wheel_multi_delta_suspend_and_tab_switch() {
    let make_rows = |range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("sync-{i:02}"),
                    role: "assistant".into(),
                    completed: true,
                    body: format!(
                        "Row {i:02} line one.\nRow {i:02} line two.\nRow {i:02} line three."
                    ),
                    parts: vec![],
                }
                .into()
            })
            .collect()
    };
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("sync-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    let send_sync = |lane: &ReadingLane, gen_id: u64, rows: Vec<crate::history::Row>| {
        lane.events
            .try_send((
                gen_id,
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
    };

    // (a) Same-frame wheel + trimmed ReaderSync [15..32]: must land on the newly scrolled row
    // (below 20), never clamped to the end of the trimmed page or reverted to sync-20.
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = make_rows(0..32);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g1 = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (hx, hy) = (hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, 120.0).at(hx, hy));
    send_sync(&lane, g1, make_rows(15..32));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        !rt.state.reader.as_ref().unwrap().blocks_send(),
        "trimmed ReaderSync must complete installation"
    );
    assert_eq!(rt.state.messages.len(), 17);
    assert_eq!(rt.state.messages[0].id, "sync-15");
    assert!(!rt.state.messages.iter().any(|m| m.id == "sync-00"));
    let trimmed_top = top_key(&rt).expect("visible row after trimmed ReaderSync");
    let trimmed_idx: usize = trimmed_top.strip_prefix("sync-").unwrap().parse().unwrap();
    assert!(
        (15..20).contains(&trimmed_idx),
        "same-frame wheel + trimmed ReaderSync [15..32] must land above sync-20, not clamp to bottom: got {trimmed_top}"
    );

    // (b) Two wheel deltas of the same gesture + ReaderSync: both deltas must apply (~160px).
    rt.state.messages = make_rows(0..32);
    rt.state.revision += 1;
    for _ in 0..15 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    let sync20_y = |rt: &Runtime<State>| -> f32 {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("sync-20"))
            .expect("sync-20 mounted")
            .rect[1]
    };
    let before_y = sync20_y(&rt);
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g2 = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let tagged_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("sync-{i:02}"),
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
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(hx, hy));
    rt.wheel_event(rune::WheelEvent::new(0.0, 80.0).at(hx, hy));
    send_sync(&lane, g2, tagged_rows("SyncedB", 0..32));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        !rt.state.reader.as_ref().unwrap().blocks_send()
            && rt.state.messages[0].body.starts_with("SyncedB"),
        "ReaderSync must be installed in multi-delta wheel case"
    );
    let after_y = sync20_y(&rt);
    assert!(
        (after_y - before_y - 160.0).abs() <= 4.0,
        "both wheel deltas (80 + 80 = 160 px) must apply with same-frame ReaderSync: before={before_y}, after={after_y}"
    );

    // (c) Same-frame touch pan + ReaderSync: pan must survive ReaderSync.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g3 = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    rt.touch(7, rune::TouchPhase::Started, hx, hy, 2.0);
    rt.touch(7, rune::TouchPhase::Moved, hx, hy + 140.0, 2.02);
    rt.touch(7, rune::TouchPhase::Ended, hx, hy + 140.0, 2.18);
    send_sync(&lane, g3, tagged_rows("SyncedC", 0..32));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        !rt.state.reader.as_ref().unwrap().blocks_send()
            && rt.state.messages[0].body.starts_with("SyncedC"),
        "ReaderSync must be installed in touch pan case"
    );
    let panned_top = top_key(&rt).expect("visible row after same-frame touch pan + ReaderSync");
    let panned_idx: usize = panned_top.strip_prefix("sync-").unwrap().parse().unwrap();
    assert!(
        panned_idx < 20,
        "same-frame touch pan + ReaderSync must move above sync-20: got {panned_top}"
    );

    // (d) 1-frame manual scroll during pending resume followed immediately by suspend()
    // before on_drawn_layout_tx drains must save the newly visible row, not the stale one.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    rt.wheel(hx, hy, 260.0);
    rt.frame(0.02);
    let live_top = top_key(&rt).expect("visible row after 1 frame of wheel");
    assert_ne!(live_top, "sync-20");
    assert!(!rt.state.transcript_display.reading().top_is_fresh());
    rt.update(|s, _| {
        suspend(s);
    });
    assert!(
        matches!(
            &rt.state.reader.as_ref().unwrap().bookmark,
            Bookmark::Message { id, .. } if id == &live_top
        ),
        "immediate suspend after 1-frame scroll must record live row {live_top}, got {:?}",
        rt.state.reader.as_ref().unwrap().bookmark
    );

    // (e) Tab A's scroll_key_to followed in the same frame by Tab B's resume() must land Tab B
    // on Tab B's own bookmark, not Tab A's message key.
    rt.update(|s, tx| {
        s.reader.as_mut().unwrap().bookmark = Bookmark::Message {
            id: "sync-20".into(),
            offset: 0.0,
        };
        // Simulate Tab A poll-time Git close scroll queued earlier in the same frame.
        tx.instant();
        tx.scroll_key_to("sync-05", 0.0);
        // Then Tab B activates in the same frame.
        resume(s, tx);
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    assert_eq!(
        top_key(&rt).as_deref(),
        Some("sync-20"),
        "Tab B resume in the same frame must beat an earlier Tab A scroll_key_to"
    );
}

#[test]
fn deferred_reader_sync_checks_connection_and_preserves_consumption_frame_gestures_and_out_of_page_scroll()
 {
    let make_rows = |prefix: &str, range: std::ops::Range<usize>| -> Vec<crate::history::Row> {
        range
            .map(|i| {
                crate::Message {
                    usage: None,
                    id: format!("sync-{i:02}"),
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
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("sync-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    let send_page = |lane: &ReadingLane,
                     gen_id: u64,
                     conn: u64,
                     rows: Vec<crate::history::Row>,
                     older: Option<serde_json::Value>| {
        lane.events
            .try_send((
                gen_id,
                conn,
                Event::ReaderSync {
                    page: crate::history::Page {
                        rows,
                        older,
                        newer: None,
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
    };

    // 1. A deferred ReaderSync must re-check connection on release and drop if invalidated
    // before ConnectionLost arrives.
    let mut s = init();
    s.phase = Phase::Reconnecting;
    s.messages = make_rows("Cached", 0..32);
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g1 = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    send_page(&lane, g1, 0, make_rows("StaleConn", 0..32), None);
    rt.frame(0.02);
    assert!(
        rt.state.reader.as_ref().unwrap().has_deferred_sync(),
        "first poll must defer ReaderSync by one frame"
    );
    // Simulate transport invalidating the connection before ConnectionLost arrives.
    lane.connection.fetch_add(1, SeqCst);
    for _ in 0..15 {
        rt.frame(0.02);
    }
    assert!(
        rt.state.reader.as_ref().unwrap().blocks_send(),
        "deferred ReaderSync from invalidated connection must be rejected"
    );
    assert!(
        rt.state.messages[0].body.starts_with("Cached"),
        "stale deferred page must not overwrite cached rows"
    );

    // 2. Wheel arriving on the consumption frame (after ReaderSync was already deferred on frame 1)
    // must survive trimmed ReaderSync [15..32].
    let conn = lane.connection.load(SeqCst);
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (hx, hy) = (hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0);
    send_page(&lane, g1, conn, make_rows("TrimWheel", 15..32), None);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.wheel_event(rune::WheelEvent::new(0.0, 120.0).at(hx, hy));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(!rt.state.reader.as_ref().unwrap().blocks_send());
    assert_eq!(rt.state.messages.len(), 17);
    assert_eq!(rt.state.messages[0].id, "sync-15");
    let after_wheel = top_key(&rt).expect("visible row after consumption-frame wheel");
    let wheel_idx: usize = after_wheel.strip_prefix("sync-").unwrap().parse().unwrap();
    assert!(
        (15..20).contains(&wheel_idx),
        "wheel on deferred consumption frame must beat jump back to sync-20: got {after_wheel}"
    );

    // 3. Zero-inertia touch pan right before the consumption frame (both steady viewport and
    // combined with a viewport shrink) must survive ReaderSync.
    for (distance, shrink) in [(70.0, false), (140.0, false), (140.0, true)] {
        rt.set_viewport((390.0, 420.0), 1.0);
        rt.state.messages = make_rows("Cached", 0..32);
        rt.state.revision += 1;
        for _ in 0..20 {
            rt.frame(0.02);
        }
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("sync-20", 0.0);
        });
        for _ in 0..25 {
            rt.frame(0.02);
        }
        rt.update(|s, tx| {
            suspend(s);
            resume(s, tx);
        });
        let g_touch = rt.state.reader.as_ref().unwrap().generation;
        for _ in 0..10 {
            rt.frame(0.02);
        }
        let h_rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        let (tx_x, tx_y) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
        send_page(&lane, g_touch, conn, make_rows("TouchSync", 0..32), None);
        rt.frame(0.02);
        assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
        // Hold after Moved > FLING_HOLD (0.2s) so velocity is 0 (no inertia).
        rt.touch(11, rune::TouchPhase::Started, tx_x, tx_y, 5.0);
        rt.touch(11, rune::TouchPhase::Moved, tx_x, tx_y + distance, 5.02);
        rt.touch(11, rune::TouchPhase::Ended, tx_x, tx_y + distance, 5.35);
        if shrink {
            rt.set_viewport((390.0, 260.0), 1.0);
        }
        for _ in 0..30 {
            rt.frame(0.02);
        }
        assert!(
            !rt.state.reader.as_ref().unwrap().blocks_send()
                && rt.state.messages[0].body.starts_with("TouchSync"),
            "ReaderSync must install in consumption-frame touch case (shrink={shrink})"
        );
        let after_touch = top_key(&rt).expect("visible row after consumption-frame touch pan");
        let touch_idx: usize = after_touch.strip_prefix("sync-").unwrap().parse().unwrap();
        assert!(
            touch_idx < 20,
            "zero-inertia touch pan on consumption frame (distance={distance}, shrink={shrink}) must beat jump back to sync-20: got {after_touch}"
        );
    }

    // 4. Manual scroll above the fetched window [15..32] (e.g. to sync-10) must not revert
    // to sync-20; it must keep sync-10 visible and re-request Target::Around(sync-10).
    rt.set_viewport((390.0, 420.0), 1.0);
    rt.state.messages = make_rows("Cached", 0..32);
    rt.state.revision += 1;
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g_out = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (ox, oy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    let mut target_above = None;
    for _ in 0..20 {
        rt.wheel(ox, oy, 220.0);
        for _ in 0..12 {
            rt.frame(0.02);
        }
        if let Some(k) = top_key(&rt)
            && let Some(idx) = k
                .strip_prefix("sync-")
                .and_then(|n| n.parse::<usize>().ok())
            && idx <= 11
        {
            target_above = Some(k);
            break;
        }
    }
    let target_above = target_above.expect("manual scroll must reach a row <= sync-11");
    send_page(
        &lane,
        g_out,
        conn,
        make_rows("Window15", 15..32),
        Some(serde_json::json!("older-cursor")),
    );
    for _ in 0..25 {
        rt.frame(0.02);
    }
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(target_above.as_str()),
        "out-of-window ReaderSync [15..32] must keep manual destination {target_above} instead of reverting to sync-20"
    );
    let g_retry = rt.state.reader.as_ref().unwrap().generation;
    assert!(
        g_retry > g_out && rt.state.reader.as_ref().unwrap().blocks_send(),
        "reader must bump generation and re-request around {target_above}"
    );
    let current = lane.demand.current();
    assert_eq!(current.generation, g_retry);
    assert_eq!(current.target, Some(Target::Around(target_above.clone())));
    send_page(&lane, g_retry, conn, make_rows("Around10", 0..20), None);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        !rt.state.reader.as_ref().unwrap().blocks_send()
            && rt.state.messages.len() == 20
            && rt.state.messages[0].body.starts_with("Around10"),
        "re-requested page around {target_above} must install cleanly"
    );
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(target_above.as_str()),
        "re-requested page must stay anchored on {target_above}"
    );

    // 5. Consumption-frame wheel aiming outside a trimmed deferred ReaderSync [16..26]
    // must roll back the trimmed rows for 1 frame, land on the cached destination (<= sync-14),
    // and re-request Target::Around(dest).
    rt.set_viewport((390.0, 420.0), 1.0);
    rt.state.messages = make_rows("Full40", 0..40);
    rt.state.history_detached = false;
    rt.state.reader.as_mut().unwrap().gap = false;
    rt.state.revision += 1;
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g_trim = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    lane.events
        .try_send((
            g_trim,
            conn,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("Trim16_26", 16..26),
                    older: Some(serde_json::json!("older-trim")),
                    newer: Some(serde_json::json!("newer-trim")),
                    running: false,
                    user_file_references: false,
                },
                version: 11,
            },
        ))
        .unwrap();
    rt.frame(0.02);
    assert!(
        rt.state.reader.as_ref().unwrap().has_deferred_sync(),
        "trimmed ReaderSync must defer on first poll"
    );
    let h_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let (wx, wy) = (h_rect[0] + h_rect[2] / 2.0, h_rect[1] + h_rect[3] / 2.0);
    // Queue two upward wheel_events (processed AFTER poll consumes ReaderSync [16..26])
    // on the consumption frame to reach well above sync-16.
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    rt.wheel_event(rune::WheelEvent::new(0.0, 360.0).at(wx, wy));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let trim_dest = top_key(&rt).expect("visible row after consumption-frame wheel");
    let trim_idx: usize = trim_dest.strip_prefix("sync-").unwrap().parse().unwrap();
    assert!(
        trim_idx < 16,
        "consumption-frame wheel past trimmed window [16..26] must reach cached row < sync-16: got {trim_dest}"
    );
    let g_trim_retry = rt.state.reader.as_ref().unwrap().generation;
    assert!(
        g_trim_retry > g_trim && rt.state.reader.as_ref().unwrap().blocks_send(),
        "rolled-back out-of-window wheel must bump generation and re-request around {trim_dest}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(trim_dest.clone())),
        "reader must request Target::Around({trim_dest})"
    );
    lane.events
        .try_send((
            g_trim_retry,
            conn,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("AroundTrimDest", 0..24),
                    older: None,
                    newer: Some(serde_json::json!("newer-trim-2")),
                    running: false,
                    user_file_references: false,
                },
                version: 12,
            },
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    // Detached window (newer: Some) keeps gap == true and blocks_send() == true until Latest
    // (composer::actions::can_send).
    assert!(
        !rt.state.reader.as_ref().unwrap().resume_pending
            && rt.state.reader.as_ref().unwrap().gap
            && rt.state.reader.as_ref().unwrap().blocks_send()
            && rt.state.messages[0].body.starts_with("AroundTrimDest"),
        "re-requested detached page around {trim_dest} must install cleanly"
    );
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(trim_dest.as_str()),
        "re-requested page must remain anchored on {trim_dest}"
    );

    // 6a. FromBottom with short cached page (max == 0) + overflowing ReaderSync:
    // a consumption-frame wheel that cannot move the short cached page must NOT cancel
    // Reading::restore(&Bookmark::Latest) or jump to sync-00.
    rt.state.messages = make_rows("Short2", 0..2);
    rt.state.history_detached = false;
    rt.state.reader.as_mut().unwrap().gap = false;
    rt.state.revision += 1;
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        latest(s, tx);
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g_short = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    send_page(&lane, g_short, conn, make_rows("Overflow32", 0..32), None);
    rt.frame(0.02);
    assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
    rt.wheel_event(rune::WheelEvent::new(0.0, 120.0).at(wx, wy));
    rt.wheel_event(rune::WheelEvent::new(0.0, -120.0).at(wx, wy));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(
        !rt.state.reader.as_ref().unwrap().blocks_send()
            && rt.state.messages.len() == 32
            && rt.state.messages[0].body.starts_with("Overflow32"),
        "overflowing ReaderSync must install"
    );
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "no-op consumption-frame wheel on short cached page must stay at Latest bottom, got top={:?}",
        top_key(&rt)
    );

    // 6b. A wheel or a zero-inertia pan from the old bottom must keep its distance
    // from the new bottom when the deferred window grows from 20 to 36 rows.
    for touch in [false, true] {
        rt.state.messages = make_rows("Base20", 0..20);
        rt.state.history_detached = false;
        rt.state.reader.as_mut().unwrap().gap = false;
        rt.state.revision += 1;
        for _ in 0..20 {
            rt.frame(0.02);
        }
        rt.update(latest);
        for _ in 0..20 {
            rt.frame(0.02);
        }
        assert_eq!(rt.scroll_at_bottom("history"), Some(true));
        rt.update(|s, tx| {
            suspend(s);
            resume(s, tx);
        });
        let g_grow = rt.state.reader.as_ref().unwrap().generation;
        for _ in 0..10 {
            rt.frame(0.02);
        }
        send_page(&lane, g_grow, conn, make_rows("Grown36", 0..36), None);
        rt.frame(0.02);
        assert!(rt.state.reader.as_ref().unwrap().has_deferred_sync());
        let (_, start, old_max) = rt.state.transcript_display.reading().scroll_snapshot();
        assert!(old_max > 120.0 && (start - old_max).abs() <= 0.5);
        if touch {
            let (x, y) = rt.find("history").unwrap();
            rt.touch(44, rune::TouchPhase::Started, x, y, 8.0);
            rt.touch(44, rune::TouchPhase::Moved, x, y + 120.0, 8.02);
            rt.touch(44, rune::TouchPhase::Ended, x, y + 120.0, 8.35);
        } else {
            rt.wheel_event(rune::WheelEvent::new(0.0, 120.0).at(wx, wy));
        }
        for _ in 0..30 {
            rt.frame(0.02);
        }
        assert_eq!(rt.state.messages.len(), 36);
        assert_eq!(rt.scroll_at_bottom("history"), Some(false), "touch={touch}");
        let (_, offset, max) = rt.state.transcript_display.reading().scroll_snapshot();
        assert!(
            max > old_max && (max - offset - 120.0).abs() <= 2.0,
            "gesture must end 120 px above the new bottom: touch={touch}, offset={offset}, max={max}"
        );
        let grown_top = top_key(&rt).expect("visible row after FromBottom gesture");
        let grown_idx: usize = grown_top.strip_prefix("sync-").unwrap().parse().unwrap();
        assert!(
            grown_idx >= 24,
            "expected a row near the new bottom: {grown_top}"
        );
    }

    // 7. Detached cached window [10..40] (gap == true) scrolled to its bottom during
    // resume_pending + delayed detached ReaderSync [0..26] (newer: Some) must NOT collapse to
    // Bookmark::Latest or jump into [0..26]; it must preserve the bottom row and request
    // Target::Around(bottom_top).
    rt.state.messages = make_rows("Detached10_40", 10..40);
    rt.state.history_detached = true;
    rt.state.reader.as_mut().unwrap().gap = true;
    rt.state.revision += 1;
    for _ in 0..20 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("sync-20", 0.0);
    });
    for _ in 0..25 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let g_det = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    for _ in 0..20 {
        rt.wheel(wx, wy, -280.0);
        for _ in 0..8 {
            rt.frame(0.02);
        }
        if rt.scroll_at_bottom("history") == Some(true) {
            break;
        }
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    let det_bottom_top = top_key(&rt).expect("top row at bottom of detached cached window");
    let det_idx: usize = det_bottom_top
        .strip_prefix("sync-")
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        det_idx >= 28,
        "detached window bottom top row must be >= sync-28: got {det_bottom_top}"
    );
    lane.events
        .try_send((
            g_det,
            conn,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: make_rows("DelayedDetached", 0..26),
                    older: None,
                    newer: Some(serde_json::json!("newer-det")),
                    running: false,
                    user_file_references: false,
                },
                version: 13,
            },
        ))
        .unwrap();
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(det_bottom_top.as_str()),
        "delayed detached page [0..26] must not hijack bottom of detached cached window {det_bottom_top}"
    );
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around(det_bottom_top.clone())),
        "bottom of detached cached window must request Target::Around({det_bottom_top}), not Latest"
    );

    // 8. Zero-inertia touch pan concurrent with width rotation OR viewport height growth
    // during resume_pending must be detected and survive ReaderSync.
    for (start_size, next_size, label) in [
        ((320.0, 420.0), (844.0, 390.0), "rotation"),
        ((390.0, 260.0), (390.0, 460.0), "height-grow"),
    ] {
        rt.set_viewport(start_size, 1.0);
        rt.state.messages = make_rows("PrePanResize", 0..32);
        rt.state.history_detached = false;
        rt.state.reader.as_mut().unwrap().gap = false;
        rt.state.revision += 1;
        for _ in 0..20 {
            rt.frame(0.02);
        }
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("sync-20", 0.0);
        });
        for _ in 0..25 {
            rt.frame(0.02);
        }
        rt.update(|s, tx| {
            suspend(s);
            resume(s, tx);
        });
        let g_pan = rt.state.reader.as_ref().unwrap().generation;
        for _ in 0..10 {
            rt.frame(0.02);
        }
        let hr = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect;
        // Start the touch pan away from the centered scroll-to-bottom floating button, which
        // occupies the middle of a compact 260 px touch viewport.
        let (px, py) = (hr[0] + 24.0, hr[1] + hr[3] / 2.0);
        rt.touch(21, rune::TouchPhase::Started, px, py, 9.0);
        rt.touch(21, rune::TouchPhase::Moved, px, py + 140.0, 9.02);
        rt.touch(21, rune::TouchPhase::Ended, px, py + 140.0, 9.35);
        rt.set_viewport(next_size, 1.0);
        rt.frame(0.02);
        rt.frame(0.02);
        send_page(&lane, g_pan, conn, make_rows("PostPanResize", 0..32), None);
        for _ in 0..30 {
            rt.frame(0.02);
        }
        assert!(
            !rt.state.reader.as_ref().unwrap().blocks_send()
                && rt.state.messages[0].body.starts_with("PostPanResize"),
            "ReaderSync must install after concurrent touch pan + {label}"
        );
        let pan_top = top_key(&rt).expect("visible row after concurrent pan + resize");
        let pan_idx: usize = pan_top.strip_prefix("sync-").unwrap().parse().unwrap();
        assert!(
            pan_idx < 20,
            "zero-inertia touch pan concurrent with {label} during resume_pending must not jump back to sync-20: got {pan_top}"
        );
    }
}
