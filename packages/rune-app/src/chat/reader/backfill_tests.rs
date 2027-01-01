use super::*;
use crate::{
    Phase, State,
    chat::actions::Display,
    history::Page,
    init,
    timeline::MAX_BACKFILL_PAGES,
    transport::{Command, Event, HistoryEdge},
};
use codenomad_client::{Receiver, bounded};
use rune::{Cx, El, Env, Runtime};
use serde_json::json;

fn view(s: &State, cx: &mut Cx<State>) -> El {
    rune_theme_codenomad::layout::render(cx, |cx| crate::chat::view::chat_view(s, cx))
}

fn read_row(id: &str) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": id,
        "type": "assistant",
        "time": { "completed": 1 },
        "content": [{
            "type": "tool",
            "id": format!("tool-{id}"),
            "name": "read",
            "state": { "status": "completed", "input": { "filePath": "/tmp/file.rs" }, "output": "ok" }
        }]
    }))
    .unwrap()
    .into()
}

fn tall_row(id: &str, repeats: usize) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": id,
        "type": "user",
        "text": format!("{id}: line of prose in the conversation.\n\n").repeat(repeats)
    }))
    .unwrap()
    .into()
}

fn page_of(rows: Vec<crate::history::Row>, older: bool, newer: bool) -> Page {
    Page {
        rows,
        older: older.then(|| json!({ "kind": "before", "messageID": "prev" })),
        newer: newer.then(|| json!({ "kind": "after", "messageID": "next" })),
        running: false,
        user_file_references: true,
    }
}

fn setup_runtime(
    rows: Vec<crate::history::Row>,
    size: (f32, f32),
    detached: bool,
) -> (Runtime<State>, ReadingLane, Receiver<Command>) {
    let mut s = init();
    s.show_chat();
    crate::settings::fixture_transcript(&mut s, json!({ "toolGroupVisibility": "collapsed" }));
    let (mut reader, lane) = Reader::open();
    reader.install(detached);
    s.reader = Some(reader);
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    s.transcript_display.messages.seed_backend(backend);
    let (cmd_tx, cmd_rx) = bounded(8);
    s.commands = Some(cmd_tx);
    s.phase = Phase::Ready;
    s.history_detached = detached;
    s.can_older = true;
    s.messages = rows;
    s.transcript_display.messages.admit_window(&s.messages);
    let mut rt = Runtime::new(s, view, size, Env::new(true, 1.0));
    rt.poll = Some(crate::poll);
    (rt, lane, cmd_rx)
}

fn settle(rt: &mut Runtime<State>, frames: usize) {
    for _ in 0..frames {
        rt.frame(0.016);
    }
}

fn drain(rx: &Receiver<Command>) {
    while rx.try_recv().is_ok() {}
}

#[test]
fn collapsed_read_group_backfills_viewport_restores_scrollbar_and_caps_at_four_pages() {
    let mut initial: Vec<_> = (0..199).map(|i| read_row(&format!("r-{i:03}"))).collect();
    initial.push(tall_row("reply-1412", 2));
    let (mut rt, _lane, cmd_rx) = setup_runtime(initial, (960.0, 900.0), false);
    settle(&mut rt, 6);

    let init_vp = rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll();
    assert!(
        init_vp.viewport[1] > 0.0 && init_vp.max[1] <= 0.5,
        "precondition: collapsed 199 reads + short reply must leave viewport unscrollable, got {init_vp:?}"
    );

    drain(&cmd_rx);
    rt.update(|s, _| arm_backfill(s, true));
    settle(&mut rt, 6);

    let Ok(Command::BackfillOlder(cancel_1)) = cmd_rx.try_recv() else {
        panic!("expected first Command::BackfillOlder");
    };
    assert!(!cancel_1.is_closed(), "cancel_1 must still be live");
    assert!(!rt.state.paging && !rt.state.history_error);

    // Page 1 adds 50 more collapsed read rows: viewport stays unscrollable, so Page 2 must follow.
    let mut page1: Vec<_> = (0..50).map(|i| read_row(&format!("p1-{i:02}"))).collect();
    page1.extend(rt.state.messages.iter().cloned());
    rt.update(|s, _| {
        assert!(admit_backfill(s, &cancel_1, || {
            assert!(!cancel_1.is_closed(), "flight must stay live during admit");
            true
        }));
        install_backfill_older(s, page_of(page1, true, false));
    });
    settle(&mut rt, 6);

    let Ok(Command::BackfillOlder(cancel_2)) = cmd_rx.try_recv() else {
        panic!("expected second Command::BackfillOlder after still-short page 1");
    };
    assert!(!cancel_2.is_closed(), "cancel_2 must still be live");

    // Page 2 adds tall older rows that push max well past 0.5 and restore the scrollbar.
    let mut page2: Vec<_> = (0..25)
        .map(|i| tall_row(&format!("old-{i:02}"), 8))
        .collect();
    page2.extend(rt.state.messages.iter().cloned());
    rt.update(|s, _| {
        assert!(admit_backfill(s, &cancel_2, || {
            assert!(!cancel_2.is_closed(), "flight must stay live during admit");
            true
        }));
        install_backfill_older(s, page_of(page2, true, false));
    });
    settle(&mut rt, 10);

    let vp_after = rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll();
    assert!(
        vp_after.max[1] > 0.5,
        "scrollbar must be restored after backfill fills viewport, got {vp_after:?}"
    );
    assert!(
        vp_after.offset[1] >= vp_after.max[1] - 1.0,
        "live tail must stay pinned at bottom after backfill, got {vp_after:?}"
    );
    let hist = rt.presented("history").expect("history rect").0;
    let reply = rt.presented("reply-1412").expect("reply-1412 rect").0;
    assert!(
        reply[1] >= hist[1] - 0.5 && reply[1] + reply[3] <= hist[1] + hist[3] + 1.0,
        "reply-1412 must remain visible inside history bottom: hist={hist:?} reply={reply:?}"
    );
    assert!(!rt.state.history_detached);
    assert!(
        cmd_rx.try_recv().is_err(),
        "backfill must stop once viewport overflows"
    );

    // Verify exact 4-page cap when every page stays unscrollable.
    let base: Vec<_> = (0..20).map(|i| read_row(&format!("cap-{i:02}"))).collect();
    let (mut cap_rt, _cap_lane, cap_rx) = setup_runtime(base, (960.0, 900.0), false);
    settle(&mut cap_rt, 6);
    drain(&cap_rx);
    cap_rt.update(|s, _| arm_backfill(s, true));
    for page_idx in 0..MAX_BACKFILL_PAGES {
        settle(&mut cap_rt, 5);
        let Ok(Command::BackfillOlder(cancel)) = cap_rx.try_recv() else {
            panic!("expected BackfillOlder #{page_idx}");
        };
        assert!(!cancel.is_closed(), "cap cancel #{page_idx} must be live");
        let mut next = vec![read_row(&format!("extra-{page_idx}"))];
        next.extend(cap_rt.state.messages.iter().cloned());
        cap_rt.update(|s, _| {
            assert!(admit_backfill(s, &cancel, || {
                assert!(
                    !cancel.is_closed(),
                    "cap flight #{page_idx} must stay live during admit"
                );
                true
            }));
            install_backfill_older(s, page_of(next, true, false));
        });
    }
    settle(&mut cap_rt, 6);
    assert!(
        cap_rx.try_recv().is_err(),
        "backfill must never exceed MAX_BACKFILL_PAGES (4)"
    );
}

#[test]
fn prepending_older_rows_never_moves_reading_position() {
    // 1. Anchored mid-transcript (max > 0.5, !following): check EVERY frame 1..=5 after prepend.
    let rows: Vec<_> = (100..140).map(|i| tall_row(&format!("m-{i}"), 6)).collect();
    let (mut rt, _lane, _cmd_rx) = setup_runtime(rows, (960.0, 600.0), false);
    settle(&mut rt, 6);
    rt.update(|s, tx| {
        s.transcript_display.reading_mut().hold("m-120".into());
        tx.instant();
        tx.scroll_key_to("m-120", -14.0);
    });
    settle(&mut rt, 10);

    let hist0 = rt.presented("history").expect("history").0;
    let m0 = rt.presented("m-120").expect("m-120 before").0;
    let y0 = m0[1] - hist0[1];
    let offset0 = rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll()
        .offset[1];
    assert!(
        (y0 + 14.0).abs() <= 0.5,
        "precondition: m-120 should rest at -14.0, got y0={y0}"
    );

    let mut prepended: Vec<_> = (70..100)
        .map(|i| tall_row(&format!("m-{i:03}"), 6))
        .collect();
    prepended.extend(rt.state.messages.iter().cloned());
    rt.update(|s, _| {
        install_backfill_older(s, page_of(prepended, true, false));
    });

    for frame in 1..=5 {
        rt.frame(0.016);
        let hist = rt.presented("history").expect("history").0;
        let m = rt.presented("m-120").expect("m-120 after").0;
        let y = m[1] - hist[1];
        assert!(
            (y - y0).abs() <= 0.5,
            "frame {frame}: m-120 moved from y0={y0} to y={y} after prepend"
        );
    }
    let offset_after = rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll()
        .offset[1];
    assert!(
        offset_after > offset0 + 1000.0,
        "offset must absorb prepended height: offset0={offset0} offset_after={offset_after}"
    );

    // 2. Detached underfilled viewport (history_detached == true, max <= 0.5).
    let mut detached_rows: Vec<_> = (0..199).map(|i| read_row(&format!("dr-{i:03}"))).collect();
    detached_rows.push(tall_row("m-anchor", 2));
    let (mut det_rt, _det_lane, _det_rx) = setup_runtime(detached_rows, (960.0, 900.0), true);
    settle(&mut det_rt, 6);
    let mut det_prepended: Vec<_> = (0..30)
        .map(|i| tall_row(&format!("dold-{i:02}"), 8))
        .collect();
    det_prepended.extend(det_rt.state.messages.iter().cloned());
    det_rt.update(|s, _| {
        install_backfill_older(s, page_of(det_prepended, true, true));
    });
    settle(&mut det_rt, 10);
    assert!(det_rt.state.history_detached);
    let det_vp = det_rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll();
    assert!(det_vp.max[1] > 0.5, "detached viewport should overflow");
    assert!(
        det_vp.offset[1] >= det_vp.max[1] - 1.0,
        "detached underfilled backfill must not stay stuck at 0.0: {det_vp:?}"
    );
    let det_hist = det_rt.presented("history").expect("history").0;
    let det_anchor = det_rt.presented("m-anchor").expect("m-anchor").0;
    assert!(
        det_anchor[1] >= det_hist[1] - 0.5
            && det_anchor[1] + det_anchor[3] <= det_hist[1] + det_hist[3] + 1.0,
        "m-anchor must remain visible inside history bounds: hist={det_hist:?} anchor={det_anchor:?}"
    );

    // 3. Late arrival rejected silently once viewport grew to max > 0.5 while in flight.
    let short_rows: Vec<_> = (0..10).map(|i| read_row(&format!("lr-{i:02}"))).collect();
    let (mut late_rt, _late_lane, late_rx) = setup_runtime(short_rows, (960.0, 900.0), false);
    settle(&mut late_rt, 6);
    drain(&late_rx);
    late_rt.update(|s, _| arm_backfill(s, true));
    settle(&mut late_rt, 5);
    let Ok(Command::BackfillOlder(late_cancel)) = late_rx.try_recv() else {
        panic!("expected late BackfillOlder");
    };
    assert!(!late_cancel.is_closed(), "late_cancel must still be live");
    let grown: Vec<_> = (0..30)
        .map(|i| tall_row(&format!("lg-{i:02}"), 8))
        .collect();
    late_rt.update(|s, tx| {
        tx.instant();
        s.messages = grown;
        s.transcript_display.messages.admit_window(&s.messages);
        s.revision += 1;
    });
    settle(&mut late_rt, 12);
    let before_count = late_rt.state.messages.len();
    let before_off = late_rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll()
        .offset[1];
    assert!(
        !late_cancel.is_closed(),
        "late_cancel must stay live so rejection comes from still_short"
    );
    late_rt.update(|s, _| {
        assert!(!admit_backfill(s, &late_cancel, || true));
    });
    settle(&mut late_rt, 4);
    assert_eq!(late_rt.state.messages.len(), before_count);
    assert!(!late_rt.state.history_error);
    let after_off = late_rt
        .state
        .transcript_display
        .timeline
        .history_viewport_scroll()
        .offset[1];
    assert!(
        (after_off - before_off).abs() <= 0.5,
        "rejected late backfill must not move reading position: {before_off} -> {after_off}"
    );
}

#[test]
fn backfill_cancels_on_user_input_fails_silently_and_rearms_on_fold_and_resize() {
    let base: Vec<_> = (0..20).map(|i| read_row(&format!("c-{i:02}"))).collect();
    let (mut rt, lane, cmd_rx) = setup_runtime(base, (960.0, 900.0), false);
    settle(&mut rt, 6);

    // 1. Wheel cancels in-flight backfill.
    drain(&cmd_rx);
    rt.update(|s, _| arm_backfill(s, true));
    settle(&mut rt, 5);
    let Ok(Command::BackfillOlder(wheel_cancel)) = cmd_rx.try_recv() else {
        panic!("expected BackfillOlder before wheel");
    };
    assert!(!wheel_cancel.is_closed(), "wheel_cancel must still be live");
    let hist = rt.presented("history").expect("history").0;
    rt.wheel_event(
        rune_theme_codenomad::timeline::WheelEvent::new(0.0, 24.0)
            .at(hist[0] + hist[2] / 2.0, hist[1] + hist[3] / 2.0),
    );
    rt.frame(0.016);
    assert!(wheel_cancel.is_closed(), "wheel must cancel backfill");
    drain(&cmd_rx);
    rt.update(|s, _| cancel_page(s));

    // 2. Manual page request cancels in-flight backfill.
    rt.update(|s, _| arm_backfill(s, true));
    settle(&mut rt, 5);
    let Ok(Command::BackfillOlder(page_cancel)) = cmd_rx.try_recv() else {
        panic!("expected BackfillOlder before manual page");
    };
    assert!(!page_cancel.is_closed(), "page_cancel must still be live");
    rt.update(|s, _| assert!(request_page(s, HistoryEdge::Before)));
    assert!(page_cancel.is_closed(), "manual page must cancel backfill");
    drain(&cmd_rx);
    rt.update(|s, _| cancel_page(s));

    // 3. Timeline jump cancellation cancels in-flight backfill.
    rt.update(|s, _| arm_backfill(s, true));
    settle(&mut rt, 5);
    let Ok(Command::BackfillOlder(jump_cancel)) = cmd_rx.try_recv() else {
        panic!("expected BackfillOlder before jump");
    };
    assert!(!jump_cancel.is_closed(), "jump_cancel must still be live");
    rt.update(|s, _| crate::timeline::cancel_jump(s));
    assert!(jump_cancel.is_closed(), "jump cancel must cancel backfill");

    // 4. Filter change re-arms and silent failure leaves history_error == false with no retry.
    drain(&cmd_rx);
    rt.update(|s, _| crate::timeline::filters_changed(s));
    settle(&mut rt, 5);
    let Ok(Command::BackfillOlder(fail_cancel)) = cmd_rx.try_recv() else {
        panic!("expected BackfillOlder after filter change");
    };
    assert!(!fail_cancel.is_closed(), "fail_cancel must still be live");
    let generation = lane.demand.current().generation;
    lane.events
        .try_send((generation, 0, Event::OlderBackfillFailed(fail_cancel)))
        .unwrap();
    settle(&mut rt, 8);
    assert!(!rt.state.history_error && !rt.state.paging);
    assert!(cmd_rx.try_recv().is_err(), "failure must not auto-retry");

    // 5. Folding an expanded tool group re-arms backfill when max drops to <= 0.5.
    let mut group_rows: Vec<_> = (0..40).map(|i| read_row(&format!("g-{i:02}"))).collect();
    group_rows.push(tall_row("g-tail", 1));
    let (mut fold_rt, _fold_lane, fold_rx) = setup_runtime(group_rows, (960.0, 900.0), false);
    fold_rt.update(|s, _| {
        crate::settings::fixture_transcript(s, json!({ "toolGroupVisibility": "expanded" }));
        s.revision += 1;
    });
    settle(&mut fold_rt, 6);
    assert!(
        fold_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            > 0.5,
        "precondition: expanded reads must overflow"
    );
    drain(&fold_rx);
    let key = crate::chat::tools::tool_key("g-00", "tool-g-00");
    let group_keys: Vec<String> = crate::chat::tool_groups::Groups::project(&fold_rt.state)
        .tool_group_keys_for(&key)
        .expect("exploration group keys for g-00")
        .to_vec();
    fold_rt.update(|s, _| Display::set_group_expanded(s, &group_keys, false));
    settle(&mut fold_rt, 8);
    assert!(
        fold_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            <= 0.5,
        "folded tool group must leave viewport unscrollable"
    );
    let Ok(Command::BackfillOlder(fold_cancel)) = fold_rx.try_recv() else {
        panic!("folding tool group to max <= 0.5 must re-arm backfill");
    };
    assert!(!fold_cancel.is_closed(), "fold_cancel must still be live");

    // 6. Growing viewport height so max drops to <= 0.5 re-arms backfill.
    let resize_rows: Vec<_> = (0..6).map(|i| tall_row(&format!("rs-{i}"), 2)).collect();
    let (mut res_rt, _res_lane, res_rx) = setup_runtime(resize_rows, (960.0, 260.0), false);
    settle(&mut res_rt, 6);
    assert!(
        res_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            > 0.5,
        "precondition: short window must overflow"
    );
    drain(&res_rx);
    res_rt.set_viewport((960.0, 1200.0), 1.0);
    settle(&mut res_rt, 8);
    assert!(
        res_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            <= 0.5,
        "growing viewport height must leave viewport unscrollable"
    );
    let Ok(Command::BackfillOlder(res_cancel)) = res_rx.try_recv() else {
        panic!("growing viewport height to max <= 0.5 must re-arm backfill");
    };
    assert!(!res_cancel.is_closed(), "res_cancel must still be live");
}

#[test]
fn resize_without_edge_flip_lifecycle_cancel_and_detached_filtered_page() {
    // 1. Growing viewport while max stays > 0.5 clears pending_check without spinning or fetching.
    let overflow_rows: Vec<_> = (0..12).map(|i| tall_row(&format!("ov-{i}"), 2)).collect();
    let (mut ov_rt, _ov_lane, ov_rx) = setup_runtime(overflow_rows, (960.0, 260.0), false);
    settle(&mut ov_rt, 6);
    assert!(
        ov_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            > 0.5
    );
    drain(&ov_rx);
    ov_rt.set_viewport((960.0, 340.0), 1.0);
    settle(&mut ov_rt, 8);
    assert!(
        ov_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            > 0.5,
        "viewport should still overflow after partial growth"
    );
    assert!(
        !ov_rt
            .state
            .transcript_display
            .timeline
            .backfill
            .needs_render()
            && !ov_rt
                .state
                .transcript_display
                .timeline
                .backfill
                .pending_check(),
        "partial resize must not spin on needs_render or leave pending_check stuck"
    );
    assert!(
        ov_rx.try_recv().is_err(),
        "partial resize keeping max > 0.5 must not request backfill"
    );

    // 2. Growing viewport while already max <= 0.5 after stop() re-arms without spinning.
    let short_rows: Vec<_> = (0..10).map(|i| read_row(&format!("sh-{i:02}"))).collect();
    let (mut sh_rt, _sh_lane, sh_rx) = setup_runtime(short_rows, (960.0, 900.0), false);
    settle(&mut sh_rt, 6);
    drain(&sh_rx);
    sh_rt.update(|s, _| cancel_backfill(s, true));
    assert!(
        sh_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            <= 0.5
    );
    sh_rt.set_viewport((960.0, 1050.0), 1.0);
    settle(&mut sh_rt, 8);
    assert!(
        !sh_rt
            .state
            .transcript_display
            .timeline
            .backfill
            .needs_render(),
        "short resize must not spin on needs_render"
    );
    let Ok(Command::BackfillOlder(sh_cancel)) = sh_rx.try_recv() else {
        panic!("growing an already-short stopped viewport must re-arm backfill");
    };
    assert!(!sh_cancel.is_closed(), "sh_cancel must still be live");

    // 3. Lifecycle cancels (go_offline, suspend) close flight without setting stopped; cancel_jump sets stopped.
    let lc_rows: Vec<_> = (0..10).map(|i| read_row(&format!("lc-{i:02}"))).collect();
    let (mut off_rt, _off_lane, off_rx) = setup_runtime(lc_rows.clone(), (960.0, 900.0), false);
    settle(&mut off_rt, 6);
    drain(&off_rx);
    off_rt.update(|s, _| arm_backfill(s, true));
    settle(&mut off_rt, 5);
    let Ok(Command::BackfillOlder(off_cancel)) = off_rx.try_recv() else {
        panic!("expected BackfillOlder before go_offline");
    };
    assert!(!off_cancel.is_closed());
    off_rt.update(|s, _| crate::timeline::go_offline(s));
    assert!(off_cancel.is_closed(), "go_offline must cancel flight");
    assert!(
        !off_rt.state.transcript_display.timeline.backfill.stopped(),
        "go_offline must not set stopped"
    );

    let (mut sus_rt, _sus_lane, sus_rx) = setup_runtime(lc_rows.clone(), (960.0, 900.0), false);
    settle(&mut sus_rt, 6);
    drain(&sus_rx);
    sus_rt.update(|s, _| arm_backfill(s, true));
    settle(&mut sus_rt, 5);
    let Ok(Command::BackfillOlder(sus_cancel)) = sus_rx.try_recv() else {
        panic!("expected BackfillOlder before suspend");
    };
    assert!(!sus_cancel.is_closed());
    sus_rt.update(|s, _| crate::timeline::suspend(s));
    assert!(sus_cancel.is_closed(), "suspend must cancel flight");
    assert!(
        !sus_rt.state.transcript_display.timeline.backfill.stopped(),
        "suspend must not set stopped"
    );

    let (mut usr_rt, _usr_lane, usr_rx) = setup_runtime(lc_rows, (960.0, 900.0), false);
    settle(&mut usr_rt, 6);
    drain(&usr_rx);
    usr_rt.update(|s, _| arm_backfill(s, true));
    settle(&mut usr_rt, 5);
    let Ok(Command::BackfillOlder(usr_cancel)) = usr_rx.try_recv() else {
        panic!("expected BackfillOlder before cancel_jump");
    };
    assert!(!usr_cancel.is_closed());
    usr_rt.update(|s, _| crate::timeline::cancel_jump(s));
    assert!(usr_cancel.is_closed(), "cancel_jump must cancel flight");
    assert!(
        usr_rt.state.transcript_display.timeline.backfill.stopped(),
        "user cancel_jump must set stopped"
    );

    // 4. Detached underfilled window prepending all-filtered rows still requests page 2.
    let mut det_rows: Vec<_> = (0..199).map(|i| read_row(&format!("df-{i:03}"))).collect();
    det_rows.push(tall_row("m-anchor", 2));
    let (mut det_rt, _det_lane, det_rx) = setup_runtime(det_rows, (960.0, 900.0), true);
    det_rt.update(|s, _| {
        crate::settings::fixture_transcript(
            s,
            json!({ "toolGroupVisibility": "collapsed", "showThinkingBlocks": false }),
        );
    });
    settle(&mut det_rt, 6);
    drain(&det_rx);
    det_rt.update(|s, _| arm_backfill(s, true));
    settle(&mut det_rt, 5);
    let Ok(Command::BackfillOlder(p1_cancel)) = det_rx.try_recv() else {
        panic!("expected page 1 BackfillOlder on detached underfilled window");
    };
    assert!(!p1_cancel.is_closed());
    let mut hidden_page: Vec<crate::history::Row> = (0..10)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("hid-{i:02}"),
                "type": "assistant",
                "time": { "completed": 1 },
                "content": [{ "type": "reasoning", "text": "hidden thought" }]
            }))
            .unwrap()
            .into()
        })
        .collect();
    assert!(
        !crate::chat::transcript::row_has_visible_content(&det_rt.state, &hidden_page[0]),
        "precondition: reasoning-only row must be hidden under showThinkingBlocks=false"
    );
    hidden_page.extend(det_rt.state.messages.iter().cloned());
    det_rt.update(|s, _| {
        assert!(admit_backfill(s, &p1_cancel, || {
            assert!(
                !p1_cancel.is_closed(),
                "p1 flight must stay live during admit"
            );
            true
        }));
        install_backfill_older(s, page_of(hidden_page, true, true));
    });
    settle(&mut det_rt, 8);
    assert!(det_rt.state.history_detached);
    assert!(
        det_rt
            .state
            .transcript_display
            .timeline
            .history_viewport_scroll()
            .max[1]
            <= 0.5
    );
    let Ok(Command::BackfillOlder(p2_cancel)) = det_rx.try_recv() else {
        panic!("detached all-filtered page 1 must not wedge page 2 backfill");
    };
    assert!(!p2_cancel.is_closed(), "p2_cancel must still be live");
}
