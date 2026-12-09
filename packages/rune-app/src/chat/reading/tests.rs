use super::navigation::user_target;
use super::wheel::effective_wheel_delta_for;
use super::*;

#[test]
fn a_bookmark_captures_the_native_row_and_its_signed_viewport_offset() {
    let mut reading = Reading::default();
    reading.following = false;
    reading.record("previous", 100.0, [0.0, 30.0, 500.0, 60.0]);
    reading.record("anchor", 100.0, [0.0, 80.0, 500.0, 60.0]);
    reading.record("next", 100.0, [0.0, 140.0, 500.0, 60.0]);
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "anchor".into(),
            offset: -20.0
        }
    );
    reading.following = true;
    assert_eq!(reading.bookmark(false), Bookmark::Latest);
    assert_eq!(
        reading.bookmark(true),
        Bookmark::Message {
            id: "anchor".into(),
            offset: -20.0,
        }
    );
}

#[test]
fn resize_guard_blocks_stale_rows_clamps_rotation_and_keeps_clamped_anchor() {
    let mut reading = Reading::default();
    reading.on_at_bottom(false, false, false);
    reading.record_for_revision(4, "anchor", 100.0, [0.0, 88.0, 360.0, 60.0], |_, _| false);
    reading.arm_resize_anchor(5, "anchor".into(), -12.0, false);
    // An off-probe overscan row at revision 5 must not admit stale revision 4 rows.
    assert_eq!(
        reading.record_for_revision(5, "overscan", 100.0, [0.0, 10.0, 720.0, 40.0], |_, _| true),
        None
    );
    assert_eq!(
        reading.record_for_revision(4, "drifted", 100.0, [0.0, 95.0, 720.0, 40.0], |_, _| true),
        None
    );
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "anchor".into(),
            offset: -12.0,
        }
    );

    // First user scroll after a height-only resize must not be cancelled as a rescue
    // even when the unchanged anchored row never emitted a callback during the resize.
    assert_eq!(
        reading.record_for_revision(5, "passage-14", 100.0, [0.0, 92.0, 360.0, 60.0], |_, _| {
            true
        }),
        None
    );
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "passage-14".into(),
            offset: -8.0,
        }
    );

    // Growing the viewport clamps at bottom (pending_resize=true): keep original anchor
    // across a resize even if an earlier row lands at probe while at_bottom=true.
    reading.record_for_revision(5, "anchor", 100.0, [0.0, 88.0, 360.0, 60.0], |_, _| false);
    reading.arm_resize_anchor(6, "anchor".into(), -12.0, true);
    reading.on_at_bottom(true, true, false);
    assert_eq!(
        reading.record_for_revision(6, "earlier", 100.0, [0.0, 96.0, 720.0, 50.0], |_, _| false),
        None
    );
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "anchor".into(),
            offset: -12.0,
        }
    );

    // Height-only resize with < 24px visible of the anchored row must not drift when row height is unchanged.
    reading.on_at_bottom(false, false, false);
    reading.record_for_revision(7, "shallow", 100.0, [0.0, 8.0, 390.0, 100.0], |_, _| false);
    reading.arm_resize_anchor(8, "shallow".into(), -92.0, false);
    reading.on_at_bottom(true, true, false);
    assert_eq!(
        reading.record_for_revision(8, "shallow", 100.0, [0.0, 8.0, 390.0, 100.0], |_, _| false),
        None
    );
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "shallow".into(),
            offset: -92.0,
        }
    );

    // An off-probe overscan row at the new revision must not clear resize_anchor before
    // the shortened anchored row delivers its drawn callback.
    reading.on_at_bottom(false, false, false);
    reading.record_for_revision(9, "long", 100.0, [0.0, -50.0, 320.0, 190.0], |_, _| false);
    reading.arm_resize_anchor(10, "long".into(), -150.0, true);
    assert_eq!(
        reading.record_for_revision(10, "overscan", 100.0, [0.0, -240.0, 720.0, 40.0], |_, _| {
            true
        }),
        None
    );
    assert_eq!(
        reading.record_for_revision(10, "long", 100.0, [0.0, -50.0, 720.0, 80.0], |_, _| false),
        Some(("long".into(), -56.0))
    );
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "long".into(),
            offset: -56.0,
        }
    );

    // If a very tall paragraph shortens out of overscan AND clamps at bottom on width growth,
    // rescue it even while at_bottom=true, keep rescued state across the jump away from bottom,
    // then clamp to -floor without letting a subsequent bottom clamp reset following=true.
    reading.on_at_bottom(false, false, false);
    reading.record_for_revision(11, "huge", 100.0, [0.0, -1070.0, 320.0, 1200.0], |_, _| {
        false
    });
    reading.arm_resize_anchor(12, "huge".into(), -1170.0, true);
    reading.on_at_bottom(true, true, false);
    assert_eq!(
        reading.record_for_revision(
            12,
            "tail-15",
            100.0,
            [0.0, 95.0, 844.0, 40.0],
            |anchor, row| anchor == "huge" && row == "tail-15"
        ),
        Some(("huge".into(), 0.0))
    );
    reading.advance_row_guard(13);
    // Moving up to huge:0.0 leaves bottom before huge delivers its drawn callback.
    reading.on_at_bottom(false, false, false);
    assert_eq!(
        reading.record_for_revision(13, "huge", 100.0, [0.0, 100.0, 844.0, 200.0], |_, _| false),
        Some(("huge".into(), -176.0))
    );
    reading.advance_row_guard(14);
    // Even if the clamp returns to bottom, settling protects following=false until the row commits.
    reading.on_at_bottom(true, false, false);
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "huge".into(),
            offset: -176.0,
        }
    );
    assert_eq!(
        reading.record_for_revision(14, "huge", 100.0, [0.0, -76.0, 844.0, 200.0], |_, _| false),
        None
    );

    // Reaching bottom outside a pending resize resumes following immediately.
    reading.on_at_bottom(true, false, false);
    assert_eq!(reading.bookmark(false), Bookmark::Latest);

    // Frame-1 width-growth eviction rescue also works when the first trailing row reports
    // with the prior tree's revision before the rebuilt tree deduplicates its rect.
    reading.on_at_bottom(false, false, false);
    reading.record_for_revision(15, "evicted", 100.0, [0.0, -476.0, 320.0, 500.0], |_, _| {
        false
    });
    reading.arm_resize_anchor(16, "evicted".into(), -576.0, true);
    assert_eq!(
        reading.record_for_revision(
            15,
            "after-evicted",
            100.0,
            [0.0, 90.0, 844.0, 60.0],
            |anchor, row| anchor == "evicted" && row == "after-evicted"
        ),
        Some(("evicted".into(), 0.0))
    );
}

#[test]
fn pending_resize_detection_tracks_history_bounds_vs_committed_size() {
    let mut state = crate::init();
    let mut tx = Tx::default();
    state
        .tool_diff_preferences
        .history_bounds
        .set([0.0, 104.0, 390.0, 200.0]);
    crate::chat::ToolDiffPreferences::history_layout(
        &mut state,
        [0.0, 104.0, 390.0, 200.0],
        false,
        &mut tx,
    );
    assert!(!state.tool_diff_preferences.has_pending_resize());
    // Rune writes history_bounds before queuing AtBottom and Layout on a resize frame.
    state
        .tool_diff_preferences
        .history_bounds
        .set([0.0, 104.0, 390.0, 520.0]);
    assert!(state.tool_diff_preferences.has_pending_resize());
    // Transient zero/NaN extents do not clobber the committed size.
    crate::chat::ToolDiffPreferences::history_layout(
        &mut state,
        [0.0, 104.0, 390.0, 0.0],
        false,
        &mut tx,
    );
    crate::chat::ToolDiffPreferences::history_layout(
        &mut state,
        [0.0, 104.0, f32::NAN, 520.0],
        false,
        &mut tx,
    );
    assert!(state.tool_diff_preferences.has_pending_resize());
    crate::chat::ToolDiffPreferences::history_layout(
        &mut state,
        [0.0, 104.0, 390.0, 520.0],
        false,
        &mut tx,
    );
    assert!(!state.tool_diff_preferences.has_pending_resize());
    state.tool_diff_preferences.reset_history_size();
    assert!(!state.tool_diff_preferences.has_pending_resize());
}

#[test]
fn same_width_restored_message_preserves_at_bottom_and_expires_settling() {
    let mut reading = Reading::default();
    reading.on_at_bottom(true, false, false);
    reading.apply_restored(
        &Bookmark::Message {
            id: "passage-28".into(),
            offset: -6.0,
        },
        3,
        false,
    );
    assert!(reading.at_bottom);
    assert!(!reading.following);
    assert!(reading.resize_anchor.is_some());
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "passage-28".into(),
            offset: -6.0,
        }
    );
    // When restore clamps at bottom without changing AtBottom, DrawnLayout clears settling
    // while keeping the anchor for a later shrink.
    assert_eq!(
        reading.record_for_revision(3, "passage-20", 100.0, [0.0, 95.0, 390.0, 50.0], |_, _| {
            false
        }),
        None
    );
    assert!(reading.resize_anchor.is_some());
    // Manual scroll away from bottom then clears the anchor cleanly.
    reading.on_at_bottom(false, false, false);
    assert!(reading.resize_anchor.is_none());
    // If restore stays off bottom without DrawnLayout firing, a later scroll advances seq
    // past settle_seq so reaching bottom resumes following.
    reading.apply_restored(
        &Bookmark::Message {
            id: "passage-12".into(),
            offset: -10.0,
        },
        4,
        false,
    );
    reading.scroll_state.set(ScrollObserved {
        offset: 500.0,
        max: 500.0,
        seq: 2,
        ..ScrollObserved::default()
    });
    reading.on_at_bottom(true, false, false);
    assert_eq!(reading.bookmark(false), Bookmark::Latest);
}

#[test]
fn user_navigation_skips_answers_and_preserves_the_draft() {
    let mut s = crate::init();
    s.messages = [("a", "user"), ("b", "assistant"), ("c", "user")]
        .into_iter()
        .map(|(id, role)| {
            crate::Message {
                id: id.into(),
                role: role.into(),
                body: id.into(),
                completed: true,
                parts: Vec::new(),
                usage: None,
            }
            .into()
        })
        .collect();
    s.draft = rune::edit::TextEdit::new("draft");
    assert_eq!(user_target(&s, true).as_deref(), Some("c"));
    assert!(user_target(&s, false).is_none());
    let reading = s.transcript_display.reading_mut();
    reading.following = false;
    reading.top = Some(("b".into(), 0.0, 0.0));
    assert_eq!(user_target(&s, true).as_deref(), Some("a"));
    assert_eq!(user_target(&s, false).as_deref(), Some("c"));
    assert_eq!(s.draft.text, "draft");
}

#[test]
fn collapsed_group_passage_target_resets_negative_offset_to_header_top() {
    use serde_json::json;
    let m1 = crate::history::decode_message(&json!({
        "id":"m1","type":"assistant","time":{"completed":1000},"content":[
            {"type":"reasoning","text":"First long thought"}
        ]
    }))
    .unwrap();
    let m2 = crate::history::decode_message(&json!({
        "id":"m2","type":"assistant","time":{"completed":2000},"content":[
            {"type":"reasoning","text":"Second long thought"}
        ]
    }))
    .unwrap();
    let mut s = crate::init();
    crate::settings::fixture_transcript(&mut s, json!({"showThinkingBlocks":true}));
    s.messages = vec![m1.into(), m2.into()];
    let reading = s.transcript_display.reading_mut();
    reading.following = false;
    reading.top = Some(("m2".into(), -300.0, 0.0));
    reading.passage = Some(Passage {
        message: "m2".into(),
        key: super::super::reasoning::block_key("m2", 0),
        offset: -300.0,
        mode: Some(crate::settings::TranscriptRow::Thinking),
    });
    assert_eq!(
        passage_target(&s),
        Some((
            format!("m1/{}", super::super::reasoning::block_key("m1", 0)),
            0.0
        ))
    );
}

#[test]
fn effective_wheel_delta_matches_rune_shift_rules() {
    let mut shift_precise = rune::WheelEvent::new(0.0, 240.0);
    shift_precise.mods.shift = true;
    shift_precise.precise = true;
    // On macOS (shift_turns_wheel == false), Shift + precise trackpad stays vertical.
    assert_eq!(
        effective_wheel_delta_for(&shift_precise, false),
        (0.0, 240.0)
    );
    // On non-macOS (shift_turns_wheel == true), Shift + vertical wheel turns horizontal.
    assert_eq!(
        effective_wheel_delta_for(&shift_precise, true),
        (240.0, 0.0)
    );

    let mut shift_notched = rune::WheelEvent::new(0.0, 240.0);
    shift_notched.mods.shift = true;
    shift_notched.precise = false;
    // Notched mouse wheel + Shift turns horizontal on every platform.
    assert_eq!(
        effective_wheel_delta_for(&shift_notched, false),
        (240.0, 0.0)
    );
    assert_eq!(
        effective_wheel_delta_for(&shift_notched, true),
        (240.0, 0.0)
    );

    let mut ctrl_shift = rune::WheelEvent::new(0.0, 240.0);
    ctrl_shift.mods.shift = true;
    ctrl_shift.mods.ctrl = true;
    // Ctrl + Shift stays vertical on every platform.
    assert_eq!(effective_wheel_delta_for(&ctrl_shift, false), (0.0, 240.0));
    assert_eq!(effective_wheel_delta_for(&ctrl_shift, true), (0.0, 240.0));
}

#[test]
fn virtualizer_reflow_offset_shift_preserves_resize_anchor() {
    let mut reading = Reading::default();
    reading.on_at_bottom(false, false, false);
    reading.scroll_state.set(ScrollObserved {
        offset: 1404.0,
        max: 3000.0,
        seq: 8,
        manual_seq: 2,
        ..ScrollObserved::default()
    });
    reading.record_for_revision(
        6,
        "connected-long",
        149.5,
        [0.0, -347.7, 320.0, 521.2],
        |_, _| false,
    );
    reading.arm_resize_anchor(7, "connected-long".into(), -497.2, true);
    // Virtualizer shifts offset and max equally (+78px) on remount without user scrolling:
    // resize_anchor must survive and clamp connected-long near 24px visible.
    reading.scroll_state.set(ScrollObserved {
        offset: 1482.0,
        max: 3078.0,
        seq: 9,
        manual_seq: 2,
        ..ScrollObserved::default()
    });
    let clamped = reading.record_for_revision(
        7,
        "connected-long",
        135.0,
        [340.0, -440.2, 504.0, 287.2],
        |_, _| false,
    );
    assert_eq!(clamped, Some(("connected-long".into(), -(287.2 - 24.0))));
    // A real user scroll (manual_seq increments) still clears the resize anchor.
    reading.arm_resize_anchor(8, "connected-long".into(), -263.2, false);
    reading.scroll_state.set(ScrollObserved {
        offset: 1560.0,
        max: 3156.0,
        seq: 10,
        manual_seq: 3,
        ..ScrollObserved::default()
    });
    assert_eq!(
        reading.record_for_revision(
            8,
            "connected-long",
            135.0,
            [340.0, -200.0, 504.0, 287.2],
            |_, _| false,
        ),
        None
    );
    assert!(reading.resize_anchor.is_none());
}

#[test]
fn top_padded_row_at_scroll_zero_replaces_stale_bottom_bookmark() {
    let mut reading = Reading::default();
    let history_bounds = [0.0, 100.0, 600.0, 500.0];
    // Start with a stale anchor recorded near the bottom of the transcript.
    reading.on_at_bottom(false, false, false);
    reading.scroll_state.set(ScrollObserved {
        offset: 1200.0,
        max: 1500.0,
        seq: 2,
        manual_seq: 1,
        ..ScrollObserved::default()
    });
    reading.record_for_revision(
        1,
        "message-00024",
        history_bounds[1],
        [0.0, 90.0, 600.0, 80.0],
        |_, _| false,
    );
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "message-00024".into(),
            offset: -10.0,
        }
    );

    // User scrolls all the way to the top (offset = 0) where row 0 sits below top padding.
    reading.scroll_state.set(ScrollObserved {
        offset: 0.0,
        max: 1500.0,
        seq: 3,
        manual_seq: 2,
        ..ScrollObserved::default()
    });
    let first_rect = [0.0, 164.0, 600.0, 80.0];
    let second_rect = [0.0, 260.0, 600.0, 80.0];
    let (row0_alive, row0_rect) = reading.live_row_handle("message-00000");
    row0_rect.set(first_rect);
    let (row1_alive, row1_rect) = reading.live_row_handle("message-00001");
    row1_rect.set(second_rect);

    // live_bookmark_fresh falls back to the top-most visible row below the probe line.
    assert_eq!(
        reading.live_bookmark_fresh(history_bounds, false),
        Some(Bookmark::Message {
            id: "message-00000".into(),
            offset: 64.0,
        })
    );

    // record_first_below_top refreshes reading.top so bookmark() returns message-00000 instead of message-00024.
    reading.record_first_below_top(2, "message-00000", history_bounds, first_rect);
    assert_eq!(
        reading.bookmark(false),
        Bookmark::Message {
            id: "message-00000".into(),
            offset: 64.0,
        }
    );
    drop((row0_alive, row1_alive));
}

#[test]
fn user_jump_clears_on_manual_scroll_and_hold_respects_revert_and_uses_loaded_outline() {
    use codenomad_client::timeline::{Entry, Kind, Outline};
    use std::sync::Arc;

    let msg = |id: &str, role: &str| -> crate::history::Row {
        crate::Message {
            usage: None,
            id: id.into(),
            role: role.into(),
            completed: true,
            body: id.into(),
            parts: vec![],
        }
        .into()
    };

    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    s.messages = vec![
        msg("u1", "user"),
        msg("a1", "assistant"),
        msg("u2", "user"),
        msg("a2", "assistant"),
        msg("u3", "user"),
        msg("a3", "assistant"),
    ];
    let mut tx = rune::Tx::default();

    // 1. Bottom-clamped jump stays active for immediate follow-up jumps, then expires on manual scroll.
    assert!(jump_user(&mut s, true, &mut tx));
    assert_eq!(s.transcript_display.reading().jump_target(), Some("u3"));
    // Simulate viewport staying at u1 (clamped near bottom) and then user manually scrolling.
    s.transcript_display.reading_mut().following = false;
    s.transcript_display.reading_mut().top = Some(("u1".into(), 0.0, 80.0));
    s.transcript_display
        .reading()
        .scroll_state
        .set(ScrollObserved {
            manual_seq: 1,
            ..ScrollObserved::default()
        });
    assert_eq!(
        s.transcript_display.reading().jump_target(),
        None,
        "manual scroll must expire a clamped jump target"
    );
    assert_eq!(
        navigation::user_target(&s, false).as_deref(),
        Some("u2"),
        "Next user message after manual scroll must advance from top (u1 -> u2), not stale jump u3"
    );

    // 2. Reading::hold (e.g. timeline rail click) clears active jump target.
    assert!(jump_user(&mut s, false, &mut tx));
    assert_eq!(s.transcript_display.reading().jump_target(), Some("u2"));
    s.transcript_display.reading_mut().hold("u1".into());
    assert_eq!(s.transcript_display.reading().jump_target(), None);

    // 3. Revert boundary hides reverted user messages from user_target.
    s.transcript_display
        .messages
        .fixture_set_boundary(Some("u3"));
    s.transcript_display.reading_mut().hold("u2".into());
    assert_eq!(
        navigation::user_target(&s, false),
        None,
        "reverted user message u3 must not be targeted by Next user message"
    );
    s.transcript_display.messages.fixture_set_boundary(None);

    // 4. Out-of-window jump reuses already-loaded timeline outline and cancels active paging.
    let (reader, _lane) = crate::chat::reader::Reader::open();
    s.reader = Some(reader);
    s.can_older = true;
    s.paging = true;
    let (cancel_tx, _cancel_rx) = codenomad_client::bounded(1);
    s.transcript_display.timeline.paging = Some((cancel_tx, crate::transport::HistoryEdge::Before));
    s.transcript_display
        .timeline
        .fixture_set_outline(Arc::new(Outline {
            entries: vec![
                Entry {
                    id: "u0-older".into(),
                    seq: 1,
                    kind: Kind::User,
                    tools: 0,
                    reasoning: 0,
                    text: Some(1),
                    tool_name: None,
                    layout: None,
                    omitted: None,
                },
                Entry {
                    id: "u1".into(),
                    seq: 2,
                    kind: Kind::User,
                    tools: 0,
                    reasoning: 0,
                    text: Some(1),
                    tool_name: None,
                    layout: None,
                    omitted: None,
                },
            ],
            total: 2,
            cacheable: true,
            saved: None,
        }));
    s.transcript_display.reading_mut().hold("u1".into());
    // A dirty/refreshing outline must not be reused; jump_user falls through to backend fetch.
    s.transcript_display.timeline.fixture_set_refresh(true);
    assert!(
        !jump_user(&mut s, true, &mut tx),
        "dirty/refreshing outline must not be reused by jump_user"
    );
    assert!(
        s.paging,
        "declined dirty-outline jump must leave paging untouched"
    );
    s.transcript_display.timeline.fixture_set_refresh(false);
    assert!(jump_user(&mut s, true, &mut tx));
    assert!(
        !s.paging && s.transcript_display.timeline.paging.is_none(),
        "out-of-window user jump must cancel in-flight page load"
    );
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "u0-older".into(),
            offset: 0.0,
        },
        "out-of-window user jump must resume directly from loaded timeline outline"
    );
}
