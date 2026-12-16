use super::super::*;
use crate::{Phase, init};
use rune::{Env, Runtime, Tx};

#[test]
fn reconcile_and_latest_reset_reading_so_resize_stays_at_tail() {
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = (0..24)
        .map(|i| {
            crate::Message {
                usage: None,
                id: format!("row-{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Reader passage {i} with wrapping text for narrow viewports."),
                parts: vec![],
            }
            .into()
        })
        .collect();
    let mut rt = Runtime::new(state, crate::view, (390.0, 844.0), Env::new(false, 1.0));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.scroll_key_to("row-8", -10.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(matches!(
        rt.state.transcript_display.reading_mut().bookmark(false),
        Bookmark::Message { .. }
    ));

    let (mut reader, lane) = Reader::open();
    reader.resume(Bookmark::Message {
        id: "missing-anchor".into(),
        offset: -10.0,
    });
    assert!(reader.defers_scroll());
    let missing_gen = reader.generation;
    rt.poll = Some(crate::poll);
    rt.state.reader = Some(reader);
    let rows = rt.state.messages.clone();
    // Deliver ReaderSync with missing anchor in the same frame as a resize:
    // reconcile_bookmark + install + renderer_ready must fall back to Latest and stay pinned.
    lane.events
        .try_send((
            missing_gen,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: rows.clone(),
                    older: None,
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    rt.set_viewport((390.0, 514.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.state.reader.as_ref().unwrap().bookmark, Bookmark::Latest);
    assert_eq!(
        rt.state.transcript_display.reading_mut().bookmark(false),
        Bookmark::Latest
    );
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));

    // Tab resume race: cached history sits at bottom while resuming a saved mid-history bookmark.
    // Delivering ReaderSync in the same frame as a viewport resize must land on row-8, not Latest.
    let (mut reader, lane) = Reader::open();
    reader.resume(Bookmark::Message {
        id: "row-8".into(),
        offset: -10.0,
    });
    let resume_gen = reader.generation;
    rt.state.reader = Some(reader);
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
                version: 2,
            },
        ))
        .unwrap();
    rt.set_viewport((390.0, 844.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(false),
        "same-frame ReaderSync + resize must restore saved bookmark instead of jumping to Latest"
    );
    let history_y = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect[1];
    let row8_y = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("row-8"))
        .unwrap()
        .rect[1];
    assert!(
        ((row8_y - history_y) + 10.0).abs() <= 2.0,
        "same-frame ReaderSync + resize must preserve row-8 at -10, got {}",
        row8_y - history_y
    );

    // After invoking Latest, resizing stays pinned to tail.
    rt.state.reader = None;
    rt.update(|_, tx| {
        tx.scroll_key_to("row-8", -10.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert!(matches!(
        rt.state.transcript_display.reading_mut().bookmark(false),
        Bookmark::Message { .. }
    ));
    rt.update(|s, tx| latest(s, tx));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(
        rt.state.transcript_display.reading_mut().bookmark(false),
        Bookmark::Latest
    );
    rt.set_viewport((390.0, 514.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
}

#[test]
fn rotation_during_pending_resume_rescues_and_clamps_shortened_paragraph() {
    let mut s = init();
    s.phase = Phase::Ready;
    for i in 0..8 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("lead-{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Lead passage {i}"),
                parts: vec![],
            }
            .into(),
        );
    }
    s.messages.push(
        crate::Message {
            usage: None,
            id: "huge-resume".into(),
            role: "assistant".into(),
            completed: true,
            body: "Very long wrapping paragraph suspended in portrait and resumed in landscape. "
                .repeat(48),
            parts: vec![],
        }
        .into(),
    );
    for i in 0..40 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below huge-resume."),
                parts: vec![],
            }
            .into(),
        );
    }
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = rune::Runtime::new(s, crate::view, (320.0, 720.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.scroll_key_to("huge-resume", 0.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let narrow = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-resume"))
        .unwrap()
        .rect;
    assert!(narrow[3] > 900.0, "got {}", narrow[3]);
    let deep = -(narrow[3] - 30.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("huge-resume", deep);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }

    // Suspend in portrait, resume tab, rotate to landscape and let geometry settle BEFORE ReaderSync arrives.
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    assert!(rt.state.reader.as_ref().unwrap().defers_scroll());
    rt.set_viewport((844.0, 390.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }

    // Now deliver ReaderSync after the rotated geometry has already settled.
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
    for _ in 0..45 {
        rt.frame(0.02);
    }
    let history = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let wide = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-resume"))
        .expect("rotated resumed huge-resume must be rescued into view")
        .rect;
    assert!(
        wide[1] < history[1] && ((wide[1] + wide[3]) - (history[1] + 24.0)).abs() <= 4.0,
        "resumed huge-resume after rotation while resume_pending must clamp near 24px visible: wide={wide:?}, history={history:?}"
    );
}

#[test]
fn second_suspension_before_reader_sync_preserves_portrait_bookmark_width() {
    let mut s = init();
    s.phase = Phase::Ready;
    for i in 0..8 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("lead2-{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Lead passage {i}"),
                parts: vec![],
            }
            .into(),
        );
    }
    s.messages.push(
        crate::Message {
            usage: None,
            id: "huge-double-suspend".into(),
            role: "assistant".into(),
            completed: true,
            body: "Very long wrapping paragraph suspended twice across portrait and landscape. "
                .repeat(48),
            parts: vec![],
        }
        .into(),
    );
    for i in 0..40 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("tail2-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below huge-double-suspend."),
                parts: vec![],
            }
            .into(),
        );
    }
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = rune::Runtime::new(s, crate::view, (320.0, 720.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.scroll_key_to("huge-double-suspend", 0.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let narrow = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-double-suspend"))
        .unwrap()
        .rect;
    assert!(narrow[3] > 900.0, "got {}", narrow[3]);
    let deep = -(narrow[3] - 30.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("huge-double-suspend", deep);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }

    // First suspend in portrait, rotate to landscape, resume WITHOUT ReaderSync, then suspend a second time.
    rt.update(|s, _| suspend(s));
    rt.set_viewport((844.0, 390.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| {
        resume(s, tx);
        suspend(s);
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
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
    for _ in 0..45 {
        rt.frame(0.02);
    }
    let history = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let wide = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-double-suspend"))
        .expect("second-suspended huge paragraph must still be rescued into view")
        .rect;
    assert!(
        wide[1] < history[1] && ((wide[1] + wide[3]) - (history[1] + 24.0)).abs() <= 4.0,
        "second suspension before ReaderSync must preserve portrait bookmark_width and clamp near 24px visible: wide={wide:?}, history={history:?}"
    );
}

#[test]
fn same_width_height_grow_tab_resume_keeps_clamped_near_bottom_anchor() {
    let mut s = init();
    s.phase = Phase::Ready;
    for i in 0..36 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("passage-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Same-width tab resume passage {i:02} with steady lines."),
                parts: vec![],
            }
            .into(),
        );
    }
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = rune::Runtime::new(s, crate::view, (390.0, 420.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.scroll_key_to("passage-28", -6.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    let before = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("passage-28"))
        .unwrap()
        .rect[1]
        - rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect[1];
    assert!((before + 6.0).abs() <= 2.0, "got {before}");

    // Suspend on short viewport, grow HEIGHT ONLY (same width 390), resume and let cached view
    // settle at bottom before ReaderSync arrives.
    rt.update(|s, _| suspend(s));
    rt.set_viewport((390.0, 1100.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|s, tx| resume(s, tx));
    for _ in 0..30 {
        rt.frame(0.02);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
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
    // Shrink height back to 420: passage-28 must restore at -6.0 instead of staying at bottom.
    rt.set_viewport((390.0, 420.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let after = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("passage-28"))
        .expect("passage-28 must restore after same-width height-grow resume and shrink")
        .rect[1]
        - rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("history"))
            .unwrap()
            .rect[1];
    assert!(
        (after - before).abs() <= 2.0,
        "same-width height-grow resume + shrink must restore passage-28 at {before}, got {after}"
    );
}

#[test]
fn same_session_rebind_preserves_portrait_bookmark_width_and_rescues_paragraph() {
    let mut s = init();
    s.phase = Phase::Ready;
    for i in 0..8 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("rebind-lead-{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Lead passage {i}"),
                parts: vec![],
            }
            .into(),
        );
    }
    s.messages.push(
        crate::Message {
            usage: None,
            id: "huge-rebind".into(),
            role: "assistant".into(),
            completed: true,
            body:
                "Very long wrapping paragraph rebound onto a fresh Reader after portrait-to-landscape rotation. "
                    .repeat(48),
            parts: vec![],
        }
        .into(),
    );
    for i in 0..40 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("rebind-tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below huge-rebind."),
                parts: vec![],
            }
            .into(),
        );
    }
    let rows = s.messages.clone();
    let (reader, _lane1) = Reader::open();
    s.reader = Some(reader);
    let mut rt = rune::Runtime::new(s, crate::view, (320.0, 720.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.scroll_key_to("huge-rebind", 0.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let narrow = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-rebind"))
        .unwrap()
        .rect;
    assert!(narrow[3] > 900.0, "got {}", narrow[3]);
    let deep = -(narrow[3] - 30.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("huge-rebind", deep);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }

    // Suspend + resume in portrait, rotate to landscape and let geometry settle BEFORE ReaderSync.
    rt.update(|s, tx| {
        suspend(s);
        resume(s, tx);
    });
    rt.set_viewport((844.0, 390.0), 1.0);
    for _ in 0..30 {
        rt.frame(0.02);
    }

    // Recreate transport Reader for the SAME session via resume_from (mirroring transport::launch).
    let (mut next_reader, lane2) = Reader::open();
    rt.update(|s, _| {
        let width = s.tool_diff_preferences.history_width();
        let history_bounds = s.tool_diff_preferences.history_bounds.get();
        if let Some(previous) = &s.reader {
            next_reader.resume_from(
                previous,
                s.transcript_display.reading_mut(),
                width,
                history_bounds,
            );
        }
        s.reader = Some(next_reader);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    lane2
        .events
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
    for _ in 0..45 {
        rt.frame(0.02);
    }
    let history = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let wide = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-rebind"))
        .expect("rebound Reader must preserve width growth and rescue huge-rebind")
        .rect;
    assert!(
        wide[1] < history[1] && ((wide[1] + wide[3]) - (history[1] + 24.0)).abs() <= 4.0,
        "same-session rebind after rotation must clamp huge-rebind near 24px visible: wide={wide:?}, history={history:?}"
    );
}

#[test]
fn fast_tab_resume_after_rotation_waits_for_history_width_and_rescues_paragraph() {
    let mut s = init();
    s.phase = Phase::Ready;
    for i in 0..8 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("fast-lead-{i}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Lead passage {i}"),
                parts: vec![],
            }
            .into(),
        );
    }
    s.messages.push(
        crate::Message {
            usage: None,
            id: "huge-fast-resume".into(),
            role: "assistant".into(),
            completed: true,
            body:
                "Very long wrapping paragraph resumed before history remounts after portrait-to-landscape rotation. "
                    .repeat(48),
            parts: vec![],
        }
        .into(),
    );
    for i in 0..40 {
        s.messages.push(
            crate::Message {
                usage: None,
                id: format!("fast-tail-{i:02}"),
                role: "assistant".into(),
                completed: true,
                body: format!("Trailing passage {i} below huge-fast-resume."),
                parts: vec![],
            }
            .into(),
        );
    }
    let rows = s.messages.clone();
    let (reader, lane) = Reader::open();
    s.reader = Some(reader);
    let mut rt = rune::Runtime::new(s, crate::view, (320.0, 720.0), rune::Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..30 {
        rt.frame(0.02);
    }
    rt.update(|_, tx| {
        tx.scroll_key_to("huge-fast-resume", 0.0);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }
    let narrow = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-fast-resume"))
        .unwrap()
        .rect;
    assert!(narrow[3] > 900.0, "got {}", narrow[3]);
    let deep = -(narrow[3] - 30.0);
    rt.update(move |_, tx| {
        tx.scroll_key_to("huge-fast-resume", deep);
        tx.instant();
    });
    for _ in 0..30 {
        rt.frame(0.02);
    }

    // Suspend into a blank/unmounted tab (resetting history_size/history_bounds to 0),
    // rotate to landscape, resume and deliver ReaderSync BEFORE the first remount frame.
    rt.update(|s, tx| {
        suspend(s);
        s.tool_diff_preferences.reset_history_size();
        resume(s, tx);
    });
    let resume_gen = rt.state.reader.as_ref().unwrap().generation;
    rt.set_viewport((844.0, 390.0), 1.0);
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
    for _ in 0..45 {
        rt.frame(0.02);
    }
    let history = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("history"))
        .unwrap()
        .rect;
    let wide = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("huge-fast-resume"))
        .expect("fast post-rotation resume must wait for history width and rescue huge-fast-resume")
        .rect;
    assert!(
        wide[1] < history[1] && ((wide[1] + wide[3]) - (history[1] + 24.0)).abs() <= 4.0,
        "fast post-rotation resume must rescue and clamp huge-fast-resume to ~24px visible: wide={wide:?}, history={history:?}"
    );
}

#[test]
fn latest_clears_stale_pending_scroll_after_preview_closes() {
    let mut s = init();
    let (mut reader, _lane) = Reader::open();
    reader.bookmark = Bookmark::Message {
        id: "row-4".into(),
        offset: -10.0,
    };
    reader.pending_scroll = true;
    reader.bookmark_width = 320.0;
    reader.width_grew_while_deferred = true;
    s.reader = Some(reader);
    let mut tx = Tx::default();
    latest(&mut s, &mut tx);
    let reader = s.reader.as_ref().unwrap();
    assert_eq!(reader.bookmark, Bookmark::Latest);
    assert!(!reader.pending_scroll);
    assert!(!reader.awaits_history_width());
    assert!(!renderer_ready(&mut s, &mut tx));
}
