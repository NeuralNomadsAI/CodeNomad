use super::super::*;
use super::*;

fn change_filter(s: &mut crate::State, tx: &mut Tx, mode: &str) {
    crate::settings::fixture_transcript(
        s,
        serde_json::json!({
            "showMessageTimeline":false,
            "toolCallExpansionDefaults":{"preset":"custom","tools":{"grep":mode}}
        }),
    );
    crate::settings::poll(s, tx);
}

#[test]
fn audit_chat_resident_search_stays_centered_after_the_pending_resume_arrives() {
    use crate::{timeline::Timeline, transport::Event};
    use codenomad_client::recovery::demand::Target;
    use rune::{Env, Runtime};

    let mut s = at_user_window_start();
    let (mut reader, lane) = crate::chat::reader::Reader::open();
    reader.install(false);
    s.reader = Some(reader);
    s.messages[0] = crate::history::decode_message(&serde_json::json!({
        "id":"row-0", "type":"user",
        "text":format!("{}Long matching row 0\n\n{}", "Before.\n\n".repeat(24), "After.\n\n".repeat(24))
    }))
    .unwrap()
    .into();
    crate::settings::fixture_transcript(&mut s, serde_json::json!({"showMessageTimeline":false}));
    Timeline::fixture_search_result(&mut s, 1);
    let mut rt = Runtime::new(s, crate::view, (900.0, 600.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    let click_result = |rt: &mut Runtime<crate::State>| {
        let revision = rt.state.revision;
        let (x, y) = rt.find("history-hit-s-row-0").expect("search result");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..15 {
            rt.frame(0.016);
        }
        assert!(rt.state.revision > revision);
        assert!(
            rt.state
                .transcript_display
                .search_highlight
                .as_ref()
                .is_some_and(|hit| hit.message == "row-0")
        );
    };
    let assert_centered = |rt: &Runtime<crate::State>, stage: &str| {
        let history = rt.presented("history").unwrap().0;
        let hit = rt
            .elements()
            .into_iter()
            .find(|el| {
                el.key.as_deref() == Some("history-search-match") && el.path.contains("/row-0/")
            })
            .map(|el| el.rect);
        let [_, y, _, h] = history;
        assert!(
            hit.is_some_and(|[_, top, _, height]| (top + height / 2.0 - y - h / 2.0).abs() <= 2.0),
            "{stage}: history={history:?}, match={hit:?}"
        );
    };
    for _ in 0..15 {
        rt.frame(0.016);
    }
    assert!(!rt.state.reader.as_ref().unwrap().is_resuming());
    assert!(rt.state.transcript_display.search_highlight.is_none());
    click_result(&mut rt);
    assert_centered(&rt, "control without resume");
    rt.update(|s, tx| {
        let mut outline = user_outline();
        outline.entries[2].id = "row-0".into();
        s.transcript_display
            .timeline
            .fixture_set_outline(outline.into());
        s.transcript_display.reading_mut().hold("row-0".into());
        assert!(jump_user(s, true, tx));
        assert_eq!(s.transcript_display.reading().jump_target(), Some("u2"));
        assert!(s.reader.as_ref().unwrap().is_resuming());
    });
    let previous = lane.demand.current();
    assert_eq!(previous.target, Some(Target::Around("u2".into())));
    click_result(&mut rt);
    assert_eq!(
        lane.demand.current().target,
        Some(Target::Around("row-0".into()))
    );
    assert_centered(&rt, "pending resume before ReaderSync");
    let install = |rt: &mut Runtime<crate::State>| {
        let reader = rt.state.reader.as_ref().unwrap();
        assert!(reader.is_resuming());
        assert!(matches!(reader.bookmark(), Bookmark::Message { id, .. } if id == "row-0"));
        let page = crate::history::Page {
            rows: rt.state.messages.clone(),
            older: Some("older".into()),
            newer: None,
            running: false,
            user_file_references: false,
        };
        lane.events
            .try_send((
                reader.generation(),
                0,
                Event::ReaderSync { page, version: 1 },
            ))
            .unwrap();
        for _ in 0..20 {
            rt.frame(0.016);
        }
        let reader = rt.state.reader.as_ref().unwrap();
        assert!(!reader.is_resuming() && !reader.has_pending_scroll());
    };
    install(&mut rt);
    assert_centered(&rt, "after ReaderSync");

    // The technical query reselects the resident match before settings refresh the window.
    let generation = lane.demand.current().generation;
    rt.update(|s, tx| {
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        s.transcript_display.messages.seed_backend(backend);
        Timeline::fixture_seek_message(s, "row-0", tx);
        change_filter(s, tx, "hidden");
    });
    for _ in 0..15 {
        rt.frame(0.016);
    }
    assert_eq!(lane.demand.current().generation, generation + 1);
    install(&mut rt);
    assert_centered(&rt, "filter during centering");

    rt.update(|s, tx| change_filter(s, tx, "collapsed"));
    let pending = lane.demand.current();
    click_result(&mut rt);
    install(&mut rt);
    assert_centered(&rt, "reselected while refreshing");
    assert_eq!(lane.demand.current(), pending);

    let offset = |rt: &Runtime<crate::State>| {
        rt.presented("row-0").unwrap().0[1] - rt.presented("history").unwrap().0[1]
    };
    let centered = offset(&rt);
    assert!(centered < -100.0);
    // Close after the center has moved, but before the filtered response arrives.
    rt.update(|_, tx| tx.scroll_to_instant("history", 0.0, 0.0));
    for _ in 0..15 {
        rt.frame(0.016);
    }
    assert!((offset(&rt) - centered).abs() > 100.0);
    let (x, y) = rt.find("history-hit-s-row-0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.update(|s, tx| change_filter(s, tx, "hidden"));
    for _ in 0..15 {
        rt.frame(0.016);
    }
    assert_centered(&rt, "before closing the search");
    let (x, y) = rt.find("history-search-close").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..15 {
        rt.frame(0.016);
    }
    assert!(rt.state.transcript_display.search_highlight.is_none());
    assert!((offset(&rt) - centered).abs() <= 2.0);
    install(&mut rt);
    assert!(
        (offset(&rt) - centered).abs() <= 2.0,
        "after close: {centered} -> {}",
        offset(&rt)
    );
}

#[test]
fn audit_chat_resident_search_reuses_only_windows_covering_the_latest_selection() {
    use crate::{chat::reader, timeline::Timeline, transport::Event};
    use codenomad_client::recovery::demand::Target;
    use rune::{Env, Runtime};

    // row-1 is at 13. Place the original target on the retained side of each cut.
    for (range, close, more) in [
        (0..30, false, false),
        (0..13, false, true),
        (0..13, true, true),
        (0..14, false, true),
        (0..14, true, true),
        (13..30, false, true),
        (0..14, false, false),
    ] {
        let mut s = at_user_window_start();
        let (mut reader, lane) = reader::Reader::open();
        reader.install(false);
        s.reader = Some(reader);
        s.can_older = false;
        s.messages = (0..30).map(|i| user_row(&format!("row-{i}"))).collect();
        s.messages.rotate_right(12);
        let leading = range.start > 0;
        if leading {
            s.messages.swap(12, 14);
        }
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        s.transcript_display.messages.seed_backend(backend);
        crate::settings::fixture_transcript(
            &mut s,
            serde_json::json!({"showMessageTimeline":false}),
        );
        Timeline::fixture_search_result(&mut s, 2);
        let mut rt = Runtime::new(s, crate::view, (900.0, 600.0), Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        let settle = |rt: &mut Runtime<crate::State>| {
            for _ in 0..20 {
                rt.frame(0.016);
            }
        };
        let click = |rt: &mut Runtime<crate::State>, key: &str| {
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            settle(rt);
        };
        settle(&mut rt);
        click(&mut rt, "history-hit-s-row-0");
        rt.update(|s, tx| change_filter(s, tx, "hidden"));
        let pending = lane.demand.current();
        assert_eq!(pending.target, Some(Target::Around("row-0".into())));
        click(&mut rt, "history-hit-s-row-1");
        assert_eq!(lane.demand.current(), pending);
        let [_, top, _, h] = rt.presented("history").unwrap().0;
        let centered = |rt: &Runtime<crate::State>| {
            rt.elements().iter().any(|e| {
                e.key.as_deref() == Some("history-search-match")
                    && e.path.contains("/row-1/")
                    && (e.rect[1] + e.rect[3] / 2.0 - top - h / 2.0).abs() <= 2.0
            })
        };
        assert!(centered(&rt));
        if close {
            click(&mut rt, "history-search-close");
        }
        let before = rt.presented("row-1").unwrap().0[1];
        let page = crate::history::Page {
            rows: rt.state.messages.clone(),
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        };
        let deliver = |rt: &mut Runtime<crate::State>, page| {
            lane.events
                .try_send((
                    lane.demand.current().generation,
                    0,
                    Event::ReaderSync { page, version: 1 },
                ))
                .unwrap();
            settle(rt);
        };
        if range.len() < page.rows.len() {
            let mut short = page.clone();
            short.rows = page.rows[range.clone()].to_vec();
            short.newer = (more && !leading).then(|| "more".into());
            short.older = leading.then(|| "older".into());
            deliver(&mut rt, short);
            if !more {
                assert_eq!(lane.demand.current(), pending);
                assert_eq!(rt.state.messages.len(), range.len());
                assert!(rt.presented("row-1").is_some());
                continue;
            }
            assert_eq!(
                lane.demand.current().target,
                Some(Target::Around("row-1".into())),
                "range={range:?}, closed={close}"
            );
            assert_eq!(rt.state.messages.len(), 30);
        }
        deliver(&mut rt, page.clone());
        assert_eq!(
            lane.demand.current().generation,
            pending.generation + u64::from(more)
        );
        assert!((rt.presented("row-1").unwrap().0[1] - before).abs() <= 2.0);
        assert_eq!(centered(&rt), !close);
        if more {
            continue;
        }
        rt.update(|s, tx| change_filter(s, tx, "collapsed"));
        let refresh = lane.demand.current();
        click(&mut rt, "history-search-close");
        click(&mut rt, "oldest");
        let first = rt.presented("row-18").unwrap().0[1];
        assert!((first - top).abs() <= 2.0);
        deliver(&mut rt, page);
        assert_eq!(lane.demand.current(), refresh);
        assert!((rt.presented("row-18").unwrap().0[1] - first).abs() <= 2.0);
    }
}
