use super::*;
use serde_json::json;
use std::sync::atomic::AtomicUsize;

#[test]
fn a_cold_window_loses_freshness_only_for_its_watched_session() {
    let hub = Hub::default();
    let first = hub.watch_window("project", "ses_cold");
    let other = hub.watch_window("other-project", "ses_cold");
    let neighbor = hub.watch_window("project", "ses_neighbor");
    let frame = |kind| {
        json!({"type":"instance.event","instanceId":"project","event":{
            "type":kind,"data":{"sessionID":"ses_cold"}
        }})
        .to_string()
    };
    hub.note_window_change(&frame("session.renamed"));
    hub.note_window_change(&frame("session.usage.updated"));
    hub.note_window_change(&frame("session.permissions"));
    hub.note_window_change(&frame("session.model.selected"));
    hub.note_window_change(&frame("session.agent.selected"));
    assert!(!first.is_closed());
    hub.note_window_change(&frame("session.text.delta"));
    assert!(first.is_closed());
    assert!(!other.is_closed());
    assert!(!neighbor.is_closed());
    hub.note_history_change("project", "ses_neighbor");
    assert!(
        neighbor.is_closed(),
        "a pruning or revert revision must abort the held HTTP read"
    );
    assert!(!other.is_closed());
}

#[test]
fn late_subscriber_receives_256_replays_evicts_workspace_error_and_sees_mid_chunk_disconnect() {
    block_bounded(
        "late_subscriber_receives_256_replays_evicts_workspace_error_and_sees_mid_chunk_disconnect",
        async {
            let hub = Arc::new(Hub::default());
            let (stop_tx, _stop_rx) = bounded(1);
            let (_done_tx, done_rx) = bounded(1);
            let first = Subscriber::new(1, None, None);
            let shared = Arc::new(SharedStream {
                base: "http://127.0.0.1:1/".into(),
                inner: Mutex::new(StreamInner {
                    phase: Phase::Connecting,
                    subscribers: vec![first.clone()],
                    replays: HashMap::new(),
                    replays_overflowed: false,
                    chunk_active: false,
                    stop: Some(stop_tx),
                }),
                done: done_rx,
            });
            hub.streams.lock().unwrap().insert(
                "http://127.0.0.1:1/".into(),
                StreamEntry {
                    stream: shared.clone(),
                    active: true,
                },
            );
            assert!(shared.mark_open());
            let _ = first.pop();
            // Fill cache to the full MAX_REPLAY_STATUSES (256) and verify workspace error evicts.
            shared.broadcast_frame(
                &hub,
                "message".into(),
                json!({
                    "type": "instance.eventStatus",
                    "instanceId": "ws-errored",
                    "status": "connected",
                    "generation": 1
                })
                .to_string(),
            );
            let _ = first.pop();
            shared.broadcast_frame(
                &hub,
                "message".into(),
                json!({
                    "type": "instance.eventStatus",
                    "instanceId": "ws-errored",
                    "status": "disconnected",
                    "reason": "workspace error",
                    "generation": 2
                })
                .to_string(),
            );
            let _ = first.pop();
            for i in 0..MAX_REPLAY_STATUSES {
                shared.broadcast_frame(
                    &hub,
                    "message".into(),
                    json!({
                        "type": "instance.eventStatus",
                        "instanceId": format!("ws-{i}"),
                        "status": "connected",
                        "generation": 1
                    })
                    .to_string(),
                );
                let _ = first.pop();
            }

            // Simulate joining mid-chunk: begin_chunk is active, then late subscriber joins,
            // then a disconnected status arrives in the SAME chunk.
            let chunk_guard = shared.begin_chunk();
            let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            backend.workspace = "ws-0".into();
            backend.session = "ses-1".into();
            let watch = crate::provider_usage::Watch::default();
            let wakes = Arc::new(AtomicUsize::new(0));
            let wakes_cb = wakes.clone();
            let ingress = crate::provider_usage::Ingress::new(
                watch.clone(),
                Arc::new(move || {
                    wakes_cb.fetch_add(1, SeqCst);
                }),
                backend.workspace.clone(),
                backend.session.clone(),
            );
            let late = tokio::time::timeout(
                Duration::from_secs(5),
                hub.subscribe(
                    &backend,
                    Some(ingress),
                    None,
                    SubscriberSignals::default(),
                    SubscriberScope::All,
                ),
            )
            .await
            .unwrap_or_else(|_| {
                let inner = shared.inner.lock().unwrap();
                panic!(
                    "late hub.subscribe timed out (subscribers={}, replays={}, first_queue_closed={})",
                    inner.subscribers.len(),
                    inner.replays.len(),
                    first.queue.lock().unwrap().closed,
                )
            });
            assert!(
                watch.backpressured(),
                "late subscriber joining mid-chunk must inherit active chunk backpressure atomically"
            );
            // All 256 replays + Opened must fit without triggering Skipped, and ws-errored must be absent.
            assert!(matches!(late.sub.pop(), Some(HubItem::Opened)));
            let mut replayed_count = 0;
            while let Some(item) = late.sub.pop() {
                match item {
                    HubItem::Frame(frame) => {
                        assert!(
                            !frame.1.contains("\"ws-errored\""),
                            "workspace error disconnect must be evicted from replay cache"
                        );
                        replayed_count += 1;
                    }
                    other => panic!(
                        "unexpected item in 256-entry replay: {}",
                        matches!(other, HubItem::Skipped)
                    ),
                }
            }
            assert_eq!(replayed_count, MAX_REPLAY_STATUSES);

            // Mid-chunk disconnect must immediately update the late subscriber's Ingress!
            shared.broadcast_frame(
                &hub,
                "message".into(),
                json!({
                    "type": "instance.eventStatus",
                    "instanceId": "ws-0",
                    "status": "disconnected",
                    "generation": 2
                })
                .to_string(),
            );
            chunk_guard.finish();
            assert!(
                !watch.current().1,
                "mid-chunk disconnect must revoke quota authority for subscriber joined during chunk"
            );
            assert!(!watch.backpressured());
            drop(late);
            shared.finish(&hub, false);
        },
    );
}

#[test]
fn chunk_guard_defers_inbox_fence_until_chunk_classification_finishes() {
    use crate::inbox::FenceState;

    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let (ev_tx, _ev_rx) = bounded(4);
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wake_count = wakes.clone();
    let state = State::observing_preferences(
        ev_tx,
        Arc::new(move || {
            wake_count.fetch_add(1, SeqCst);
        }),
    );
    let sub = Subscriber::with_signals(
        1,
        None,
        None,
        SubscriberSignals {
            conversation: Some(("ws-1".into(), "ses-1".into())),
            session_directory: None,
            closed: Some(state.closed_signal()),
            auth_expired: state.auth_expired.clone(),
            placement: state.placement_signal(),
            inbox: Some(state.inbox.clone()),
            session_deleted: None,
            history_revision: Some(state.history_revision.clone()),
            upstream: Some(state.upstream.clone()),
            disconnect_mark: Some(state.disconnect_mark.clone()),
            fence_watch: Some(state.fence_watch.clone()),
        },
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:3/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![sub.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());

    // Chunk 1: unrelated text frame followed by inbox cancellation in the same HTTP chunk.
    let fence1 = state.inbox.fence(state.inbox.capture(), 0);
    let chunk1 = shared.begin_chunk();
    shared.broadcast_frame(
        &hub,
        "message".into(),
        r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.text.delta","data":{"sessionID":"ses-1","delta":"hi"}}}"#.into(),
    );
    assert_eq!(
        fence1.check(),
        FenceState::Deferred,
        "snapshot must be held while the received chunk is still being parsed"
    );
    shared.broadcast_frame(
        &hub,
        "message".into(),
        r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.inbox.cancelled","data":{"sessionID":"ses-1","inboxID":"q1"}}}"#.into(),
    );
    assert_eq!(
        fence1.check(),
        FenceState::Invalid,
        "cancellation in second frame of chunk must invalidate the fence immediately"
    );
    chunk1.finish();
    assert_eq!(
        wakes.load(SeqCst),
        1,
        "finishing a chunk with a waiting inbox publication must wake the UI"
    );

    // Chunk 2: unrelated frame only -> Deferred during chunk, then Valid after chunk finishes.
    let mark = state.inbox.ingress();
    state.inbox.advance_applied(mark);
    let fence2 = state.inbox.fence(state.inbox.capture(), 0);
    let chunk2 = shared.begin_chunk();
    assert_eq!(fence2.check(), FenceState::Deferred);
    shared.broadcast_frame(
        &hub,
        "message".into(),
        r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.text.delta","data":{"sessionID":"ses-1","delta":"ok"}}}"#.into(),
    );
    assert_eq!(fence2.check(), FenceState::Deferred);
    chunk2.finish();
    assert_eq!(wakes.load(SeqCst), 2);
    assert_eq!(fence2.check(), FenceState::Valid);
}

#[test]
fn seed_opened_numbers_replayed_status_monotonically_before_live_inbox_frames() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let replay_status = Arc::new((
        "message".to_owned(),
        r#"{"type":"instance.eventStatus","instanceId":"ws-1","status":"connected"}"#.to_owned(),
    ));
    let state = State::default();
    let sub = Subscriber::with_signals(
        1,
        None,
        None,
        SubscriberSignals {
            conversation: Some(("ws-1".into(), "ses-1".into())),
            inbox: Some(state.inbox.clone()),
            ..SubscriberSignals::default()
        },
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:4/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Open,
            subscribers: vec![sub.clone()],
            replays: HashMap::from([("ws-1".to_owned(), replay_status.clone())]),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(!sub.seed_opened(&[replay_status], false));
    shared.broadcast_frame(
        &hub,
        "message".into(),
        r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.inbox.enqueued","data":{"sessionID":"ses-1","item":{"id":"q1","delivery":"queue","text":"hi"}}}}"#.into(),
    );
    let (first, mark_opened) = sub.pop_marked().unwrap();
    assert!(matches!(first, HubItem::Opened));
    assert_eq!(mark_opened, 0);
    let (_, mark_replay) = sub.pop_marked().unwrap();
    let (_, mark_live) = sub.pop_marked().unwrap();
    assert!(
        mark_replay > 0 && mark_live > mark_replay,
        "replayed status ({mark_replay}) must be numbered strictly before subsequent live inbox frame ({mark_live})"
    );
    state.inbox.advance_applied(mark_replay);
    assert!(
        !state.inbox.applied_caught_up(),
        "applying replayed status must not skip past later buffered live inbox frame"
    );
    state.inbox.advance_applied(mark_live);
    assert!(state.inbox.applied_caught_up());
}

#[test]
fn the_undo_of_a_conversation_follows_lists_and_events() {
    let backend = Backend {
        workspace: "workspace".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    let hub = backend.client.sse_hub();
    let (_done, done) = bounded(1);
    let shared = SharedStream {
        base: backend.base.clone(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Open,
            subscribers: Vec::new(),
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: None,
        }),
        done,
    };
    let event = |kind: &str| {
        let data = json!({
            "type":"instance.event", "instanceId":"workspace",
            "event":{"type":kind,"data":{"sessionID":"session","revert":{"messageID":"msg_2"}}}
        });
        shared.broadcast_frame(&hub, String::new(), data.to_string());
    };
    let read = |boundary, mark| hub.note_read_undo("workspace", "session", boundary, mark);
    // A list read says where the undo cuts.
    read(Some("msg_1"), hub.begin_undo_read());
    assert_eq!(backend.known_undo().as_deref(), Some("msg_1"));
    // A list in flight while the undo is staged then cleared answers last.
    let slow = hub.begin_undo_read();
    event("session.revert.staged");
    assert_eq!(backend.known_undo().as_deref(), Some("msg_2"));
    event("session.revert.cleared");
    read(None, hub.begin_undo_read());
    read(Some("msg_2"), slow);
    assert_eq!(backend.known_undo(), None);
    // Two reads in flight, the older answering last.
    let (older, newer) = (hub.begin_undo_read(), hub.begin_undo_read());
    read(None, newer);
    read(Some("msg_1"), older);
    assert_eq!(backend.known_undo(), None);
    // Conversations without an undo never crowd out a new one.
    for i in 0..super::MAX_TRACKED_LOCATIONS {
        hub.note_undo("workspace", &format!("redone-{i}"), None);
    }
    hub.note_undo("workspace", "late", Some("msg_3"));
    assert_eq!(
        hub.undo_boundary("workspace", "late").as_deref(),
        Some("msg_3")
    );
}

#[test]
fn history_fence_observes_revert_and_deletion_without_a_session_subscriber() {
    let backend = Backend {
        workspace: "workspace".into(),
        session: "session".into(),
        ..Backend::unauthenticated("http://127.0.0.1:9/").unwrap()
    };
    let hub = backend.client.sse_hub();
    let (_done, done) = bounded(1);
    let shared = SharedStream {
        base: backend.base.clone(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Open,
            subscribers: Vec::new(),
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: None,
        }),
        done,
    };
    for kind in [
        "session.revert.staged",
        "session.revert.committed",
        "session.revert.cleared",
        "rpc.codenomad.session-pruning.pruned",
        "session.deleted",
    ] {
        let before = backend.history_fence();
        let data = serde_json::json!({
            "type":"instance.event", "instanceId":"workspace",
            "event":{"type":kind,"data":{"sessionID":"session"}}
        })
        .to_string();
        shared.broadcast_frame(&hub, String::new(), data);
        assert!(!before.is_current());
        assert_eq!(before.placement_current(), kind != "session.deleted");
        assert!(backend.history_fence().is_current());
    }
    let before = backend.history_fence();
    shared.broadcast_skipped(&hub);
    assert!(!before.is_current());
    assert!(!before.placement_current());

    let before = backend.history_fence();
    let other = Backend {
        workspace: "other".into(),
        ..backend.clone()
    }
    .history_fence();
    for status in ["error", "connected"] {
        shared.broadcast_frame(
            &hub,
            String::new(),
            json!({
                "type":"instance.eventStatus", "instanceId":"workspace", "status":status
            })
            .to_string(),
        );
    }
    assert!(!before.placement_current());
    assert!(other.placement_current());

    // Only a lost connection leaves the content current; a change received before it still counts.
    assert!(before.content_current());
    let dropped = backend.history_fence();
    backend.client.record_transport_drop("lost", true);
    assert!(!dropped.is_current() && dropped.content_current());
    let undone = backend.history_fence();
    hub.note_history_change("workspace", "session");
    let moved = backend.history_fence();
    hub.note_session_location_change("workspace", "session");
    let stopped = backend.history_fence();
    hub.note_workspace_stopped("workspace");
    hub.note_workspace_upstream_status("workspace", false);
    for fence in [undone, moved, stopped] {
        assert!(!fence.content_current());
    }

    for (workspace, session) in [
        ("x".repeat(257), "session".into()),
        ("workspace".into(), "x".repeat(257)),
    ] {
        let frame = serde_json::json!({
            "type":"instance.event", "instanceId":workspace,
            "event":{"type":"rpc.codenomad.session-pruning.pruned","data":{"sessionID":session}}
        })
        .to_string();
        assert!(matches!(classify_frame("", &frame), FrameClass::None));
    }
}

#[test]
fn hub_location_state_reads_revision_and_health_atomically() {
    let hub = Hub::default();
    let (rev0, healthy0) = hub.location_state("ws-a", Some("ses-1"));
    assert_eq!(rev0, 0);
    assert!(healthy0);

    hub.note_session_location_change("ws-a", "ses-1");
    let (rev1, healthy1) = hub.location_state("ws-a", Some("ses-1"));
    assert_eq!(rev1, 1);
    assert!(healthy1);
    assert_eq!(hub.location_revision("ws-a", Some("ses-1")), rev1);
    assert_eq!(hub.workspace_upstream_healthy("ws-a"), healthy1);

    hub.note_workspace_upstream_status("ws-a", false);
    let (rev2, healthy2) = hub.location_state("ws-a", Some("ses-1"));
    assert_eq!(rev2, 2);
    assert!(!healthy2);

    hub.note_workspace_upstream_status("ws-a", true);
    let (rev3, healthy3) = hub.location_state("ws-a", Some("ses-1"));
    assert_eq!(rev3, 3);
    assert!(healthy3);
}

#[test]
fn routed_instance_classification_matches_unrouted_across_unicode_and_control_events() {
    let class_tag = |class: FrameClass| match class {
        FrameClass::None => "none".to_owned(),
        FrameClass::ReplayStatus { id, connected } => format!("replay:{id}:{connected}"),
        FrameClass::ReplayStopped { id, error } => format!("replay-stop:{id}:{error}"),
        FrameClass::WorkspaceStopped(id) => format!("ws-stop:{id}"),
        FrameClass::WorkspaceLocationChanged(id) => format!("ws-loc:{id}"),
        FrameClass::SessionMoved {
            workspace,
            session,
            destination,
            foreign_workspace,
        } => format!("moved:{workspace}:{session}:{destination:?}:{foreign_workspace}"),
        FrameClass::SessionDeleted { workspace, session } => {
            format!("deleted:{workspace}:{session}")
        }
        FrameClass::HistoryChanged { workspace, session } => {
            format!("history:{workspace}:{session}")
        }
    };

    let hub = Hub::default();
    let watch = crate::provider_usage::Watch::default();
    let ingress = crate::provider_usage::Ingress::new(
        watch.clone(),
        Arc::new(|| {}),
        "ws_a".into(),
        "ses_a".into(),
    );
    let inbox = crate::inbox::InboxWire::default();
    let rev = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let sub = Subscriber::with_signals(
        1,
        None,
        None,
        SubscriberSignals {
            conversation: Some(("ws_a".into(), "ses_a".into())),
            inbox: Some(inbox),
            history_revision: Some(rev.clone()),
            ..SubscriberSignals::default()
        },
    );

    // Streaming/tool payloads containing unicode escapes and decoy control strings must be
    // ignored cleanly by every routed hook without touching undo, inbox, or quota state.
    for decoy in [
        r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.text.delta","data":{"sessionID":"ses_a","delta":"\u001b[31msession.revert.staged\u001b[0m"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.tool.completed","data":{"sessionID":"ses_a","text":"done \u2014 ok"}}}"#,
    ] {
        let route = route_instance_event("message", decoy);
        assert!(route.is_some());
        assert_eq!(
            class_tag(classify_frame_routed("message", decoy, route.as_ref())),
            "none"
        );
        hub.note_undo_event_routed(decoy, route.as_ref());
        assert_eq!(hub.undo_boundary("ws_a", "ses_a"), None);
        assert_eq!(
            sub.note_inbox_frame_routed("message", decoy, route.as_ref()),
            0
        );
        let routed_tuple = route.as_ref().map(|r| {
            (
                r.workspace.as_deref(),
                r.native_kind.as_deref(),
                r.session.as_deref(),
            )
        });
        assert!(!ingress.frame_quiet_routed(decoy, routed_tuple));
    }

    // Strict parity between routed and unrouted classification across control events and oversized IDs.
    let long_id = "x".repeat(257);
    for frame in [
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"worktree.updated","data":{}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"session.deleted","data":{"sessionID":"ses_a"}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"session.moved","data":{"sessionID":"ses_a","location":{"directory":"/repo/new"}}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"session.revert.staged","data":{"sessionID":"ses_a","revert":{"messageID":"msg_1"}}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"rpc.codenomad.session-pruning.pruned","data":{"sessionID":"ses_a"}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"session.inbox.delivered","data":{"sessionID":"ses_a"}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":long_id,"event":{"type":"session.deleted","data":{"sessionID":"ses_a"}}}).to_string(),
        serde_json::json!({"type":"instance.event","instanceId":"ws_a","event":{"type":"session.deleted","data":{"sessionID":long_id}}}).to_string(),
    ] {
        let route = route_instance_event("message", &frame);
        assert_eq!(
            class_tag(classify_frame_routed("message", &frame, route.as_ref())),
            class_tag(classify_frame("message", &frame)),
            "mismatch for {frame}"
        );
    }

    // Routed inbox hook admits matching workspace events and rejects foreign workspace.
    for (frame, expected_nonzero) in [
        (
            r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"server.connected","data":{}}}"#,
            true,
        ),
        (
            r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.inbox.delivered","data":{"sessionID":"ses_a"}}}"#,
            true,
        ),
        (
            r#"{"type":"instance.event","instanceId":"ws_b","event":{"type":"server.connected","data":{}}}"#,
            false,
        ),
    ] {
        let route = route_instance_event("message", frame);
        let mark = sub.note_inbox_frame_routed("message", frame, route.as_ref());
        assert_eq!(
            mark > 0,
            expected_nonzero,
            "inbox hook mismatch for {frame}"
        );
    }

    // Routed quota hook observes matching workspace/session updates and ignores foreign/delta frames.
    assert!(watch.transport(true));
    for (frame, expected) in [
        (
            r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"credential.updated","data":{}}}"#,
            true,
        ),
        (
            r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.model.selected","data":{"sessionID":"ses_a"}}}"#,
            true,
        ),
        (
            r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.model.selected","data":{"sessionID":"ses_other"}}}"#,
            false,
        ),
        (
            r#"{"type":"instance.event","instanceId":"ws_b","event":{"type":"credential.updated","data":{}}}"#,
            false,
        ),
        (
            r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.text.delta","data":{"sessionID":"ses_a","delta":"hi"}}}"#,
            false,
        ),
    ] {
        let route = route_instance_event("message", frame);
        let routed_tuple = route.as_ref().map(|r| {
            (
                r.workspace.as_deref(),
                r.native_kind.as_deref(),
                r.session.as_deref(),
            )
        });
        assert_eq!(
            ingress.frame_quiet_routed(frame, routed_tuple),
            expected,
            "quota hook mismatch for {frame}"
        );
    }

    // Routed undo hook updates and clears the staged boundary on real revert events.
    let staged = r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.revert.staged","data":{"sessionID":"ses_a","revert":{"messageID":"msg_1"}}}}"#;
    let cleared = r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.revert.cleared","data":{"sessionID":"ses_a"}}}"#;
    let staged_route = route_instance_event("message", staged);
    assert!(staged_route.is_some());
    hub.note_undo_event_routed(staged, staged_route.as_ref());
    assert_eq!(hub.undo_boundary("ws_a", "ses_a").as_deref(), Some("msg_1"));
    let cleared_route = route_instance_event("message", cleared);
    assert!(cleared_route.is_some());
    hub.note_undo_event_routed(cleared, cleared_route.as_ref());
    assert_eq!(hub.undo_boundary("ws_a", "ses_a"), None);

    // History boundary with data.form.sessionID only still bumps history_revision on the routed path.
    let rev_before = rev.load(SeqCst);
    let form_only = r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.revert.staged","data":{"form":{"sessionID":"ses_a"}}}}"#;
    let form_route = route_instance_event("message", form_only);
    assert!(
        form_route
            .as_ref()
            .is_some_and(|route| route.session.is_none())
    );
    assert_eq!(
        sub.note_inbox_frame_routed("message", form_only, form_route.as_ref()),
        0
    );
    assert_eq!(rev.load(SeqCst), rev_before + 1);

    // Non-string data.sessionID makes route_instance_event return None and exercises unrouted fallback.
    let malformed = r#"{"type":"instance.event","instanceId":"ws_a","event":{"type":"session.revert.staged","data":{"sessionID":123,"form":{"sessionID":"ses_a"}}}}"#;
    assert!(route_instance_event("message", malformed).is_none());
    assert_eq!(
        class_tag(classify_frame_routed("message", malformed, None)),
        class_tag(classify_frame("message", malformed))
    );
    assert_eq!(
        class_tag(classify_frame_routed("message", malformed, None)),
        "none"
    );
    assert_eq!(sub.note_inbox_frame_routed("message", malformed, None), 0);
    assert_eq!(rev.load(SeqCst), rev_before + 2);
}
