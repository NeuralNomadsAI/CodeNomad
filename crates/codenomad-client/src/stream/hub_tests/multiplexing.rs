use super::*;
use crate::{
    settings::PreferencesWatch,
    stream::{CatalogueWatch, start},
    transport::WorkspaceEvent,
};
use serde_json::json;
use std::sync::atomic::AtomicUsize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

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
fn shared_stream_staleness_and_hanging_pong_close_all_subscribers_and_unregister_probes() {
    use crate::runtime::Instant;
    use crate::stream::staleness::{Clock, ProbeSource, STALE_THRESHOLD, Stamp, Watchdog};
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
                crate::stream::native::pump_shared_with(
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
            crate::stream::probe_stale();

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
                    .all(|id| !crate::stream::staleness::has_probe_id(*id)),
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
