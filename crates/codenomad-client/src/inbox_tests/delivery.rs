use super::{
    FixtureState, LoopbackServer, assistant_json, inbox_json, recv_reader, run, user_json,
};
use crate::{
    bounded, inbox,
    recovery::{self, ReadingLane, demand},
    transport::{Command, Event},
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[test]
fn cross_client_user_message_with_image_appears_live_before_assistant_reply() {
    run(async {
        // Minimal valid 1x1 PNG (base64).
        const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let mut initial = FixtureState::new(
            vec![
                user_json("u1", "initial"),
                assistant_json("a1", "done", true),
            ],
            vec![],
        );
        initial.running = false;
        let server = LoopbackServer::start(initial);
        let backend = server.backend();
        let (out_tx, _out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let gen1 = demand_tx.publish(Some(demand::Target::Latest));
        let (reader_tx, reader_rx) = bounded(128);
        let reading = ReadingLane {
            demand: demand_rx,
            events: reader_tx,
            connection: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            on_session_deleted: None,
            revoked: Default::default(),
        };
        let wake: crate::Wake = Arc::new(|| {});
        let task = tokio::spawn(recovery::run_with_reading(
            backend,
            out_tx,
            cmd_rx,
            wake,
            Some(reading),
        ));

        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1 && matches!(event, Event::ReaderSync { .. })
        })
        .await;

        // Second client (e.g. Legacy) sends a user prompt with an inline PNG attachment;
        // OpenCode emits enqueued -> delivered -> step.started -> text.started/delta.
        {
            let mut st = server.state.lock().unwrap();
            st.running = true;
            st.emit_native(json!({
                "type": "session.inbox.enqueued",
                "created": 200,
                "data": {
                    "sessionID": "ses",
                    "inboxID": "u_other",
                    "item": {
                        "id": "u_other",
                        "type": "user",
                        "delivery": "steer",
                        "payload": {
                            "text": "Screenshot from legacy",
                            "files": [{
                                "name": "shot.png",
                                "mime": "image/png",
                                "source": { "type": "inline", "data": PNG_1X1 }
                            }]
                        }
                    }
                }
            }));
            st.emit_native(json!({
                "type": "session.inbox.delivered",
                "created": 201,
                "data": { "sessionID": "ses", "inboxID": "u_other" }
            }));
            st.emit_native(json!({
                "type": "session.step.started",
                "created": 202,
                "data": { "sessionID": "ses", "assistantMessageID": "a2" }
            }));
            st.emit_native(json!({
                "type": "session.text.started",
                "created": 203,
                "data": { "sessionID": "ses", "assistantMessageID": "a2", "ordinal": 0 }
            }));
            st.emit_native(json!({
                "type": "session.text.delta",
                "created": 204,
                "data": { "sessionID": "ses", "assistantMessageID": "a2", "ordinal": 0, "delta": "Looking at shot.png" }
            }));
        }

        let mut observed_messages: Vec<(String, String)> = Vec::new();
        let mut saw_user_attachment = false;
        recv_reader(&reader_rx, |seen_gen, event| {
            if seen_gen != gen1 {
                return false;
            }
            if let Event::Message(row) = event {
                if row.id == "u_other" {
                    assert_eq!(row.body, "Screenshot from legacy");
                    saw_user_attachment = row.parts.iter().any(|part| {
                        matches!(
                            part,
                            crate::content::Part::File(file)
                                if file.name.as_deref() == Some("shot.png")
                                    && file.mime == "image/png"
                                    && matches!(file.picture, Some(crate::content::PictureSource::Inline(_)))
                        )
                    });
                }
                observed_messages.push((row.id, row.role));
            }
            observed_messages.iter().any(|(id, _)| id == "a2")
        })
        .await;

        assert_eq!(
            observed_messages,
            vec![
                ("u_other".into(), "user".into()),
                ("a2".into(), "assistant".into()),
            ],
            "cross-client user message must appear live in exact order BEFORE assistant reply"
        );
        assert!(
            saw_user_attachment,
            "cross-client user message must carry its inline image attachment live"
        );

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn missed_delivered_event_resyncs_inbox_on_execution_end_and_records_delivered_timestamp() {
    run(async {
        let mut initial = FixtureState::new(
            vec![
                user_json("u1", "initial"),
                assistant_json("a1", "working", false),
            ],
            vec![inbox_json("q_busy", "steer", "follow-up during turn")],
        );
        initial.running = true;
        let server = LoopbackServer::start(initial);
        let backend = server.backend();
        let (out_tx, _out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let gen1 = demand_tx.publish(Some(demand::Target::Latest));
        let (reader_tx, reader_rx) = bounded(128);
        let reading = ReadingLane {
            demand: demand_rx,
            events: reader_tx,
            connection: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            on_session_deleted: None,
            revoked: Default::default(),
        };
        let wake: crate::Wake = Arc::new(|| {});
        let task = tokio::spawn(recovery::run_with_reading(
            backend.clone(),
            out_tx,
            cmd_rx,
            wake,
            Some(reading),
        ));

        // Initial authoritative inbox contains q_busy.
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q_busy"
                )
        })
        .await;

        // Server delivers q_busy into history and finishes execution WITHOUT sending session.inbox.delivered.
        {
            let mut st = server.state.lock().unwrap();
            st.inbox.clear();
            st.running = false;
            st.rows = vec![
                user_json("u1", "initial"),
                assistant_json("a1", "working", true),
                user_json("q_busy", "follow-up during turn"),
                assistant_json("a2", "replied", true),
            ];
            st.emit_native(json!({
                "type": "session.execution.succeeded",
                "created": 300,
                "data": { "sessionID": "ses" }
            }));
        }

        // Recovery must resync GET /inbox and publish an authoritative empty inbox + reconciled history.
        let mut saw_empty_inbox = false;
        let mut saw_committed_q_busy = false;
        recv_reader(&reader_rx, |seen_gen, event| {
            if seen_gen != gen1 {
                return false;
            }
            match event {
                Event::Inbox {
                    items,
                    authoritative: true,
                    ..
                } if items.is_empty() => {
                    saw_empty_inbox = true;
                }
                Event::ReaderSync { page, .. }
                    if page.rows.iter().any(|row| row.id == "q_busy") =>
                {
                    saw_committed_q_busy = true;
                }
                _ => {}
            }
            saw_empty_inbox && saw_committed_q_busy
        })
        .await;

        // Verify decode_inbox_id fallbacks (`data.id` / `data.item.id`) and delivered timestamp recording.
        assert_eq!(
            inbox::decode_inbox_id(&json!({ "data": { "id": "q_fallback" } })).as_deref(),
            Some("q_fallback")
        );
        assert_eq!(
            inbox::decode_inbox_id(&json!({ "data": { "item": { "id": "q_nested" } } })).as_deref(),
            Some("q_nested")
        );
        {
            let mut st = server.state.lock().unwrap();
            st.emit_native(json!({
                "type": "session.inbox.enqueued",
                "created": 1_764_402_111_000u64,
                "data": {
                    "sessionID": "ses",
                    "inboxID": "q_ts",
                    "item": {
                        "id": "q_ts",
                        "type": "user",
                        "delivery": "queue",
                        "payload": { "text": "with ts" }
                    }
                }
            }));
            st.emit_native(json!({
                "type": "session.inbox.delivered",
                "created": 1_764_402_222_000u64,
                "data": { "sessionID": "ses", "inboxID": "q_ts" }
            }));
        }
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1 && matches!(event, Event::Message(ref row) if row.id == "q_ts")
        })
        .await;
        assert_eq!(
            backend.message_created("q_ts"),
            Some(1_764_402_111_000u64),
            "delivered queued prompt must retain its created timestamp"
        );

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}
