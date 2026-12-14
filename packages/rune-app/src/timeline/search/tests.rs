use super::*;
use codenomad_client::search::{Hit, Kind};
use rune::{Cx, El, Env, Mods, Runtime};
use rune_theme_codenomad::layout::Layout;

fn hit(session: &str, message: &str, kind: Kind, part: u64) -> Hit {
    Hit {
        session: session.into(),
        message: message.into(),
        role: "assistant".into(),
        kind,
        part,
        excerpt: "Technical needle".into(),
    }
}

#[test]
fn typing_revokes_an_anchor_before_the_reader_drains_and_retry_uses_current_selection() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let (out, commands) = bounded(1);
    let (send, incoming) = bounded(1);
    s.commands = Some(out);
    s.incoming = Some(incoming);
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.016);
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("Old phrase");
        m.query.focused = true;
        m.text = "Old phrase".into();
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: vec![],
            page: Page {
                hits: vec![hit("here", "old", Kind::Tool, 1)],
                ..Page::default()
            },
        });
        select(s, 0, tx);
        tx.focus_when_shown(FOCUS, true);
    });
    rt.frame(0.016);
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.path.contains(FIELD) && el.focused)
    );
    let crate::transport::Command::Anchor(jump) = commands.try_recv().unwrap() else {
        panic!("expected jump")
    };
    send.try_send(crate::transport::Event::AnchorFailed(jump.ticket))
        .unwrap();
    rt.key(KeyEvent {
        key: Key::Text(" changed".into()),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(
        jump.cancelled.is_closed(),
        "the committed edit revokes the ticket before its queued completion"
    );
    rt.update(|s, tx| {
        assert!(crate::poll(s, 1.0, tx));
        super::super::navigation::retry(s, tx);
        assert!(commands.try_recv().is_err());
        assert!(state(s).selected.is_none());
    });
}

#[test]
fn ranked_groups_keep_consecutive_runs_without_reordering() {
    let hits = [
        hit("a", "one", Kind::Text, 0),
        hit("a", "two", Kind::Text, 0),
        hit("b", "three", Kind::Text, 0),
        hit("a", "four", Kind::Text, 0),
    ];
    assert_eq!(super::view::group_starts(&hits), [0, 0, 2, 3]);
}

#[test]
fn an_other_session_preflight_applies_filters_at_completion() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "source".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend.clone()));
    s.chat_title = "Source".into();
    state(&mut s).open = true;
    let (guard, _) = bounded(1);
    let (reply, received) = bounded(1);
    state(&mut s).destination = Some((guard, received));
    backend.session = "other".into();
    let row = crate::history::decode_message(&serde_json::json!({
        "id":"step","type":"assistant","content":[
            {"type":"tool","id":"call","name":"grep","state":{"status":"completed","output":"Needle"}}
        ]
    })).unwrap().into();
    let result = crate::chat::search_hit::SearchHit::new(
        &hit("other", "step", Kind::Tool, 0),
        "Needle",
        false,
    );
    reply
        .try_send(Ok((backend, "Other".into(), "root".into(), result, row)))
        .unwrap();
    let mut rt = Runtime::new(s, view, (900., 600.), Env::new(false, 1.0));
    rt.update(|s, tx| {
        crate::settings::fixture_transcript(
            s,
            serde_json::json!({"toolCallExpansionDefaults":{"tools":{"grep":"hidden"}}}),
        );
        assert!(settle_destination(s, tx));
        assert!(s.transcript_display.timeline.jump.filtered);
        assert!(state(s).open && state(s).destination.is_none());
        assert_eq!(s.chat_title, "Source");
        assert_eq!(
            s.transcript_display
                .timeline
                .backend
                .as_ref()
                .unwrap()
                .session,
            "source"
        );
    });
}

#[test]
fn preview_selection_revokes_a_previous_distant_jump_and_keeps_the_broker_excerpt() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let (out, commands) = bounded(1);
    s.commands = Some(out);
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: vec![],
            page: Page {
                hits: vec![
                    hit("here", "old", Kind::Tool, 1),
                    hit("elsewhere", "other", Kind::Reasoning, 4),
                ],
                ..Page::default()
            },
        });
        select(s, 0, tx);
        let crate::transport::Command::Anchor(jump) = commands.try_recv().unwrap() else {
            panic!("expected jump")
        };
        select(s, 1, tx);
        assert!(jump.cancelled.is_closed() && !super::super::navigation::pending_search(s));
        assert!(s.transcript_display.search_highlight.is_none());
        assert_eq!(
            preview::blocks(
                &hit("elsewhere", "other", Kind::Tool, 1),
                &["Earlier preview prefix".into()]
            )
            .collect::<Vec<_>>(),
            ["Technical needle", "Earlier preview prefix"]
        );
    });
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    rune_theme_codenomad::layout::render(cx, |cx| {
        let mut overlays = Vec::new();
        super::overlay(s, cx, &mut overlays);
        rune_theme_codenomad::layout::with_overlays(
            rune::col().full_width().full_height().children(trigger(s)),
            overlays,
        )
        .key(super::HOST)
    })
}

#[test]
fn the_toolbar_drags_the_search_window_and_resize_keeps_its_close_button_visible() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    let mut rt = Runtime::new(s, view, (900., 600.), Env::new(false, 1.));
    let settle = |rt: &mut Runtime<State>| {
        for _ in 0..12 {
            rt.frame(0.016);
        }
    };
    settle(&mut rt);
    rt.update(|s, tx| {
        state(s).open = true;
        state(s).query.focused = true;
        tx.focus_when_shown(FOCUS, true);
    });
    settle(&mut rt);
    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|el| el.path.contains(FIELD) && el.focused)
    };
    assert!(focused(&rt), "the query has focus before dragging");
    let before = rt.presented("history-search").unwrap().0;
    let [left, top, _, height] = rt.presented("history-search-drag").unwrap().0;
    let (x, y) = (left + 8., top + height / 2.);
    rt.pointer_down(x, y);
    rt.pointer_move(x + 40., y + 80.);
    rt.frame(0.016);
    assert!(
        state(&mut rt.state).drag.is_some(),
        "the title receives the drag"
    );
    assert!(focused(&rt), "dragging must not blur the query field");
    rt.pointer_up(x + 40., y + 80.);
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Text("still focused".into()),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    let dragged = rt.presented("history-search").unwrap().0;
    let model = state(&mut rt.state);
    assert_eq!(model.query.text, "still focused");
    assert!(
        dragged[0] > before[0] + 30. && dragged[1] > before[1] + 70.,
        "before={before:?} after={dragged:?} frame={:?} position={:?}",
        model.frame.0.get(),
        model.position,
    );
    rt.set_viewport((390., 300.), 1.);
    settle(&mut rt);
    let [x, y, w, h] = rt.presented("history-search-close").unwrap().0;
    assert!(
        x >= 0. && y >= 0. && x + w <= 390. && y + h <= 300.,
        "close bounds={:?}",
        [x, y, w, h]
    );
}

#[test]
fn the_short_search_body_scrolls_to_its_cursor_without_moving_the_toolbar() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    // Short viewport well below the 288px results cap while leaving room for one hit row
    // plus the pagination button beneath the two-row Solid-parity header (~102px).
    let mut rt = Runtime::new(s, view, (844., 275.), Env::new(false, 1.));
    rt.update(|s, _| {
        let m = state(s);
        m.open = true;
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: vec![],
            page: Page {
                hits: (0..20)
                    .map(|i| hit("here", &format!("hit-{i}"), Kind::Text, 0))
                    .collect(),
                cursor: Some("older".into()),
                ..Page::default()
            },
        });
    });
    for _ in 0..12 {
        rt.frame(0.016);
    }
    let toolbar = rt.presented("history-search-close").unwrap().0;
    let [_, by, _, bh] = rt.presented("history-search-body").unwrap().0;
    let [rx, ry, rw, rh] = rt.presented("history-search-results").unwrap().0;
    let last_hit = |rt: &Runtime<State>| rt.presented("history-hit-here-hit-19").unwrap().0;
    let more = |rt: &Runtime<State>| rt.presented("history-search-more").unwrap().0;
    assert!(
        last_hit(&rt)[1] >= ry + rh,
        "20th hit must start below the bounded results viewport"
    );
    let [_, top, _, height] = more(&rt);
    assert!(
        top >= by && top + height <= by + bh + 1.,
        "pagination button must remain visible at the bottom of the search body"
    );
    rt.wheel(rx + rw / 2., ry + rh / 2., -3500.);
    for _ in 0..12 {
        rt.frame(0.016);
    }
    let [_, hit_top, _, hit_height] = last_hit(&rt);
    assert!(
        hit_top >= ry && hit_top + hit_height <= ry + rh + 1.,
        "wheeling the bounded results list must scroll the last hit into view"
    );
    assert_eq!(rt.presented("history-search-close").unwrap().0, toolbar);
    let [left, top, width, height] = more(&rt);
    rt.pointer_down(left + width / 2., top + height / 2.);
    rt.pointer_up(left + width / 2., top + height / 2.);
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).cursor.as_deref(), Some("older"));
}

#[test]
fn keyboard_opens_the_search_and_query_edits_revoke_obsolete_results() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "test-session".into();
    backend.workspace = "test-workspace".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.016);
    rt.update(|s, tx| {
        assert!(keys(
            s,
            &KeyEvent {
                key: Key::Command('f'),
                mods: Mods {
                    ctrl: !cfg!(target_os = "macos"),
                    cmd: true,
                    logo: cfg!(target_os = "macos"),
                    ..Default::default()
                }
            },
            tx
        ));
    });
    rt.frame(0.016);
    assert!(
        rt.elements()
            .into_iter()
            .any(|el| el.path.contains(FIELD) && el.role == "textbox" && el.focused)
    );
    rt.update(|s, tx| {
        let model = state(s);
        model.query = TextEdit::new("ab");
        query_changed(s, tx);
        poll(s, tx.clock(), tx);
        assert!(state(s).due.is_none());
        let model = state(s);
        model.text = "obsolete".into();
        model.query = TextEdit::new("Été");
        let (signal, cancelled) = bounded(1);
        let (out, complete) = bounded(1);
        model.flight = Some(Flight {
            _cancel: signal,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        out.try_send(Ok(Ranked::Unsupported)).ok().unwrap();
        query_changed(s, tx);
        poll(s, tx.clock(), tx);
        assert!(cancelled.is_closed() && state(s).results.is_none());
        assert_eq!(state(s).due, Some(tx.clock() + DEBOUNCE));
        assert!(keys(
            s,
            &KeyEvent {
                key: Key::Escape,
                mods: Mods::default()
            },
            tx
        ));
        assert!(!is_open(s));
    });
}

#[test]
fn progressive_batches_render_incrementally_while_searching_indicator_stays_visible() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let progress = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (cancel, _cancelled) = bounded(1);
    let (done_tx, complete) = bounded(1);
    {
        let m = state(&mut s);
        m.open = true;
        m.query = TextEdit::new("terminal");
        m.text = "terminal".into();
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: progress.clone(),
            complete,
        });
    }
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    rt.frame(0.016);
    assert!(rt.find("history-search-searching").is_some());

    // Batch 1 arrives while the search is still running.
    *progress.lock().unwrap() = Some(Page {
        hits: vec![hit("here", "m-0", Kind::Text, 0)],
        cursor: Some("c1".into()),
        scanned: 1024,
        skipped: 0,
    });
    rt.update(|s, tx| assert!(poll(s, 0.5, tx)));
    for _ in 0..6 {
        rt.frame(0.016);
    }
    assert!(
        rt.find("history-search-searching").is_some(),
        "searching indicator must remain visible while streaming incremental batches"
    );
    assert!(
        rt.find("history-hit-here-m-0").is_some(),
        "arrived hits must render before the search finishes"
    );
    let [mx, my, mw, mh] = rt
        .presented("history-search-more")
        .expect("more button renders disabled while pending with cursor")
        .0;
    rt.pointer_down(mx + mw / 2.0, my + mh / 2.0);
    rt.pointer_up(mx + mw / 2.0, my + mh / 2.0);
    rt.frame(0.016);
    assert!(
        state(&mut rt.state).cursor.is_none(),
        "disabled pagination button must ignore clicks while search is still pending"
    );

    // Two fast progress batches arrive before the next poll; latest batch wins without dropping.
    *progress.lock().unwrap() = Some(Page {
        hits: vec![
            hit("here", "m-0", Kind::Text, 0),
            hit("here", "m-1", Kind::Text, 0),
        ],
        cursor: Some("c2".into()),
        scanned: 2048,
        skipped: 0,
    });
    *progress.lock().unwrap() = Some(Page {
        hits: vec![
            hit("here", "m-0", Kind::Text, 0),
            hit("here", "m-1", Kind::Text, 0),
            hit("here", "m-2", Kind::Text, 0),
        ],
        cursor: Some("c3".into()),
        scanned: 3072,
        skipped: 0,
    });
    rt.update(|s, tx| assert!(poll(s, 0.6, tx)));
    for _ in 0..6 {
        rt.frame(0.016);
    }
    assert!(rt.find("history-search-searching").is_some());
    assert!(rt.find("history-hit-here-m-2").is_some());
    assert_eq!(state(&mut rt.state).page().unwrap().scanned, 3072);

    // Final completion clears the searching indicator and enables the pagination button.
    done_tx
        .try_send(Ok(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![
                    hit("here", "m-0", Kind::Text, 0),
                    hit("here", "m-1", Kind::Text, 0),
                    hit("here", "m-2", Kind::Text, 0),
                    hit("here", "m-3", Kind::Text, 0),
                ],
                cursor: Some("c4".into()),
                scanned: 4096,
                skipped: 0,
            },
        }))
        .unwrap();
    rt.update(|s, tx| assert!(poll(s, 0.7, tx)));
    for _ in 0..6 {
        rt.frame(0.016);
    }
    assert!(rt.find("history-search-searching").is_none());
    assert!(rt.find("history-hit-here-m-3").is_some());
    let [mx, my, mw, mh] = rt
        .presented("history-search-more")
        .expect("more button present after settling")
        .0;
    rt.pointer_down(mx + mw / 2.0, my + mh / 2.0);
    rt.pointer_up(mx + mw / 2.0, my + mh / 2.0);
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).cursor.as_deref(), Some("c4"));
}

#[test]
fn clicking_a_resident_search_hit_highlights_the_term_in_transcript() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let user_row: Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-user",
        "type": "user",
        "text": "Open the terminal pane please"
    }))
    .unwrap()
    .into();
    let assistant_row: Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-assistant",
        "type": "assistant",
        "time": {"completed": 1},
        "content": [{"type": "text", "text": "The terminal output is ready."}]
    }))
    .unwrap()
    .into();
    s.messages = vec![user_row, assistant_row];
    s.phase = crate::Phase::Ready;
    s.revision += 1;

    let combined_view = |s: &State, cx: &mut Cx<State>| {
        rune_theme_codenomad::layout::render(cx, |cx| crate::chat::view::chat_view(s, cx))
    };

    let mut rt = Runtime::new(s, combined_view, (900.0, 600.0), Env::new(true, 1.0));
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert!(rt.find("history-search-match").is_none());

    // Open search with two resident hits and no selection yet.
    rt.update(|s, _| {
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("terminal");
        m.text = "terminal".into();
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![
                    Hit {
                        session: "here".into(),
                        message: "m-user".into(),
                        role: "user".into(),
                        part: 0,
                        kind: Kind::Text,
                        excerpt: "Open the terminal pane please".into(),
                    },
                    Hit {
                        session: "here".into(),
                        message: "m-assistant".into(),
                        role: "assistant".into(),
                        part: 0,
                        kind: Kind::Text,
                        excerpt: "The terminal output is ready.".into(),
                    },
                ],
                cursor: None,
                scanned: 2,
                skipped: 0,
            },
        });
    });
    for _ in 0..12 {
        rt.frame(0.016);
    }

    // Clicking the first resident hit must bump s.revision and paint the yellow highlight in the transcript.
    let rev_before = rt.state.revision;
    let [hx, hy, hw, hh] = rt
        .presented("history-hit-here-m-user")
        .expect("first search hit mounted")
        .0;
    rt.pointer_down(hx + hw / 2.0, hy + hh / 2.0);
    rt.pointer_up(hx + hw / 2.0, hy + hh / 2.0);
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert!(
        rt.state.revision > rev_before,
        "selecting a resident hit must increment s.revision so virtual rows rebuild"
    );
    let first_match = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-match"))
        .expect("active yellow highlight must appear in resident user message");
    assert!(
        first_match.path.contains("/m-user/"),
        "highlight must belong to m-user, got {}",
        first_match.path
    );

    // Clicking the second resident hit moves the highlight to the assistant message.
    let [hx2, hy2, hw2, hh2] = rt
        .presented("history-hit-here-m-assistant")
        .expect("second search hit mounted")
        .0;
    rt.pointer_down(hx2 + hw2 / 2.0, hy2 + hh2 / 2.0);
    rt.pointer_up(hx2 + hw2 / 2.0, hy2 + hh2 / 2.0);
    for _ in 0..12 {
        rt.frame(0.016);
    }
    let second_match = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-match"))
        .expect("active yellow highlight must move to resident assistant message");
    assert!(
        second_match.path.contains("/m-assistant/"),
        "highlight must belong to m-assistant, got {}",
        second_match.path
    );

    // Closing search clears the highlight from the virtualized transcript as well.
    let rev_before_close = rt.state.revision;
    rt.update(|s, _| close(s));
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert!(rt.state.revision > rev_before_close);
    assert!(
        rt.find("history-search-match").is_none(),
        "closing search must remove the transcript highlight"
    );
}

#[test]
fn resident_first_hit_auto_selects_once_and_invalidate_does_not_rejump() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let user_row: Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-user",
        "type": "user",
        "text": "Open the terminal pane please"
    }))
    .unwrap()
    .into();
    s.messages = vec![user_row];
    s.phase = crate::Phase::Ready;
    s.revision += 1;

    let combined_view = |s: &State, cx: &mut Cx<State>| {
        rune_theme_codenomad::layout::render(cx, |cx| crate::chat::view::chat_view(s, cx))
    };

    let make_complete = || Ranked::Ranked {
        version: 1,
        capped: false,
        examined_before: 0,
        exclusions: Vec::new(),
        page: Page {
            hits: vec![Hit {
                session: "here".into(),
                message: "m-user".into(),
                role: "user".into(),
                part: 0,
                kind: Kind::Text,
                excerpt: "Open the terminal pane please".into(),
            }],
            cursor: None,
            scanned: 1,
            skipped: 0,
        },
    };

    let mut rt = Runtime::new(s, combined_view, (900.0, 600.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        crate::preview::toggle_active_session(s, tx);
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("terminal");
        m.text = "terminal".into();
        m.results = Some(make_complete());
        auto_select_resident_first(s, tx);
        assert!(crate::preview::is_showing_for_active_session(s));
        assert!(state(s).selected.is_none());
        crate::preview::close_active(s, tx);
    });
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("terminal");
        m.text = "terminal".into();
        let (cancel, _cancelled) = bounded(1);
        let (done_tx, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        done_tx.try_send(Ok(make_complete())).unwrap();
        assert!(poll(s, 0.5, tx));
    });
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert_eq!(state(&mut rt.state).selected, Some(0));
    assert!(
        rt.find("history-search-match").is_some(),
        "settling on a resident first hit must auto-highlight it once"
    );

    // After history invalidation / reconnect, completing the same query must NOT jump again.
    rt.update(|s, tx| {
        invalidate(s);
        let m = state(s);
        m.due = None;
        let (cancel, _cancelled) = bounded(1);
        let (done_tx, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        done_tx.try_send(Ok(make_complete())).unwrap();
        assert!(poll(s, 1.0, tx));
    });
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert_eq!(
        state(&mut rt.state).selected,
        None,
        "invalidate must preserve auto_placed so reconnect does not yank the reader back"
    );
    assert!(rt.find("history-search-match").is_none());

    // Changing the query clears auto_placed so a fresh query highlights its resident first hit again.
    rt.update(|s, tx| {
        state(s).query = TextEdit::new("pane");
        query_changed(s, tx);
        let m = state(s);
        m.due = None;
        let (cancel, _cancelled) = bounded(1);
        let (done_tx, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        done_tx.try_send(Ok(make_complete())).unwrap();
        assert!(poll(s, 1.5, tx));
    });
    for _ in 0..12 {
        rt.frame(0.016);
    }
    assert_eq!(state(&mut rt.state).selected, Some(0));
    assert!(rt.find("history-search-match").is_some());
}

#[test]
fn search_next_and_prev_result_honor_defaults_overrides_disable_and_tooltips() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let first: Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-1",
        "type": "user",
        "text": "alpha match one"
    }))
    .unwrap()
    .into();
    let second: Row = crate::history::decode_message(&serde_json::json!({
        "id": "m-2",
        "type": "assistant",
        "time": {"completed": 1},
        "content": [{"type": "text", "text": "alpha match two"}]
    }))
    .unwrap()
    .into();
    s.messages = vec![first, second];
    s.phase = crate::Phase::Ready;
    s.revision += 1;

    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    rt.frame(0.016);
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("alpha");
        m.query.focused = true;
        m.text = "alpha".into();
        m.selected = Some(0);
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![
                    Hit {
                        session: "here".into(),
                        message: "m-1".into(),
                        role: "user".into(),
                        part: 0,
                        kind: Kind::Text,
                        excerpt: "alpha match one".into(),
                    },
                    Hit {
                        session: "here".into(),
                        message: "m-2".into(),
                        role: "assistant".into(),
                        part: 0,
                        kind: Kind::Text,
                        excerpt: "alpha match two".into(),
                    },
                ],
                cursor: None,
                scanned: 2,
                skipped: 0,
            },
        });
        tx.focus_when_shown(FOCUS, true);
    });
    for _ in 0..6 {
        rt.frame(0.016);
    }
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.path.contains(FIELD) && el.focused),
        "history search input should be focused before shortcut dispatch"
    );

    // Default Enter moves forward (0 -> 1) and Shift+Enter moves backward (1 -> 0).
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(1));
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(0));

    // Custom overrides remap navigation keys and update nav button tooltips.
    rt.update(|s, _| {
        crate::settings::fixture_shortcuts(
            s,
            serde_json::json!({
                "search-next-result": [{"key": "F3"}],
                "search-prev-result": [{"key": "F4"}]
            }),
        );
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let prev_help = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-prev"))
        .and_then(|el| el.help);
    let next_help = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-next"))
        .and_then(|el| el.help);
    assert!(
        prev_help.as_deref().is_some_and(|h| h.contains("(F4)")),
        "prev button tooltip must reflect search-prev-result override, got {prev_help:?}"
    );
    assert!(
        next_help.as_deref().is_some_and(|h| h.contains("(F3)")),
        "next button tooltip must reflect search-next-result override, got {next_help:?}"
    );

    // Old Enter no longer moves; custom F3 moves forward and F4 moves backward.
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(0));
    rt.key(KeyEvent {
        key: Key::Function(3),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(1));
    rt.key(KeyEvent {
        key: Key::Function(4),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(0));

    // Physical-key slot overrides (e.g. Ctrl+Shift+7 -> Digit7 sending '&') work while the query
    // input is focused because search navigation runs in panel on_key_preview before TextInput strips
    // physical_key.
    rt.update(|s, _| {
        crate::settings::fixture_shortcuts(
            s,
            serde_json::json!({
                "search-next-result": [{"key": "Digit7", "ctrl": true, "shift": true}],
                "search-prev-result": [{"key": "F4"}]
            }),
        );
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    rt.key_with(
        KeyEvent {
            key: Key::Command('&'),
            mods: Mods {
                ctrl: true,
                shift: true,
                cmd: !cfg!(target_os = "macos"),
                ..Mods::default()
            },
        },
        rune::PhysicalKeyCode::Digit7,
        Some('7'),
    );
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(1));
    rt.key(KeyEvent {
        key: Key::Function(4),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(0));

    // When both directions share a chord, Previous wins dispatch so Next does not advertise it.
    rt.update(|s, _| {
        crate::settings::fixture_shortcuts(
            s,
            serde_json::json!({
                "search-next-result": [{"key": "F3"}],
                "search-prev-result": [{"key": "F3"}]
            }),
        );
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let prev_help = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-prev"))
        .and_then(|el| el.help);
    let next_help = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-next"))
        .and_then(|el| el.help);
    assert!(
        prev_help.as_deref().is_some_and(|h| h.contains("(F3)")),
        "prev button should advertise shared chord, got {prev_help:?}"
    );
    assert!(
        next_help.as_deref().is_none_or(|h| !h.contains("(F3)")),
        "next button must not advertise chord shadowed by prev, got {next_help:?}"
    );

    // Remapping search-next-result to ArrowDown must not steal Down from the scope combobox.
    rt.update(|s, _| {
        crate::settings::fixture_shortcuts(
            s,
            serde_json::json!({
                "search-next-result": [{"key": "ArrowDown"}],
                "search-prev-result": [{"key": "ArrowUp"}]
            }),
        );
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let [sx, sy, sw, sh] = rt
        .presented("history-search-scope-trigger")
        .expect("scope trigger presented")
        .0;
    rt.pointer_down(sx + sw / 2.0, sy + sh / 2.0);
    rt.pointer_up(sx + sw / 2.0, sy + sh / 2.0);
    rt.frame(0.016);
    assert!(state(&mut rt.state).scope_open);
    let selected_before = state(&mut rt.state).selected;
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(
        state(&mut rt.state).selected,
        selected_before,
        "Down in the scope combobox must not trigger search-next-result"
    );
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(!state(&mut rt.state).scope_open);
    // Re-focus query input before the disable check.
    rt.update(|_, tx| tx.focus_when_shown(FOCUS, true));
    for _ in 0..4 {
        rt.frame(0.016);
    }

    // Explicit disable ([]) disables search navigation keys and removes chords from both tooltips.
    rt.update(|s, _| {
        crate::settings::fixture_shortcuts(
            s,
            serde_json::json!({
                "search-next-result": [],
                "search-prev-result": []
            }),
        );
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    let prev_help = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-prev"))
        .and_then(|el| el.help);
    let next_help = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-next"))
        .and_then(|el| el.help);
    assert_eq!(
        prev_help.as_deref(),
        Some(crate::strings::t("messageSection.search.previousAriaLabel")),
        "disabled prev tooltip must keep plain label without chord"
    );
    assert_eq!(
        next_help.as_deref(),
        Some(crate::strings::t("messageSection.search.nextAriaLabel")),
        "disabled next tooltip must keep plain label without chord"
    );
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key(KeyEvent {
        key: Key::Function(3),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).selected, Some(0));

    // Down on the closed, focused scope trigger stays with the combobox too. It may change
    // scope (restarting the search), but must not step to the next hit.
    rt.update(|s, _| {
        crate::settings::fixture_shortcuts(
            s,
            serde_json::json!({ "search-next-result": [{"key": "ArrowDown"}] }),
        );
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| tx.focus("history-search-scope-trigger", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Down,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_ne!(
        state(&mut rt.state).selected,
        Some(1),
        "Down on the closed scope trigger must not trigger search-next-result"
    );
}

#[test]
fn dropped_search_preview_and_destination_channels_surface_errors_instead_of_hanging() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.text = "needle".into();
        m.query = TextEdit::new("needle");
        let (cancel, _cancelled) = bounded(1);
        let (out, complete) = bounded(1);
        drop(out);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        assert!(poll(s, 0.5, tx));
        assert!(state(s).flight.is_none());
        assert!(state(s).error);

        let (p_cancel, _p_cancelled) = bounded(1);
        let (p_out, p_inbox) = bounded(1);
        drop(p_out);
        state(s).preview.fixture_flight(p_cancel, p_inbox);
        assert!(preview::poll(s));
        assert!(!state(s).preview.pending());
        assert!(state(s).preview.failed);

        let (d_cancel, _d_cancelled) = bounded(1);
        let (d_out, d_inbox) = bounded(1);
        drop(d_out);
        state(s).destination = Some((d_cancel, d_inbox));
        assert!(settle_destination(s, tx));
        assert!(state(s).destination.is_none());
        assert!(state(s).open_error);
    });
}

#[test]
fn pressing_next_during_debounce_flushes_valid_query_immediately() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("terminal");
        query_changed(s, tx);
        assert!(state(s).due.is_some_and(|d| d > 0.0));
        move_match(s, tx, true);
        assert_eq!(state(s).due, Some(0.0));

        // Queries below the minimum length must remain unscheduled.
        state(s).query = TextEdit::new("ab");
        query_changed(s, tx);
        let before = state(s).due;
        move_match(s, tx, true);
        assert_eq!(state(s).due, before);
    });
}

#[test]
fn indexed_marker_match_handles_exact_kind_fallback_and_large_marker_lists() {
    use codenomad_client::timeline::MarkerKind;
    use rune_theme_codenomad::timeline::SearchMark;

    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    let mk = |message: &str, kind: MarkerKind, ord: u64| super::super::Marker {
        id: format!("{message}:{kind:?}:{ord}:false"),
        message: message.into(),
        kind,
        ordinal: ord,
        continued: false,
        omitted_before: false,
        tool: None,
        pending: false,
    };
    let mut markers = Vec::with_capacity(5_020);
    // Message with both text and tool markers: text hit must NOT mark tool markers.
    markers.push(mk("mixed", MarkerKind::Assistant, 0));
    for i in 0..20 {
        markers.push(mk("mixed", MarkerKind::Tool, i));
    }
    // Message where tool hit has no visible Tool marker: falls back to its Assistant marker.
    markers.push(mk("fallback", MarkerKind::Assistant, 0));
    // Filler markers to exercise large-transcript lookup.
    for i in 0..5_000 {
        markers.push(mk(&format!("fill-{i}"), MarkerKind::Tool, 0));
    }
    s.transcript_display.timeline.markers = markers;
    let m = state(&mut s);
    m.open = true;
    m.text = "needle".into();
    m.selected = Some(0);
    m.results = Some(Ranked::Ranked {
        version: 1,
        capped: false,
        examined_before: 0,
        exclusions: Vec::new(),
        page: Page {
            hits: vec![
                hit("here", "mixed", Kind::Text, 0),
                hit("here", "fallback", Kind::Tool, 1),
                hit("other", "fill-0", Kind::Tool, 0),
            ],
            cursor: None,
            scanned: 3,
            skipped: 0,
        },
    });
    assert_eq!(
        marker_match(&s, &s.transcript_display.timeline.markers[0]),
        SearchMark::Active
    );
    assert_eq!(
        marker_match(&s, &s.transcript_display.timeline.markers[1]),
        SearchMark::None
    );
    assert_eq!(
        marker_match(&s, &s.transcript_display.timeline.markers[21]),
        SearchMark::Match
    );
    assert_eq!(
        marker_match(&s, &s.transcript_display.timeline.markers[22]),
        SearchMark::None
    );
    // Scanning all 5,022 markers reuses the cached index in O(1) per marker.
    let mut matched = 0usize;
    for marker in &s.transcript_display.timeline.markers {
        if marker_match(&s, marker) != SearchMark::None {
            matched += 1;
        }
    }
    assert_eq!(matched, 2);
}

#[test]
fn history_search_toggle_honors_enter_space_and_ignores_modified_enter() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(false, 1.0));
    for _ in 0..4 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| tx.focus("history-search-toggle", true));
    rt.frame(0.016);

    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.016);
    assert!(
        !is_open(&rt.state),
        "Ctrl+Enter on history-search-toggle must not open search"
    );

    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(
        is_open(&rt.state),
        "Space on history-search-toggle must open search"
    );

    rt.update(|_, tx| tx.focus("history-search-toggle", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(
        !is_open(&rt.state),
        "Enter on history-search-toggle must close search"
    );
}

#[test]
fn history_search_nav_keeps_input_focus_and_escape_respects_ime_and_modifiers() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(false, 1.0));
    rt.frame(0.016);
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.text = "needle".into();
        m.query = TextEdit::new("needle");
        m.query.focused = true;
        m.selected = Some(0);
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![
                    hit("here", "m-0", Kind::Text, 0),
                    hit("here", "m-1", Kind::Text, 0),
                ],
                cursor: None,
                scanned: 2,
                skipped: 0,
            },
        });
        tx.focus_when_shown(FOCUS, true);
    });
    for _ in 0..4 {
        rt.frame(0.016);
    }
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("history-search-row") && el.role == "search"),
        "history-search-row must expose the search landmark role"
    );
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.path.contains(FIELD) && el.focused),
        "history search input should be focused"
    );

    // Clicking next/prev steps matches without stealing focus from history-search-query.
    for (btn_key, expected) in [
        ("history-search-next", Some(1)),
        ("history-search-prev", Some(0)),
    ] {
        let [bx, by, bw, bh] = rt
            .presented(btn_key)
            .unwrap_or_else(|| panic!("{btn_key} presented"))
            .0;
        rt.pointer_down(bx + bw / 2.0, by + bh / 2.0);
        rt.pointer_up(bx + bw / 2.0, by + bh / 2.0);
        rt.frame(0.016);
        assert_eq!(state(&mut rt.state).selected, expected);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.path.contains(FIELD) && el.focused),
            "clicking {btn_key} must keep focus in history-search-query"
        );
    }

    // Escape during IME preedit must not close history search.
    rt.ime(rune::Ime::Preedit("かな".into(), None, Vec::new()));
    rt.frame(0.016);
    assert!(
        state(&mut rt.state).query.is_composing(),
        "history search input must be composing during IME preedit"
    );
    let plain_escape = KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    };
    rt.key(plain_escape.clone());
    rt.key_up(plain_escape.clone());
    rt.frame(0.016);
    assert!(
        is_open(&rt.state),
        "Escape during IME preedit must not close history search"
    );

    rt.ime(rune::Ime::Preedit(String::new(), None, Vec::new()));
    rt.frame(0.016);
    assert!(
        !state(&mut rt.state).query.is_composing(),
        "empty preedit must leave composition"
    );

    // Modified Escape must not close history search; re-focus before testing plain Escape
    // because unhandled Escape blurs the underlying TextEdit.
    let ctrl_escape = KeyEvent {
        key: Key::Escape,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    };
    rt.key(ctrl_escape.clone());
    rt.key_up(ctrl_escape);
    rt.frame(0.016);
    assert!(
        is_open(&rt.state),
        "Ctrl+Escape must not close history search"
    );

    rt.update(|s, tx| {
        state(s).query.focused = true;
        tx.focus_when_shown(FOCUS, true);
    });
    rt.frame(0.016);
    rt.key(plain_escape.clone());
    rt.key_up(plain_escape);
    rt.frame(0.016);
    assert!(
        !is_open(&rt.state),
        "plain Escape must close history search"
    );
}
