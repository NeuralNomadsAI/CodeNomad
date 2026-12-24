use super::{
    FixtureState, LoopbackServer, assistant_json, inbox_json, recv_reader, run, user_json,
};
use crate::{
    bounded,
    inbox::QueuedPrompt,
    prompt::Delivery,
    recovery::{self, ReadingLane, demand},
    transport::{Command, Event, HistoryEdge},
};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

#[test]
fn delivery_promotion_and_reconnect_reconcile_authoritative_order_without_duplicates() {
    run(async {
        let server = LoopbackServer::start(FixtureState::new(
            vec![
                user_json("u1", "start"),
                assistant_json("a1", "working", false),
            ],
            vec![
                inbox_json("q1", "queue", "first queued"),
                inbox_json("q2", "queue", "second queued"),
            ],
        ));
        let backend = server.backend();
        let (out_tx, _out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let generation = demand_tx.publish(Some(demand::Target::Latest));
        let (reader_tx, reader_rx) = bounded(64);
        let connection = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let reading = ReadingLane {
            demand: demand_rx,
            events: reader_tx,
            connection,
            on_session_deleted: None,
            revoked: Default::default(),
        };
        let wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = wakes.clone();
        let wake: crate::Wake = Arc::new(move || {
            wake_count.fetch_add(1, SeqCst);
        });
        let task = tokio::spawn(recovery::run_with_reading(
            backend,
            out_tx,
            cmd_rx,
            wake,
            Some(reading),
        ));

        // 1. Initial sync delivers committed rows and authoritative inbox.
        let mut initial_rows = Vec::new();
        let mut initial_inbox: Vec<QueuedPrompt> = Vec::new();
        recv_reader(&reader_rx, |seen_gen, event| {
            assert_eq!(seen_gen, generation);
            match event {
                Event::ReaderSync { page, .. } => {
                    initial_rows = page.rows.iter().map(|r| r.id.clone()).collect();
                }
                Event::Inbox {
                    items,
                    authoritative: true,
                    ..
                } => {
                    initial_inbox = items;
                }
                _ => {}
            }
            !initial_rows.is_empty() && initial_inbox.len() == 2
        })
        .await;
        assert_eq!(initial_rows, vec!["u1", "a1"]);
        assert_eq!(
            initial_inbox
                .iter()
                .map(|i| (i.id.as_str(), i.delivery))
                .collect::<Vec<_>>(),
            vec![("q1", Delivery::Queue), ("q2", Delivery::Queue)]
        );

        // 2. Promote q2 to steer -> SSE event + authoritative inbox reorders [q2(steer), q1(queue)].
        {
            let mut st = server.state.lock().unwrap();
            st.inbox = vec![
                inbox_json("q2", "steer", "second queued"),
                inbox_json("q1", "queue", "first queued"),
            ];
            st.emit_native(json!({
                "type": "session.inbox.delivery.changed",
                "data": { "sessionID": "ses", "inboxID": "q2", "delivery": "steer" }
            }));
        }
        let mut promoted_order = Vec::new();
        recv_reader(&reader_rx, |_, event| {
            if let Event::Inbox {
                items,
                authoritative: true,
                ..
            } = event
            {
                let ids: Vec<_> = items.iter().map(|i| (i.id.clone(), i.delivery)).collect();
                if ids
                    == vec![
                        ("q2".into(), Delivery::Steer),
                        ("q1".into(), Delivery::Queue),
                    ]
                {
                    promoted_order = ids;
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(
            promoted_order,
            vec![
                ("q2".into(), Delivery::Steer),
                ("q1".into(), Delivery::Queue)
            ]
        );

        // 3. Deliver q2 while moving it ahead of a1 in authoritative history -> ReaderSync reconciles exact order.
        {
            let mut st = server.state.lock().unwrap();
            st.inbox = vec![inbox_json("q1", "queue", "first queued")];
            st.rows = vec![
                user_json("u1", "start"),
                user_json("q2", "second queued"),
                assistant_json("a1", "working", true),
            ];
            st.emit_native(json!({
                "type": "session.inbox.delivered",
                "data": { "sessionID": "ses", "inboxID": "q2" }
            }));
        }
        let mut delivered_rows = Vec::new();
        recv_reader(&reader_rx, |_, event| {
            if let Event::ReaderSync { page, .. } = event {
                let ids: Vec<_> = page.rows.iter().map(|r| r.id.clone()).collect();
                if ids == vec!["u1", "q2", "a1"] {
                    delivered_rows = ids;
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(delivered_rows, vec!["u1", "q2", "a1"]);

        // 4. Drop SSE. An inbox read still pending from q2 must see q1 queued
        // until the next stream opens and exposes the silent delivery.
        {
            let mut st = server.state.lock().unwrap();
            assert_eq!(st.sse_connections, 1);
            st.finish_on_reconnect = Some(vec![
                user_json("u1", "start"),
                user_json("q2", "second queued"),
                assistant_json("a1", "working", true),
                user_json("q1", "first queued"),
                assistant_json("a2", "done", true),
            ]);
        }
        let mut reconnected_rows = Vec::new();
        let mut reconnected_inbox = vec![inbox_json("placeholder", "queue", "x")];
        recv_reader(&reader_rx, |seen_gen, event| {
            assert_eq!(seen_gen, generation);
            match event {
                Event::ReaderSync { page, .. } => {
                    reconnected_rows = page.rows.iter().map(|r| r.id.clone()).collect();
                }
                Event::Inbox {
                    items,
                    authoritative: true,
                    ..
                } if items.is_empty() => {
                    reconnected_inbox.clear();
                }
                _ => {}
            }
            reconnected_rows == vec!["u1", "q2", "a1", "q1", "a2"] && reconnected_inbox.is_empty()
        })
        .await;
        assert!(server.state.lock().unwrap().sse_connections >= 2);

        // 5. Generation change fences old generation events cleanly.
        let next_gen = demand_tx.publish(Some(demand::Target::Latest));
        assert!(next_gen > generation);
        let mut saw_next_gen = false;
        recv_reader(&reader_rx, |seen_gen, event| {
            if seen_gen == next_gen && matches!(event, Event::ReaderSync { .. }) {
                saw_next_gen = true;
                return true;
            }
            false
        })
        .await;
        assert!(saw_next_gen);

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn pagination_detects_reordered_overlap_and_schedules_authoritative_resync() {
    run(async {
        let mut initial =
            FixtureState::new(vec![user_json("m1", "one"), user_json("m2", "two")], vec![]);
        initial.newer_cursor = Some(json!({"kind":"after","messageID":"m2"}));
        let server = LoopbackServer::start(initial);
        let backend = server.backend();
        let (out_tx, _out_rx) = bounded(64);
        let (cmd_tx, cmd_rx) = bounded(16);
        let (demand_tx, demand_rx) = demand::open();
        let _ = demand_tx.publish(Some(demand::Target::Around("m1".into())));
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

        // Wait for initial historical window [m1, m2].
        recv_reader(&reader_rx, |_, event| {
            matches!(event, Event::ReaderSync { page, .. } if page.rows.len() == 2 && page.newer.is_some())
        })
        .await;

        // Server reorders overlap [m2, m1, m3] at tail while paging After.
        {
            let mut st = server.state.lock().unwrap();
            st.rows = vec![
                user_json("m2", "two"),
                user_json("m1", "one"),
                user_json("m3", "three"),
            ];
            st.newer_cursor = None;
        }
        let (_cancel_tx, cancel_rx) = bounded(1);
        cmd_tx
            .send(Command::Page(HistoryEdge::After, cancel_rx))
            .await
            .unwrap();

        let mut offered = Vec::new();
        let mut resynced = Vec::new();
        recv_reader(&reader_rx, |_, event| {
            match event {
                Event::PageOffered { page, admit, .. } => {
                    assert!(admit.accept());
                    offered = page.rows.iter().map(|r| r.id.clone()).collect();
                }
                Event::ReaderSync { page, .. } => {
                    resynced = page.rows.iter().map(|r| r.id.clone()).collect();
                }
                _ => {}
            }
            offered == vec!["m2", "m1", "m3"] && resynced == vec!["m2", "m1", "m3"]
        })
        .await;
        assert_eq!(offered, vec!["m2", "m1", "m3"]);
        assert_eq!(resynced, vec!["m2", "m1", "m3"]);

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn persistent_inbox_history_overlap_prefers_committed_and_bounds_repairs() {
    run(async {
        // Server persistently reports already-committed u1 inside /inbox alongside q2.
        let initial = FixtureState::new(
            vec![user_json("u1", "committed")],
            vec![
                inbox_json("u1", "queue", "stale duplicate"),
                inbox_json("q2", "queue", "real queued"),
            ],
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

        // Published Event::Inbox must suppress committed u1 and retain only q2.
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1
                && matches!(
                    event,
                    Event::Inbox {
                        items,
                        authoritative: true,
                        ..
                    } if items.len() == 1 && items[0].id == "q2"
                )
        })
        .await;

        // Initial overlap schedules repair #1; wait for it to settle before measuring further SyncInbox triggers.
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1 && matches!(event, Event::ReaderSync { .. })
        })
        .await;

        // Next SyncInbox hits repair #2 (the cap); wait for its history repair to settle.
        let page_calls_before = server.state.lock().unwrap().page_calls;
        cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
        recv_reader(&reader_rx, |seen_gen, event| {
            seen_gen == gen1 && matches!(event, Event::ReaderSync { .. })
        })
        .await;
        let page_calls_after_cap = server.state.lock().unwrap().page_calls;
        assert_eq!(
            page_calls_after_cap - page_calls_before,
            1,
            "second overlap should trigger exactly one bounded repair"
        );

        // Further SyncInbox triggers with persistent overlap must NOT schedule any more history repairs.
        for _ in 0..3 {
            cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
            recv_reader(&reader_rx, |seen_gen, event| {
                seen_gen == gen1
                    && matches!(
                        event,
                        Event::Inbox {
                            items,
                            authoritative: true,
                            ..
                        } if items.len() == 1 && items[0].id == "q2"
                    )
            })
            .await;
        }
        assert_eq!(
            server.state.lock().unwrap().page_calls,
            page_calls_after_cap,
            "once capped, further SyncInbox triggers must not schedule more overlap repairs"
        );

        // Even with overlap repairs saturated on u1, an unrelated disappearance of q2 still resyncs history.
        {
            let mut st = server.state.lock().unwrap();
            st.inbox = vec![inbox_json("u1", "queue", "stale duplicate")];
            st.rows = vec![user_json("u1", "committed"), user_json("q2", "real queued")];
        }
        cmd_tx.send(Command::SyncInbox(0)).await.unwrap();
        let mut saw_committed_q2 = false;
        recv_reader(&reader_rx, |seen_gen, event| {
            if seen_gen == gen1
                && let Event::ReaderSync { page, .. } = event
                && page.rows.iter().any(|r| r.id == "q2")
            {
                saw_committed_q2 = true;
                return true;
            }
            false
        })
        .await;
        assert!(saw_committed_q2);

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}

#[test]
fn transient_blocked_window_retries_and_loads_history_without_parking() {
    run(async {
        let mut initial = FixtureState::new(
            vec![
                user_json("u1", "hello"),
                assistant_json("a1", "world", true),
            ],
            vec![],
        );
        initial.running = false;
        initial.blocked_window_count = 2;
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

        let mut loaded_ids = Vec::new();
        recv_reader(&reader_rx, |seen_gen, event| {
            assert!(
                !matches!(event, Event::Failed(_)),
                "transient blocked window must retry before emitting Event::Failed"
            );
            if seen_gen == gen1
                && let Event::ReaderSync { page, .. } = event
            {
                loaded_ids = page.rows.iter().map(|r| r.id.clone()).collect();
                return true;
            }
            false
        })
        .await;
        assert_eq!(loaded_ids, vec!["u1", "a1"]);
        assert!(server.state.lock().unwrap().page_calls >= 3);

        let _ = cmd_tx.send(Command::Close).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    });
}
