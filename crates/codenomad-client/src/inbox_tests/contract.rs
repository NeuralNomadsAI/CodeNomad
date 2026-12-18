use super::{FixtureState, LoopbackServer, inbox_json, recv_reader, run, user_json};
use crate::{
    Message, bounded,
    history::{self, Row},
    inbox::{self, InboxUnavailable},
    prompt::Delivery,
    recovery::{self, ReadingLane, demand},
    transport::{Command, Event},
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

fn row(id: &str) -> Row {
    Arc::new(Message {
        id: id.into(),
        role: "user".into(),
        completed: true,
        body: id.into(),
        usage: None,
        parts: vec![],
    })
}

#[test]
fn inbox_decoder_validates_items_and_order_consistency_detects_displaced_rows() {
    let payload = json!({
        "data": [
            {
                "id": "q1",
                "type": "user",
                "delivery": "queue",
                "time": { "created": 10 },
                "payload": {
                    "text": "raw prompt",
                    "metadata": { "displayText": "Display prompt" },
                    "skills": [{ "id": "sk_1", "name": "review" }],
                    "files": [{
                        "name": "note.txt",
                        "mime": "text/plain",
                        "source": { "type": "uri", "uri": "file:///tmp/note.txt" }
                    }]
                }
            },
            {
                "id": "syn1",
                "type": "synthetic",
                "delivery": "queue",
                "payload": { "text": "ignored synthetic" }
            },
            {
                "id": "q2",
                "type": "user",
                "delivery": "steer",
                "payload": { "text": "steer me" }
            }
        ]
    });
    let items = inbox::decode_list(&payload).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].id, "q1");
    assert_eq!(items[0].delivery, Delivery::Queue);
    assert_eq!(items[0].text, "Display prompt");
    assert_eq!(items[0].parts.len(), 2);
    assert_eq!(items[0].created, Some(10));
    assert_eq!(items[1].id, "q2");
    assert_eq!(items[1].delivery, Delivery::Steer);
    assert_eq!(items[1].text, "steer me");

    // Duplicate IDs and invalid delivery fail closed.
    assert!(
        inbox::decode_list(&json!({
            "data": [
                { "id": "dup", "type": "user", "delivery": "queue", "payload": { "text": "a" } },
                { "id": "dup", "type": "user", "delivery": "steer", "payload": { "text": "b" } }
            ]
        }))
        .is_err()
    );
    assert!(
        inbox::decode_list(&json!({
            "data": [
                { "id": "bad", "type": "user", "delivery": "urgent", "payload": { "text": "a" } }
            ]
        }))
        .is_err()
    );

    // Order consistency accepts insertions/subsets and rejects swapped shared rows.
    assert!(history::order_consistent(
        &[row("u1"), row("a1"), row("u2")],
        &[row("u0"), row("u1"), row("a1"), row("a2"), row("u2")],
    ));
    assert!(!history::order_consistent(
        &[row("u1"), row("u2"), row("a1")],
        &[row("u1"), row("a1"), row("u2")],
    ));
}

#[test]
fn decode_marks_only_lossless_plain_text_prompts_editable_and_accepts_attachment_only() {
    let list = json!({
        "data": [
            {"id": "plain", "type": "user", "delivery": "queue", "payload": {"text": "Plain follow-up", "resume": false}},
            {"id": "with_display", "type": "user", "delivery": "queue", "payload": {"text": "expanded", "metadata": {"displayText": "[Pasted #1]"}}},
            {"id": "with_agent", "type": "user", "delivery": "queue", "payload": {"text": "@coder check", "agents": [{"name": "coder"}]}},
            {"id": "att_only", "type": "user", "delivery": "steer", "payload": {"files": [{"name": "a.txt", "mime": "text/plain", "source": {"type": "uri", "uri": "file:///a.txt"}}]}},
            {"id": "with_resume", "type": "user", "delivery": "queue", "payload": {"text": "Resume turn", "resume": true}},
            {"id": "with_extra", "type": "user", "delivery": "queue", "payload": {"text": "Extra metadata", "model": {"id": "m1"}}}
        ]
    });
    let items = inbox::decode_list(&list).unwrap();
    assert_eq!(items.len(), 6);
    assert!(items[0].editable);
    assert!(!items[1].editable);
    assert!(!items[2].editable);
    assert!(!items[3].editable);
    assert_eq!(items[3].text, "");
    assert_eq!(items[3].parts.len(), 1);
    assert!(!items[4].editable);
    assert!(!items[5].editable);
}

#[test]
fn pending_inbox_keeps_a_large_admitted_prompt_and_its_sibling() {
    let prompt = crate::prompt::Prompt {
        id: Some("q1".into()),
        text: "🌊".repeat(64 * 1024 + 1),
        delivery: Some(Delivery::Queue),
        ..Default::default()
    };
    assert!(crate::prompt::fits_body(&prompt, 0));
    run(async {
        let server = LoopbackServer::start(FixtureState::new(
            vec![user_json("u1", "start")],
            vec![inbox_json("q2", "queue", "next")],
        ));
        let (out, _events) = bounded(64);
        let (commands, input) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        demand_tx.publish(Some(demand::Target::Latest));
        let (events, reader) = bounded(64);
        let task = tokio::spawn(recovery::run_with_reading(
            server.backend(),
            out,
            input,
            Arc::new(|| {}),
            Some(ReadingLane {
                demand: demand_rx,
                events,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: Default::default(),
            }),
        ));
        recv_reader(&reader, |_, event| {
            matches!(event, Event::Inbox { authoritative: true, items, .. } if items.len() == 1)
        })
        .await;
        {
            let mut state = server.state.lock().unwrap();
            let item = inbox_json("q1", "queue", &prompt.text);
            state.inbox.insert(0, item.clone());
            state.emit_native(json!({
                "type":"session.inbox.enqueued",
                "data":{"sessionID":"ses","inboxID":"q1","item":item}
            }));
        }
        recv_reader(&reader, |_, event| match event {
            Event::InboxDelta(inbox::InboxDelta::Upsert(_)) => {
                panic!("oversized enqueues must use the authoritative list")
            }
            Event::Inbox {
                authoritative: true,
                items,
                ..
            } if items.len() == 2 => {
                assert_eq!(items[0].id, "q1");
                assert!(
                    items[0].text == prompt.text,
                    "copy must keep the entire prompt"
                );
                assert_eq!(items[1].text, "next");
                true
            }
            _ => false,
        })
        .await;
        let _ = commands.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn pending_inbox_redirect_does_not_confirm_delivery_or_cancellation() {
    run(async {
        let mut state = FixtureState::new(vec![], vec![inbox_json("q1", "queue", "draft")]);
        state.patch_status = 307;
        state.delete_status = 307;
        let server = LoopbackServer::start(state);
        let backend = server.backend();
        let delivery = backend
            .update_queued_prompt_delivery("q1", Delivery::Steer)
            .await;
        let cancellation = backend.cancel_queued_prompt("q1").await;
        assert_eq!((delivery.is_ok(), cancellation.is_ok()), (false, false));
    });
}

#[test]
fn inbox_http_methods_handle_success_missing_and_unavailable() {
    run(async {
        let server = LoopbackServer::start(FixtureState::new(
            vec![user_json("u1", "hi")],
            vec![inbox_json("q1", "queue", "follow up")],
        ));
        let backend = server.backend();

        let listed = backend.session_inbox().await.unwrap().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "q1");
        assert_eq!(listed[0].delivery, Delivery::Queue);

        backend
            .update_queued_prompt_delivery("q1", Delivery::Steer)
            .await
            .unwrap();
        backend.cancel_queued_prompt("q1").await.unwrap();
        {
            let st = server.state.lock().unwrap();
            assert_eq!(st.mutations.len(), 2);
            assert_eq!(st.mutations[0].0, "PATCH");
            assert_eq!(
                st.mutations[0].1,
                "/workspaces/ws/instance/api/session/ses/inbox/q1"
            );
            assert_eq!(st.mutations[0].2, json!({"delivery": "steer"}));
            assert_eq!(st.mutations[1].0, "DELETE");
            assert_eq!(
                st.mutations[1].1,
                "/workspaces/ws/instance/api/session/ses/inbox/q1"
            );
        }

        {
            let mut st = server.state.lock().unwrap();
            st.inbox_status = 404;
            st.patch_status = 501;
            st.delete_status = 501;
        }
        assert!(backend.session_inbox().await.unwrap().is_none());
        let patch_err = backend
            .update_queued_prompt_delivery("q1", Delivery::Queue)
            .await
            .unwrap_err();
        assert!(patch_err.is::<InboxUnavailable>());
        let delete_err = backend.cancel_queued_prompt("q1").await.unwrap_err();
        assert!(delete_err.is::<InboxUnavailable>());
    });
}
