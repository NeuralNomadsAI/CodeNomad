//! Unit tests for reader fences, deduplication, reconciliation, and inbox admission.
use super::{
    Reader,
    dedup::{
        OverlapKind, OverlapSnapshot, Seen, apply_frozen_tool_end_times, can_restart,
        collect_unsettled_turn_tools, drain_resident_inbox_overlaps, evicted_live_prefix,
        reconcile_owed_synthetics, retain_unclosed_owed_text, same_synthetic_report, tool_settled,
    },
    fence::{
        PostReadOutcome, SyncAdmission, SyncAdmissionInput, SyncReadErrorAction,
        classify_fenced_result, decide_sync_admission, decide_sync_read_error, read_diagnostic,
    },
    reconcile::{
        EXECUTION_SETTLEMENT_ATTEMPTS, InboxScheduleInput, REPAIR_COOLDOWN, SETTLEMENT_BACKOFF_MS,
        SyncScheduleInput, advance_settlement_retries, can_start_inbox_sync, can_start_sync,
        compute_repair_target, decide_inbox_overlap_repair, next_inbox_retry_delay,
        settlement_delay,
    },
};
use crate::{
    content::{Part, Text, TextProvenance},
    history,
    inbox::QueuedPrompt,
    prompt::Delivery,
    runtime::Instant,
};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

fn decode_row(value: serde_json::Value) -> history::Row {
    Arc::new(history::decode_message(&value).unwrap())
}

fn queued_prompt(id: &str) -> QueuedPrompt {
    QueuedPrompt {
        id: id.into(),
        delivery: Delivery::Queue,
        text: format!("text-{id}"),
        parts: vec![],
        created: Some(1),
        editable: true,
    }
}

#[test]
fn a_replayed_start_cannot_restart_a_row_that_already_produced_output() {
    let mut row =
        history::decode_message(&json!({"id":"assistant","type":"assistant","content":[]}))
            .unwrap();
    assert!(can_restart(&row));
    row.parts.push(Part::Text(Text::new(
        None,
        String::new(),
        TextProvenance::Live,
    )));
    assert!(can_restart(&row));
    row.completed = true;
    assert!(!can_restart(&row));
    row.completed = false;
    row.parts[0] = Part::Text(Text::new(
        None,
        "already painted".into(),
        TextProvenance::Live,
    ));
    assert!(!can_restart(&row));
    let tool = history::decode_message(&json!({"id":"assistant","type":"assistant","content":[
        {"type":"tool","id":"read","name":"read","state":{"status":"running"}}
    ]}))
    .unwrap();
    assert!(!can_restart(&tool));
}

#[test]
fn unknown_error_details_are_private_and_known_anchor_failures_are_distinct() {
    let unknown: history::Error = "credential text that must stay private".into();
    assert_eq!(read_diagnostic(&unknown), "contract validation");
    let anchor: history::Error = "resident anchor missing".into();
    assert_eq!(read_diagnostic(&anchor), "resident anchor missing");
}

#[test]
fn seen_deduplicates_events_and_evicts_oldest_past_ring_limit() {
    let mut seen = Seen::new();
    let first = json!({"type":"delta","id":0,"nested":[true,null,"x"]});
    assert!(seen.insert(&first));
    assert!(!seen.insert(&first));
    // Distinct JSON types with similar representations must not collide.
    assert!(seen.insert(&json!({"type":"delta","id":"0","nested":[true,null,"x"]})));
    assert!(seen.insert(&json!({"type":"delta","id":0.0,"nested":[true,null,"x"]})));
    for i in 1..300 {
        assert!(seen.insert(&json!({"type":"delta","seq":i})));
    }
    // `first` was evicted after 256 subsequent unique entries and can be inserted again.
    assert!(seen.insert(&first));
    seen.clear();
    assert!(seen.insert(&first));
}

#[test]
fn decide_sync_admission_distinguishes_quiescent_streaming_and_deferred() {
    let base = SyncAdmissionInput {
        reused_or_cold_fence: false,
        historical_target: false,
        page_has_newer: false,
        wire_history_current: true,
        wire_valid_stamp: true,
        execution_revision_matches: true,
        rx_empty: true,
        window_fence_current: true,
        cold_boundary_current: true,
    };
    assert_eq!(decide_sync_admission(base), SyncAdmission::Quiescent);

    // Live version advanced during streaming -> admitted as Streaming, not Quiescent.
    assert_eq!(
        decide_sync_admission(SyncAdmissionInput {
            wire_valid_stamp: false,
            ..base
        }),
        SyncAdmission::Streaming
    );

    // Non-empty rx queue prevents quiescence but still allows live streaming admission.
    assert_eq!(
        decide_sync_admission(SyncAdmissionInput {
            rx_empty: false,
            ..base
        }),
        SyncAdmission::Streaming
    );

    // Cold/reused window requires matching execution revision and current window fence for quiescence.
    assert_eq!(
        decide_sync_admission(SyncAdmissionInput {
            reused_or_cold_fence: true,
            execution_revision_matches: false,
            ..base
        }),
        SyncAdmission::Streaming
    );
    assert_eq!(
        decide_sync_admission(SyncAdmissionInput {
            reused_or_cold_fence: true,
            cold_boundary_current: false,
            window_fence_current: false,
            ..base
        }),
        SyncAdmission::Defer
    );

    // Historical target with `newer` cursor is quiescent solely when wire history revision is current.
    assert_eq!(
        decide_sync_admission(SyncAdmissionInput {
            historical_target: true,
            page_has_newer: true,
            wire_valid_stamp: false,
            rx_empty: false,
            ..base
        }),
        SyncAdmission::Quiescent
    );
    assert_eq!(
        decide_sync_admission(SyncAdmissionInput {
            historical_target: true,
            page_has_newer: true,
            wire_history_current: false,
            ..base
        }),
        SyncAdmission::Defer
    );
}

#[test]
fn classify_fenced_result_prioritizes_placement_and_stream_invalidation() {
    assert_eq!(
        classify_fenced_result(true, false, true, true, false, false),
        PostReadOutcome::Invalidate
    );
    assert_eq!(
        classify_fenced_result(false, true, true, true, false, false),
        PostReadOutcome::Invalidate
    );
    assert_eq!(
        classify_fenced_result(false, false, true, false, true, true),
        PostReadOutcome::StreamClosed
    );
    assert_eq!(
        classify_fenced_result(false, false, false, true, false, true),
        PostReadOutcome::StreamClosed
    );
    assert_eq!(
        classify_fenced_result(false, false, false, true, true, false),
        PostReadOutcome::Invalidate
    );
    assert_eq!(
        classify_fenced_result(false, false, false, false, true, false),
        PostReadOutcome::Keep
    );
}

#[test]
fn decide_sync_read_error_handles_anchor_fallback_and_bounded_retries() {
    assert_eq!(
        decide_sync_read_error(true, true, "contract validation", false, 0),
        SyncReadErrorAction::FallbackAroundToLatest
    );
    assert_eq!(
        decide_sync_read_error(true, false, "resident anchor missing", false, 0),
        SyncReadErrorAction::FallbackAroundToLatest
    );
    assert_eq!(
        decide_sync_read_error(false, true, "resident anchor missing", false, 0),
        SyncReadErrorAction::ParkAndFail
    );
    assert_eq!(
        decide_sync_read_error(
            false,
            false,
            "window unavailable or anchor changed",
            false,
            0
        ),
        SyncReadErrorAction::RetryAfter(Duration::from_millis(150))
    );
    assert_eq!(
        decide_sync_read_error(
            false,
            false,
            "http status=None timeout=true decode=false",
            true,
            3
        ),
        SyncReadErrorAction::RetryAfter(Duration::from_millis(1200))
    );
    assert_eq!(
        decide_sync_read_error(
            false,
            false,
            "http status=None timeout=true decode=false",
            true,
            4
        ),
        SyncReadErrorAction::ParkAndFail
    );
}

#[test]
fn repair_cooldown_settlement_backoff_and_inbox_decisions_are_pure() {
    let t0 = Instant::now();
    assert_eq!(
        compute_repair_target(t0, None, false, false),
        Some(t0 + Duration::from_millis(100))
    );
    assert_eq!(compute_repair_target(t0, None, true, false), None);
    assert_eq!(
        compute_repair_target(t0, Some(t0), true, true),
        Some(t0 + REPAIR_COOLDOWN)
    );

    // Settlement backoff takes the minimum delay across execution, tools, and synthetics.
    let mut exec = EXECUTION_SETTLEMENT_ATTEMPTS;
    let mut owed_tools = HashMap::from([(("m1".into(), "c1".into()), 2)]);
    let mut owed_synthetics = HashMap::from([("s1".into(), (0, 0))]);
    let delay = advance_settlement_retries(&mut exec, true, &mut owed_tools, &mut owed_synthetics);
    assert_eq!(delay, Some(Duration::from_millis(SETTLEMENT_BACKOFF_MS[0])));
    assert_eq!(exec, EXECUTION_SETTLEMENT_ATTEMPTS - 1);
    assert_eq!(owed_tools.get(&("m1".into(), "c1".into())), Some(&3));
    assert_eq!(owed_synthetics.get("s1"), Some(&(1, 0)));
    assert_eq!(settlement_delay(0), None);
    assert_eq!(settlement_delay(7), None);

    // Inbox overlap repair caps at 2 consecutive overlap-triggered repairs and resets when clean.
    let mut repairs = 0;
    assert!(decide_inbox_overlap_repair(false, true, &mut repairs));
    assert_eq!(repairs, 1);
    assert!(decide_inbox_overlap_repair(false, true, &mut repairs));
    assert_eq!(repairs, 2);
    assert!(!decide_inbox_overlap_repair(false, true, &mut repairs));
    assert!(decide_inbox_overlap_repair(true, true, &mut repairs));
    assert!(!decide_inbox_overlap_repair(false, false, &mut repairs));
    assert_eq!(repairs, 0);

    // Inbox retry backoff yields 200ms, 400ms, 600ms, then exhausts.
    let mut inbox_retries = 0;
    assert_eq!(
        next_inbox_retry_delay(&mut inbox_retries),
        Some(Duration::from_millis(200))
    );
    assert_eq!(
        next_inbox_retry_delay(&mut inbox_retries),
        Some(Duration::from_millis(400))
    );
    assert_eq!(
        next_inbox_retry_delay(&mut inbox_retries),
        Some(Duration::from_millis(600))
    );
    assert_eq!(next_inbox_retry_delay(&mut inbox_retries), None);

    let sync_ready = SyncScheduleInput {
        active_reader: true,
        demand_closed: false,
        dirty: true,
        parked: false,
        awaiting_anchor: false,
        opened: true,
        upstream: true,
        stream_closed: false,
        placement_changed: false,
        historical: false,
    };
    assert!(can_start_sync(sync_ready));
    assert!(!can_start_sync(SyncScheduleInput {
        awaiting_anchor: true,
        ..sync_ready
    }));
    let inbox_ready = InboxScheduleInput {
        active_reader: true,
        demand_closed: false,
        inbox_dirty: true,
        inbox_supported: true,
        opened: true,
        upstream: true,
        stream_closed: false,
        placement_changed: false,
        applied_caught_up: true,
        has_flight: false,
    };
    assert!(can_start_inbox_sync(inbox_ready));
    assert!(!can_start_inbox_sync(InboxScheduleInput {
        applied_caught_up: false,
        ..inbox_ready
    }));
}

#[test]
fn pure_row_reconciliation_handles_eviction_tools_synthetics_and_inbox_overlap() {
    let r1 = decode_row(json!({"id":"m1","type":"user","text":"first"}));
    let r2 = decode_row(json!({"id":"m2","type":"assistant","content":[
        {"type":"tool","id":"call_1","name":"read","time":{"ran":10},"state":{"status":"running"}}
    ]}));
    let r3 = decode_row(json!({"id":"m3","type":"user","text":"second"}));
    let resident = vec![r1.clone(), r2.clone(), r3.clone()];

    // Prefix before shared boundary `m2` is identified as evicted; `m3` is not.
    let live_page = history::Page {
        rows: vec![r2.clone(), r3.clone()],
        older: Some(json!({"kind":"before","messageID":"m2"})),
        newer: None,
        running: false,
        user_file_references: false,
    };
    let evicted = evicted_live_prefix(&resident, &live_page);
    assert!(evicted.contains("m1"));
    assert!(!evicted.contains("m2"));
    assert!(!evicted.contains("m3"));

    // Unsettled tools after the last user message are collected and frozen with bounded end time.
    let mut owed_tools = HashMap::new();
    let mut frozen_tools = HashMap::new();
    let turn_rows = vec![r1.clone(), r2.clone()];
    collect_unsettled_turn_tools(&turn_rows, Some(42), &mut owed_tools, &mut frozen_tools);
    assert!(owed_tools.contains_key(&("m2".into(), "call_1".into())));
    assert_eq!(frozen_tools.get(&("m2".into(), "call_1".into())), Some(&42));
    assert!(!tool_settled(&turn_rows, "m2", "call_1"));

    let mut mutable_rows = turn_rows;
    apply_frozen_tool_end_times(&mut mutable_rows, &frozen_tools);
    let frozen_end = mutable_rows[1].parts.iter().find_map(|p| match p {
        Part::Tool(t) if t.id == "call_1" => t.ended,
        _ => None,
    });
    assert_eq!(frozen_end, Some(42));

    // Owed text clears once its text part reaches TextProvenance::Closed.
    let mut closed_msg =
        history::decode_message(&json!({"id":"m4","type":"assistant","content":[]})).unwrap();
    closed_msg.parts.push(Part::Text(Text::new(
        None,
        "done".into(),
        TextProvenance::Closed,
    )));
    let closed_row = Arc::new(closed_msg);
    let mut owed = HashSet::from([("m4".into(), 0), ("m5".into(), 0)]);
    retain_unclosed_owed_text(&mut owed, &[closed_row]);
    assert!(!owed.contains(&("m4".into(), 0)));
    assert!(owed.contains(&("m5".into(), 0)));

    // Owed synthetic rows absent from live snapshot are preserved, and duplicate reports clear them.
    let make_synthetic = |id: &str| {
        let mut msg =
            history::decode_message(&json!({"id":id,"type":"synthetic","content":[]})).unwrap();
        msg.parts
            .push(Part::SubagentReport(crate::content::SubagentReport {
                child: "c1".into(),
                state: "completed".into(),
                body: "ok".into(),
                created: 100,
            }));
        Arc::new(msg)
    };
    let syn_a = make_synthetic("syn-local");
    let syn_server = make_synthetic("msg_server");
    assert!(same_synthetic_report(&syn_a, &syn_server));
    let mut page_missing_syn = history::Page {
        rows: vec![r1.clone()],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    let mut owed_synthetics = HashMap::from([("syn-local".into(), (0u8, 0usize))]);
    reconcile_owed_synthetics(
        &[r1.clone(), syn_a.clone()],
        &mut page_missing_syn,
        &mut owed_synthetics,
    );
    assert!(page_missing_syn.rows.iter().any(|r| r.id == "syn-local"));
    assert!(owed_synthetics.contains_key("syn-local"));

    let mut page_with_server_syn = history::Page {
        rows: vec![r1, syn_server],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    reconcile_owed_synthetics(&[syn_a], &mut page_with_server_syn, &mut owed_synthetics);
    assert!(owed_synthetics.is_empty());

    // Inbox overlaps with resident known IDs are drained in order.
    let mut inbox = vec![
        queued_prompt("m2"),
        queued_prompt("q-keep"),
        queued_prompt("m3"),
    ];
    let known = HashSet::from(["m2".into(), "m3".into()]);
    let removed = drain_resident_inbox_overlaps(&mut inbox, &known);
    assert_eq!(removed, vec!["m2".to_string(), "m3".to_string()]);
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].id, "q-keep");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stream_close_aborts_in_flight_page_with_stream_closed_failure() {
    use super::fence::{Fence, PageFailure, read_page};
    use crate::{backend::Backend, stream};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let wire = stream::State::default();
        wire.alive.store(true, std::sync::atomic::Ordering::SeqCst);
        wire.upstream
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut fut = std::pin::pin!(read_page(
            &backend,
            None,
            0,
            &wire,
            Fence::History(0),
            std::future::pending(),
        ));
        assert!(futures_lite::future::poll_once(&mut fut).await.is_none());
        wire.close_stream();
        assert!(matches!(
            futures_lite::future::poll_once(&mut fut).await,
            Some(Some(Err(PageFailure::StreamClosed)))
        ));

        // Exercise the HTTP-error branch directly: wire is still open when polling starts,
        // closes during the HTTP poll, and the HTTP future returns Err(...) so read_page
        // must reclassify the read error as StreamClosed rather than Read.
        let closing_wire = Arc::new(stream::State::default());
        closing_wire
            .alive
            .store(true, std::sync::atomic::Ordering::SeqCst);
        closing_wire
            .upstream
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let close_on_poll = Arc::clone(&closing_wire);
        let outcome = read_page(
            &backend,
            None,
            0,
            &closing_wire,
            Fence::History(0),
            std::future::poll_fn(move |_| {
                close_on_poll.close_stream();
                std::task::Poll::Ready(Err("transient read failure".into()))
            }),
        )
        .await;
        assert!(matches!(outcome, Some(Err(PageFailure::StreamClosed))));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn read_fenced_reacts_immediately_to_fence_invalidations_without_polling() {
    use super::fence::{Fence, read_page};
    use crate::{backend::Backend, stream};
    use std::sync::atomic::Ordering::SeqCst;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.workspace = "ws-reactive".into();
        backend.session = "ses-reactive".into();

        let active_wire = || {
            let wire = stream::State::default();
            wire.alive.store(true, SeqCst);
            wire.upstream.store(true, SeqCst);
            wire
        };

        // 1. Fence::History ignores version bumps and cancels immediately on history revision.
        let wire = active_wire();
        let mut hist_fut = std::pin::pin!(read_page(
            &backend,
            None,
            0,
            &wire,
            Fence::History(0),
            std::future::pending(),
        ));
        assert!(
            futures_lite::future::poll_once(&mut hist_fut)
                .await
                .is_none()
        );
        wire.bump_version();
        assert!(
            futures_lite::future::poll_once(&mut hist_fut)
                .await
                .is_none()
        );
        wire.bump_history_revision();
        assert!(matches!(
            futures_lite::future::poll_once(&mut hist_fut).await,
            Some(None)
        ));

        // 2. Fence::Navigation cancels immediately on interruption revision bump.
        let wire = active_wire();
        let mut nav_fut = std::pin::pin!(read_page(
            &backend,
            None,
            0,
            &wire,
            Fence::Navigation(0, 0),
            std::future::pending(),
        ));
        assert!(
            futures_lite::future::poll_once(&mut nav_fut)
                .await
                .is_none()
        );
        wire.bump_interruption_revision();
        assert!(matches!(
            futures_lite::future::poll_once(&mut nav_fut).await,
            Some(None)
        ));

        // 3. Fence::Cold cancels immediately when HistoryFence's hub location changes.
        let wire = active_wire();
        let boundary = backend.history_fence();
        let mut cold_fut = std::pin::pin!(read_page(
            &backend,
            None,
            0,
            &wire,
            Fence::Cold {
                revision: 0,
                boundary: &boundary,
            },
            std::future::pending(),
        ));
        assert!(
            futures_lite::future::poll_once(&mut cold_fut)
                .await
                .is_none()
        );
        backend
            .client
            .sse_hub()
            .note_session_location_change(&backend.workspace, &backend.session);
        assert!(matches!(
            futures_lite::future::poll_once(&mut cold_fut).await,
            Some(None)
        ));

        // 4. Fence::Cold cancels immediately when WindowFence::invalidate() revokes boundary.
        let wire = active_wire();
        let boundary = backend.history_fence();
        let window_fence = boundary.prefetched_window_fence();
        let mut revoked_fut = std::pin::pin!(read_page(
            &backend,
            None,
            0,
            &wire,
            Fence::Cold {
                revision: 0,
                boundary: &boundary,
            },
            std::future::pending(),
        ));
        assert!(
            futures_lite::future::poll_once(&mut revoked_fut)
                .await
                .is_none()
        );
        window_fence.invalidate();
        assert!(matches!(
            futures_lite::future::poll_once(&mut revoked_fut).await,
            Some(None)
        ));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn wire_inbox_fence_rejects_in_flight_and_blocked_publication_invalidation() {
    use super::{super::demand, InboxReply, Lane, ReadingLane};
    use crate::{backend::Backend, bounded, stream, transport::Event};
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let (out_tx, _out_rx) = bounded(4);
        let (_in_tx, in_rx) = bounded(4);
        let (_demand_tx, demand_rx) = demand::open();
        let (reader_tx, reader_rx) = bounded(1);
        let reading = ReadingLane {
            demand: demand_rx,
            events: reader_tx.clone(),
            connection: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            on_session_deleted: None,
            revoked: Default::default(),
        };
        let wake: crate::Wake = Arc::new(|| {});
        let wire = Arc::new(stream::State::default());
        let mut reader = Reader::new();
        let lane = Lane {
            backend: &backend,
            reading: Some(&reading),
            rx: &in_rx,
            wire: &wire,
            out: &out_tx,
            wake: &wake,
        };
        let stale_item = queued_prompt("q-stale");

        // 1. Reader seq still matches, but SSE ingress already bumped wire.inbox -> rejected.
        let captured = wire.inbox.capture();
        let mark1 = wire.inbox.record_ingress();
        let _ = reader
            .finish_inbox_read(
                &lane,
                1,
                InboxReply {
                    epoch: 1,
                    generation: reader.generation,
                    seq: reader.inbox_version,
                    sync_epoch: 0,
                    wire_inbox: captured,
                    result: Ok(Some(vec![stale_item.clone()])),
                },
            )
            .await
            .unwrap();
        assert!(reader_rx.is_empty());
        assert!(reader.inbox_dirty && !reader.inbox_published);

        // 1b. Capturing an unapplied ingress watermark must also be rejected before recovery catches up.
        let captured_unapplied = wire.inbox.capture();
        let _ = reader
            .finish_inbox_read(
                &lane,
                1,
                InboxReply {
                    epoch: 1,
                    generation: reader.generation,
                    seq: reader.inbox_version,
                    sync_epoch: 0,
                    wire_inbox: captured_unapplied,
                    result: Ok(Some(vec![stale_item.clone()])),
                },
            )
            .await
            .unwrap();
        assert!(
            reader_rx.is_empty(),
            "snapshot must not be admitted while applied watermark lags ingress"
        );
        wire.inbox.advance_applied(mark1);

        // 2. Reader channel is full while finish_inbox_read awaits send; SSE bumps wire.inbox
        // before the slot drains -> emitted Event::Inbox carries an invalidated fence and reader reschedules.
        reader_tx.send((0, 0, Event::Done)).await.unwrap();
        let captured2 = wire.inbox.capture();
        let wire_for_bump = wire.clone();
        let rx_for_drain = reader_rx.clone();
        let unblocker = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            wire_for_bump.inbox.record_ingress();
            let first = rx_for_drain.recv().await.unwrap();
            assert!(matches!(first.2, Event::Done));
            rx_for_drain.recv().await.unwrap()
        });
        let _ = reader
            .finish_inbox_read(
                &lane,
                1,
                InboxReply {
                    epoch: 1,
                    generation: reader.generation,
                    seq: reader.inbox_version,
                    sync_epoch: 0,
                    wire_inbox: captured2,
                    result: Ok(Some(vec![stale_item])),
                },
            )
            .await
            .unwrap();
        let (_, _, queued_event) = tokio::time::timeout(Duration::from_secs(2), unblocker)
            .await
            .expect("blocked inbox publication unblocked")
            .unwrap();
        match queued_event {
            Event::Inbox {
                authoritative: true,
                fence: Some(fence),
                ..
            } => assert!(
                !fence.is_valid(),
                "snapshot invalidated while blocked on full channel must report invalid fence"
            ),
            other => panic!("expected fenced authoritative Event::Inbox, got {other:?}"),
        }
        assert!(
            reader.inbox_dirty && !reader.inbox_published && reader.inbox.is_empty(),
            "invalidated publication must restore previous cache and schedule a replacement inbox GET"
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn select_input_bounds_rx_burst_to_eight_before_ready_inbox_reply() {
    use super::{
        super::{
            Input,
            transport::{MAX_RX_BURST_BEFORE_INBOX, select_input},
        },
        InboxReply,
    };
    use crate::bounded;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let (rx_tx, rx) = bounded(32);
        let (inbox_tx, inbox_rx) = bounded(4);
        for i in 0..16u64 {
            rx_tx.send(Input::Hint(1, i + 1, 0)).await.unwrap();
        }
        inbox_tx
            .send(InboxReply {
                epoch: 1,
                generation: 0,
                seq: 0,
                sync_epoch: 0,
                wire_inbox: crate::inbox::InboxStamp::default(),
                result: Ok(Some(Vec::new())),
            })
            .await
            .unwrap();

        let mut rx_burst = 0u8;
        let mut rx_before_inbox = 0u8;
        loop {
            let (input, reply) =
                select_input(&rx, &inbox_rx, &mut rx_burst, None, 0, true, None).await;
            if reply.is_some() {
                break;
            }
            assert!(input.is_some());
            rx_before_inbox += 1;
            assert!(
                rx_before_inbox <= MAX_RX_BURST_BEFORE_INBOX,
                "rx burst exceeded hard bound"
            );
        }
        assert_eq!(rx_before_inbox, MAX_RX_BURST_BEFORE_INBOX);
        assert_eq!(rx_burst, 0);
        assert!(!rx.is_empty(), "remaining rx inputs must still be queued");
    });
}

#[test]
fn dirty_history_and_applied_watermark_control_inbox_deadline() {
    let mut reader = Reader::new();
    reader.active_reader = true;
    reader.historical = false;
    reader.dirty = true;
    reader.parked = false;
    reader.inbox_dirty = true;
    let wire = crate::stream::State::default();
    wire.upstream
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Dirty unparked history must NOT block independent inbox scheduling.
    assert!(
        reader.inbox_deadline(true, &wire, None).is_some(),
        "dirty unparked history must not stall inbox refresh"
    );
    // Parked dirty history also allows inbox refresh.
    reader.parked = true;
    assert!(
        reader.next_sync_at(true, &wire, None).is_none(),
        "parked history reader must not schedule history sync"
    );
    assert!(
        reader.inbox_deadline(true, &wire, None).is_some(),
        "parked dirty history reader must still allow scheduled inbox refresh"
    );
    // Retry invalidates an already-valid published fence even with zero intervening SSE ingress.
    let valid_before_retry = wire.inbox.fence(wire.inbox.capture(), 0);
    assert!(valid_before_retry.is_valid());
    wire.inbox.invalidate_published();
    assert!(
        !valid_before_retry.is_valid(),
        "Retry invalidation must revoke a valid published fence without SSE ingress"
    );
    // Unapplied inbox ingress blocks starting a new GET until recovery drains the watermark.
    let mark1 = wire.inbox.record_ingress();
    let mark2 = wire.inbox.record_ingress();
    assert!(
        reader.inbox_deadline(true, &wire, None).is_none(),
        "inbox_deadline must wait while applied watermark lags ingress"
    );
    // Retry invalidates published state without jumping applied past buffered SSE frames.
    wire.inbox.invalidate_published();
    assert!(
        !wire.inbox.applied_caught_up(),
        "Retry invalidation must not mark buffered SSE frames as applied"
    );
    assert!(
        reader.inbox_deadline(true, &wire, None).is_none(),
        "inbox_deadline must remain blocked until buffered SSE frames are applied"
    );
    wire.inbox.advance_applied(mark1);
    assert!(
        reader.inbox_deadline(true, &wire, None).is_none(),
        "inbox_deadline must stay blocked until the latest buffered mark is applied"
    );
    wire.inbox.advance_applied(mark2);
    assert!(
        reader.inbox_deadline(true, &wire, None).is_some(),
        "inbox_deadline must resume once applied watermark catches up"
    );
}

#[test]
fn overlap_snapshot_only_tracks_non_empty_incomplete_assistant_parts() {
    let rows = vec![
        decode_row(json!({"id":"user_1","type":"user","text":"hello"})),
        decode_row(json!({"id":"empty_parts","type":"assistant","content":[]})),
        decode_row(json!({"id":"empty_text","type":"assistant","content":[
            {"type":"text","text":""},
            {"type":"reasoning","text":""}
        ]})),
        decode_row(json!({"id":"reasoning_only","type":"assistant","content":[
            {"type":"reasoning","text":"thinking"},
            {"type":"text","text":""}
        ]})),
        decode_row(json!({"id":"multi_text","type":"assistant","content":[
            {"type":"text","text":"first"},
            {"type":"tool","id":"call_1","name":"read","state":{"status":"running"}},
            {"type":"text","text":""}
        ]})),
        decode_row(
            json!({"id":"completed_row","type":"assistant","time":{"completed":20},"content":[
                {"type":"reasoning","text":"thought"},
                {"type":"text","text":"done"}
            ]}),
        ),
    ];
    let mut snapshot = OverlapSnapshot::default().renewed(&rows, &[]);
    let mut unseen =
        |id: &str, kind, ordinal, delta: &str| snapshot.unseen(id, kind, ordinal, delta);
    for id in ["user_1", "empty_parts", "empty_text", "completed_row"] {
        assert_eq!(unseen(id, OverlapKind::Text, 0, "x"), None);
        assert_eq!(unseen(id, OverlapKind::Reasoning, 0, "x"), None);
    }
    assert_eq!(unseen("reasoning_only", OverlapKind::Text, 0, "x"), None);
    assert_eq!(
        unseen("reasoning_only", OverlapKind::Reasoning, 0, "x").as_deref(),
        Some("x")
    );
    assert_eq!(unseen("multi_text", OverlapKind::Text, 1, "x"), None);
    assert_eq!(
        unseen("multi_text", OverlapKind::Text, 0, "x").as_deref(),
        Some("x")
    );
    assert!(
        OverlapSnapshot::default()
            .renewed(&rows, &rows)
            .unseen("multi_text", OverlapKind::Text, 0, "x")
            .is_none(),
        "text already followed live needs no comparison"
    );
}

#[test]
fn deltas_already_in_a_snapshot_are_dropped_and_none_is_lost() {
    let rows = vec![decode_row(
        json!({"id":"open","type":"assistant","content":[
            {"type":"text","text":"the cat saw é"}
        ]}),
    )];
    let admit = |deltas: &[&str]| {
        let mut snapshot = OverlapSnapshot::default().renewed(&rows, &[]);
        deltas
            .iter()
            .map(|delta| {
                snapshot
                    .unseen("open", OverlapKind::Text, 0, delta)
                    .unwrap_or_else(|| (*delta).to_owned())
            })
            .collect::<String>()
    };
    assert_eq!(admit(&["saw ", "é", " the", " dog"]), " the dog");
    assert_eq!(admit(&["saw é and", " ran"]), " and ran");
    // New text that also occurs earlier waits for the next words instead of vanishing.
    assert_eq!(admit(&["the", " dog"]), "the dog");
}

#[test]
fn without_a_window_only_the_newest_rows_are_held_and_nothing_is_owed() {
    let mut reader = Reader::new();
    reader.live_without_window();
    for id in 0..5000 {
        assert!(reader.owe_text(&format!("x{id}"), 0));
    }
    assert!(reader.owed.is_empty());
    for id in 0..100 {
        let id = format!("m{id}");
        reader.known.insert(id.clone());
        let row = decode_row(json!({"id": id, "type": "user", "text": "x"}));
        assert!(reader.push_resident_checked(row));
        reader.trim_unread();
    }
    assert_eq!((reader.resident.len(), reader.known.len()), (64, 64));
    assert_eq!(reader.resident[0].id, "m36");
}

#[test]
fn without_a_window_a_reply_under_way_keeps_its_row() {
    let mut reader = Reader::new();
    reader.live_without_window();
    let reply = json!({"id": "a", "type": "assistant", "content": [], "time": {"created": 1}});
    assert!(reader.push_resident_checked(decode_row(reply)));
    let push = |reader: &mut Reader, id: String| {
        let row = decode_row(json!({"id": id, "type": "user", "text": "x"}));
        assert!(reader.push_resident_checked(row));
        reader.trim_unread();
    };
    for id in 0..100 {
        push(&mut reader, format!("m{id}"));
    }
    assert_eq!((reader.resident.len(), &*reader.resident[0].id), (64, "a"));

    // A retried read does not forget that the history cannot be read.
    reader.unpark();
    reader.settle_unread(Some("a"));
    push(&mut reader, "last".into());
    assert_eq!(reader.resident.len(), 64);
    assert_ne!(reader.resident[0].id, "a");
}
