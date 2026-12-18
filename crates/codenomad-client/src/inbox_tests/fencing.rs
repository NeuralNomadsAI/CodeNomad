use super::{
    FixtureState, LoopbackServer, assistant_json, inbox_json, recv_reader, run, user_json,
};
use crate::{
    bounded,
    recovery::{self, ReadingLane, demand},
    transport::{Command, Event},
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

#[test]
fn background_inbox_read_does_not_block_streaming_or_stall_and_generation_switch_clears_stale() {
    run(async {
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let mut initial = FixtureState::new(
            vec![user_json("u1", "start"), assistant_json("a1", "hi", false)],
            vec![inbox_json("q1", "steer", "promoted")],
        );
        initial.hold_inbox = Some((entered.clone(), release.clone()));
        let server = LoopbackServer::start(initial);
        let backend = server.backend();
        let (out_tx, out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let gen1 = demand_tx.publish(Some(demand::Target::Latest));
        let (reader_tx, reader_rx) = bounded(64);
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

        // Initial history sync completes while GET /inbox is held open in the background.
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1 && matches!(event, Event::ReaderSync { .. })
        })
        .await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while !entered.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("background GET /inbox must start");

        // While GET /inbox is held, send a live streaming delta and verify it arrives immediately.
        server.state.lock().unwrap().emit_native(json!({
            "type": "session.text.delta",
            "data": {
                "sessionID": "ses",
                "assistantMessageID": "a1",
                "ordinal": 0,
                "delta": " live-chunk"
            }
        }));
        let saw_delta = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok((_, _, Event::Text(id, _))) = reader_rx.recv().await
                    && id == "a1"
                {
                    return true;
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(
            saw_delta,
            "held background inbox GET must not block live streaming text deltas"
        );

        // Release GET /inbox: unrelated text delta must NOT reject or stall the inbox result.
        release.store(true, SeqCst);
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q1"
                )
        })
        .await;

        // Lone session.inbox.enqueued with zero subsequent SSE frames wakes via inbox_deadline.
        {
            let mut st = server.state.lock().unwrap();
            st.inbox = vec![
                inbox_json("q1", "steer", "promoted"),
                inbox_json("q2", "queue", "lone enqueue"),
            ];
            st.emit_native(json!({
                "type": "session.inbox.enqueued",
                "created": 100,
                "data": {
                    "sessionID": "ses",
                    "inboxID": "q2",
                    "item": {
                        "id": "q2",
                        "type": "user",
                        "delivery": "queue",
                        "payload": {"text": "lone enqueue"}
                    }
                }
            }));
        }
        let calls_before = server.state.lock().unwrap().inbox_calls;
        tokio::time::timeout(Duration::from_secs(3), async {
            while server.state.lock().unwrap().inbox_calls <= calls_before {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("lone enqueue must wake the loop and fetch authoritative inbox order");

        // Hold an old-generation GET /inbox across generation switch; new generation returns empty [].
        let old_entered = Arc::new(AtomicBool::new(false));
        let old_release = Arc::new(AtomicBool::new(false));
        {
            let mut st = server.state.lock().unwrap();
            st.inbox = vec![inbox_json("q-stale", "queue", "from old gen")];
            st.hold_inbox = Some((old_entered.clone(), old_release.clone()));
        }
        cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !old_entered.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("old-gen GET /inbox must start");

        // Switch generation and clear server inbox to empty [].
        server.state.lock().unwrap().inbox.clear();
        let gen2 = demand_tx.publish(Some(demand::Target::Latest));
        assert!(gen2 > gen1);
        // Release the late old-generation reply; it must be discarded and gen2 must emit empty [].
        old_release.store(true, SeqCst);
        let mut saw_gen2_empty = false;
        recv_reader(&reader_rx, |seen_gen, event| {
            if seen_gen == gen2
                && let Event::Inbox {
                    items,
                    authoritative: true,
                    ..
                } = event
            {
                assert!(
                    items.is_empty(),
                    "late old-generation inbox items must never leak into new generation"
                );
                saw_gen2_empty = true;
                return true;
            }
            false
        })
        .await;
        assert!(saw_gen2_empty);

        // Persistent inbox failure emits Event::InboxFailed after bounded retries,
        // and a subsequent successful GET with identical rows still republishes authoritative: true.
        server.state.lock().unwrap().inbox_status = 500;
        cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen2 && matches!(event, Event::InboxFailed)
        })
        .await;
        server.state.lock().unwrap().inbox_status = 200;
        cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen2
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.is_empty()
                )
        })
        .await;
        drop(out_rx);
        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn available_retry_and_queued_sse_cancel_fence_and_resync_inbox() {
    run(async {
        let initial = FixtureState::new(
            vec![user_json("u1", "start")],
            vec![inbox_json("q1", "queue", "first")],
        );
        let server = LoopbackServer::start(initial);
        let backend = server.backend();
        let (out_tx, _out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let gen1 = demand_tx.publish(Some(demand::Target::Latest));
        let (reader_tx, reader_rx) = bounded(64);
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
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q1"
                )
        })
        .await;

        // 1. Unavailable -> Available without server.connected must still resync inbox authoritatively.
        {
            let mut st = server.state.lock().unwrap();
            st.sse_queue.push_back(format!(
                "data: {}\n\n",
                json!({"type":"instance.eventStatus","instanceId":"ws","status":"disconnected"})
            ));
            st.sse_queue.push_back(format!(
                "data: {}\n\n",
                json!({"type":"instance.eventStatus","instanceId":"ws","status":"connected"})
            ));
        }
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q1"
                )
        })
        .await;

        // 2. Command::Retry must also trigger an authoritative inbox refresh even with unchanged rows.
        cmd_tx.send(Command::Retry).await.unwrap();
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q1"
                )
        })
        .await;

        // 3. In-flight GET /inbox racing a queued session.inbox.cancelled SSE frame must be fenced out.
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        {
            let mut st = server.state.lock().unwrap();
            st.hold_inbox = Some((entered.clone(), release.clone()));
        }
        cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !entered.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("raced GET /inbox must start");

        {
            let mut st = server.state.lock().unwrap();
            st.inbox.clear();
            st.emit_native(json!({
                "type": "session.inbox.cancelled",
                "data": { "sessionID": "ses", "inboxID": "q1" }
            }));
        }
        // Wait for the targeted SSE cancellation delta to be observed, then release stale GET.
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::InboxDelta(crate::inbox::InboxDelta::Removed(ref id)) if id == "q1"
                )
        })
        .await;
        release.store(true, SeqCst);

        // Authoritative replacement GET must settle with empty []; stale [q1] must NEVER reappear.
        recv_reader(&reader_rx, |seen_gen, event| {
            if seen_gen == gen1
                && let Event::Inbox {
                    items,
                    authoritative,
                    ..
                } = event
            {
                assert!(
                    items.is_empty(),
                    "stale in-flight GET must not resurrect cancelled item q1"
                );
                return authoritative;
            }
            false
        })
        .await;

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn unrelated_sse_text_burst_does_not_starve_completed_inbox_read() {
    run(async {
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let mut initial = FixtureState::new(
            vec![user_json("u1", "start"), assistant_json("a1", "hi", false)],
            vec![inbox_json("q-burst", "queue", "ready under burst")],
        );
        initial.hold_inbox = Some((entered.clone(), release.clone()));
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
            wake.clone(),
            Some(reading),
        ));

        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1 && matches!(event, Event::ReaderSync { .. })
        })
        .await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while !entered.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("held GET /inbox must start");

        // Enqueue a burst of 24 unrelated text deltas while releasing the completed inbox read.
        {
            let mut st = server.state.lock().unwrap();
            for i in 0..24 {
                st.emit_native(json!({
                    "type": "session.text.delta",
                    "data": {
                        "sessionID": "ses",
                        "assistantMessageID": "a1",
                        "ordinal": 0,
                        "delta": format!(" c{i}")
                    }
                }));
            }
        }
        release.store(true, SeqCst);

        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        fence: Some(ref fence),
                    } if items.len() == 1 && items[0].id == "q-burst" && fence.is_valid()
                )
        })
        .await;

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;

        // A historical reader receiving server.connected still schedules and publishes a fresh valid inbox GET.
        let mut hist = FixtureState::new(
            vec![user_json("m1", "older")],
            vec![inbox_json("q-hist", "queue", "pending while historical")],
        );
        hist.newer_cursor = Some(json!({"kind": "after", "messageID": "m1"}));
        let hist_server = LoopbackServer::start(hist);
        let hist_backend = hist_server.backend();
        let (out_tx, _out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let hgen = demand_tx.publish(Some(demand::Target::Around("m1".into())));
        let (h_tx, h_rx) = bounded(64);
        let h_reading = ReadingLane {
            demand: demand_rx,
            events: h_tx,
            connection: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            on_session_deleted: None,
            revoked: Default::default(),
        };
        let h_task = tokio::spawn(recovery::run_with_reading(
            hist_backend,
            out_tx,
            cmd_rx,
            wake,
            Some(h_reading),
        ));
        recv_reader(&h_rx, |seen_gen, event| {
            seen_gen == hgen
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q-hist"
                )
        })
        .await;
        let calls_before = hist_server.state.lock().unwrap().inbox_calls;
        hist_server
            .state
            .lock()
            .unwrap()
            .emit_native(json!({"type": "server.connected", "data": {}}));
        recv_reader(&h_rx, |seen_gen, event| {
            seen_gen == hgen
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        fence: Some(ref f),
                    } if items.len() == 1 && items[0].id == "q-hist" && f.is_valid()
                )
        })
        .await;
        assert!(hist_server.state.lock().unwrap().inbox_calls > calls_before);
        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), h_task).await;
    });
}
