use super::*;

#[test]
fn search_next_and_prev_result_honor_defaults_overrides_disable_and_tooltips() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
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
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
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
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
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
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
    let mk = |message: &str, kind: MarkerKind, ord: u64| crate::timeline::Marker {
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
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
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
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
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

#[test]
fn settled_search_does_not_hijack_pending_rail_or_paging_jump() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
    s.transcript_display.timeline.online = true;
    s.messages = vec![
        crate::history::decode_message(&serde_json::json!({
            "id": "m-1",
            "type": "user",
            "text": "needle match"
        }))
        .unwrap()
        .into(),
    ];
    s.phase = crate::Phase::Ready;
    let (cmd_tx, cmd_rx) = bounded(2);
    s.commands = Some(cmd_tx);
    let make_results = || Ranked::Ranked {
        version: 1,
        capped: false,
        examined_before: 0,
        exclusions: Vec::new(),
        page: Page {
            hits: vec![Hit {
                session: "here".into(),
                message: "m-1".into(),
                role: "user".into(),
                part: 0,
                kind: Kind::Text,
                excerpt: "needle match".into(),
            }],
            cursor: None,
            scanned: 1,
            skipped: 0,
        },
    };
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        // Put a remote rail jump in flight while search completes.
        crate::timeline::owner(s)
            .markers
            .push(crate::timeline::Marker::from(
                codenomad_client::timeline::Marker {
                    message: "distant-target",
                    kind: codenomad_client::timeline::MarkerKind::User,
                    ordinal: 0,
                    continued: false,
                    omitted_before: false,
                    tool_name: None,
                },
            ));
        crate::timeline::navigation::select(s, "distant-target:User:0:false", tx);
        assert!(crate::timeline::owner(s).jump.has_flight());
        let crate::transport::Command::Anchor(anchor) = cmd_rx.try_recv().unwrap() else {
            panic!("expected anchor")
        };

        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("needle");
        m.text = "needle".into();
        let (cancel, _cancelled) = bounded(1);
        let (out, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        out.try_send(Ok(make_results())).unwrap();
        assert!(poll(s, 0.5, tx));
        assert!(
            state(s).selected.is_none(),
            "settled search must not auto-select over an in-flight rail jump"
        );
        assert!(
            !anchor.cancelled.is_closed(),
            "settled search must not cancel an in-flight rail jump"
        );

        // Once the rail jump is cleared, a fresh search still auto-selects the resident first hit.
        crate::timeline::cancel_jump(s);
        let m = state(s);
        m.auto_placed = None;
        let (cancel, _cancelled) = bounded(1);
        let (out, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        out.try_send(Ok(make_results())).unwrap();
        assert!(poll(s, 1.0, tx));
        assert_eq!(state(s).selected, Some(0));
    });
}

#[test]
fn pairing_loss_takes_timeline_offline_cancels_reads_and_blocks_search_poll() {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    let fence = backend.history_fence();
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
    crate::timeline::owner(&mut s).online = true;
    crate::timeline::owner(&mut s).refresh = false;

    let (scan_cancel, scan_cancelled) = bounded(1);
    let (_scan_out, scan_rx) = bounded(1);
    crate::timeline::owner(&mut s).scan = Some((scan_cancel, scan_rx, fence));
    crate::timeline::owner(&mut s)
        .previews
        .fixture_set_scope(1, Some("m-1".into()));
    assert_eq!(
        crate::timeline::owner(&mut s).previews.active_target(),
        Some("m-1")
    );

    let (page_cancel, page_cancelled) = bounded(1);
    crate::timeline::owner(&mut s).paging =
        Some((page_cancel, crate::transport::HistoryEdge::Before));
    s.paging = true;
    s.transcript_display
        .reading_mut()
        .arm_deferred_passage(("m-1".into(), -12.0));

    let (search_cancel, search_cancelled) = bounded(1);
    let (_search_out, search_complete) = bounded(1);
    let m = state(&mut s);
    m.open = true;
    m.text = "needle".into();
    m.query = TextEdit::new("needle");
    m.flight = Some(Flight {
        _cancel: search_cancel,
        progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
        complete: search_complete,
    });
    m.results = Some(Ranked::Unsupported);
    s.transcript_display.search_highlight = Some(crate::chat::search_hit::SearchHit::new(
        &hit("here", "m-1", Kind::Text, 0),
        "needle",
        false,
    ));

    crate::chat::events::connection::on_pairing_lost(&mut s);

    assert!(!crate::timeline::owner(&mut s).online);
    assert!(crate::timeline::owner(&mut s).refresh);
    assert!(crate::timeline::owner(&mut s).scan.is_none());
    assert!(scan_cancelled.is_closed());
    assert!(
        crate::timeline::owner(&mut s)
            .previews
            .active_target()
            .is_none()
    );
    assert!(crate::timeline::owner(&mut s).paging.is_none());
    assert!(!s.paging);
    assert!(page_cancelled.is_closed());
    assert!(s.transcript_display.reading().deferred_passage.is_none());
    assert!(state(&mut s).flight.is_none());
    assert!(search_cancelled.is_closed());
    assert!(state(&mut s).results.is_none());
    assert!(s.transcript_display.search_highlight.is_none());
    assert_eq!(state(&mut s).due, Some(0.0));

    // Polling search while offline must not start an unauthenticated HTTP request.
    let mut tx = rune::Tx::default();
    assert!(!poll(&mut s, 1.0, &mut tx));
    assert!(state(&mut s).flight.is_none());
    assert_eq!(state(&mut s).due, Some(0.0));

    // Once the connection returns online, search resumes from the armed due slot.
    crate::timeline::first_window_visible(&mut s);
    assert!(crate::timeline::owner(&mut s).online);
    assert!(poll(&mut s, 2.0, &mut tx));
    assert!(state(&mut s).flight.is_some());
    assert!(state(&mut s).due.is_none());
    close(&mut s);
}

#[test]
fn bottom_clamped_user_jump_consumes_inflight_after_first_layout_cycle() {
    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        serde_json::json!({ "showMessageTimeline": false }),
    );
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    crate::timeline::observe(&mut s, &crate::transport::Event::Connected(backend));
    crate::timeline::owner(&mut s).online = true;
    let (mut reader, _lane) = crate::chat::reader::Reader::open();
    reader.install(false);
    s.reader = Some(reader);

    let mut messages: Vec<Row> = (0..8)
        .map(|i| {
            crate::history::decode_message(&serde_json::json!({
                "id": format!("u-{i}"),
                "type": "user",
                "text": "Long transcript paragraph.\n\n".repeat(6),
            }))
            .unwrap()
            .into()
        })
        .collect();
    messages.push(
        crate::history::decode_message(&serde_json::json!({
            "id": "u-last",
            "type": "user",
            "text": "needle match"
        }))
        .unwrap()
        .into(),
    );
    messages.push(
        crate::history::decode_message(&serde_json::json!({
            "id": "a-tail",
            "type": "assistant",
            "time": { "completed": 1 },
            "content": [{ "type": "text", "text": "tail reply" }]
        }))
        .unwrap()
        .into(),
    );
    s.messages = messages;
    s.phase = crate::Phase::Ready;
    s.revision += 1;

    let combined_view = |s: &State, cx: &mut Cx<State>| {
        rune_theme_codenomad::layout::render(cx, |cx| crate::chat::view::chat_view(s, cx))
    };
    let make_results = || Ranked::Ranked {
        version: 1,
        capped: false,
        examined_before: 0,
        exclusions: Vec::new(),
        page: Page {
            hits: vec![Hit {
                session: "here".into(),
                message: "u-last".into(),
                role: "user".into(),
                part: 0,
                kind: Kind::Text,
                excerpt: "needle match".into(),
            }],
            cursor: None,
            scanned: 1,
            skipped: 0,
        },
    };

    let mut rt = Runtime::new(s, combined_view, (900.0, 420.0), Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..20 {
        rt.frame(0.016);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(true));
    let history_rect = rt.presented("history").expect("history presented").0;
    let u_last_rect = rt.presented("u-last").expect("u-last presented").0;
    assert!(
        u_last_rect[1] > history_rect[1] + 20.0,
        "u-last must start bottom-clamped below history top: history={history_rect:?}, u_last={u_last_rect:?}"
    );

    // While jump_user is in flight, both preserve_anchor_in_place and Ctrl+F auto-select stay blocked.
    rt.update(|s, tx| {
        assert!(crate::chat::reading::jump_user(s, true, tx));
        assert_eq!(s.transcript_display.reading().active_jump(), Some("u-last"));
        assert!(s.transcript_display.reading().has_pending_user_jump());

        crate::chat::reader::preserve_anchor_in_place(s);
        assert!(
            !s.reader.as_ref().unwrap().has_pending_scroll(),
            "preserve_anchor_in_place must stay blocked while jump_user is in flight"
        );

        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("needle");
        m.text = "needle".into();
        let (cancel, _cancelled) = bounded(1);
        let (out, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        out.try_send(Ok(make_results())).unwrap();
        assert!(poll(s, 1.0, tx));
        assert!(
            state(s).selected.is_none(),
            "auto_select_resident_first must stay blocked while jump_user is in flight"
        );
    });

    // First layout cycle consumes the in-flight state even with zero scroll movement,
    // while keeping active_jump() intact for subsequent jump_user chaining.
    rt.frame(0.016);
    assert_eq!(
        rt.state.transcript_display.reading().active_jump(),
        Some("u-last")
    );
    assert!(
        !rt.state
            .transcript_display
            .reading()
            .has_pending_user_jump()
    );

    // Without any manual scroll, preserve_anchor_in_place and auto_select_resident_first both work.
    rt.update(|s, _| {
        crate::chat::reader::preserve_anchor_in_place(s);
        assert!(
            s.reader.as_ref().unwrap().has_pending_scroll(),
            "preserve_anchor_in_place must work after bottom-clamped jump_user commits"
        );
    });
    for _ in 0..3 {
        rt.frame(0.016);
    }
    assert!(!rt.state.reader.as_ref().unwrap().defers_scroll());
    assert_eq!(
        rt.state.transcript_display.reading().active_jump(),
        Some("u-last")
    );
    rt.update(|s, tx| {
        let m = state(s);
        m.auto_placed = None;
        m.selected = None;
        let (cancel, _cancelled) = bounded(1);
        let (out, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        out.try_send(Ok(make_results())).unwrap();
        assert!(poll(s, 2.0, tx));
        assert_eq!(
            state(s).selected,
            Some(0),
            "Ctrl+F auto_select_resident_first must work after bottom-clamped jump_user commits"
        );
    });
}
