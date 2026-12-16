use super::*;

#[test]
fn scroll_before_sync_does_not_reveal_a_filtered_hit_or_rearm_it_on_the_next_page() {
    use codenomad_client::search::{Hit, Kind};

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks": false}));
    s.messages = vec![
        crate::history::decode_message(&json!({
            "id":"a", "type":"assistant", "time":{"completed":1},
            "content":[{"type":"reasoning","text":"needle"},{"type":"text","text":"answer"}]
        }))
        .unwrap()
        .into(),
    ];
    let mut hit = crate::chat::search_hit::SearchHit::new(
        &Hit {
            session: "s".into(),
            message: "a".into(),
            role: "assistant".into(),
            part: 0,
            kind: Kind::Reasoning,
            excerpt: "needle".into(),
        },
        "needle",
        false,
    );
    hit.restore_pending = true;
    s.transcript_display.search_highlight = Some(hit);

    // The scroll observer has published the gesture, but navigation::poll has not run.
    let t = owner(&mut s);
    let mut scroll = t.scroll.get();
    scroll.transcript += 1;
    t.scroll.set(scroll);
    navigation::restore_search(&mut s);
    assert!(!owner(&mut s).jump.filtered);
    assert!(s.transcript_display.search_highlight.is_some());
    owner(&mut s).jump.last = scroll;
    navigation::restore_search(&mut s);
    assert!(!owner(&mut s).jump.filtered);
    assert!(s.transcript_display.search_highlight.is_some());
}

#[test]
fn restore_search_filtered_notice_survives_disabled_timeline_and_reveal_defers_for_input() {
    use codenomad_client::search::{Hit, Kind};

    let mut s = crate::init();
    crate::settings::fixture_transcript(
        &mut s,
        json!({ "showMessageTimeline": false, "showThinkingBlocks": false }),
    );
    let row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "hidden-thought",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [
            { "type": "reasoning", "text": "Hidden needle" },
            { "type": "text", "text": "Visible answer" }
        ]
    }))
    .unwrap()
    .into();
    s.messages = vec![row];
    let mut hit = crate::chat::search_hit::SearchHit::new(
        &Hit {
            session: "s".into(),
            message: "hidden-thought".into(),
            role: "assistant".into(),
            part: 0,
            kind: Kind::Reasoning,
            excerpt: "Hidden needle".into(),
        },
        "Hidden needle",
        false,
    );
    hit.restore_pending = true;
    s.transcript_display.search_highlight = Some(hit);
    let mut rt = Runtime::new(s, view, (800.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.update(|s, _| navigation::restore_search(s));
    for _ in 0..10 {
        rt.frame(0.016);
    }
    assert!(
        owner(&mut rt.state).jump.filtered
            && rt.presented("timeline-destination-filtered").is_some(),
        "disabled timeline without search must not erase restore_search filtered banner"
    );

    // Disabling showMessageTimeline after narrowing (live=true, search CLOSED) must NOT erase a
    // restored search highlight or its pending alignment while the transcript stays shown;
    // rail-originated filtered notices still clear cleanly when disabling showMessageTimeline.
    let mut s = crate::init();
    s.messages = (0..30)
        .map(|i| {
            if i == 1 {
                crate::history::decode_message(&json!({
                    "id": "m-1",
                    "type": "user",
                    "text": format!("{}m-1 match line\n\n{}", "Preface line.\n\n".repeat(4), "Tail line.\n\n".repeat(6))
                }))
                .unwrap()
                .into()
            } else {
                user(&format!("m-{i}"))
            }
        })
        .collect();
    owner(&mut s).width = 800.0;
    owner(&mut s).outline = Some(Arc::new(Outline {
        entries: vec![
            serde_json::from_value(json!({
                "id": "m-0",
                "seq": 1,
                "type": "user",
                "tools": 0,
                "reasoning": 0,
                "text": 1,
            }))
            .unwrap(),
        ],
        total: 1,
        cacheable: false,
        saved: None,
    }));
    owner(&mut s).changed = true;
    owner(&mut s).index_changed = true;
    let mut rt = Runtime::new(s, view, (800.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..10 {
        rt.frame(0.016);
    }
    rt.update(|s, _| {
        let mut restored = crate::chat::search_hit::SearchHit::new(
            &Hit {
                session: "s".into(),
                message: "m-1".into(),
                role: "user".into(),
                part: 0,
                kind: Kind::Text,
                excerpt: "m-1".into(),
            },
            "m-1",
            false,
        );
        restored.restore_pending = true;
        s.transcript_display.search_highlight = Some(restored);
        navigation::restore_search(s);
    });
    rt.set_viewport((419.0, 420.0), 1.0);
    for _ in 0..15 {
        rt.frame(0.016);
    }
    assert!(
        rt.presented("timeline").is_none()
            && owner(&mut rt.state).outline.is_none()
            && rt.state.transcript_display.search_highlight.is_some(),
        "narrowing must drop non-cacheable outline immediately while keeping restored search highlight"
    );
    // Move the transcript away from m-1 first so the second restore_search must actually re-align.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("m-29", 0.0);
    });
    for _ in 0..15 {
        rt.frame(0.016);
    }
    let hist_away = rt.presented("history").expect("history presented").0;
    assert!(
        rt.presented("m-1")
            .is_none_or(|(r, _)| (r[1] - hist_away[1]).abs() > 20.0),
        "precondition: m-1 must be scrolled away before second restore_search"
    );
    rt.update(|s, _| {
        if let Some(hit) = s.transcript_display.search_highlight.as_mut() {
            hit.restore_pending = true;
        }
        navigation::restore_search(s);
        crate::settings::fixture_transcript(s, json!({ "showMessageTimeline": false }));
    });
    for _ in 0..15 {
        rt.frame(0.016);
    }
    let hist_restored = rt.presented("history").expect("history presented").0;
    let m1_row = rt.presented("m-1").expect("restored m-1 row presented").0;
    let matched = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("history-search-match") && el.path.contains("/m-1/"))
        .expect("restored match in m-1")
        .rect;
    let center_y = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
    assert!(
        rt.state.transcript_display.search_highlight.is_some()
            && (center_y(matched) - center_y(hist_restored)).abs() <= 2.0,
        "disabling showMessageTimeline must preserve and center the restored match: hist={hist_restored:?}, m1={m1_row:?}, match={matched:?}"
    );

    // Real rail-originated destinationFiltered refusal must be cleared when showMessageTimeline is disabled.
    let mut s = crate::init();
    s.messages = vec![
        user("m-keep"),
        crate::history::decode_message(&json!({
            "id": "tool-msg",
            "type": "assistant",
            "content": [
                { "type": "tool", "id": "t-read", "name": "read", "state": { "status": "completed", "input": {} } }
            ],
        }))
        .unwrap()
        .into(),
    ];
    owner(&mut s).width = 800.0;
    let mut rt = Runtime::new(s, view, (800.0, 360.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..10 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_instant("history", 0.0, 0.0);
    });
    rt.frame(0.016);
    // Hide the read tool without reprojecting yet, then click the still-present rail marker so
    // navigation::select() triggers a genuine rail-originated filtered refusal without moving history.
    let local_hist_before = owner(&mut rt.state).scroll.get().viewport.offset[1];
    rt.update(|s, tx| {
        crate::settings::fixture_transcript(
            s,
            json!({ "showMessageTimeline": true, "toolCallExpansionDefaults": { "tools": { "read": "hidden" } } }),
        );
        navigation::select(s, "tool-msg:Tool:0:false", tx);
    });
    rt.frame(0.016);
    let local_hist_after = owner(&mut rt.state).scroll.get().viewport.offset[1];
    assert!(
        owner(&mut rt.state).jump.filtered
            && rt.presented("timeline-destination-filtered").is_some()
            && (local_hist_after - local_hist_before).abs() <= 0.5,
        "rail click on a now-hidden destination must show timeline-destination-filtered without scrolling history: hist={local_hist_before}->{local_hist_after}"
    );
    crate::settings::fixture_transcript(&mut rt.state, json!({ "showMessageTimeline": false }));
    rt.frame(0.016);
    assert!(
        !owner(&mut rt.state).jump.filtered
            && rt.presented("timeline-destination-filtered").is_none(),
        "disabling showMessageTimeline must clear a rail-originated destinationFiltered alert"
    );

    // Distant rail-originated destinationFiltered refusal (landing from an outline click via
    // admit_window) must reject the page without installing it, keep messages intact, and clear
    // when showMessageTimeline is disabled.
    let mut s = crate::init();
    let (distant_tx, distant_rx) = codenomad_client::bounded(4);
    s.commands = Some(distant_tx);
    s.messages = vec![user("m-keep")];
    crate::settings::fixture_transcript(
        &mut s,
        json!({ "showMessageTimeline": true, "toolCallExpansionDefaults": { "tools": { "read": "hidden" } } }),
    );
    owner(&mut s).width = 800.0;
    owner(&mut s).online = true;
    owner(&mut s).outline = Some(Arc::new(Outline {
        entries: [
            json!({ "id": "distant-tool", "seq": 1, "type": "assistant", "tools": 1, "reasoning": 0, "text": 0 }),
            json!({ "id": "m-keep", "seq": 2, "type": "user", "tools": 0, "reasoning": 0, "text": 1 }),
        ]
        .into_iter()
        .map(|v| serde_json::from_value(v).unwrap())
        .collect(),
        total: 2,
        cacheable: true,
        saved: None,
    }));
    owner(&mut s).changed = true;
    owner(&mut s).index_changed = true;
    let mut rt = Runtime::new(s, view, (800.0, 360.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..10 {
        rt.frame(0.016);
    }
    rt.update(|s, tx| navigation::select(s, "distant-tool:Tool:0:false", tx));
    let distant_ticket = match distant_rx.try_recv().expect("distant rail jump dispatched") {
        crate::transport::Command::Anchor(jump) => jump.ticket,
        other => panic!("unexpected command: {other:?}"),
    };
    let distant_page = crate::history::Page {
        rows: vec![
            crate::history::decode_message(&json!({
                "id": "distant-tool",
                "type": "assistant",
                "content": [
                    { "type": "tool", "id": "t-distant", "name": "read", "state": { "status": "completed", "input": {} } }
                ],
            }))
            .unwrap()
            .into(),
            user("m-keep"),
        ],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    let mut distant_accepted = false;
    rt.update(|s, _| {
        navigation::admit_window(s, distant_ticket, distant_page.clone(), || {
            distant_accepted = true;
            true
        });
    });
    for _ in 0..5 {
        rt.frame(0.016);
    }
    assert!(
        !distant_accepted
            && rt.state.messages.len() == 1
            && rt.state.messages[0].id == "m-keep"
            && owner(&mut rt.state).jump.filtered
            && rt.presented("timeline-destination-filtered").is_some(),
        "distant rail landing on a filtered destination must reject the page without installing it and show timeline-destination-filtered: accepted={distant_accepted}, messages={}",
        rt.state.messages.len()
    );
    crate::settings::fixture_transcript(&mut rt.state, json!({ "showMessageTimeline": false }));
    rt.frame(0.016);
    assert!(
        !owner(&mut rt.state).jump.filtered
            && rt.presented("timeline-destination-filtered").is_none(),
        "disabling showMessageTimeline must clear a distant rail-originated destinationFiltered alert"
    );

    // Directly exercise reveal_active deferral with an isolated deferred frame and immediate wake check.
    let mut s = crate::init();
    s.messages = (0..40).map(|i| user(&format!("m-{i}"))).collect();
    owner(&mut s).width = 800.0;
    let mut rt = Runtime::new(s, view, (800.0, 320.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..45 {
        rt.frame(0.016);
    }
    let offset_before = owner(&mut rt.state).scroll.get().at.offset[1];
    assert!(
        offset_before > 100.0,
        "rail must start scrolled toward bottom before selecting m-0: {offset_before}"
    );
    rt.poll = None;
    rt.update(|s, tx| navigation::select(s, "m-0:User:0:false", tx));
    for _ in 0..5 {
        rt.frame(0.016);
    }
    assert!(
        rt.wake_deadline().is_none()
            && (owner(&mut rt.state).scroll.get().at.offset[1] - offset_before).abs() <= 0.5,
        "precondition: no pending wake and rail still at bottom before reveal_active (wake={:?}, before={offset_before}, after={})",
        rt.wake_deadline(),
        owner(&mut rt.state).scroll.get().at.offset[1]
    );
    let mut deferred = true;
    let mut clock_at_defer = 0.0;
    rt.update(|s, tx| {
        clock_at_defer = tx.clock();
        deferred = !navigation::reveal_active(s, tx, true);
    });
    rt.frame(0.016);
    let wake = rt
        .wake_deadline()
        .expect("reveal_active(input_waiting=true) must schedule an immediate wake");
    assert!(
        deferred
            && wake <= clock_at_defer + 0.02
            && owner(&mut rt.state)
                .scroll
                .get()
                .programmatic_rail
                .is_none()
            && (owner(&mut rt.state).scroll.get().at.offset[1] - offset_before).abs() <= 0.5,
        "isolated frame after reveal_active(input_waiting=true) must schedule an immediate wake without scrolling: clock={clock_at_defer}, wake={wake}"
    );
    let mut revealed = false;
    rt.update(|s, tx| {
        revealed = navigation::reveal_active(s, tx, false);
    });
    assert!(
        revealed
            && owner(&mut rt.state)
                .scroll
                .get()
                .programmatic_rail
                .is_some(),
        "reveal_active(input_waiting=false) must schedule the reveal glide"
    );
    for _ in 0..45 {
        rt.frame(0.016);
    }
    let rail = rt.presented("timeline").expect("timeline presented").0;
    let m0_visible = rt.elements().into_iter().any(|n| {
        n.key.as_deref() == Some("m-0:User:0:false")
            && n.visible[2] > 0.0
            && n.visible[3] > 0.0
            && n.rect[1] >= rail[1] - 1.0
            && n.rect[1] + n.rect[3] <= rail[1] + rail[3] + 1.0
    });
    assert!(
        owner(&mut rt.state).scroll.get().at.offset[1] < offset_before - 100.0 && m0_visible,
        "reveal_active(input_waiting=false) must move the rail upward and make m-0 visible"
    );
}

#[test]
fn returning_to_a_session_does_not_replay_a_deferred_rail_reflow() {
    let mut s = crate::init();
    s.transcript_display.bind("server", "workspace", "first");
    s.transcript_display.reading_mut().deferred_passage = Some(("old-row".into(), -10.0));
    s.transcript_display.bind("server", "workspace", "second");
    s.transcript_display.bind("server", "workspace", "first");
    assert!(s.transcript_display.reading().deferred_passage.is_none());
}

#[test]
fn directed_jumps_win_over_concurrent_and_deferred_rail_reflow() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::fixture_transcript(&mut s, json!({"showMessageTimeline":true}));
    s.messages = (0..20).map(|i| user(&format!("row-{i}"))).collect();
    owner(&mut s).width = 800.0;
    let mut rt = Runtime::new(s, view, (800.0, 520.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("row-10", -100.0);
    });
    settle(&mut rt);
    assert!(rt.presented("timeline").is_some());
    assert!(crate::chat::reading::passage_target(&rt.state).is_some());
    rt.update(|s, tx| {
        assert!(crate::chat::reading::jump_user(s, true, tx));
        crate::settings::fixture_transcript(s, json!({"showMessageTimeline":false}));
    });
    settle(&mut rt);
    assert!(rt.presented("timeline").is_none());
    let history = rt.presented("history").unwrap().0;
    let row = rt.presented("row-9").unwrap().0;
    assert!((row[1] - history[1]).abs() < 3.0, "{row:?} {history:?}");

    for (first, offline) in [(true, false), (false, false), (false, true)] {
        rt.update(|_, tx| {
            tx.instant();
            tx.scroll_key_to("row-10", -100.0);
        });
        settle(&mut rt);
        rt.update(|s, tx| {
            super::defer_keep_passage(s, tx);
            assert!(s.transcript_display.reading().deferred_passage.is_some());
            s.stream_offline = offline;
            if first {
                assert!(crate::chat::reader::oldest(s, tx));
            } else {
                crate::latest(s, tx);
            }
        });
        settle(&mut rt);
        if first {
            assert_eq!(rt.scroll_offset_f64("history").unwrap().1, 0.0);
        } else {
            assert_eq!(
                rt.scroll_at_bottom("history"),
                Some(true),
                "offline={offline}"
            );
        }
    }
}

#[test]
fn toggling_rail_at_fixed_width_keeps_inner_passage_anchored() {
    const WIDTH: f32 = 470.0;
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({ "showMessageTimeline": true }));
    let long_intro = "Reflowing opening paragraph with plenty of words so narrowing by forty pixels wraps onto extra lines. ".repeat(18);
    let second_block = "Anchored second paragraph inside the same long message. ".repeat(8);
    let tail_block = "Trailing text below the anchored passage. ".repeat(14);
    let long_msg: crate::history::Row = crate::history::decode_message(&json!({
        "id": "long-msg",
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [
            { "type": "text", "text": long_intro },
            { "type": "text", "text": second_block },
            { "type": "text", "text": tail_block }
        ]
    }))
    .unwrap()
    .into();
    s.messages = vec![user("head"), long_msg, user("tail")];
    owner(&mut s).width = WIDTH;
    let mut rt = Runtime::new(s, view, (WIDTH, 320.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    for _ in 0..10 {
        rt.frame(0.016);
    }
    assert!(rt.presented("timeline").is_some());
    // Scroll to the second text block inside `long-msg` so `reading.passage` tracks fragment 1, not the message top.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("long-msg/fragment-long-msg:1", 0.0);
    });
    for _ in 0..10 {
        rt.frame(0.016);
    }
    let hist_before = rt.presented("history").expect("history presented").0;
    let frag0_before = rt
        .presented("fragment-long-msg:0")
        .expect("opening block presented before rail hide")
        .0;
    let before = rt
        .presented("fragment-long-msg:1")
        .expect("second block presented before rail hide")
        .0;
    let before_rel = before[1] - hist_before[1];
    assert!(
        before_rel.abs() <= 4.0,
        "precondition: fragment-long-msg:1 aligned near top of history before toggling rail: before={before:?}, hist={hist_before:?}"
    );
    // Hide the rail at fixed window width: history widens and fragment 0 reflows shorter,
    // yet keep_passage must hold fragment 1 at its reading offset.
    crate::settings::fixture_transcript(&mut rt.state, json!({ "showMessageTimeline": false }));
    for _ in 0..10 {
        rt.frame(0.016);
    }
    assert!(rt.presented("timeline").is_none());
    let hist_after_hide = rt.presented("history").expect("history presented").0;
    let frag0_after_hide = rt
        .presented("fragment-long-msg:0")
        .expect("opening block presented after rail hide")
        .0;
    let after_hide = rt
        .presented("fragment-long-msg:1")
        .expect("second block presented after rail hide")
        .0;
    let after_hide_rel = after_hide[1] - hist_after_hide[1];
    assert!(
        hist_after_hide[2] > hist_before[2] + 30.0
            && frag0_after_hide[3] < frag0_before[3] - 10.0
            && (after_hide_rel - before_rel).abs() <= 2.0,
        "hiding rail at fixed width must widen history, reflow fragment 0 shorter, and keep fragment 1 anchored: hist_w={}->{}, frag0_h={}->{}, rel={before_rel}->{after_hide_rel}",
        hist_before[2],
        hist_after_hide[2],
        frag0_before[3],
        frag0_after_hide[3]
    );
    // Show the rail again at fixed window width: history narrows and fragment 0 reflows taller,
    // yet keep_passage must keep fragment 1 anchored.
    crate::settings::fixture_transcript(&mut rt.state, json!({ "showMessageTimeline": true }));
    for _ in 0..10 {
        rt.frame(0.016);
    }
    assert!(rt.presented("timeline").is_some());
    let hist_after_show = rt.presented("history").expect("history presented").0;
    let frag0_after_show = rt
        .presented("fragment-long-msg:0")
        .expect("opening block presented after rail show")
        .0;
    let after_show = rt
        .presented("fragment-long-msg:1")
        .expect("second block presented after rail show")
        .0;
    let after_show_rel = after_show[1] - hist_after_show[1];
    assert!(
        hist_after_show[2] < hist_after_hide[2] - 30.0
            && frag0_after_show[3] > frag0_after_hide[3] + 10.0
            && (after_show_rel - before_rel).abs() <= 2.0,
        "showing rail at fixed width must narrow history, reflow fragment 0 taller, and keep fragment 1 anchored: hist_w={}->{}, frag0_h={}->{}, rel={before_rel}->{after_show_rel}",
        hist_after_hide[2],
        hist_after_show[2],
        frag0_after_hide[3],
        frag0_after_show[3]
    );

    // Lock a landed rail marker and keep fragment 1 at the top before narrowing across 420px:
    // on_layout_tx must re-anchor with tx.instant() so fragment 1 stays anchored on the very first
    // unmounted frame AND the locked marker is NOT mistakenly unlocked by gesture().
    rt.update(|s, tx| navigation::select(s, "head:User:0:false", tx));
    for _ in 0..5 {
        rt.frame(0.016);
    }
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("long-msg/fragment-long-msg:1", 0.0);
    });
    for _ in 0..5 {
        rt.frame(0.016);
    }
    assert!(
        owner(&mut rt.state).jump.is_locked()
            && owner(&mut rt.state).jump.active.as_deref() == Some("head:User:0:false"),
        "precondition: landed rail marker must be locked before narrowing across 420px"
    );
    // Narrowing across the 420px threshold hides the rail inside on_layout_tx: Frame 1 measures
    // 419px and enqueues Action::Layout; Frame 2 executes on_layout_tx (unmounting the rail BEFORE
    // timeline::poll sees 419px) and must keep fragment 1 anchored on that very first unmounted frame.
    rt.set_viewport((419.0, 320.0), 1.0);
    rt.frame(0.016);
    assert!(rt.presented("timeline").is_some());
    rt.frame(0.016);
    assert!(rt.presented("timeline").is_none());
    let hist_narrow = rt.presented("history").expect("history presented").0;
    let frag0_narrow = rt
        .presented("fragment-long-msg:0")
        .expect("opening block presented after narrowing")
        .0;
    let after_narrow = rt
        .presented("fragment-long-msg:1")
        .expect("second block presented after narrowing")
        .0;
    let after_narrow_rel = after_narrow[1] - hist_narrow[1];
    // Step one more frame so navigation::poll -> gesture() observes the on_layout_tx scroll_key_to.
    rt.frame(0.016);
    assert!(
        frag0_narrow[3] > frag0_after_show[3] + 10.0
            && (after_narrow_rel - before_rel).abs() <= 2.0
            && owner(&mut rt.state).jump.is_locked()
            && owner(&mut rt.state).jump.active.as_deref() == Some("head:User:0:false"),
        "narrowing across 420px must keep inner passage anchored on the very first unmounted frame without unlocking or clearing a landed marker: frag0_h={}->{}, rel={before_rel}->{after_narrow_rel}, locked={}, active={:?}",
        frag0_after_show[3],
        frag0_narrow[3],
        owner(&mut rt.state).jump.is_locked(),
        owner(&mut rt.state).jump.active
    );
}

#[test]
fn manual_paging_key_and_scroll_cancel_deferred_rail_reflow() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::fixture_transcript(&mut s, json!({"showMessageTimeline": true}));
    s.messages = (0..20).map(|i| user(&format!("row-{i}"))).collect();
    owner(&mut s).width = 800.0;
    let mut rt = Runtime::new(s, view, (800.0, 520.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);

    // 1. PageUp targeting history clears deferred_passage and cancels pending jumps.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("row-10", -100.0);
        tx.focus("history", true);
    });
    settle(&mut rt);
    rt.update(|s, tx| {
        super::defer_keep_passage(s, tx);
        assert!(s.transcript_display.reading().deferred_passage.is_some());
        let page_up = rune::KeyEvent {
            key: rune::Key::PageUp,
            mods: rune::Mods::default(),
        };
        assert!(!crate::chat::reading::history_paging_key(s, &page_up, tx));
        assert!(
            s.transcript_display.reading().deferred_passage.is_none(),
            "PageUp targeting history must discard deferred_passage immediately"
        );
    });

    // 2. A manual scroll seq advance without scroll.transcript changing cancels deferred_passage.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("row-10", -100.0);
    });
    settle(&mut rt);
    let before = rt.scroll_offset_f64("history").unwrap().1;
    rt.update(|s, tx| {
        super::defer_keep_passage(s, tx);
        assert!(s.transcript_display.reading().deferred_passage.is_some());
        tx.instant();
        tx.scroll_key_to("row-4", 0.0);
        s.transcript_display.reading().note_pending_manual_scroll();
    });
    settle(&mut rt);
    let after = rt.scroll_offset_f64("history").unwrap().1;
    assert!(
        rt.state
            .transcript_display
            .reading()
            .deferred_passage
            .is_none()
            && after < before - 100.0,
        "manual scroll seq advance must cancel deferred_passage instead of snapping back: {before}->{after}"
    );
}

#[test]
fn explicit_jumps_recenter_and_receipts_win_over_reflow_and_same_clock() {
    use codenomad_client::search::{Hit, Kind};

    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    crate::settings::fixture_transcript(&mut s, json!({"showMessageTimeline": true}));
    s.messages = (0..20)
        .map(|i| {
            if i == 10 {
                crate::history::decode_message(&json!({
                    "id": "row-10",
                    "type": "user",
                    "text": format!(
                        "{}Needle in middle\n\n{}",
                        "Preface paragraph.\n\n".repeat(16),
                        "Trailing paragraph.\n\n".repeat(16)
                    )
                }))
                .unwrap()
                .into()
            } else {
                user(&format!("row-{i}"))
            }
        })
        .collect();
    let (mut reader, _lane) = crate::chat::reader::Reader::open();
    reader.install(false);
    s.reader = Some(reader);
    owner(&mut s).width = 800.0;
    let mut rt = Runtime::new(s, view, (800.0, 420.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    settle(&mut rt);

    // 1. Offline Latest beats an earlier same-frame scroll_key_to.
    rt.update(|s, tx| {
        tx.instant();
        tx.scroll_key_to("row-10", -100.0);
        s.stream_offline = true;
        crate::latest(s, tx);
    });
    settle(&mut rt);
    assert_eq!(
        rt.scroll_at_bottom("history"),
        Some(true),
        "offline Latest must override an earlier same-frame scroll_key_to"
    );
    rt.state.stream_offline = false;

    // 2. Resident rail marker jump does not falsely bump manual_scroll_seq.
    let manual_before = rt.state.transcript_display.reading().manual_scroll_seq();
    rt.update(|s, tx| navigation::select(s, "row-2:User:0:false", tx));
    settle(&mut rt);
    assert_eq!(
        rt.state.transcript_display.reading().manual_scroll_seq(),
        manual_before,
        "programmatic rail jump must not bump manual_scroll_seq"
    );

    // 3. Remote rail jump discards deferred_passage so an idle poll cannot snap back.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_key_to("row-10", -100.0);
    });
    settle(&mut rt);
    let (cmd_tx, cmd_rx) = codenomad_client::bounded(2);
    rt.update(|s, tx| {
        s.commands = Some(cmd_tx);
        owner(s).online = true;
        owner(s).markers.insert(
            0,
            Marker::from(timeline::Marker {
                message: "distant-row",
                kind: MarkerKind::User,
                ordinal: 0,
                continued: false,
                omitted_before: false,
                tool_name: None,
            }),
        );
        super::defer_keep_passage(s, tx);
        assert!(s.transcript_display.reading().deferred_passage.is_some());
        navigation::select(s, "distant-row:User:0:false", tx);
        assert!(owner(s).jump.has_flight());
        assert!(
            s.transcript_display.reading().deferred_passage.is_none(),
            "remote rail jump must clear deferred_passage immediately"
        );
    });
    assert!(cmd_rx.try_recv().is_ok());
    rt.update(|s, _| navigation::cancel_jump(s));

    // 4. Session receipt arrival (preserve_anchor_in_place) must not hijack pending search
    //    centering or a pending jump_user, and same-clock Alignment::Center must schedule a wake.
    rt.update(|_, tx| {
        tx.instant();
        tx.scroll_to_instant("history", 0.0, 0.0);
    });
    settle(&mut rt);
    rt.poll = None;
    let mut hit_id = 0;
    rt.update(|s, tx| {
        let hit = crate::chat::search_hit::SearchHit::new(
            &Hit {
                session: "s".into(),
                message: "row-10".into(),
                role: "user".into(),
                part: 0,
                kind: Kind::Text,
                excerpt: "Needle in middle".into(),
            },
            "Needle in middle",
            false,
        );
        hit_id = hit.id;
        s.transcript_display.search_highlight = Some(hit);
        navigation::seek_message(s, "row-10", tx);
        assert!(matches!(
            owner(s).jump.align,
            Some(navigation::Alignment::Center { .. })
        ));
        crate::chat::reader::preserve_anchor_in_place(s);
        assert!(
            !s.reader.as_ref().unwrap().has_pending_scroll(),
            "session receipt must not arm pending_scroll while Alignment::Center is pending"
        );
    });
    // Drain the wake scheduled by seek_message so the next assertion proves same-clock
    // Alignment::Center deferral itself schedules an immediate wake.
    for _ in 0..5 {
        rt.frame(0.016);
    }
    assert!(rt.wake_deadline().is_none());
    let mut deferred_clock = 0.0;
    rt.update(|s, tx| {
        deferred_clock = tx.clock();
        owner(s).jump.align = Some(navigation::Alignment::Center {
            hit: hit_id,
            clock: deferred_clock,
        });
        assert!(!navigation::apply_alignment(s, tx));
        assert!(matches!(
            owner(s).jump.align,
            Some(navigation::Alignment::Center { .. })
        ));
    });
    rt.frame(0.0);
    let wake = rt
        .wake_deadline()
        .expect("same-clock Alignment::Center deferral must schedule a wake");
    assert!(wake <= deferred_clock + 0.02);
    rt.poll = Some(crate::poll);
    settle(&mut rt);
    let history = rt.presented("history").unwrap().0;
    let matched = rt
        .elements()
        .into_iter()
        .find(|el| {
            el.key.as_deref() == Some("history-search-match") && el.path.contains("/row-10/")
        })
        .expect("centered search match")
        .rect;
    assert!(
        ((matched[1] + matched[3] / 2.0) - (history[1] + history[3] / 2.0)).abs() <= 2.0,
        "search match must center cleanly after same-clock deferral: history={history:?}, match={matched:?}"
    );

    // 5. jump_user updates bookmark immediately and blocks preserve_anchor_in_place before layout.
    rt.update(|s, tx| {
        assert!(crate::chat::reading::jump_user(s, true, tx));
        assert_eq!(
            s.transcript_display.reading().bookmark(false),
            crate::chat::reading::Bookmark::Message {
                id: "row-9".into(),
                offset: 0.0,
            }
        );
        crate::chat::reader::preserve_anchor_in_place(s);
        assert!(!s.reader.as_ref().unwrap().has_pending_scroll());
    });
}

#[test]
fn filtered_and_missing_search_restore_unlock_rail_and_connected_clears_stale_state() {
    use codenomad_client::search::{Hit, Kind};

    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks": true}));
    s.messages = vec![
        crate::history::decode_message(&json!({
            "id": "a",
            "type": "assistant",
            "time": {"completed": 1},
            "content": [
                {"type": "reasoning", "text": "hidden needle"},
                {"type": "text", "text": "visible text"}
            ]
        }))
        .unwrap()
        .into(),
    ];
    let make_hit = |message: &str, kind: Kind, part: u64| {
        let mut hit = crate::chat::search_hit::SearchHit::new(
            &Hit {
                session: "s".into(),
                message: message.into(),
                role: "assistant".into(),
                part,
                kind,
                excerpt: "hidden needle".into(),
            },
            "hidden needle",
            false,
        );
        hit.restore_pending = true;
        hit
    };

    // Visible restore_search locks the search jump so resume_centering works after cross-session open.
    let hit = make_hit("a", Kind::Reasoning, 0);
    let hit_id = hit.id;
    s.transcript_display.search_highlight = Some(hit);
    navigation::restore_search(&mut s);
    assert!(owner(&mut s).jump.is_locked());
    assert!(owner(&mut s).resume_centering(hit_id));

    // Hiding reasoning during restore_search must unlock jump.locked and clear search_highlight.
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks": false}));
    navigation::restore_search(&mut s);
    assert!(owner(&mut s).jump.filtered);
    assert!(s.transcript_display.search_highlight.is_none());
    assert!(
        !owner(&mut s).jump.is_locked(),
        "filtered restore_search must unlock the rail active marker"
    );

    // Missing target during restore_search must also unlock jump.locked and clear ghost highlight.
    owner(&mut s).jump.align = None;
    let visible_hit = make_hit("a", Kind::Text, 1);
    s.transcript_display.search_highlight = Some(visible_hit);
    navigation::restore_search(&mut s);
    assert!(owner(&mut s).jump.is_locked());
    let missing_hit = make_hit("gone", Kind::Text, 0);
    s.transcript_display.search_highlight = Some(missing_hit);
    navigation::restore_search(&mut s);
    assert!(s.transcript_display.search_highlight.is_none());
    assert!(!owner(&mut s).jump.is_locked());

    // Resident seek_message with missing part sets retry and clears ghost search_highlight.
    let mut tx = rune::Tx::default();
    let bad_part = make_hit("a", Kind::Text, 9);
    s.transcript_display.search_highlight = Some(bad_part);
    navigation::seek_message(&mut s, "a", &mut tx);
    assert!(owner(&mut s).jump.retry.is_some());
    assert!(s.transcript_display.search_highlight.is_none());

    // Event::Connected for a different session clears stale paging and non-pending highlight,
    // while keeping a pending cross-session restore_pending highlight.
    let mut b1 = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    b1.session = "ses-1".into();
    super::observe(&mut s, &crate::transport::Event::Connected(b1));
    let (cancel, _) = codenomad_client::bounded(1);
    owner(&mut s).paging = Some((cancel, crate::transport::HistoryEdge::Before));
    s.paging = true;
    let mut non_pending = make_hit("a", Kind::Text, 1);
    non_pending.restore_pending = false;
    s.transcript_display.search_highlight = Some(non_pending);
    let mut b2 = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    b2.session = "ses-2".into();
    super::observe(&mut s, &crate::transport::Event::Connected(b2.clone()));
    assert!(!s.paging);
    assert!(s.transcript_display.search_highlight.is_none());

    let pending = make_hit("a", Kind::Text, 1);
    s.transcript_display.search_highlight = Some(pending);
    let mut b3 = b2;
    b3.session = "ses-3".into();
    super::observe(&mut s, &crate::transport::Event::Connected(b3));
    assert!(
        s.transcript_display
            .search_highlight
            .as_ref()
            .is_some_and(|h| h.restore_pending),
        "cross-session restore_pending highlight must survive Event::Connected"
    );
}
