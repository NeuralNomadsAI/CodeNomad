use super::*;

#[test]
fn slow_subscriber_overflow_closes_only_the_slow_subscriber_without_disrupting_sibling() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
    let client = backend.client.clone();
    let (gen0, seq0, _) = client.begin_meta_probe();
    assert!(client.observe_capabilities_at(gen0, seq0, true, true));
    let slow_guard = client.track_stream("slow-tab");
    let fast_guard = client.track_stream("fast-tab");
    let slow_watch = crate::provider_usage::Watch::default();
    let slow_ingress = crate::provider_usage::Ingress::new(
        slow_watch.clone(),
        Arc::new(|| {}),
        "ws-slow".into(),
        "ses-1".into(),
    );
    let slow = Subscriber::new(
        1,
        Some(slow_ingress),
        Some(GuardHook {
            http: client.clone(),
            guard: Arc::new(slow_guard),
            count_open_stream: true,
        }),
    );
    let fast = Subscriber::new(
        2,
        None,
        Some(GuardHook {
            http: client.clone(),
            guard: Arc::new(fast_guard),
            count_open_stream: true,
        }),
    );
    let shared = Arc::new(SharedStream {
        base: backend.base.clone(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![slow.clone(), fast.clone()],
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
    assert!(slow_watch.current().1);
    assert!(matches!(fast.pop(), Some(HubItem::Opened)));
    for i in 0..=MAX_SUBSCRIBER_FRAMES {
        shared.broadcast_frame(
            &hub,
            "message".into(),
            format!("{{\"type\":\"memory.changed\",\"seq\":{i}}}"),
        );
        assert!(
            matches!(fast.pop(), Some(HubItem::Frame(_))),
            "fast sibling must keep receiving every frame on the shared stream"
        );
    }
    // Slow subscriber is detached and closed so its standard reconnect loop runs cleanly
    // (recovering workspace.stopped, session.moved, PreferencesWatch, etc.), while the physical
    // stream stays open for the fast sibling.
    assert!(
        matches!(
            slow.pop(),
            Some(HubItem::Closed {
                auth_expired: false
            })
        ),
        "overflowing subscriber must close cleanly"
    );
    assert!(slow.pop().is_none());
    assert!(
        !slow_watch.current().1,
        "overflowing subscriber must revoke quota authority immediately"
    );
    assert_eq!(client.transport_drops("slow-tab"), 1);
    assert_eq!(client.transport_drops("fast-tab"), 0);
    assert!(
        !client.needs_capability_recheck(),
        "fast sibling still holds an open stream so global attestation stays valid"
    );
    assert!(
        !client.has_unattested_stream_drop(),
        "local subscriber overflow while physical stream stays open must not poison global stream_drop_epoch"
    );
    assert!(
        !stop_rx.is_closed(),
        "physical SSE pump must stay alive while fast sibling is still subscribed"
    );
    shared.finish(&hub, false);
}

#[test]
fn overflow_preserves_pending_session_moved_and_signals_placement_and_close() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let (ev_tx, _ev_rx) = bounded(1);
    let state_queued = State::observing_preferences(ev_tx.clone(), Arc::new(|| {}));
    let state_overflow = State::observing_preferences(ev_tx.clone(), Arc::new(|| {}));
    let state_popped = State::observing_preferences(ev_tx, Arc::new(|| {}));

    let make_sub = |id, session: &str, state: &State| {
        Subscriber::with_signals(
            id,
            None,
            None,
            SubscriberSignals {
                conversation: Some(("ws-1".into(), session.into())),
                session_directory: None,
                closed: Some(state.closed_signal()),
                auth_expired: state.auth_expired.clone(),
                placement: state.placement_signal(),
                inbox: Some(state.inbox.clone()),
                session_deleted: state.session_deleted_hook(),
                history_revision: Some(state.history_revision.clone()),
                upstream: Some(state.upstream.clone()),
                disconnect_mark: Some(state.disconnect_mark.clone()),
                fence_watch: Some(state.fence_watch.clone()),
            },
        )
    };
    let queued = make_sub(1, "ses-1", &state_queued);
    let on_overflow = make_sub(2, "ses-2", &state_overflow);
    let already_popped = make_sub(3, "ses-3", &state_popped);
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:1/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![queued.clone(), on_overflow.clone(), already_popped.clone()],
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
    // Drain Opened on already_popped and deliver its session.moved before later overflow.
    assert!(matches!(already_popped.pop(), Some(HubItem::Opened)));
    let moved_1 = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-1"}}}"#;
    let moved_2 = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-2"}}}"#;
    let moved_3 = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-3"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), moved_3.into());
    assert!(state_popped.is_placement_changed());
    assert!(matches!(already_popped.pop(), Some(HubItem::Frame(f)) if f.1 == moved_3));

    // Queue session.moved for ses-1 while it has not popped yet.
    shared.broadcast_frame(&hub, "message".into(), moved_1.into());
    assert!(state_queued.is_placement_changed());
    assert!(!state_overflow.is_placement_changed());

    // Fill queues to capacity (256 frames): already_popped has 1 frame left to capacity,
    // queued and on_overflow have Opened + 2 frames already -> fill up to MAX_SUBSCRIBER_FRAMES - 1.
    for i in 0..(MAX_SUBSCRIBER_FRAMES - 2) {
        shared.broadcast_frame(
            &hub,
            "message".into(),
            format!("{{\"type\":\"memory.changed\",\"seq\":{i}}}"),
        );
    }
    // Now queued & on_overflow are at MAX_SUBSCRIBER_FRAMES; broadcast moved_2 as the overflowing frame.
    shared.broadcast_frame(&hub, "message".into(), moved_2.into());
    assert!(state_queued.is_stream_closed());
    assert!(state_overflow.is_placement_changed());
    assert!(!state_overflow.workspace_stopped());
    assert!(state_overflow.is_stream_closed());

    // Both queued (earlier session.moved) and on_overflow (overflowing session.moved) retain it before Closed.
    assert!(matches!(queued.pop(), Some(HubItem::Frame(f)) if f.1 == moved_1));
    assert!(matches!(
        queued.pop(),
        Some(HubItem::Closed {
            auth_expired: false
        })
    ));
    assert!(queued.pop().is_none());

    assert!(matches!(on_overflow.pop(), Some(HubItem::Frame(f)) if f.1 == moved_2));
    assert!(matches!(
        on_overflow.pop(),
        Some(HubItem::Closed {
            auth_expired: false
        })
    ));
    assert!(on_overflow.pop().is_none());

    // Overflow already_popped as well: already-delivered session.moved is NOT re-emitted.
    for i in 0..4 {
        shared.broadcast_frame(
            &hub,
            "message".into(),
            format!("{{\"type\":\"memory.changed\",\"tail\":{i}}}"),
        );
    }
    assert!(state_popped.is_stream_closed());
    assert!(matches!(
        already_popped.pop(),
        Some(HubItem::Closed {
            auth_expired: false
        })
    ));
    assert!(already_popped.pop().is_none());
    shared.finish(&hub, false);
}

#[test]
fn read_shared_delivers_session_moved_before_closed_after_overflow() {
    block_bounded(
        "read_shared_delivers_session_moved_before_closed_after_overflow",
        async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            let hub = backend.client.sse_hub();
            let (stop_tx, _stop_rx) = bounded(1);
            let (_done_tx, done_rx) = bounded(1);
            let anchor = Subscriber::new(u64::MAX, None, None);
            let shared = Arc::new(SharedStream {
                base: backend.base.clone(),
                inner: Mutex::new(StreamInner {
                    phase: Phase::Connecting,
                    subscribers: vec![anchor.clone()],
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
            assert!(matches!(anchor.pop(), Some(HubItem::Opened)));

            let (ev_tx, _ev_rx) = bounded(8);
            let state = Arc::new(State::observing_preferences(ev_tx, Arc::new(|| {})));
            // Capacity 1 lets the first Opened sit in `out` while we overflow the hub queue.
            let (out, inbox) = bounded(1);
            crate::stream::start(backend.clone(), 1, out, state.clone());

            // Wait until the subscriber attaches and fills `out` (capacity 1) with Input::Opened(1).
            while inbox.is_empty() {
                tokio::task::yield_now().await;
            }
            // Push a filler frame, then session.moved, then overflow synchronously so session.moved
            // is guaranteed to sit unpopped in the hub queue when close_overflow() runs.
            shared.broadcast_frame(
                hub,
                "message".into(),
                r#"{"type":"memory.changed","seq":0}"#.into(),
            );
            assert!(matches!(anchor.pop(), Some(HubItem::Frame(_))));
            let moved = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-1"}}}"#;
            shared.broadcast_frame(hub, "message".into(), moved.into());
            assert!(matches!(anchor.pop(), Some(HubItem::Frame(_))));
            for i in 1..=MAX_SUBSCRIBER_FRAMES {
                shared.broadcast_frame(
                    hub,
                    "message".into(),
                    format!("{{\"type\":\"memory.changed\",\"seq\":{i}}}"),
                );
                assert!(matches!(anchor.pop(), Some(HubItem::Frame(_))));
            }
            assert!(state.is_placement_changed());
            assert!(state.is_stream_closed());

            // Drain inbox: must observe Input::Native(1, _, session.moved) before Input::Closed(1).
            let mut saw_moved = false;
            let mut saw_closed = false;
            while let Ok(item) = inbox.recv().await {
                match item {
                    Input::Native(1, _, _, native) if native["type"] == "session.moved" => {
                        assert!(
                            !saw_closed,
                            "session.moved must arrive before Input::Closed"
                        );
                        saw_moved = true;
                    }
                    Input::Closed(1) => {
                        saw_closed = true;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(saw_moved, "preserved session.moved must be delivered");
            assert!(
                saw_closed,
                "Input::Closed must follow preserved session.moved"
            );
            state.wait_stopped().await;
            shared.finish(hub, false);
        },
    );
}

#[test]
fn broadcast_session_deleted_fires_hook_once_even_on_overflow() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let hits_match = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits_other = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hm = hits_match.clone();
    let ho = hits_other.clone();
    let (ev_tx, _ev_rx) = bounded(4);
    let state_match = State::observing_preferences(ev_tx.clone(), Arc::new(|| {}))
        .with_session_deleted(Some(Arc::new(move || {
            hm.fetch_add(1, SeqCst);
        })));
    let state_other = State::observing_preferences(ev_tx, Arc::new(|| {})).with_session_deleted(
        Some(Arc::new(move || {
            ho.fetch_add(1, SeqCst);
        })),
    );
    let sub_match = Subscriber::with_signals(
        1,
        None,
        None,
        SubscriberSignals {
            conversation: Some(("ws-1".into(), "ses-1".into())),
            placement: state_match.placement_signal(),
            session_deleted: state_match.session_deleted_hook(),
            ..SubscriberSignals::default()
        },
    );
    let sub_other = Subscriber::with_signals(
        2,
        None,
        None,
        SubscriberSignals {
            conversation: Some(("ws-1".into(), "ses-2".into())),
            placement: state_other.placement_signal(),
            session_deleted: state_other.session_deleted_hook(),
            ..SubscriberSignals::default()
        },
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:5/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![sub_match.clone(), sub_other.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    // Fill sub_match queue to capacity so the session.deleted frame triggers overflow.
    for i in 0..MAX_SUBSCRIBER_FRAMES {
        shared.broadcast_frame(
            &hub,
            "message".into(),
            format!("{{\"type\":\"memory.changed\",\"seq\":{i}}}"),
        );
    }
    let deleted = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.deleted","data":{"sessionID":"ses-1"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), deleted.into());
    shared.broadcast_frame(&hub, "message".into(), deleted.into());
    assert_eq!(
        hits_match.load(SeqCst),
        1,
        "matching session.deleted hook must fire exactly once even when overflowing"
    );
    assert_eq!(
        hits_other.load(SeqCst),
        0,
        "non-matching subscriber hook must not fire"
    );
    assert!(
        state_match.placement_closed(),
        "matching session.deleted must revoke send placement immediately even on overflow"
    );
    assert!(!state_match.workspace_stopped());
    assert!(
        !state_other.placement_closed(),
        "non-matching subscriber placement must remain open"
    );
    match sub_match.pop_marked() {
        Some((HubItem::Frame(frame), _)) => {
            assert_eq!(
                frame.1, deleted,
                "overflow must preserve session.deleted frame"
            );
        }
        _ => panic!("expected preserved session.deleted frame before Closed"),
    }
    assert!(matches!(
        sub_match.pop_marked(),
        Some((
            HubItem::Closed {
                auth_expired: false
            },
            _
        ))
    ));
    shared.finish(&hub, false);
}
