use super::*;
use codenomad_client::search::{Hit, Kind};
use rune::{Cx, El, Env, Runtime};
use rune_theme_codenomad::layout::Layout;

fn view(s: &State, cx: &mut Cx<State>) -> El {
    rune_theme_codenomad::layout::render(cx, |cx| {
        let mut overlays = Vec::new();
        super::overlay(s, cx, &mut overlays);
        rune_theme_codenomad::layout::with_overlays(
            rune::col()
                .full_width()
                .full_height()
                .children(super::trigger(s)),
            overlays,
        )
        .key(super::HOST)
    })
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..12 {
        rt.frame(0.016);
    }
}

fn hit(session: &str, message: &str, kind: Kind, excerpt: &str) -> Hit {
    Hit {
        session: session.into(),
        message: message.into(),
        role: "assistant".into(),
        part: 0,
        kind,
        excerpt: excerpt.into(),
    }
}

fn connected_state() -> (State, crate::backend::Backend) {
    let mut s = crate::init();
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.session = "here".into();
    super::super::observe(&mut s, &crate::transport::Event::Connected(backend.clone()));
    s.transcript_display.timeline.online = true;
    (s, backend)
}

fn search_with_hits(count: usize) -> State {
    let (mut s, mut backend) = connected_state();
    backend.session = "s".into();
    s.transcript_display.timeline.backend = Some(backend);
    fixture_hits(&mut s, count);
    s
}

#[test]
fn audit_chat_retry_revokes_the_jump_from_partial_results() {
    let mut s = search_with_hits(1);
    let (send, commands) = bounded(1);
    s.commands = Some(send);
    let mut rt = Runtime::new(s, view, (900., 600.), Env::new(false, 1.));
    rt.update(|s, tx| {
        select(s, 0, tx);
        state(s).error = true; // A later batch failed after the first hit was selected.
    });
    let crate::transport::Command::Anchor(jump) = commands.try_recv().unwrap() else {
        panic!("expected a distant jump")
    };
    settle(&mut rt);
    let (x, y) = rt.find("history-search-retry").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(state(&mut rt.state).page().is_none());
    assert!(
        jump.cancelled.is_closed(),
        "retry left the discarded hit in flight"
    );
    assert!(rt.state.transcript_display.search_highlight.is_none());
}

#[test]
fn audit_chat_previous_from_query_reveals_the_last_result() {
    let mut s = search_with_hits(20);
    s.messages.push(
        crate::history::decode_message(&serde_json::json!({
            "id":"row-19","type":"user","text":"Long matching row 19"
        }))
        .unwrap()
        .into(),
    );
    let mut rt = Runtime::new(s, view, (900., 600.), Env::new(false, 1.));
    rt.update(open);
    settle(&mut rt);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: rune::Mods {
            shift: true,
            ..Default::default()
        },
    });
    settle(&mut rt);
    assert_eq!(state(&mut rt.state).selected, Some(19));
    let [_, top, _, height] = rt.presented("history-search-results").unwrap().0;
    let [_, y, _, h] = rt.presented("history-hit-s-row-19").unwrap().0;
    assert!(
        y < top + height && y + h > top,
        "selected result is outside the list: y={y}, top={top}, height={height}"
    );
}

#[test]
fn search_window_surfaces_match_counter_and_tooltips_hold_in_light_and_dark() {
    let inspect = |dark: bool| {
        let (mut s, _) = connected_state();
        let m = state(&mut s);
        m.open = true;
        m.text = "needle".into();
        m.query = TextEdit::new("needle");
        m.selected = Some(1);
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![
                    hit("here", "m-0", Kind::Text, "First needle match"),
                    hit("here", "m-1", Kind::Text, "Second needle match"),
                    hit("here", "m-2", Kind::Tool, "Third needle match"),
                ],
                cursor: None,
                scanned: 12,
                skipped: 0,
            },
        });
        let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let panel = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search"))
            .expect("history-search floating panel mounted");
        assert_eq!(panel.role, "region");
        assert_eq!(panel.radius, 0.0, "history-search window must stay square");
        assert!(panel.fill.a > 0.0, "history-search must paint overlay fill");
        assert!(
            panel.border_color.is_some(),
            "history-search window must have a visible border (dark={dark})"
        );
        let overlay_fill = panel.fill;

        let toolbar = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-toolbar"))
            .expect("history-search-toolbar mounted");
        let search_row = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-row"))
            .expect("history-search-row mounted");
        assert_eq!(
            toolbar.fill, overlay_fill,
            "history-search toolbar must use surface-overlay fill (dark={dark})"
        );
        assert!(
            toolbar.border_color.is_some(),
            "history-search toolbar must separate rows with a horizontal hairline (dark={dark})"
        );
        let search_row_fill = search_row.fill;
        assert_ne!(
            search_row_fill, overlay_fill,
            "history-search row must paint surface-field distinct from overlay surface (dark={dark})"
        );
        let two_row_height = toolbar.rect[3] + search_row.rect[3];
        assert!(
            (98.0..=116.0).contains(&two_row_height),
            "two-row history search height must stay near ~100-110px (dark={dark}), got {two_row_height}"
        );

        let query_field = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(FIELD))
            .expect("query field mounted");
        assert_eq!(
            query_field.border_color, None,
            "history-search input must be borderless inside the field row (dark={dark})"
        );
        assert!(
            query_field.rect[2] < search_row.rect[2] && query_field.rect[3] >= 20.0,
            "search query input must sit inside the search row beside the icon (dark={dark}): field={:?} row={:?}",
            query_field.rect,
            search_row.rect
        );
        let technical_cb = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-technical"))
            .expect("technical checkbox mounted");
        let tech_prefix = format!("{}/", technical_cb.path);
        let tech_label = elements
            .iter()
            .find(|el| el.path.starts_with(&tech_prefix) && el.text.is_some())
            .expect("technical checkbox label");
        let tech_ink = tech_label.text_color.expect("technical checkbox label ink");
        if dark {
            assert!(
                tech_ink.r > 0.55 && tech_ink.g > 0.55 && tech_ink.b > 0.55,
                "checkbox label must be white in dark mode: {tech_ink:?}"
            );
        } else {
            assert!(
                tech_ink.r < 0.25 && tech_ink.g < 0.25 && tech_ink.b < 0.25,
                "checkbox label must use primary dark ink in light mode: {tech_ink:?}"
            );
        }
        assert!(
            tech_label.rect[3] >= 18.0,
            "checkbox label line height must match 14px text (dark={dark}): {:?}",
            tech_label.rect
        );
        let query_field_fill = search_row_fill;

        assert!(
            panel.rect[0] <= 16.0,
            "history-search window must align to the left of the transcript (dark={dark}): {:?}",
            panel.rect
        );

        let count = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-count"))
            .expect("match counter label mounted");
        assert_eq!(count.role, "status");
        assert_eq!(
            count.radius, 0.0,
            "match counter must be plain text, not a pill badge"
        );
        assert_eq!(
            count.fill.a, 0.0,
            "match counter must not paint a blue pill background"
        );
        assert_eq!(
            count.text.as_deref(),
            Some("2 / 3"),
            "match counter must display active/total index"
        );

        for key in [
            "history-search-close",
            "history-search-prev",
            "history-search-next",
        ] {
            let control = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} mounted"));
            assert!(
                control.help.as_deref().is_some_and(|tip| !tip.is_empty()),
                "{key} must expose a hover tooltip"
            );
        }

        assert!(
            elements.iter().any(|el| {
                el.key.as_deref() == Some("history-search-progress") && el.role == "status"
            }),
            "search progress caption must carry status role"
        );

        (overlay_fill, query_field_fill)
    };

    let (light_overlay, light_field) = inspect(false);
    let (dark_overlay, dark_field) = inspect(true);
    assert_ne!(
        light_overlay, dark_overlay,
        "overlay surface must adapt across themes"
    );
    assert_ne!(
        light_field, dark_field,
        "field surface must adapt across themes"
    );

    // Matching timeline markers map to Active (selected hit) / Match (other hits) / None.
    let (mut s, _) = connected_state();
    let mk = |message: &str, kind: codenomad_client::timeline::MarkerKind| super::super::Marker {
        id: format!("{message}:{kind:?}:0:false"),
        message: message.into(),
        kind,
        ordinal: 0,
        continued: false,
        omitted_before: false,
        tool: None,
        pending: false,
    };
    let m0 = mk("m-0", codenomad_client::timeline::MarkerKind::Assistant);
    let m1 = mk("m-1", codenomad_client::timeline::MarkerKind::Assistant);
    let m2 = mk("m-2", codenomad_client::timeline::MarkerKind::Tool);
    let m3 = mk("m-3", codenomad_client::timeline::MarkerKind::User);
    s.transcript_display.timeline.markers = vec![m0.clone(), m1.clone(), m2.clone(), m3.clone()];
    let m = state(&mut s);
    m.open = true;
    m.text = "needle".into();
    m.selected = Some(1);
    m.results = Some(Ranked::Ranked {
        version: 1,
        capped: false,
        examined_before: 0,
        exclusions: Vec::new(),
        page: Page {
            hits: vec![
                hit("here", "m-0", Kind::Text, "First"),
                hit("here", "m-1", Kind::Text, "Second"),
                hit("here", "m-2", Kind::Tool, "Third"),
                hit("other-session", "m-3", Kind::Text, "Other session"),
            ],
            cursor: None,
            scanned: 4,
            skipped: 0,
        },
    });
    assert_eq!(
        marker_match(&s, &m0),
        rune_theme_codenomad::timeline::SearchMark::Match
    );
    assert_eq!(
        marker_match(&s, &m1),
        rune_theme_codenomad::timeline::SearchMark::Active
    );
    assert_eq!(
        marker_match(&s, &m2),
        rune_theme_codenomad::timeline::SearchMark::Match
    );
    assert_eq!(
        marker_match(&s, &m3),
        rune_theme_codenomad::timeline::SearchMark::None
    );
}

#[test]
fn search_status_notes_and_error_alerts_use_semantic_roles_and_ink() {
    for dark in [false, true] {
        let (mut s, _) = connected_state();
        let m = state(&mut s);
        m.open = true;
        m.text = "a".into();
        m.query = TextEdit::new("a");
        m.error = true;
        let (cancel, _cancelled) = bounded(1);
        let (_out, complete) = bounded(1);
        m.flight = Some(Flight {
            _cancel: cancel,
            progress: std::sync::Arc::new(std::sync::Mutex::new(None)),
            complete,
        });
        m.results = Some(Ranked::Unsupported);
        s.transcript_display.timeline.jump.filtered = true;

        let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();

        let min_chars = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-min-chars"))
            .expect("min-chars hint mounted");
        assert_eq!(min_chars.role, "status");
        assert_eq!(min_chars.radius, 0.0);

        let search_error = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-error"))
            .expect("history-search-error mounted");
        let filtered_alert = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-filtered"))
            .expect("history-search-filtered mounted");
        assert_eq!(search_error.role, "alert");
        assert_eq!(filtered_alert.role, "alert");
        let error_ink = search_error.text_color.expect("search error ink");
        assert_eq!(
            filtered_alert.text_color,
            Some(error_ink),
            "search alerts must share semantic error ink (dark={dark})"
        );

        for note_key in ["history-search-searching", "history-search-unsupported"] {
            let note = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(note_key))
                .unwrap_or_else(|| panic!("{note_key} mounted"));
            assert_eq!(note.role, "status", "{note_key} must use status role");
            assert_eq!(note.radius, 0.0, "{note_key} must not use pill radius");
            let note_prefix = format!("{}/", note.path);
            let ink = note.text_color.or_else(|| {
                elements
                    .iter()
                    .find(|el| el.path.starts_with(&note_prefix) && el.text_color.is_some())
                    .and_then(|el| el.text_color)
            });
            assert!(
                ink.is_some(),
                "{note_key} must render visible status text color"
            );
            assert_ne!(
                ink,
                Some(error_ink),
                "{note_key} must use muted ink, not error ink"
            );
        }

        // RestartRequired inset row + Fresh search action
        rt.update(|s, _| {
            let m = state(s);
            m.flight = None;
            m.error = false;
            m.results = Some(Ranked::RestartRequired);
            s.transcript_display.timeline.jump.filtered = false;
        });
        settle(&mut rt);
        let restart_els = rt.elements();
        let restart_row = restart_els
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-restart-row"))
            .expect("restart row mounted");
        assert_eq!(restart_row.radius, 0.0);
        assert!(
            restart_row.fill.a > 0.0,
            "restart row uses inset surface fill"
        );
        assert!(
            restart_els
                .iter()
                .any(|el| el.key.as_deref() == Some("history-search-fresh") && el.role == "button"),
            "fresh search action button mounted"
        );

        // Empty search results note
        rt.update(|s, _| {
            state(s).results = Some(Ranked::Ranked {
                version: 1,
                capped: false,
                examined_before: 0,
                exclusions: Vec::new(),
                page: Page::default(),
            });
        });
        settle(&mut rt);
        let empty_els = rt.elements();
        let empty = empty_els
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-empty"))
            .expect("empty search note mounted");
        assert_eq!(empty.role, "status");
        assert_eq!(empty.radius, 0.0);
    }
}

#[test]
fn ranked_group_headers_show_worktree_chip_and_inter_session_preview_uses_inset_surface() {
    let inspect = |dark: bool| {
        let (mut s, backend) = connected_state();
        crate::git::connected(&mut s, &backend);
        crate::git::fixture_worktrees(&mut s);

        let m = state(&mut s);
        m.open = true;
        m.ranked = true;
        m.text = "needle".into();
        m.query = TextEdit::new("needle");
        m.selected = Some(0);
        m.labels.fixture_set("other", "Release triage", "review");
        m.preview.body = Some(preview::Body {
            title: "Release triage".into(),
            slug: "review".into(),
            created: Some(1),
            blocks: vec!["Context around the needle match.".into()],
        });
        m.preview.failed = true;
        m.open_error = true;
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: true,
            examined_before: 10,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![hit("other", "msg-1", Kind::Text, "Needle in other session")],
                cursor: None,
                scanned: 25,
                skipped: 1,
            },
        });

        let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(dark, 1.0));
        settle(&mut rt);

        let elements = rt.elements();
        let query_field_fill = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-row"))
            .map(|el| el.fill)
            .expect("query field surface fill");

        let group = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-result-group-0"))
            .expect("ranked session group header mounted");
        assert_eq!(group.role, "heading");
        let group_label = group.label.as_deref().expect("group accessible label");
        assert!(
            group_label.contains("Release triage") && group_label.contains("feature"),
            "group label must include session title and worktree label: {group_label}"
        );

        let worktree = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-result-worktree-0"))
            .expect("worktree badge chip mounted");
        assert_eq!(worktree.role, "note");
        assert!(worktree.radius > 0.0, "worktree tag uses chip radius");
        assert!(
            worktree
                .help
                .as_deref()
                .is_some_and(|tip| tip.contains("feature")),
            "worktree badge must carry tooltip naming worktree: {:?}",
            worktree.help
        );

        let preview = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-inter-session-preview"))
            .expect("inter-session preview card mounted");
        assert_eq!(preview.role, "group");
        assert_eq!(
            preview.radius, 0.0,
            "inter-session preview card stays square"
        );
        assert!(
            preview.fill.a > 0.0,
            "inter-session preview must paint inset fill"
        );
        let preview_fill = preview.fill;
        assert_ne!(
            preview_fill, query_field_fill,
            "inter-session preview inset surface must differ from input field surface (dark={dark})"
        );

        let progress_ink = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-search-progress"))
            .and_then(|el| el.text_color)
            .expect("progress caption ink");
        let preview_error = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-preview-error"))
            .expect("history-preview-error mounted");
        let open_error = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("history-preview-open-error"))
            .expect("history-preview-open-error mounted");
        assert_eq!(preview_error.role, "alert");
        assert_eq!(open_error.role, "alert");
        let error_ink = preview_error.text_color.expect("preview error ink");
        assert_eq!(open_error.text_color, Some(error_ink));
        assert_ne!(
            error_ink, progress_ink,
            "preview alerts must use error ink distinct from caption ink (dark={dark})"
        );

        preview_fill
    };

    let light_preview = inspect(false);
    let dark_preview = inspect(true);
    assert_ne!(
        light_preview, dark_preview,
        "inter-session preview inset surface must adapt across themes"
    );
}

#[test]
fn pending_debounce_clear_restores_focus_and_empty_hides_on_error() {
    let (s, _) = connected_state();
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        let m = state(s);
        m.open = true;
        m.query = TextEdit::new("terminal");
        query_changed(s, tx);
    });
    settle(&mut rt);

    assert!(rt.find("history-search-searching").is_some());
    assert!(rt.find("history-search-clear").is_some());

    // Offline debounce must not claim an active search until the connection is online.
    rt.update(|s, _| {
        s.transcript_display.timeline.online = false;
    });
    settle(&mut rt);
    assert!(rt.find("history-search-searching").is_none());
    rt.update(|s, _| {
        s.transcript_display.timeline.online = true;
    });
    settle(&mut rt);
    assert!(rt.find("history-search-searching").is_some());

    // Settled empty page with cursor shows progress, pagination button, and empty notice.
    rt.update(|s, _| {
        let m = state(s);
        m.due = None;
        m.flight = None;
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: Vec::new(),
                cursor: Some("next-page".into()),
                scanned: 2,
                skipped: 0,
            },
        });
    });
    settle(&mut rt);

    assert!(rt.find("history-search-progress").is_some());
    assert!(rt.find("history-search-more").is_some());
    assert!(rt.find("history-search-empty").is_some());

    // A search error suppresses the empty-results notice alongside the failure state.
    rt.update(|s, _| {
        state(s).error = true;
    });
    settle(&mut rt);
    assert!(rt.find("history-search-empty").is_none());

    // Clicking clear empties the query, drops results, hides the clear button, and restores focus.
    let (cx, cy) = rt.find("history-search-clear").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    settle(&mut rt);
    assert!(state(&mut rt.state).query.text.is_empty());
    assert!(state(&mut rt.state).text.is_empty());
    assert!(state(&mut rt.state).results.is_none());
    assert!(state(&mut rt.state).due.is_none());
    assert!(rt.find("history-search-clear").is_none());
    assert!(rt.find("history-search-searching").is_none());
    assert!(
        rt.elements()
            .iter()
            .any(|el| el.path.contains(FIELD) && el.role == "textbox" && el.focused),
        "clear button must restore focus to search input"
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("again".into()),
        mods: Default::default(),
    });
    settle(&mut rt);
    assert_eq!(state(&mut rt.state).query.text, "again");
}

#[test]
fn result_cards_show_type_label_and_wrap_normalized_excerpts_within_panel_width() {
    let (mut s, _) = connected_state();
    let long_multiline = "Line one with\n\nmultiple\tbreaks and enough prose about the terminal session to wrap across several visual lines inside the 608px history search popover without clipping past the right edge of the window.\nTrailing terminal note.";
    let long_unspaced = format!("https://example.com/{}/terminal", "segment".repeat(25));
    {
        let m = state(&mut s);
        m.open = true;
        m.text = "terminal".into();
        m.query = TextEdit::new("terminal");
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: vec![
                    hit("here", "m-short", Kind::Text, "Short terminal hit"),
                    hit("here", "m-long", Kind::Tool, long_multiline),
                    hit("here", "m-token", Kind::Tool, &long_unspaced),
                    hit(
                        "here",
                        "m-reason",
                        Kind::Reasoning,
                        "Thinking about terminal",
                    ),
                ],
                cursor: None,
                scanned: 10,
                skipped: 0,
            },
        });
    }
    let mut rt = Runtime::new(s, view, (900.0, 600.0), Env::new(true, 1.0));
    settle(&mut rt);

    let elements = rt.elements();
    let panel = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history-search"))
        .expect("history-search panel mounted");
    let panel_right = panel.rect[0] + panel.rect[2];

    for (key, expected_kind, expected_excerpt) in [
        (
            "history-hit-here-m-short",
            crate::strings::t("history.text"),
            "Short terminal hit",
        ),
        (
            "history-hit-here-m-long",
            crate::strings::t("history.tool"),
            "Line one with multiple breaks and enough prose about the terminal session to wrap across several visual lines inside the 608px history search popover without clipping past the right edge of the window. Trailing terminal note.",
        ),
        (
            "history-hit-here-m-token",
            crate::strings::t("history.tool"),
            long_unspaced.as_str(),
        ),
        (
            "history-hit-here-m-reason",
            crate::strings::t("history.reasoning"),
            "Thinking about terminal",
        ),
    ] {
        let card = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("{key} mounted"));
        assert!(
            card.label
                .as_deref()
                .is_some_and(|label| label.starts_with(expected_kind)),
            "{key} accessible label must include its type label: {:?}",
            card.label
        );
        let prefix = format!("{}/", card.path);
        let texts: Vec<_> = elements
            .iter()
            .filter(|el| el.path.starts_with(&prefix) && el.text.is_some())
            .collect();
        let kind_el = texts
            .iter()
            .find(|el| el.text.as_deref() == Some(expected_kind))
            .unwrap_or_else(|| {
                panic!("{key} must display its localized type label {expected_kind}")
            });
        let excerpt_el = texts
            .iter()
            .find(|el| el.text.as_deref() == Some(expected_excerpt))
            .unwrap_or_else(|| {
                panic!("{key} must render normalized excerpt without raw newlines/tabs")
            });
        assert!(
            kind_el.rect[1] < excerpt_el.rect[1],
            "{key} type label must sit above the excerpt: kind={:?} excerpt={:?}",
            kind_el.rect,
            excerpt_el.rect
        );
        assert!(
            excerpt_el.rect[0] + excerpt_el.rect[2] <= panel_right + 1.0,
            "{key} excerpt must stay within panel width: excerpt={:?} panel={:?}",
            excerpt_el.rect,
            panel.rect
        );
    }

    let short_card = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history-hit-here-m-short"))
        .unwrap();
    let long_card = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history-hit-here-m-long"))
        .unwrap();
    let token_card = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history-hit-here-m-token"))
        .unwrap();
    assert!(
        long_card.rect[3] > short_card.rect[3] + 16.0,
        "long excerpt must wrap onto multiple lines instead of clipping on one line: short={:?} long={:?}",
        short_card.rect,
        long_card.rect
    );
    assert!(
        token_card.rect[3] > short_card.rect[3] + 16.0,
        "long unspaced URL/token must break anywhere inside panel width: short={:?} token={:?}",
        short_card.rect,
        token_card.rect
    );
}

#[test]
fn results_list_is_height_bounded_scrollable_and_keeps_more_button_visible() {
    let (mut s, _) = connected_state();
    {
        let m = state(&mut s);
        m.open = true;
        m.text = "terminal".into();
        m.query = TextEdit::new("terminal");
        m.results = Some(Ranked::Ranked {
            version: 1,
            capped: false,
            examined_before: 0,
            exclusions: Vec::new(),
            page: Page {
                hits: (0..32)
                    .map(|i| {
                        hit(
                            "here",
                            &format!("m-{i}"),
                            Kind::Text,
                            &format!(
                                "Result {i} discussing the terminal history search panel layout with enough words to wrap onto two lines"
                            ),
                        )
                    })
                    .collect(),
                cursor: Some("page-2".into()),
                scanned: 4752,
                skipped: 0,
            },
        });
    }
    let mut rt = Runtime::new(s, view, (1200.0, 800.0), Env::new(true, 1.0));
    settle(&mut rt);

    let panel = rt.presented("history-search").unwrap().0;
    let results = rt.presented("history-search-results").unwrap().0;
    let more = rt.presented("history-search-more").unwrap().0;
    let last_hit = rt.presented("history-hit-here-m-31").unwrap().0;

    assert!(
        results[3] <= 289.0,
        "results list must cap height around Solid's 18rem (288px): results={results:?}"
    );
    assert!(
        panel[3] < 540.0,
        "search popover must stay compact instead of stretching to the bottom of an 800px window: panel={panel:?}"
    );
    assert!(
        more[1] >= results[1] + results[3] - 1.0 && more[1] + more[3] <= panel[1] + panel[3] + 1.0,
        "pagination button must sit visibly below the bounded results list: results={results:?} more={more:?} panel={panel:?}"
    );
    assert!(
        more[2] < results[2] * 0.5 && (more[0] - results[0]).abs() <= 2.0,
        "pagination button must stay compact and start-aligned instead of stretching full panel width: results={results:?} more={more:?}"
    );
    assert!(
        last_hit[1] >= results[1] + results[3],
        "32nd hit must start below the bounded results viewport before scrolling"
    );

    // Wheeling inside the bounded results list reveals the 32nd hit.
    rt.wheel(
        results[0] + results[2] / 2.0,
        results[1] + results[3] / 2.0,
        -4000.0,
    );
    settle(&mut rt);
    let scrolled_last = rt.presented("history-hit-here-m-31").unwrap().0;
    assert!(
        scrolled_last[1] >= results[1]
            && scrolled_last[1] + scrolled_last[3] <= results[1] + results[3] + 1.0,
        "wheeling the bounded results list must bring the 32nd hit into view: results={results:?} last={scrolled_last:?}"
    );

    // Clicking the visible pagination button requests the next cursor page.
    rt.pointer_down(more[0] + more[2] / 2.0, more[1] + more[3] / 2.0);
    rt.pointer_up(more[0] + more[2] / 2.0, more[1] + more[3] / 2.0);
    rt.frame(0.016);
    assert_eq!(state(&mut rt.state).cursor.as_deref(), Some("page-2"));
}
