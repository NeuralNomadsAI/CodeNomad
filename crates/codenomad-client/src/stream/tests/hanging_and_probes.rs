use super::*;
use serde_json::json;

struct HangingServer {
    addr: std::net::SocketAddr,
    accepted: crate::Receiver<()>,
    release: Option<std::sync::mpsc::Sender<()>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl HangingServer {
    fn spawn() -> Self {
        use std::io::Read;
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (accepted_tx, accepted) = crate::bounded(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                let mut buf = [0u8; 256];
                loop {
                    if release_rx.try_recv().is_ok() {
                        return;
                    }
                    match stream.read(&mut buf) {
                        Ok(_) => break,
                        Err(err)
                            if matches!(
                                err.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => break,
                    }
                }
                let _ = accepted_tx.try_send(());
                let _ = release_rx.recv();
            }
        });
        Self {
            addr,
            accepted,
            release: Some(release_tx),
            handle: Some(handle),
        }
    }
}

impl Drop for HangingServer {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        // Unblock accept() if the test exited before connecting.
        let _ = std::net::TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn native_handshake_hanging_server_expires_on_staleness_instead_of_24h() {
    enum Step<A, B> {
        First(A),
        Second(B),
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let server = HangingServer::spawn();
            let backend = Backend::unauthenticated(&format!("http://{}/", server.addr)).unwrap();
            let (out, _recovery) = crate::bounded(4);
            let state = State::default();
            let clock = FakeClock::new(20_000_000);
            let (probe, probes) = staleness::ProbeSource::local();
            let watchdog = Arc::new(staleness::Watchdog::with_clock(
                clock.clone(),
                staleness::STALE_THRESHOLD,
                staleness::CHECK_INTERVAL,
            ));
            let mut wire = std::pin::pin!(native::read_native_with(
                &backend, 1, &out, &state, watchdog, probes,
            ));

            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(
                    async { Step::First(server.accepted.recv().await) },
                    async { Step::Second((&mut wire).await) },
                ),
            )
            .await
            .unwrap()
            {
                Step::First(Ok(())) => {}
                Step::First(Err(err)) => panic!("accept channel closed: {err}"),
                Step::Second(result) => {
                    panic!("handshake ended before server accepted: {result:?}")
                }
            }

            // Under 45 s, a wake probe must not abort a connecting stream.
            clock.advance_wall_ms(20_000);
            probe.trigger();
            runtime::sleep(Duration::from_millis(10)).await;
            assert!(futures_lite::future::poll_once(&mut wire).await.is_none());

            // At 45 s of silence during handshake, wake probe aborts immediately.
            clock.advance_wall_ms(25_000);
            probe.trigger();
            let result = tokio::time::timeout(Duration::from_secs(2), wire)
                .await
                .expect("hanging handshake must abort on staleness");
            assert_eq!(result.unwrap_err().to_string(), "event stream stale");
        });
}

#[test]
fn hanging_pong_past_45s_closes_stream_as_stale() {
    use futures_lite::{StreamExt, future::poll_once};
    enum Step<A, B> {
        First(A),
        Second(B),
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let server = HangingServer::spawn();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}/", server.addr)).unwrap();
            backend.workspace = "project".into();
            let (out, recovery) = crate::bounded(8);
            let (events, _display) = crate::bounded(8);
            let watch = crate::provider_usage::Watch::default();
            let state = State::observing_preferences(events, Arc::new(|| {}))
                .with_provider_usage(Some(watch.clone()));
            let (send, chunks) = crate::bounded(4);
            let clock = FakeClock::new(28_000_000);
            let (probe, probes) = staleness::ProbeSource::local();
            let watchdog = Arc::new(staleness::Watchdog::with_clock(
                clock.clone(),
                staleness::STALE_THRESHOLD,
                staleness::CHECK_INTERVAL,
            ));
            let mut wire = std::pin::pin!(native::read_frames_with(
                &backend,
                1,
                &out,
                &state,
                "stream-pong",
                chunks.map(Ok),
                watchdog,
                probes,
            ));

            send.send(b"event: codenomad.client.ping\ndata: {\"ts\":1}\n\n".to_vec())
                .await
                .unwrap();
            // Queue two frames behind the ping so `read` blocks on the bounded internal channel
            // and holds `read_watchdog.pause()`; only the pong's own forked watchdog can expire.
            let trailing = format!("data: {}\n\n", json!({"type": "memory.changed"})).into_bytes();
            send.send(trailing.clone()).await.unwrap();
            send.send(trailing).await.unwrap();
            let wait_pong = async {
                assert!(matches!(recovery.recv().await.unwrap(), Input::Opened(1)));
                server.accepted.recv().await.unwrap();
            };
            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(
                    async {
                        wait_pong.await;
                        Step::First(())
                    },
                    async { Step::Second((&mut wire).await) },
                ),
            )
            .await
            .unwrap()
            {
                Step::First(()) => {}
                Step::Second(result) => {
                    panic!("stream ended before pong reached server: {result:?}")
                }
            }
            assert!(
                watch.current().1,
                "transport should be online while pong is in flight"
            );

            // Under 45 s, a wake probe must not cut an in-flight pong.
            clock.advance_wall_ms(20_000);
            probe.trigger();
            runtime::sleep(Duration::from_millis(10)).await;
            assert!(poll_once(&mut wire).await.is_none());

            // Past 45 s, a hanging pong POST is a network wait and must close the stream as stale.
            clock.advance_wall_ms(25_000);
            probe.trigger();
            let result = tokio::time::timeout(Duration::from_secs(2), wire)
                .await
                .expect("hanging pong past 45 s must abort stream immediately");
            assert_eq!(result.unwrap_err().to_string(), "event stream stale");
            assert!(
                !watch.current().1,
                "transport must be marked offline after stale pong close"
            );
        });
}

#[test]
fn probe_registry_unregisters_closed_and_cancelled_streams() {
    use futures_lite::{StreamExt, future::poll_once};
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            let (out, recovery) = crate::bounded(8);
            let state = State::default();

            // 1. Stream closed by EOF unregisters from the process-local probe registry.
            let (eof_ids, eof_source) = staleness::ProbeSource::global_capturing();
            let (send_eof, chunks_eof) = crate::bounded::<Vec<u8>>(2);
            let mut wire_eof = std::pin::pin!(native::read_frames_with(
                &backend,
                1,
                &out,
                &state,
                "stream-eof",
                chunks_eof.map(Ok),
                Arc::new(staleness::Watchdog::new(staleness::STALE_THRESHOLD)),
                eof_source,
            ));
            assert!(poll_once(&mut wire_eof).await.is_none());
            let eof_id = eof_ids.lock().unwrap()[0];
            assert!(staleness::has_probe_id(eof_id));
            drop(send_eof);
            let _ = recovery.recv().await;
            let result = tokio::time::timeout(Duration::from_secs(2), wire_eof)
                .await
                .unwrap();
            assert_eq!(result.unwrap_err().to_string(), "event stream ended");
            assert!(
                !staleness::has_probe_id(eof_id),
                "closed stream must unregister from probe_stale()"
            );

            // 2. Cancelling/dropping one open stream removes only its own entry while an already
            //    registered sibling stream remains active and wakes on probe_stale().
            let clock = FakeClock::new(30_000_000);
            let (drop_ids, drop_source) = staleness::ProbeSource::global_capturing();
            let (live_ids, live_source) = staleness::ProbeSource::global_capturing();
            let (_send_drop, chunks_drop) = crate::bounded::<Vec<u8>>(2);
            let (_send_live, chunks_live) = crate::bounded::<Vec<u8>>(2);
            let mut wire_live = std::pin::pin!(native::read_frames_with(
                &backend,
                3,
                &out,
                &state,
                "stream-live",
                chunks_live.map(Ok),
                Arc::new(staleness::Watchdog::with_clock(
                    clock.clone(),
                    staleness::STALE_THRESHOLD,
                    staleness::CHECK_INTERVAL,
                )),
                live_source,
            ));
            assert!(poll_once(&mut wire_live).await.is_none());
            let live_id = live_ids.lock().unwrap()[0];
            assert!(staleness::has_probe_id(live_id));

            let drop_id;
            {
                let mut wire_drop = std::pin::pin!(native::read_frames_with(
                    &backend,
                    2,
                    &out,
                    &state,
                    "stream-drop",
                    chunks_drop.map(Ok),
                    Arc::new(staleness::Watchdog::with_clock(
                        clock.clone(),
                        staleness::STALE_THRESHOLD,
                        staleness::CHECK_INTERVAL,
                    )),
                    drop_source,
                ));
                assert!(poll_once(&mut wire_drop).await.is_none());
                drop_id = drop_ids.lock().unwrap()[0];
                assert!(staleness::has_probe_id(drop_id));
                assert!(staleness::has_probe_id(live_id));
            }
            assert!(
                !staleness::has_probe_id(drop_id),
                "dropped/cancelled stream must unregister from probe_stale()"
            );
            assert!(
                staleness::has_probe_id(live_id),
                "sibling open stream must remain registered after another stream drops"
            );

            while recovery.try_recv().is_ok() {}
            clock.advance_wall_ms(45_000);
            probe_stale();
            let result = tokio::time::timeout(Duration::from_secs(2), wire_live)
                .await
                .unwrap();
            assert_eq!(result.unwrap_err().to_string(), "event stream stale");
            assert!(
                !staleness::has_probe_id(live_id),
                "stale-closed stream must unregister from probe_stale()"
            );
        });
}
