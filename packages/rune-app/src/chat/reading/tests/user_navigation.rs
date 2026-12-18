use super::super::navigation::user_target;
use super::super::*;
use super::*;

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
        key: super::super::super::reasoning::block_key("m2", 0),
        offset: -300.0,
        mode: Some(crate::settings::TranscriptRow::Thinking),
    });
    assert_eq!(
        passage_target(&s),
        Some((
            format!("m1/{}", super::super::super::reasoning::block_key("m1", 0)),
            0.0
        ))
    );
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
                    tool_names: None,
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
                    tool_names: None,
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

fn previous_user_pending() -> crate::State {
    let mut s = at_user_window_start();
    s.transcript_display
        .timeline
        .fixture_set_outline(user_outline().into());
    assert!(jump_user(&mut s, true, &mut Tx::default()));
    assert_eq!(s.transcript_display.reading().jump_target(), Some("u2"));
    s
}

#[test]
fn audit_chat_previous_user_follows_broker_sequence_before_an_absent_revert_boundary() {
    let mut s = at_user_window_start();
    s.messages = vec![user_row("msg_1")];
    s.transcript_display.reading_mut().hold("msg_1".into());
    s.transcript_display
        .messages
        .fixture_set_boundary(Some("msg_2"));
    s.transcript_display.messages.admit_window(&s.messages);
    let mut outline = user_outline();
    outline.entries.truncate(2);
    outline.total = 2;
    outline.entries[0].id = "msg_f".into();
    outline.entries[1].id = "msg_1".into();
    s.transcript_display
        .timeline
        .fixture_set_outline(outline.into());
    assert_eq!(crate::chat::anchors::visible_rows(&s).len(), 1);
    assert!(user_target(&s, true).is_none());
    assert!(jump_user(&mut s, true, &mut Tx::default()));
    assert_eq!(s.transcript_display.reading().jump_target(), Some("msg_f"));
}

#[test]
fn audit_chat_previous_twice_crosses_the_pending_window_in_order() {
    let mut s = previous_user_pending();
    assert!(jump_user(&mut s, true, &mut Tx::default()));
    assert_eq!(s.transcript_display.reading().jump_target(), Some("u1"));
    for id in ["u2", "u3"] {
        assert!(jump_user(&mut s, false, &mut Tx::default()));
        assert_eq!(s.transcript_display.reading().jump_target(), Some(id));
        assert_eq!(
            s.reader.as_ref().unwrap().bookmark(),
            &Bookmark::Message {
                id: id.into(),
                offset: 0.0,
            }
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_previous_twice_before_outline_uses_one_read_and_lands_two_users_back() {
    use crate::files::test_http::{Http, wait};
    use serde_json::json;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = at_user_window_start();
        s.composer.picker.bind(http.backend.clone());
        let (wake, ready) = codenomad_client::bounded(1);
        s.wake = std::sync::Arc::new(move || {
            let _ = wake.try_send(());
        });
        let mut tx = Tx::default();
        let session = json!({"data":{"id":"session","location":{"directory":"/project"}}});
        assert!(jump_user(&mut s, true, &mut tx));
        http.accept().await.reply(200, session.clone()).await;
        let outline = http.accept().await;
        assert!(outline.header.contains("/session-history/outline"));
        assert!(jump_user(&mut s, true, &mut tx));
        http.quiet().await;
        outline
            .reply(
                200,
                json!({
                    "status":"outline","entries":user_outline_entries(),"total":4,"cursor":null,
                    "checkpoints":[{"after":-1,"through":4,"digest":"a".repeat(64),"changed":true}]
                }),
            )
            .await;
        http.accept().await.reply(200, session).await;
        wait(ready.recv()).await.unwrap();
        assert!(poll_jump(&mut s, &mut tx));
        assert_eq!(s.transcript_display.reading().jump_target(), Some("u1"));
    });
}

fn scroll_inside_current_user(s: &mut crate::State) {
    let reading = s.transcript_display.reading_mut();
    reading.bump_manual_scroll();
    reading.record("u3", 100.0, [0.0, 60.0, 500.0, 120.0]);
}

fn previous_lookup_at(id: &str, outline: codenomad_client::timeline::Outline) -> crate::State {
    let mut s = at_user_window_start();
    s.transcript_display.reading_mut().hold(id.into());
    let (send, result) = codenomad_client::bounded(1);
    s.transcript_display.reading_mut().lookup = Some(Jump {
        scope: s.input_scope.clone(),
        position: Some(id.into()),
        manual_seq: s.transcript_display.reading().manual_scroll_seq(),
        steps: vec![true],
        result,
    });
    send.try_send(Some(outline)).unwrap();
    s
}

#[test]
fn audit_chat_previous_at_the_outline_start_does_not_consume_the_next_press() {
    let mut s = previous_lookup_at("u2", user_outline());
    s.messages.insert(0, user_row("u2"));
    let mut tx = Tx::default();
    assert!(user_target(&s, true).is_none());
    assert!(jump_user(&mut s, true, &mut tx));
    assert!(jump_user(&mut s, false, &mut tx));
    poll_jump(&mut s, &mut tx);
    assert_eq!(s.transcript_display.reading().jump_target(), Some("u2"));
}

#[test]
fn audit_chat_previous_then_next_from_an_answer_lands_on_the_following_user() {
    use serde_json::json;
    let mut outline = user_outline();
    for row in &mut outline.entries[2..] {
        row.seq += 1;
    }
    outline.entries.insert(
        2,
        serde_json::from_value(json!({
            "id":"a2","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":1
        }))
        .unwrap(),
    );
    outline.total += 1;
    let mut s = previous_lookup_at("a2", outline);
    s.messages.insert(
        0,
        crate::history::decode_message(&json!({
            "id":"a2","type":"assistant","time":{"completed":1},
            "content":[{"type":"text","text":"answer"}]
        }))
        .unwrap()
        .into(),
    );
    assert!(user_target(&s, true).is_none());
    assert_eq!(user_target(&s, false).as_deref(), Some("u3"));
    let mut tx = Tx::default();
    assert!(jump_user(&mut s, false, &mut tx));
    poll_jump(&mut s, &mut tx);
    assert_eq!(s.transcript_display.reading().jump_target(), Some("u3"));
}

fn seek_distant_user(s: &mut crate::State) -> codenomad_client::timeline::Jump {
    use crate::transport::{Command, Event};
    let (commands, input) = codenomad_client::bounded(1);
    s.commands = Some(commands);
    s.history_detached = true;
    crate::timeline::observe(s, &Event::AgentHint(true));
    crate::timeline::Timeline::fixture_seek_message(s, "u1", &mut Tx::default());
    let Command::Anchor(anchor) = input.try_recv().unwrap() else {
        panic!("expected a search anchor");
    };
    assert_eq!(anchor.message, "u1");
    assert!(!anchor.cancelled.is_closed());
    anchor
}

#[test]
fn audit_chat_newer_search_keeps_its_anchor_when_previous_user_lookup_finishes() {
    let mut s = previous_lookup_at("u3", user_outline());
    let anchor = seek_distant_user(&mut s);
    poll_jump(&mut s, &mut Tx::default());
    assert!(!anchor.cancelled.is_closed());
    assert_eq!(s.transcript_display.reading().jump_target(), None);
}

#[test]
fn audit_chat_scroll_inside_message_cancels_pending_user_lookup() {
    let mut s = previous_lookup_at("u3", user_outline());
    scroll_inside_current_user(&mut s);
    poll_jump(&mut s, &mut Tx::default());
    assert_eq!(s.transcript_display.reading().jump_target(), None);
}

#[test]
fn audit_chat_scroll_inside_message_wins_over_pending_user_window() {
    let mut s = previous_user_pending();
    assert_scrolled_bookmark_survives_resume(&mut s);
}

#[test]
fn audit_chat_wheel_cancelling_remote_search_keeps_the_scrolled_passage_on_resume() {
    let mut s = previous_user_pending();
    let anchor = seek_distant_user(&mut s);
    let scope = s.input_scope.clone();
    crate::timeline::observe_history_wheel(
        &mut s,
        &scope,
        &rune::WheelEvent::new(0.0, -40.0),
        &mut Tx::default(),
        false,
    );
    assert!(anchor.cancelled.is_closed());
    assert_scrolled_bookmark_survives_resume(&mut s);
}

fn assert_scrolled_bookmark_survives_resume(s: &mut crate::State) {
    assert!(s.reader.as_ref().unwrap().is_resuming());
    scroll_inside_current_user(s);
    let page = crate::history::Page {
        rows: vec![
            user_row("u1"),
            user_row("u2"),
            user_row("u3"),
            user_row("u4"),
        ],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    assert!(!crate::chat::reader::reconcile_bookmark(s, &page));
    assert_eq!(
        s.reader.as_ref().unwrap().bookmark(),
        &Bookmark::Message {
            id: "u3".into(),
            offset: -40.0,
        }
    );
}
