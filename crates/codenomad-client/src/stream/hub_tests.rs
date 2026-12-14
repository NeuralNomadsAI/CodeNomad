use super::*;
use crate::{
    backend::Backend,
    settings::PreferencesWatch,
    stream::{CatalogueWatch, start},
    transport::WorkspaceEvent,
};
use serde_json::json;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

const TEST_TIMEOUT: Duration = Duration::from_secs(30);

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

fn block_bounded<F: std::future::Future<Output = ()>>(name: &str, future: F) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async move {
            tokio::time::timeout(TEST_TIMEOUT, future)
                .await
                .unwrap_or_else(|_| panic!("{name} timed out after {TEST_TIMEOUT:?}"));
        });
}

#[test]
fn tabs_catalogue_and_preferences_share_one_sse_connection_and_close_on_zero() {
    block_bounded(
        "tabs_catalogue_and_preferences_share_one_sse_connection_and_close_on_zero",
        async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let sse_opens = Arc::new(AtomicUsize::new(0));
            let pong_count = Arc::new(AtomicUsize::new(0));
            let (frame_tx, frame_rx) = bounded::<String>(16);
            let (closed_tx, closed_rx) = bounded::<()>(4);
            let opens = sse_opens.clone();
            let pongs = pong_count.clone();
            let server = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("POST /api/client-connections/pong ") {
                        pongs.fetch_add(1, SeqCst);
                        let _ = sock
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                            .await;
                        continue;
                    }
                    if req.starts_with("GET /api/events?") {
                        opens.fetch_add(1, SeqCst);
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            )
                            .await;
                        let frame_rx = frame_rx.clone();
                        let closed_tx = closed_tx.clone();
                        tokio::spawn(async move {
                            let mut probe = [0u8; 16];
                            enum ServerStep {
                                Frame(std::result::Result<String, async_channel::RecvError>),
                                Read(std::io::Result<usize>),
                            }
                            loop {
                                let step = futures_lite::future::race(
                                    async { ServerStep::Frame(frame_rx.recv().await) },
                                    async { ServerStep::Read(sock.read(&mut probe).await) },
                                )
                                .await;
                                match step {
                                    ServerStep::Frame(Ok(msg)) => {
                                        if sock.write_all(msg.as_bytes()).await.is_err() {
                                            break;
                                        }
                                    }
                                    ServerStep::Frame(Err(_))
                                    | ServerStep::Read(Ok(0))
                                    | ServerStep::Read(Err(_)) => break,
                                    ServerStep::Read(Ok(_)) => {}
                                }
                            }
                            let _ = closed_tx.try_send(());
                        });
                    }
                }
            });

            let base = Backend::unauthenticated(&addr).unwrap();
            let mut tab_a = base.clone();
            tab_a.workspace = "ws-a".into();
            let mut tab_b = base.clone();
            tab_b.client_id.push_str("-tab-b");
            tab_b.workspace = "ws-b".into();

            let (out_a, in_a) = bounded(16);
            let state_a = Arc::new(State::default());
            start(tab_a, 1, out_a, state_a.clone());
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), in_a.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                Input::Opened(1)
            ));

            let (out_b, in_b) = bounded(16);
            let state_b = Arc::new(State::default());
            start(tab_b, 1, out_b, state_b.clone());
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), in_b.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                Input::Opened(1)
            ));

            let (catalogue, cat_task) = CatalogueWatch::new(base.clone(), Arc::new(|| {}));
            let cat_handle = tokio::spawn(cat_task);
            let (prefs, prefs_task) = PreferencesWatch::task(base.clone(), None, Arc::new(|| {}));
            let prefs_handle = tokio::spawn(prefs_task);

            // Wait for PreferencesWatch and CatalogueWatch to complete initial Open, then clear
            // their initial-open flags so we prove live frames reach both afterwards.
            tokio::time::timeout(Duration::from_secs(2), async {
                while !prefs.take().0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("PreferencesWatch must open on shared SSE");
            tokio::time::timeout(Duration::from_secs(2), async {
                while catalogue.take_workspace_events().0 == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("CatalogueWatch must open on shared SSE");
            assert_eq!(
                sse_opens.load(SeqCst),
                1,
                "4 subscribers on one backend must open exactly 1 /api/events SSE stream"
            );

            // Ping triggers exactly one pong.
            frame_tx
                .send("event: codenomad.client.ping\ndata: {\"ts\":1}\n\n".into())
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), async {
                while pong_count.load(SeqCst) == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert_eq!(pong_count.load(SeqCst), 1);

            // Broadcast events reach tab B, CatalogueWatch, and PreferencesWatch cleanly.
            frame_tx
                .send(format!(
                    "data: {}\n\ndata: {}\n\n",
                    json!({"type":"workspace.stopped","workspaceId":"ws-b"}),
                    json!({"type":"storage.configChanged","owner":"ui","value":{}})
                ))
                .await
                .unwrap();
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), in_b.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                Input::Workspace(1, WorkspaceEvent::Stopped { workspace_id, .. }) if workspace_id == "ws-b"
            ));
            tokio::time::timeout(Duration::from_secs(2), async {
                loop {
                    let (_, _, events) = catalogue.take_workspace_events();
                    if events.iter().any(|ev| {
                        matches!(ev, WorkspaceEvent::Stopped { workspace_id, .. } if workspace_id == "ws-b")
                    }) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("CatalogueWatch must receive workspace.stopped");
            tokio::time::timeout(Duration::from_secs(2), async {
                while !prefs.take().0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("PreferencesWatch must receive storage.configChanged after open");

            // Closing 3 of 4 subscribers keeps the shared SSE open; closing the last closes it.
            state_a.cancel();
            drop(catalogue);
            state_b.cancel();
            tokio::time::sleep(Duration::from_millis(60)).await;
            assert!(
                closed_rx.try_recv().is_err(),
                "physical SSE must stay open while PreferencesWatch is still subscribed"
            );
            // Stopping PreferencesWatch as the last subscriber must close the physical TCP socket
            // before its closed receiver resolves (and within a bounded deadline).
            let stopped = prefs.stop();
            let stop_res = tokio::time::timeout(Duration::from_secs(2), stopped.recv())
                .await
                .expect("PreferencesWatch::stop must settle promptly");
            assert!(stop_res.is_err());
            tokio::time::timeout(Duration::from_millis(250), closed_rx.recv())
                .await
                .expect(
                    "physical SSE socket must have already received FIN on PreferencesWatch::stop",
                )
                .unwrap();
            let _ = (cat_handle, prefs_handle);
            assert_eq!(sse_opens.load(SeqCst), 1);
            server.abort();
        },
    );
}

#[test]
fn physical_401_fans_out_authentication_required_to_all_subscribers() {
    block_bounded(
        "physical_401_fans_out_authentication_required_to_all_subscribers",
        async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 4096];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\n\r\n{}")
                        .await;
                }
            });
            let base = Backend::unauthenticated(&addr).unwrap();
            let (out_a, in_a) = bounded(4);
            let (out_b, in_b) = bounded(4);
            start(base.clone(), 1, out_a, Arc::new(State::default()));
            start(base, 2, out_b, Arc::new(State::default()));
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), in_a.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                Input::AuthenticationRequired(1)
            ));
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), in_b.recv())
                    .await
                    .unwrap()
                    .unwrap(),
                Input::AuthenticationRequired(2)
            ));
            server.abort();
        },
    );
}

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
fn shared_stream_staleness_and_hanging_pong_close_all_subscribers_and_unregister_probes() {
    use super::super::staleness::{Clock, ProbeSource, STALE_THRESHOLD, Stamp, Watchdog};
    use crate::runtime::Instant;
    #[derive(Clone)]
    struct FakeClock(Arc<Mutex<Stamp>>);
    impl FakeClock {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Stamp {
                monotonic: Instant::now(),
                wall_ms: 1_000_000,
            })))
        }
        fn advance_wall(&self, ms: u64) {
            self.0.lock().unwrap().wall_ms += ms;
        }
    }
    impl Clock for FakeClock {
        fn now(&self) -> Stamp {
            *self.0.lock().unwrap()
        }
    }

    block_bounded(
        "shared_stream_staleness_and_hanging_pong_close_all_subscribers_and_unregister_probes",
        async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://{}/", listener.local_addr().unwrap());
            let (frame_tx, frame_rx) = bounded::<String>(8);
            let (closed_tx, closed_rx) = bounded::<()>(1);
            let (pong_seen_tx, pong_seen_rx) = bounded::<()>(1);
            let server = tokio::spawn(async move {
                let mut held_pongs = Vec::new();
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if req.starts_with("POST /api/client-connections/pong ") {
                        let _ = pong_seen_tx.try_send(());
                        // Deliberately hang the pong response to exercise forked pong staleness.
                        held_pongs.push(sock);
                        continue;
                    }
                    if req.starts_with("GET /api/events?") {
                        let _ = sock
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            )
                            .await;
                        let frame_rx = frame_rx.clone();
                        let closed_tx = closed_tx.clone();
                        tokio::spawn(async move {
                            let mut probe = [0u8; 16];
                            enum Step {
                                Frame(std::result::Result<String, async_channel::RecvError>),
                                Read(std::io::Result<usize>),
                            }
                            loop {
                                let step = futures_lite::future::race(
                                    async { Step::Frame(frame_rx.recv().await) },
                                    async { Step::Read(sock.read(&mut probe).await) },
                                )
                                .await;
                                match step {
                                    Step::Frame(Ok(msg)) => {
                                        if sock.write_all(msg.as_bytes()).await.is_err() {
                                            break;
                                        }
                                    }
                                    Step::Frame(Err(_))
                                    | Step::Read(Ok(0))
                                    | Step::Read(Err(_)) => break,
                                    Step::Read(Ok(_)) => {}
                                }
                            }
                            let _ = closed_tx.try_send(());
                        });
                    }
                }
            });

            let hub = Arc::new(Hub::default());
            let (stop_tx, stop_rx) = bounded(1);
            let (done_tx, done_rx) = bounded(1);
            let sub_a = Subscriber::new(1, None, None);
            let sub_b = Subscriber::new(2, None, None);
            let shared = Arc::new(SharedStream {
                base: addr.clone(),
                inner: Mutex::new(StreamInner {
                    phase: Phase::Connecting,
                    subscribers: vec![sub_a.clone(), sub_b.clone()],
                    replays: HashMap::new(),
                    replays_overflowed: false,
                    chunk_active: false,
                    stop: Some(stop_tx),
                }),
                done: done_rx,
            });
            hub.streams.lock().unwrap().insert(
                addr.clone(),
                StreamEntry {
                    stream: shared.clone(),
                    active: true,
                },
            );
            let clock = FakeClock::new();
            let watchdog = Arc::new(Watchdog::with_clock(
                clock.clone(),
                STALE_THRESHOLD,
                Duration::from_secs(15),
            ));
            let (captured_ids, probes) = ProbeSource::global_capturing();
            let backend = Backend::unauthenticated(&addr).unwrap();
            let pump_hub = hub.clone();
            let pump_shared = shared.clone();
            tokio::spawn(async move {
                let _done = done_tx;
                super::super::native::pump_shared_with(
                    pump_hub,
                    pump_shared,
                    backend,
                    "hub-stale-test".into(),
                    stop_rx,
                    watchdog,
                    probes,
                )
                .await;
            });

            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), sub_a.recv())
                    .await
                    .unwrap(),
                HubItem::Opened
            ));
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), sub_b.recv())
                    .await
                    .unwrap(),
                HubItem::Opened
            ));

            // Trigger ping whose pong hangs, then send a trailing SSE frame to prove the
            // forked pong watchdog still closes the shared stream on wake probe.
            frame_tx
                .send("event: codenomad.client.ping\ndata: {\"ts\":1}\n\n".into())
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(2), pong_seen_rx.recv())
                .await
                .unwrap()
                .unwrap();
            frame_tx
                .send("data: {\"type\":\"memory.changed\"}\n\n".into())
                .await
                .unwrap();
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), sub_a.recv())
                    .await
                    .unwrap(),
                HubItem::Frame(_)
            ));
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), sub_b.recv())
                    .await
                    .unwrap(),
                HubItem::Frame(_)
            ));

            clock.advance_wall(STALE_THRESHOLD.as_millis() as u64 + 1_000);
            super::super::probe_stale();

            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), sub_a.recv())
                    .await
                    .unwrap(),
                HubItem::Closed {
                    auth_expired: false
                }
            ));
            assert!(matches!(
                tokio::time::timeout(Duration::from_secs(2), sub_b.recv())
                    .await
                    .unwrap(),
                HubItem::Closed {
                    auth_expired: false
                }
            ));
            // Because pump_shared awaits pong_done BEFORE finish(), every probe ID is ALREADY
            // unregistered the moment Closed arrives.
            let ids = captured_ids.lock().unwrap().clone();
            assert!(!ids.is_empty());
            assert!(
                ids.iter()
                    .all(|id| !super::super::staleness::has_probe_id(*id)),
                "all shared-stream and pong probes must already be unregistered when Closed arrives"
            );
            tokio::time::timeout(Duration::from_secs(2), closed_rx.recv())
                .await
                .unwrap()
                .unwrap();
            server.abort();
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
fn hub_upstream_health_evicts_stopped_workspaces_and_recovers_after_overflow() {
    let hub = Arc::new(Hub::default());
    // Creating and stopping more than MAX_TRACKED_LOCATIONS workspaces must never
    // leak upstream_unhealthy or trigger a permanent global lockout.
    for i in 0..(MAX_TRACKED_LOCATIONS + 25) {
        let id = format!("stopped-{i}");
        assert!(matches!(
            classify_frame(
                "message",
                &json!({
                    "type": "workspace.stopped",
                    "workspaceId": id,
                })
                .to_string(),
            ),
            FrameClass::WorkspaceStopped(_)
        ));
        assert!(matches!(
            classify_frame(
                "message",
                &json!({
                    "type": "instance.eventStatus",
                    "instanceId": id,
                    "status": "disconnected",
                    "reason": "workspace stopped",
                })
                .to_string(),
            ),
            FrameClass::ReplayStopped { error: false, .. }
        ));
        hub.note_workspace_upstream_status(&id, false);
        assert!(!hub.workspace_upstream_healthy(&id));
        hub.note_workspace_stopped(&id);
    }
    assert!(
        hub.workspace_upstream_healthy("healthy-ws"),
        "stopped workspaces must be evicted from upstream_unhealthy instead of tripping overflow"
    );

    // Even if more than MAX_TRACKED_LOCATIONS live workspaces simultaneously error and trip
    // overflow_unhealthy, a workspace that receives `connected` must recover immediately while
    // unknown workspaces remain fail-closed.
    for i in 0..(MAX_TRACKED_LOCATIONS + 10) {
        hub.note_workspace_upstream_status(&format!("errored-{i}"), false);
    }
    assert!(!hub.workspace_upstream_healthy("unverified-ws"));
    hub.note_workspace_upstream_status("recovered-ws", true);
    assert!(
        hub.workspace_upstream_healthy("recovered-ws"),
        "connected workspace must remain usable even after upstream_unhealthy overflow"
    );
    hub.note_workspace_upstream_status("recovered-ws", false);
    assert!(!hub.workspace_upstream_healthy("recovered-ws"));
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

fn open_test_stream(backend: &Backend) -> (Arc<SharedStream>, Arc<Subscriber>) {
    open_test_stream_with_done(backend, bounded(1).1)
}

fn open_test_stream_with_done(
    backend: &Backend,
    done: Receiver<()>,
) -> (Arc<SharedStream>, Arc<Subscriber>) {
    let anchor = Subscriber::new(u64::MAX, None, None);
    let shared = Arc::new(SharedStream {
        base: backend.base.clone(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![anchor.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: None,
        }),
        done,
    });
    backend.client.sse_hub().streams.lock().unwrap().insert(
        backend.base.clone(),
        StreamEntry {
            stream: shared.clone(),
            active: true,
        },
    );
    assert!(shared.mark_open());
    assert!(matches!(anchor.pop(), Some(HubItem::Opened)));
    (shared, anchor)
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
fn workspace_stop_wakes_deferred_inbox_outside_stream_lock() {
    use crate::inbox::FenceState;

    let check = |trigger: fn(&SharedStream, &Hub)| async move {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, _) = open_test_stream(&backend);
        let stream = Arc::downgrade(&shared);
        let registry = Arc::downgrade(hub);
        let (wake, observed) = bounded(2);
        let state = Arc::new(State::observing_preferences(
            bounded(1).0,
            Arc::new(move || {
                if let (Some(stream), Some(hub)) = (stream.upgrade(), registry.upgrade()) {
                    let unlocked =
                        hub.streams.try_lock().is_ok() && stream.inner.try_lock().is_ok();
                    let _ = wake.try_send(unlocked);
                }
            }),
        ));
        let (out, inbox) = bounded(1);
        start(backend.clone(), 1, out, state.clone());
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
        let fence = state.inbox.fence(state.inbox.capture(), 0);
        let chunk = shared.begin_chunk();
        assert_eq!(fence.check(), FenceState::Deferred);
        assert!(observed.is_empty());
        trigger(&shared, hub);
        assert_eq!(fence.check(), FenceState::Invalid);
        assert_eq!(
            observed.try_recv(),
            Ok(true),
            "inbox wake under stream lock"
        );
        chunk.finish();
        assert!(observed.is_empty());
        shared.finish(hub, false);
    };
    block_bounded("workspace_stop_wakes_deferred_inbox", async {
        check(|shared, hub| {
            shared.broadcast_frame(
                hub,
                "message".into(),
                r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted"}"#.into(),
            );
        })
        .await;
        check(|shared, hub| {
            for _ in 0..=MAX_SUBSCRIBER_FRAMES {
                shared.broadcast_frame(
                    hub,
                    "message".into(),
                    r#"{"type":"memory.changed"}"#.into(),
                );
            }
        })
        .await;
        check(SharedStream::begin_close).await;
        check(|shared, hub| shared.finish(hub, false)).await;
    });
}

#[test]
fn workspace_stopped_survives_subscriber_overflow() {
    block_bounded("workspace_stopped_survives_subscriber_overflow", async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, fast) = open_test_stream(&backend);
        let (events, _display) = bounded(4);
        let state = Arc::new(State::observing_preferences(events, Arc::new(|| {})));
        let (out, inbox) = bounded(1);
        start(backend.clone(), 1, out, state.clone());
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));

        // No yield on this single-thread runtime: only the fast subscriber drains.
        let send = |frame: &str| {
            shared.broadcast_frame(hub, "message".into(), frame.into());
            assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
        };
        for _ in 1..MAX_SUBSCRIBER_FRAMES {
            send(r#"{"type":"memory.changed"}"#);
        }
        send(
            r#"{"type":"instance.eventStatus","instanceId":"ws","status":"disconnected","reason":"workspace stopped","generation":1}"#,
        );
        assert!(!state.is_stream_closed());
        send(
            r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted","temporaryRetained":true}"#,
        );
        assert!(state.is_stream_closed());
        let revoked_at_ingress = state.placement_closed();
        let mut stopped = false;
        loop {
            match inbox.recv().await.unwrap() {
                Input::Workspace(
                    1,
                    WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted: true,
                        temporary_retained: true,
                    },
                ) if workspace_id == "ws" => stopped = true,
                Input::Closed(1) => break,
                _ => {}
            }
        }
        shared.finish(hub, false);
        assert!(stopped, "workspace.stopped must precede Closed on overflow");
        assert!(revoked_at_ingress, "stop must fence sends before dispatch");
    });
}

#[test]
fn stop_status_overflow_revokes_only_the_stopped_occurrence() {
    block_bounded("stop_status_overflow", async {
        for (workspace, reason, should_revoke) in [
            ("ws", None, false),
            ("ws", Some("workspace error"), false),
            ("other", Some("workspace stopped"), false),
            ("ws", Some("workspace stopped"), true),
        ] {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
            backend.workspace = "ws".into();
            backend.session = "ses".into();
            let hub = backend.client.sse_hub();
            let (shared, fast) = open_test_stream(&backend);
            let state = Arc::new(State::observing_preferences(bounded(1).0, Arc::new(|| {})));
            let (out, inbox) = bounded(1);
            start(backend.clone(), 1, out, state.clone());
            assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
            let send = |frame: &str| {
                shared.broadcast_frame(hub, "message".into(), frame.into());
                assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
            };
            for _ in 0..MAX_SUBSCRIBER_FRAMES {
                send(r#"{"type":"memory.changed"}"#);
            }
            assert!(!state.is_stream_closed());
            let mut status = json!({
                "type":"instance.eventStatus", "instanceId":workspace,
                "status":"disconnected", "generation":1
            });
            if let Some(reason) = reason {
                status["reason"] = json!(reason);
            }
            send(&status.to_string());
            let revoked = state.placement_closed();
            assert_eq!(state.workspace_stopped(), should_revoke, "{status}");
            if workspace == "ws" {
                assert!(state.is_stream_closed());
            }
            if should_revoke {
                send(r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted"}"#);
                while let Ok(input) = inbox.recv().await {
                    assert!(!matches!(
                        input,
                        Input::Workspace(_, WorkspaceEvent::Stopped { .. })
                    ));
                }
            }
            shared.finish(hub, false);
            assert_eq!(revoked, should_revoke, "{status}");
        }
    });
}

#[test]
fn stop_status_without_final_frame_closes_transport() {
    use crate::recovery::{ReadingLane, demand};
    use crate::transport::{Event, run_backend_reading};

    block_bounded("stop_status_without_final_frame", async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, fast) = open_test_stream(&backend);
        let (out, events) = bounded(8);
        let (commands, input) = bounded(1);
        let (demand, observer) = demand::open();
        demand.publish(None);
        let task = tokio::spawn(run_backend_reading(
            backend.clone(),
            out,
            input,
            Arc::new(|| {}),
            ReadingLane {
                demand: observer,
                events: bounded(1).0,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: Default::default(),
            },
        ));
        while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
        for _ in 0..MAX_SUBSCRIBER_FRAMES {
            shared.broadcast_frame(hub, "message".into(), r#"{"type":"memory.changed"}"#.into());
            assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
        }
        shared.broadcast_frame(
            hub,
            "message".into(),
            r#"{"type":"instance.eventStatus","instanceId":"ws","status":"disconnected","reason":"workspace stopped","generation":1}"#.into(),
        );
        assert!(matches!(events.recv().await.unwrap(), Event::Failed));
        task.await.unwrap().unwrap();
        assert!(commands.is_closed());
        shared.finish(hub, false);
    });
}

#[test]
fn queued_workspace_stopped_survives_overflow() {
    block_bounded("queued_workspace_stopped_survives_overflow", async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let hub = backend.client.sse_hub();
        let (shared, fast) = open_test_stream(&backend);
        let subscribe = |workspace: &str| {
            let mut target = backend.clone();
            target.workspace = workspace.into();
            let state = Arc::new(State::observing_preferences(bounded(1).0, Arc::new(|| {})));
            let (out, inbox) = bounded(1);
            start(target, 1, out, state.clone());
            (state, inbox)
        };
        let (owner, inbox) = subscribe("ws");
        let (other, sibling) = subscribe("other");
        assert!(matches!(inbox.recv().await.unwrap(), Input::Opened(1)));
        assert!(matches!(sibling.recv().await.unwrap(), Input::Opened(1)));

        let send = |frame: &str| {
            shared.broadcast_frame(hub, "message".into(), frame.into());
            assert!(matches!(fast.pop(), Some(HubItem::Frame(_))));
        };
        // The sibling queue is full; the owner has one slot left for its stop.
        send(
            r#"{"type":"instance.event","instanceId":"other","event":{"type":"session.renamed"}}"#,
        );
        for _ in 1..MAX_SUBSCRIBER_FRAMES {
            send(r#"{"type":"memory.changed"}"#);
        }
        send(r#"{"type":"workspace.stopped","workspaceId":"ws","reason":"deleted"}"#);
        assert!(owner.placement_closed());
        assert!(!other.placement_closed());
        assert!(!owner.is_stream_closed());
        send(
            r#"{"type":"instance.event","instanceId":"ws","event":{"type":"session.deleted","data":{"sessionID":"ses"}}}"#,
        );
        assert!(owner.is_stream_closed());
        assert!(!other.is_stream_closed());
        assert!(matches!(
            inbox.recv().await.unwrap(),
            Input::Workspace(1, WorkspaceEvent::Stopped { workspace_id, deleted: true, .. })
                if workspace_id == "ws"
        ));
        assert!(matches!(inbox.recv().await.unwrap(), Input::Closed(1)));
        shared.finish(hub, false);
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

#[test]
fn hub_broadcast_ignores_delayed_same_directory_session_moved_and_revokes_moves_away() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let (ev_tx, _ev_rx) = bounded(4);

    let make_state_and_sub = |id: u64, dir: Option<&str>| {
        let state = State::observing_preferences(ev_tx.clone(), Arc::new(|| {}));
        let sub = Subscriber::with_signals(
            id,
            None,
            None,
            SubscriberSignals {
                conversation: Some(("ws-1".into(), "ses-1".into())),
                session_directory: dir.map(str::to_owned),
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
        (state, sub)
    };

    // Subscriber already bound to review worktree vs subscriber still on main vs unbound directory.
    let (state_review, sub_review) = make_state_and_sub(1, Some(r"D:\repo\review"));
    let (state_main, sub_main) = make_state_and_sub(2, Some(r"D:\repo\main"));
    let (state_unbound, sub_unbound) = make_state_and_sub(3, None);

    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:6/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![sub_review.clone(), sub_main.clone(), sub_unbound.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    for sub in [&sub_review, &sub_main, &sub_unbound] {
        assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    }

    // Delayed session.moved targeting review (with different Windows case/separator spelling).
    let moved_to_review = r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","location":{"directory":"D:\\repo\\main"},"data":{"sessionID":"ses-1","location":{"directory":"d:/repo/review/"}}}}"#;
    shared.broadcast_frame(&hub, "message".into(), moved_to_review.into());

    assert!(
        !state_review.is_placement_changed() && !state_review.placement_closed(),
        "delayed session.moved into the bound directory must not revoke placement on the hub"
    );
    assert_eq!(state_review.history_revision.load(SeqCst), 0);
    assert_eq!(state_review.inbox.ingress(), 0);
    assert!(state_review.inbox.applied_caught_up());

    assert!(
        state_main.is_placement_changed() && state_main.placement_closed(),
        "subscriber bound to old directory must have placement revoked immediately"
    );
    assert!(state_main.history_revision.load(SeqCst) > 0);
    assert!(
        state_unbound.is_placement_changed() && state_unbound.placement_closed(),
        "subscriber without bound session_directory must fail-safely revoke placement"
    );

    // Popping and dispatching the queued frame on sub_review leaves placement open and emits no Native move.
    let (item, mark) = sub_review.pop_marked().expect("queued frame");
    assert_eq!(mark, 0);
    let HubItem::Frame(frame) = item else {
        panic!("expected frame");
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::connect("http://127.0.0.1:6/", "").await.unwrap();
            backend.workspace = "ws-1".into();
            backend.session = "ses-1".into();
            backend.session_directory = Some(r"D:\repo\review".into());
            let (out, inbox) = bounded(4);
            crate::stream::routing::dispatch_marked(
                &backend,
                1,
                &out,
                &state_review,
                "stream-1",
                &frame.0,
                &frame.1,
                mark,
            )
            .await
            .unwrap();
            assert!(!state_review.placement_closed());
            assert_eq!(state_review.history_revision.load(SeqCst), 0);
            while let Ok(input) = inbox.try_recv() {
                assert!(
                    !matches!(input, crate::recovery::Input::Native(_, _, _, ref native) if native["type"] == "session.moved")
                );
            }
        });

    // Foreign workspaceID or missing destination directory still revokes sub_review immediately.
    for (label, frame) in [
        (
            "foreign-workspace",
            r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-1","location":{"directory":"D:\\repo\\review","workspaceID":"ws-foreign"}}}}"#,
        ),
        (
            "missing-directory",
            r#"{"type":"instance.event","instanceId":"ws-1","event":{"type":"session.moved","data":{"sessionID":"ses-1","location":{}}}}"#,
        ),
    ] {
        let (state_case, sub_case) = make_state_and_sub(10, Some(r"D:\repo\review"));
        let (stop_c, _stop_c_rx) = bounded(1);
        let (_done_c, done_c_rx) = bounded(1);
        let shared_case = Arc::new(SharedStream {
            base: "http://127.0.0.1:7/".into(),
            inner: Mutex::new(StreamInner {
                phase: Phase::Connecting,
                subscribers: vec![sub_case.clone()],
                replays: HashMap::new(),
                replays_overflowed: false,
                chunk_active: false,
                stop: Some(stop_c),
            }),
            done: done_c_rx,
        });
        assert!(shared_case.mark_open());
        shared_case.broadcast_frame(&hub, "message".into(), frame.into());
        assert!(
            state_case.is_placement_changed() && state_case.placement_closed(),
            "{label}: hub must fail-safely revoke placement"
        );
        shared_case.finish(&hub, false);
    }

    shared.finish(&hub, false);
}

#[test]
fn broadcast_frame_prefilters_cross_workspace_and_streaming_deltas_per_scope() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let ws_a = Subscriber::with_scope(
        1,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-a".into(),
            session: "ses-a".into(),
        },
    );
    let ws_b = Subscriber::with_scope(
        2,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-b".into(),
            session: "ses-b".into(),
        },
    );
    let catalogue = Subscriber::with_scope(
        3,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Catalogue,
    );
    let prefs = Subscriber::with_scope(
        4,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Preferences,
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:8/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![ws_a.clone(), ws_b.clone(), catalogue.clone(), prefs.clone()],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    for sub in [&ws_a, &ws_b, &catalogue, &prefs] {
        assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    }

    // Flood streaming deltas for ws-b (> MAX_SUBSCRIBER_FRAMES): ws-a, catalogue, and prefs
    // must receive ZERO of them and stay completely open with empty queues.
    let delta_b = r#"{"type":"instance.event","instanceId":"ws-b","event":{"type":"session.text.delta","data":{"sessionID":"ses-b","assistantMessageID":"m1","delta":"tok"}}}"#;
    for _ in 0..(MAX_SUBSCRIBER_FRAMES + 100) {
        shared.broadcast_frame(&hub, "message".into(), delta_b.into());
        assert!(matches!(ws_b.pop(), Some(HubItem::Frame(_))));
    }
    assert!(
        ws_a.pop().is_none(),
        "ws-a must skip ws-b instance.event frames"
    );
    assert!(
        catalogue.pop().is_none(),
        "catalogue must skip session.text.delta"
    );
    assert!(
        prefs.pop().is_none(),
        "preferences must skip instance.event frames"
    );

    // Same-workspace sibling text delta is skipped by ws_a (ses-a), while sibling tool event is kept.
    let sibling_delta = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.text.delta","data":{"sessionID":"ses-other","assistantMessageID":"m2","delta":"sib"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), sibling_delta.into());
    assert!(
        ws_a.pop().is_none(),
        "ws-a must skip same-workspace sibling text delta"
    );
    let own_delta = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.text.delta","data":{"sessionID":"ses-a","assistantMessageID":"m1","delta":"own"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), own_delta.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == own_delta));
    let sibling_tool = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.called","data":{"sessionID":"ses-child","id":"call-1"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), sibling_tool.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == sibling_tool));
    assert!(matches!(catalogue.pop(), Some(HubItem::Frame(f)) if f.1 == sibling_tool));
    assert!(ws_b.pop().is_none());
    assert!(prefs.pop().is_none());

    // Lifecycle instance.event on ws-a reaches ws-a and catalogue, not ws-b or prefs.
    let created_a = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.created","data":{"sessionID":"ses-a"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), created_a.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == created_a));
    assert!(matches!(catalogue.pop(), Some(HubItem::Frame(f)) if f.1 == created_a));
    assert!(ws_b.pop().is_none());
    assert!(prefs.pop().is_none());

    // Global storage.configChanged reaches every subscriber.
    let cfg = r#"{"type":"storage.configChanged","owner":"ui"}"#;
    shared.broadcast_frame(&hub, "message".into(), cfg.into());
    for sub in [&ws_a, &ws_b, &catalogue, &prefs] {
        assert!(matches!(sub.pop(), Some(HubItem::Frame(f)) if f.1 == cfg));
    }
    shared.finish(&hub, false);
}

#[test]
fn hub_filters_tool_deltas_from_inactive_tabs_and_catalogue_while_keeping_own_and_watched_child() {
    let hub = Arc::new(Hub::default());
    let (stop_tx, _stop_rx) = bounded(1);
    let (_done_tx, done_rx) = bounded(1);
    let mut backend_a = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend_a.workspace = "ws-a".into();
    backend_a.session = "ses-a".into();
    let http = backend_a.client.clone();

    let hook = |http: &crate::http::Http| {
        Some(GuardHook {
            http: http.clone(),
            guard: Arc::new(http.track_stream("sub")),
            count_open_stream: false,
        })
    };
    let ws_a = Subscriber::with_scope(
        1,
        None,
        hook(&http),
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-a".into(),
            session: "ses-a".into(),
        },
    );
    let ws_a_idle = Subscriber::with_scope(
        2,
        None,
        hook(&http),
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-a".into(),
            session: "ses-idle".into(),
        },
    );
    let ws_b = Subscriber::with_scope(
        3,
        None,
        hook(&http),
        SubscriberSignals::default(),
        SubscriberScope::Conversation {
            workspace: "ws-b".into(),
            session: "ses-b".into(),
        },
    );
    let catalogue = Subscriber::with_scope(
        4,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Catalogue,
    );
    let prefs = Subscriber::with_scope(
        5,
        None,
        None,
        SubscriberSignals::default(),
        SubscriberScope::Preferences,
    );
    let shared = Arc::new(SharedStream {
        base: "http://127.0.0.1:9/".into(),
        inner: Mutex::new(StreamInner {
            phase: Phase::Connecting,
            subscribers: vec![
                ws_a.clone(),
                ws_a_idle.clone(),
                ws_b.clone(),
                catalogue.clone(),
                prefs.clone(),
            ],
            replays: HashMap::new(),
            replays_overflowed: false,
            chunk_active: false,
            stop: Some(stop_tx),
        }),
        done: done_rx,
    });
    assert!(shared.mark_open());
    for sub in [&ws_a, &ws_a_idle, &ws_b, &catalogue, &prefs] {
        assert!(matches!(sub.pop(), Some(HubItem::Opened)));
    }

    // Tool streaming deltas for ws-a/ses-a reach only ws_a (including unicode-escaped payloads).
    let tool_deltas_a = [
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.started","data":{"sessionID":"ses-a","id":"call-1","name":"write"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.delta","data":{"sessionID":"ses-a","id":"call-1","delta":"\u0041chunk"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.ended","data":{"sessionID":"ses-a","id":"call-1"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.progress","data":{"sessionID":"ses-a","id":"call-1","output":"line"}}}"#,
    ];
    for frame in &tool_deltas_a {
        shared.broadcast_frame(&hub, "message".into(), (*frame).into());
        assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == *frame));
    }
    assert!(
        ws_a_idle.pop().is_none(),
        "inactive sibling tab must skip tool deltas"
    );
    assert!(
        ws_b.pop().is_none(),
        "other workspace tab must skip tool deltas"
    );
    assert!(catalogue.pop().is_none(), "catalogue must skip tool deltas");
    assert!(prefs.pop().is_none(), "preferences must skip tool deltas");

    // Unwatched child session tool deltas are skipped by every tab and catalogue.
    let child_deltas = [
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.started","data":{"sessionID":"ses-child","id":"c1","name":"bash"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.delta","data":{"sessionID":"ses-child","id":"c1","delta":"echo hi"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.input.ended","data":{"sessionID":"ses-child","id":"c1"}}}"#,
        r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.progress","data":{"sessionID":"ses-child","id":"c1","output":"hi\n"}}}"#,
    ];
    for frame in &child_deltas {
        shared.broadcast_frame(&hub, "message".into(), (*frame).into());
    }
    for sub in [&ws_a, &ws_a_idle, &ws_b, &catalogue, &prefs] {
        assert!(
            sub.pop().is_none(),
            "unwatched child tool deltas must be filtered"
        );
    }

    // Once ws_a actively watches ses-child, its live child tool deltas are delivered to ws_a only.
    let watch = backend_a
        .watch_child("ses-child")
        .expect("child watch must register");
    for frame in &child_deltas {
        shared.broadcast_frame(&hub, "message".into(), (*frame).into());
        assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == *frame));
    }
    assert!(
        ws_a_idle.pop().is_none(),
        "non-watching sibling tab must still skip child tool deltas"
    );
    assert!(ws_b.pop().is_none());
    assert!(
        catalogue.pop().is_none(),
        "catalogue must still skip watched child tool deltas"
    );
    assert!(prefs.pop().is_none());

    // Dropping the child watch restores filtering immediately.
    drop(watch);
    shared.broadcast_frame(&hub, "message".into(), child_deltas[1].into());
    shared.broadcast_frame(&hub, "message".into(), child_deltas[3].into());
    for sub in [&ws_a, &ws_a_idle, &ws_b, &catalogue, &prefs] {
        assert!(
            sub.pop().is_none(),
            "dropped child watch must restore tool delta filtering"
        );
    }

    // Structural tool events (session.tool.called) remain unfiltered for same workspace & catalogue.
    let called = r#"{"type":"instance.event","instanceId":"ws-a","event":{"type":"session.tool.called","data":{"sessionID":"ses-child","id":"c1"}}}"#;
    shared.broadcast_frame(&hub, "message".into(), called.into());
    assert!(matches!(ws_a.pop(), Some(HubItem::Frame(f)) if f.1 == called));
    assert!(matches!(ws_a_idle.pop(), Some(HubItem::Frame(f)) if f.1 == called));
    assert!(matches!(catalogue.pop(), Some(HubItem::Frame(f)) if f.1 == called));
    assert!(ws_b.pop().is_none());
    assert!(prefs.pop().is_none());

    shared.finish(&hub, false);
}
