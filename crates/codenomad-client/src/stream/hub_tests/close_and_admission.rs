use super::*;
use crate::{stream::start, transport::WorkspaceEvent};
use tokio::{io::AsyncWriteExt, net::TcpListener};

#[test]
fn physical_close_revokes_attestation_immediately_and_queued_opened_cannot_reinstate_it() {
    block_bounded(
        "physical_close_revokes_attestation_immediately_and_queued_opened_cannot_reinstate_it",
        async {
            let hub = Arc::new(Hub::default());
            let (stop_tx, _stop_rx) = bounded(1);
            let (_done_tx, done_rx) = bounded(1);
            let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            let client = backend.client.clone();
            let (gen0, seq0, _) = client.begin_meta_probe();
            assert!(client.observe_capabilities_at(gen0, seq0, true, true));
            assert!(!client.needs_capability_recheck());

            // Do NOT pre-initialize open_streams: mark_open() itself must transition the guard
            // to open, finish() must immediately revoke it BEFORE Opened is popped, and draining
            // Opened afterwards via stream::opened() must NOT reinstate open_streams or clear outage.
            let guard = Arc::new(client.track_stream(&backend.client_id));
            let state = State::default();
            let sub = Subscriber::new(
                1,
                None,
                Some(GuardHook {
                    http: client.clone(),
                    guard: guard.clone(),
                    count_open_stream: true,
                }),
            );
            let shared = Arc::new(SharedStream {
                base: backend.base.clone(),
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
            assert_eq!(client.open_streams_counter().load(SeqCst), 1);
            // Queue a pre-EOF frame while Opened is STILL undrained in sub.queue.
            shared.broadcast_frame(
                &hub,
                "message".into(),
                r#"{"type":"memory.changed"}"#.into(),
            );
            // Physical close must immediately drop open_streams to 0, bump drop_generation
            // (needs_capability_recheck), and record the outage BEFORE Opened or Frame drains.
            shared.finish(&hub, false);
            assert_eq!(client.open_streams_counter().load(SeqCst), 0);
            assert!(
                client.needs_capability_recheck(),
                "physical SSE close must revoke attestation immediately even if Opened is still queued"
            );
            assert_eq!(client.transport_drops(&backend.client_id), 1);
            assert!(client.is_in_outage(&backend.client_id));

            // Draining the already-queued Opened through the real stream::opened() helper or
            // retrying try_mark_open() must NOT increment open_streams or clear outage.
            let (out, rx) = bounded(8);
            assert!(matches!(sub.pop(), Some(HubItem::Opened)));
            opened(1, &out, &state).await.unwrap();
            assert!(!guard.try_mark_open(&client, true));
            assert!(matches!(rx.try_recv(), Ok(Input::Opened(1))));
            assert_eq!(
                client.open_streams_counter().load(SeqCst),
                0,
                "draining queued Opened after finish() must never increment open_streams"
            );
            assert!(
                client.is_in_outage(&backend.client_id),
                "draining queued Opened after finish() must never clear outage state"
            );
            assert!(matches!(sub.pop(), Some(HubItem::Frame(_))));
            assert!(matches!(
                sub.pop(),
                Some(HubItem::Closed {
                    auth_expired: false
                })
            ));
            assert!(sub.pop().is_none());
            // Final guard cleanup on read_shared return must not double-count transport_drops.
            guard.close_and_revoke(&client, true, true);
            assert_eq!(client.transport_drops(&backend.client_id), 1);
        },
    );
}

#[test]
fn begin_close_revokes_guards_and_blocks_new_subscribers_before_finish() {
    block_bounded(
        "begin_close_revokes_guards_and_blocks_new_subscribers_before_finish",
        async {
            let hub = Arc::new(Hub::default());
            let (stop_tx, _stop_rx) = bounded(1);
            let (_done_tx, done_rx) = bounded(1);
            let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            let client = backend.client.clone();
            let (gen0, seq0, _) = client.begin_meta_probe();
            assert!(client.observe_capabilities_at(gen0, seq0, true, true));
            assert!(!client.needs_capability_recheck());

            let guard = Arc::new(client.track_stream(&backend.client_id));
            let watch = crate::provider_usage::Watch::default();
            let ingress = crate::provider_usage::Ingress::new(
                watch.clone(),
                Arc::new(|| {}),
                "ws-1".into(),
                "ses-1".into(),
            );
            let sub = Subscriber::new(
                1,
                Some(ingress),
                Some(GuardHook {
                    http: client.clone(),
                    guard: guard.clone(),
                    count_open_stream: true,
                }),
            );
            let shared = Arc::new(SharedStream {
                base: backend.base.clone(),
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
            hub.streams.lock().unwrap().insert(
                backend.base.clone(),
                StreamEntry {
                    stream: shared.clone(),
                    active: true,
                },
            );
            assert!(shared.mark_open());
            assert_eq!(client.open_streams_counter().load(SeqCst), 1);
            assert!(matches!(sub.pop(), Some(HubItem::Opened)));
            shared.broadcast_frame(
                &hub,
                "message".into(),
                r#"{"type":"memory.changed"}"#.into(),
            );

            // Simulates EOF detected while pong teardown has not resolved yet:
            // begin_close() must immediately deactivate the hub entry and revoke guards/quotas.
            shared.begin_close(&hub);
            assert_eq!(client.open_streams_counter().load(SeqCst), 0);
            assert!(
                client.needs_capability_recheck(),
                "begin_close() must revoke attestation before awaiting pong teardown"
            );
            assert!(!client.supports_atomic_settings_patches());
            assert_eq!(client.transport_drops(&backend.client_id), 1);
            assert!(!watch.current().1);
            assert!(
                !hub.streams.lock().unwrap()[&backend.base].active,
                "closing hub entry must not accept new subscribers while pong teardown runs"
            );
            // Pre-EOF frame is still buffered ahead of Closed until finish() runs.
            assert!(matches!(sub.pop(), Some(HubItem::Frame(_))));
            assert!(sub.pop().is_none());

            shared.finish(&hub, false);
            assert!(matches!(
                sub.pop(),
                Some(HubItem::Closed {
                    auth_expired: false
                })
            ));
            assert!(hub.streams.lock().unwrap().is_empty());
            // finish() must not double-count transport drops already recorded by begin_close().
            assert_eq!(client.transport_drops(&backend.client_id), 1);
        },
    );
}

#[test]
fn voluntary_detach_revokes_guard_immediately_without_outage_before_pump_exits() {
    block_bounded(
        "voluntary_detach_revokes_guard_immediately_without_outage_before_pump_exits",
        async {
            let hub = Arc::new(Hub::default());
            let (stop_tx, _stop_rx) = bounded(1);
            let (_done_tx, done_rx) = bounded(1);
            let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            let client = backend.client.clone();
            let (gen0, seq0, _) = client.begin_meta_probe();
            assert!(client.observe_capabilities_at(gen0, seq0, true, true));
            assert!(!client.needs_capability_recheck());

            let guard = Arc::new(client.track_stream(&backend.client_id));
            let watch = crate::provider_usage::Watch::default();
            let ingress = crate::provider_usage::Ingress::new(
                watch.clone(),
                Arc::new(|| {}),
                "ws-1".into(),
                "ses-1".into(),
            );
            let sub = Subscriber::new(
                1,
                Some(ingress),
                Some(GuardHook {
                    http: client.clone(),
                    guard: guard.clone(),
                    count_open_stream: true,
                }),
            );
            let shared = Arc::new(SharedStream {
                base: backend.base.clone(),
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
            hub.streams.lock().unwrap().insert(
                backend.base.clone(),
                StreamEntry {
                    stream: shared.clone(),
                    active: true,
                },
            );
            assert!(shared.mark_open());
            assert_eq!(client.open_streams_counter().load(SeqCst), 1);
            assert!(watch.current().1);

            let mut subscription = Subscription {
                hub: hub.clone(),
                shared: shared.clone(),
                sub,
                closed: false,
                seeded_open: false,
            };
            // Voluntary detach while pump has NOT exited yet (done_tx still held):
            // open_streams must immediately drop to 0 and bump drop_generation without outage.
            let done = subscription.detach();
            assert!(done.is_some());
            assert_eq!(client.open_streams_counter().load(SeqCst), 0);
            assert!(
                client.needs_capability_recheck(),
                "last subscriber voluntary detach must immediately bump drop_generation before pump exits"
            );
            assert_eq!(
                client.transport_drops(&backend.client_id),
                0,
                "voluntary detach must not record a transport outage"
            );
            assert!(!watch.current().1);

            // A new stream opening before the old pump exits transitions 0 -> 1 cleanly.
            let next_guard = client.track_stream(&backend.client_id);
            assert!(next_guard.try_mark_open(&client, true));
            assert_eq!(client.open_streams_counter().load(SeqCst), 1);
            // Final cleanup of the detached guard must be a no-op and keep next_guard's count at 1.
            guard.close_and_revoke(&client, true, false);
            assert_eq!(client.open_streams_counter().load(SeqCst), 1);
            drop(next_guard);
            assert_eq!(client.open_streams_counter().load(SeqCst), 0);
        },
    );
}

#[test]
fn begin_close_signals_stream_closed_immediately_behind_queued_frames() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let state = State::default();
    let sub = Subscriber::with_signals(
        1,
        None,
        None,
        SubscriberSignals {
            conversation: None,
            session_directory: None,
            closed: Some(state.closed_signal()),
            auth_expired: state.auth_expired.clone(),
            placement: None,
            inbox: Some(state.inbox.clone()),
            session_deleted: None,
            history_revision: None,
            upstream: None,
            disconnect_mark: None,
            fence_watch: None,
        },
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:1/".into(),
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
    hub.streams.lock().unwrap().insert(
        shared.base.clone(),
        StreamEntry {
            stream: shared.clone(),
            active: true,
        },
    );
    assert!(shared.mark_open());
    shared.broadcast_frame(
        &hub,
        "message".into(),
        r#"{"type":"memory.changed","seq":1}"#.into(),
    );
    assert!(!state.is_stream_closed());

    // Physical EOF signals stream_closed immediately even while pre-EOF items remain queued.
    shared.begin_close(&hub);
    assert!(state.is_stream_closed());
    shared.finish(&hub, false);

    assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    assert!(matches!(sub.pop(), Some(HubItem::Frame(_))));
    assert!(matches!(
        sub.pop(),
        Some(HubItem::Closed {
            auth_expired: false
        })
    ));

    // finish() without a prior begin_close() must also signal stream_closed immediately.
    let state2 = State::default();
    let sub2 = Subscriber::with_signals(
        2,
        None,
        None,
        SubscriberSignals {
            conversation: None,
            session_directory: None,
            closed: Some(state2.closed_signal()),
            auth_expired: state2.auth_expired.clone(),
            placement: None,
            inbox: Some(state2.inbox.clone()),
            session_deleted: None,
            history_revision: None,
            upstream: None,
            disconnect_mark: None,
            fence_watch: None,
        },
    );
    let (stop_tx2, _stop_rx2) = bounded(1);
    let (_done_tx2, done_rx2) = bounded(1);
    let shared2 = Arc::new(SharedStream {
        base: "http://127.0.0.1:2/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![sub2.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx2),
        }),
        done: done_rx2,
    });
    hub.streams.lock().unwrap().insert(
        shared2.base.clone(),
        StreamEntry {
            stream: shared2.clone(),
            active: true,
        },
    );
    assert!(shared2.mark_open());
    shared2.broadcast_frame(
        &hub,
        "message".into(),
        r#"{"type":"memory.changed","seq":2}"#.into(),
    );
    assert!(!state2.is_stream_closed());
    shared2.finish(&hub, false);
    assert!(state2.is_stream_closed());
    assert!(matches!(sub2.pop(), Some(HubItem::Opened)));
    assert!(matches!(sub2.pop(), Some(HubItem::Frame(_))));
    assert!(matches!(
        sub2.pop(),
        Some(HubItem::Closed {
            auth_expired: false
        })
    ));
}

#[test]
fn admission_review_pong_401_revokes_sends_at_first_close_wake() {
    use tokio::io::{AsyncBufReadExt, BufReader};

    block_bounded("pong_401_first_close_wake", async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = Arc::downgrade(backend.client.sse_hub());
        let quota = crate::provider_usage::Watch::default();
        let (wake, observed) = bounded(1);
        let (events, _display) = bounded(4);
        let wire = Arc::new_cyclic(|wire: &std::sync::Weak<State>| {
            let wire = wire.clone();
            let watch = quota.clone();
            State::observing_preferences(
                events,
                Arc::new(move || {
                    if let Some(wire) = wire.upgrade()
                        && wire.is_stream_closed()
                        && wire.running.load(SeqCst)
                        && !watch.current().1
                    {
                        let closing = hub.upgrade().is_some_and(|hub| {
                            hub.streams.try_lock().is_ok_and(|streams| {
                                streams.get(&base).is_some_and(|entry| !entry.active)
                            })
                        });
                        let _ = wake.try_send((wire.auth_expired.load(SeqCst), closing));
                    }
                }),
            )
            .with_provider_usage(Some(quota.clone()))
        });
        let (out, inbox) = bounded(2);
        start(backend, 1, out, wire.clone());
        let mut sse = BufReader::new(listener.accept().await.unwrap().0);
        let mut line = String::new();
        sse.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("GET /api/events?"));
        sse.get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
        assert!(quota.current().1);
        sse.get_mut()
            .write_all(b"event: codenomad.client.ping\ndata: {}\n\n")
            .await
            .unwrap();
        let mut pong = BufReader::new(listener.accept().await.unwrap().0);
        line.clear();
        pong.read_line(&mut line).await.unwrap();
        assert!(line.starts_with("POST /api/client-connections/pong "));
        assert!(observed.is_empty());
        // Keep SSE open: the pong response alone must cause the close.
        pong.get_mut()
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        assert!(matches!(
            inbox.recv().await.unwrap(),
            Input::AuthenticationRequired(1)
        ));
        assert!(wire.auth_expired.load(SeqCst));
        let (expired, closing) = observed.try_recv().expect("missing quota close wake");
        assert!(
            expired,
            "pong 401 not visible at close wake (closing={closing})"
        );
    });
}

#[test]
fn admission_review_pong_refusal_survives_eof_in_either_order() {
    block_bounded("pong_refusal_and_eof", async {
        for eof_first in [false, true] {
            let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            let hub = backend.client.sse_hub();
            let (_done_tx, done) = bounded(1);
            let (shared, sub) = open_test_stream_with_done(&backend, done);
            let frame = r#"{"type":"memory.changed"}"#;
            let tail = r#"{"type":"memory.changed","seq":2}"#;
            shared.broadcast_frame(hub, "message".into(), frame.into());
            if eof_first {
                shared.begin_close(hub);
                assert!(!sub.signals.auth_expired.load(SeqCst));
            }
            shared.abort_read(true);
            assert!(sub.signals.auth_expired.load(SeqCst));
            let late = hub.subscribe(
                &backend,
                None,
                None,
                SubscriberSignals::default(),
                SubscriberScope::All,
            );
            assert!(futures_lite::future::poll_once(late).await.is_none());
            if !eof_first {
                // A frame already in the current chunk still precedes the terminal notification.
                shared.broadcast_frame(hub, "message".into(), tail.into());
                shared.begin_close(hub);
            }
            shared.finish(hub, false);
            assert!(matches!(sub.pop(), Some(HubItem::Frame(f)) if f.1 == frame));
            if !eof_first {
                assert!(matches!(sub.pop(), Some(HubItem::Frame(f)) if f.1 == tail));
            }
            assert!(matches!(
                sub.pop(),
                Some(HubItem::Closed { auth_expired: true })
            ));
        }
    });
}

#[test]
fn admission_review_auth_expiry_is_visible_before_subscriber_drain() {
    block_bounded("admission_review_auth_expiry", async {
        for expired in [false, true] {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            backend.workspace = "ws".into();
            backend.session = "ses".into();
            let hub = backend.client.sse_hub();
            let (shared, _) = open_test_stream(&backend);
            let (events, _display) = bounded(4);
            let wire = Arc::new(State::observing_preferences(events, Arc::new(|| {})));
            let (out, inbox) = bounded(1);
            start(backend.clone(), 1, out, wire.clone());
            assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));

            // No yield until the admission flag is sampled on this single-thread runtime.
            shared.broadcast_frame(hub, "message".into(), r#"{"type":"memory.changed"}"#.into());
            shared.begin_close(hub);
            shared.finish(hub, expired);
            assert!(wire.is_stream_closed());
            assert!(!wire.placement_closed());
            let before_drain = wire.auth_expired.load(SeqCst);

            assert!(matches!(
                inbox.recv().await.unwrap(),
                Input::Workspace(1, WorkspaceEvent::MemoryChanged)
            ));
            match inbox.recv().await.unwrap() {
                Input::AuthenticationRequired(1) => assert!(expired),
                Input::Closed(1) => assert!(!expired),
                _ => panic!("expected terminal stream notification"),
            }
            assert_eq!(before_drain, expired, "send admission at finish({expired})");
        }
    });
}

#[test]
fn late_detach_preserves_replacement_stream_window() {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses".into();
    let hub = backend.client.sse_hub();
    let (shared, sub) = open_test_stream(&backend);
    let old = Subscription {
        hub: hub.clone(),
        shared,
        sub,
        closed: false,
        seeded_open: false,
    };
    old.shared.begin_close(hub);
    old.shared.finish(hub, false);

    let (replacement, _) = open_test_stream(&backend);
    replacement.broadcast_frame(
        hub,
        "message".into(),
        r#"{"type":"instance.eventStatus","instanceId":"ws","status":"connected","generation":2}"#
            .into(),
    );
    let window = backend.history_fence().prefetched_window_fence();
    assert!(window.is_current());
    drop(old);
    assert!(window.is_current(), "old detach revoked the new window");
    replacement.broadcast_frame(
        hub,
        "message".into(),
        r#"{"type":"instance.event","instanceId":"ws","event":{"type":"session.text.delta","data":{"sessionID":"ses","delta":"x"}}}"#.into(),
    );
    assert!(!window.is_current());
    replacement.finish(hub, false);
}
