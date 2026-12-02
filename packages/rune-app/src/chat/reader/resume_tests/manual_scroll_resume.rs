use super::super::*;
use crate::{Phase, State, init};
use rune::{Env, Runtime};

#[test]
fn manual_scroll_during_pending_resume_is_not_overwritten_by_reader_sync() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..32)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("cached-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Cached transcript passage {i:02} with steady lines."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("cached-20", -8.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    // Suspend at cached-20, then return to tab with cached transcript still visible.
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    // User manually scrolls upward in the cached transcript before ReaderSync arrives.
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    rt.wheel(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0, 420.0);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("cached-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    let scrolled_top = top_key(&rt).expect("visible passage after manual scroll");
    assert_ne!(
        scrolled_top, "cached-20",
        "manual wheel before ReaderSync must move away from cached-20"
    );

    // Delayed ReaderSync arrives: must keep user's manual scroll instead of jumping back to cached-20.
    lane.events
        .try_send((
            resume_gen,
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
    let after_sync = top_key(&rt).expect("visible passage after ReaderSync");
    assert_eq!(
        after_sync, scrolled_top,
        "delayed ReaderSync must preserve manual scroll made while resuming: expected {scrolled_top}, got {after_sync}"
    );
}

#[test]
fn reconcile_restores_valid_bookmark_when_cached_scroll_target_missing() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..32)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("cached-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Cached transcript passage {i:02} with steady lines."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let all_rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("cached-20", -8.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    rt.wheel(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0, 420.0);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("cached-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    let scrolled_top = top_key(&rt).expect("visible passage after manual scroll");
    assert_ne!(scrolled_top, "cached-20");

    // Deliver a page that keeps cached-20 (valid server bookmark) but omits scrolled_top.
    let filtered_rows: Vec<_> = all_rows
        .into_iter()
        .filter(|r| r.id != scrolled_top)
        .collect();
    lane.events
        .try_send((
            resume_gen,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: filtered_rows,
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
    let after_sync = top_key(&rt).expect("visible passage after ReaderSync");
    assert_eq!(
        after_sync, "cached-20",
        "when cached manual-scroll target is absent from ReaderSync, valid bookmark cached-20 must be restored: got {after_sync}"
    );
}

#[test]
fn reconnect_during_pending_resume_preserves_manual_scroll() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..32)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("cached-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Cached transcript passage {i:02} with steady lines."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("cached-20", -8.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    rt.wheel(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0, 420.0);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("cached-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    let scrolled_top = top_key(&rt).expect("visible passage after manual scroll");
    assert_ne!(scrolled_top, "cached-20");

    // Trigger SSE reconnect before ReaderSync arrives; reconnect generation must still honor scrolled_top.
    rt.update(|s, _| {
        reconnecting(s, true);
    });
    let reconnect_gen = rt.state.reader.as_ref().unwrap().generation;
    lane.events
        .try_send((
            reconnect_gen,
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
    let after_sync = top_key(&rt).expect("visible passage after reconnect ReaderSync");
    assert_eq!(
        after_sync, scrolled_top,
        "SSE reconnect during pending resume must keep manual scroll {scrolled_top}: got {after_sync}"
    );
}

#[test]
fn wheel_when_all_rows_fit_does_not_cancel_pending_resume() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..10)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("fit-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Short passage {i:02}."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (360.0, 260.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("fit-02", 0.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    // Suspend at fit-02, enlarge window so all 10 rows fit without overflow, then resume.
    rt.update(|s, _| {
        suspend(s);
    });
    rt.set_viewport((360.0, 1200.0), 1.0);
    rt.update(|s, tx| {
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..20 {
        rt.frame(0.02);
    }
    // Wheel over history while all rows fit (max == 0): must not cancel saved fit-02 bookmark.
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    rt.wheel(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0, -240.0);
    for _ in 0..10 {
        rt.frame(0.02);
    }
    lane.events
        .try_send((
            resume_gen,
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
    for _ in 0..25 {
        rt.frame(0.02);
    }
    // Shrink viewport back so overflow returns: saved fit-02 bookmark must be restored, not Latest.
    rt.set_viewport((360.0, 260.0), 1.0);
    for _ in 0..35 {
        rt.frame(0.02);
    }
    assert!(
        matches!(
            rt.state.transcript_display.reading().bookmark(false),
            Bookmark::Message { ref id, .. } if id == "fit-02"
        ),
        "non-moving wheel when all rows fit must not cancel saved bookmark fit-02: got {:?}",
        rt.state.transcript_display.reading().bookmark(false)
    );
}

#[test]
fn restore_position_and_second_suspend_preserve_manual_scroll_during_pending_resume() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..32)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("cached-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Cached transcript passage {i:02} with steady lines."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("cached-20", -8.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    rt.wheel(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0, 420.0);
    for _ in 0..20 {
        rt.frame(0.02);
    }
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("cached-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    let scrolled_top = top_key(&rt).expect("visible passage after manual scroll");
    assert_ne!(scrolled_top, "cached-20");

    // (a) Closing a Git diff preview while resume is still pending must restore scrolled_top, not cached-20.
    rt.update(|s, tx| {
        crate::chat::reading::restore_position(s, tx);
    });
    for _ in 0..20 {
        rt.frame(0.02);
    }
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(scrolled_top.as_str()),
        "closing Git preview during pending resume must restore manual scroll {scrolled_top}"
    );

    // (b) Suspending and reopening the tab before ReaderSync must preserve scrolled_top across ReaderSync.
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let second_gen = rt.state.reader.as_ref().unwrap().generation;
    assert!(
        matches!(
            rt.state.reader.as_ref().unwrap().bookmark,
            Bookmark::Message { ref id, .. } if id == &scrolled_top
        ),
        "second suspend after manual scroll must save {scrolled_top}, got {:?}",
        rt.state.reader.as_ref().unwrap().bookmark
    );
    lane.events
        .try_send((
            second_gen,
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
    assert_eq!(
        top_key(&rt).as_deref(),
        Some(scrolled_top.as_str()),
        "second resume ReaderSync must restore {scrolled_top}, not stale cached-20"
    );
}

#[test]
fn same_frame_wheel_and_reader_sync_keeps_manual_wheel() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..32)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("cached-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Cached transcript passage {i:02} with steady lines."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("cached-20", -8.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    for _ in 0..10 {
        rt.frame(0.02);
    }
    let hist = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    // Queue both wheel_event and ReaderSync for the EXACT same frame().
    rt.wheel_event(
        rune::WheelEvent::new(0.0, 420.0).at(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0),
    );
    lane.events
        .try_send((
            resume_gen,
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
    let h = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let probe = h[1] + 0.5;
    let landed = rt
        .elements()
        .into_iter()
        .find_map(|e| {
            let k = e.key?;
            (k.starts_with("cached-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
        .expect("visible passage after same-frame wheel + ReaderSync");
    assert_ne!(
        landed, "cached-20",
        "same-frame wheel_event must beat ReaderSync jump back to cached-20: landed={landed}"
    );
}

#[test]
fn unprobed_manual_scroll_before_reader_sync_preserves_present_target() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.messages = (0..60)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("row-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Transcript row {i:02} with steady lines for probe timing."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let all_messages = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = Runtime::new(s, crate::view, (390.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    // Bookmark row-20, suspend and reopen with delayed ReaderSync.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("row-20", -6.0);
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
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
    let top_key = |rt: &Runtime<State>| -> Option<String> {
        let h = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))?
            .rect;
        let probe = h[1] + 0.5;
        rt.elements().into_iter().find_map(|e| {
            let k = e.key?;
            (k.starts_with("row-")
                && e.rect[3] > 0.0
                && e.rect[1] <= probe
                && e.rect[1] + e.rect[3] > probe)
                .then_some(k)
        })
    };
    // Step 1: scroll down from row-20 past row-36 and settle so reading.top records an
    // out-of-window row far enough below row-20 for an unclamped ReaderSync window.
    let mut settled_high = None;
    for _ in 0..32 {
        rt.wheel(hx, hy, -220.0);
        for _ in 0..15 {
            rt.frame(0.02);
        }
        if let Some(k) = top_key(&rt)
            && let Some(num) = k.strip_prefix("row-").and_then(|s| s.parse::<usize>().ok())
            && (36..=48).contains(&num)
        {
            settled_high = Some((k, num));
            break;
        }
    }
    let (settled_high, settled_high_num) =
        settled_high.expect("first scroll must settle on row-36..=48");
    let sync_window: Vec<_> = all_messages[15..settled_high_num].to_vec();
    assert!(
        !sync_window.iter().any(|r| r.id == settled_high),
        "first scroll must settle outside sync window, got {settled_high}"
    );
    // Step 2: wheel up by more than the history viewport height in a single frame so the
    // visible top row moves well inside sync_window (!= row-20, with more than one viewport
    // of trailing rows before settled_high to avoid bottom clamping across system fonts)
    // while its on_drawn_layout_tx is still queued in frame.queue.
    let wheel_up = (hist[3] + 160.0).max(460.0);
    rt.wheel(hx, hy, wheel_up);
    rt.frame(0.02);
    let target = top_key(&rt).expect("visible row after single upward wheel");
    assert!(
        sync_window.iter().any(|r| r.id == target) && target != "row-20",
        "single upward wheel must reach a row inside sync_window != row-20: got {target}, settled={settled_high}"
    );
    assert_eq!(
        rt.state.transcript_display.reading().bookmark(false),
        Bookmark::Message {
            id: settled_high.clone(),
            offset: match rt.state.transcript_display.reading().bookmark(false) {
                Bookmark::Message { offset, .. } => offset,
                Bookmark::Latest => f32::NAN,
            },
        },
        "reading.top must still hold out-of-window {settled_high} before queued probe drains"
    );
    assert!(
        !rt.state.transcript_display.reading().top_is_fresh(),
        "reading.top must be marked stale while queued row probe has not drained"
    );
    // Step 3: deliver ReaderSync immediately before the next frame drains Action::Layout.
    lane.events
        .try_send((
            resume_gen,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: sync_window,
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
    let after = top_key(&rt).expect("visible row after ReaderSync");
    assert_eq!(
        after, target,
        "ReaderSync arriving before queued row probe must preserve {target} instead of reverting to row-20: got {after}"
    );
}
