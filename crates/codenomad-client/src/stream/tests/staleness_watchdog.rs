use super::*;
use serde_json::json;

#[test]
fn staleness_watchdog_tracks_monotonic_wall_wake_and_clock_rollback() {
    let clock = FakeClock::new(1_000_000);
    let watchdog = staleness::Watchdog::with_clock(
        clock.clone(),
        staleness::STALE_THRESHOLD,
        staleness::CHECK_INTERVAL,
    );
    assert!(!watchdog.is_stale());
    assert_eq!(watchdog.next_check_delay(), Duration::from_secs(15));

    clock.advance_monotonic(Duration::from_millis(44_999));
    assert!(!watchdog.is_stale());
    assert_eq!(watchdog.next_check_delay(), Duration::from_millis(1));

    clock.advance_monotonic(Duration::from_millis(1));
    assert!(watchdog.is_stale());
    assert_eq!(watchdog.next_check_delay(), Duration::ZERO);

    watchdog.activity();
    assert!(!watchdog.is_stale());

    // Simulate OS sleep where monotonic time stays frozen while wall clock advances 45 s.
    clock.advance_wall_ms(45_000);
    assert!(watchdog.is_stale());
    assert_eq!(watchdog.next_check_delay(), Duration::ZERO);

    // Wall-clock rollback (NTP adjustment) must not trigger false staleness.
    watchdog.activity();
    clock.rewind_wall_ms(60_000);
    assert!(!watchdog.is_stale());
    assert_eq!(watchdog.elapsed(), Duration::ZERO);

    // Pausing during local queue backpressure suspends staleness and restarts the clock on drop.
    {
        let _pause = watchdog.pause();
        clock.advance_monotonic(Duration::from_secs(60));
        clock.advance_wall_ms(60_000);
        assert!(!watchdog.is_stale());
        assert_eq!(watchdog.next_check_delay(), Duration::from_secs(15));
    }
    assert!(!watchdog.is_stale());
    clock.advance_monotonic(Duration::from_secs(44));
    assert!(!watchdog.is_stale());
    clock.advance_monotonic(Duration::from_secs(1));
    assert!(watchdog.is_stale());

    // A replacement connection starts with its own full 45 s silence deadline.
    clock.advance_wall_ms(30_000);
    let replacement = staleness::Watchdog::with_clock(
        clock.clone(),
        staleness::STALE_THRESHOLD,
        staleness::CHECK_INTERVAL,
    );
    clock.advance_wall_ms(20_000);
    assert!(!replacement.is_stale());
    clock.advance_wall_ms(25_000);
    assert!(replacement.is_stale());
}

#[test]
fn native_stream_wake_probe_closes_stale_stream_after_sleep_and_keeps_fresh_stream_open() {
    use futures_lite::StreamExt;
    enum Step<A, B> {
        First(A),
        Second(B),
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            let (out, recovery) = crate::bounded(8);
            let (events, _display) = crate::bounded(8);
            let watch = crate::provider_usage::Watch::default();
            let state = State::observing_preferences(events, Arc::new(|| {}))
                .with_provider_usage(Some(watch.clone()));
            let (send, chunks) = crate::bounded(4);
            let clock = FakeClock::new(10_000_000);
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
                "stream-1",
                chunks.map(Ok),
                watchdog,
                probes,
            ));
            let event = |kind| {
                format!(
                    "data: {}\n\n",
                    json!({"type": "memory.changed", "tag": kind})
                )
                .into_bytes()
            };

            send.send(event("first")).await.unwrap();
            let drain = async {
                assert!(matches!(recovery.recv().await.unwrap(), Input::Opened(1)));
                assert!(matches!(
                    recovery.recv().await.unwrap(),
                    Input::Workspace(1, WorkspaceEvent::MemoryChanged)
                ));
            };
            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(
                    async {
                        drain.await;
                        Step::First(())
                    },
                    async { Step::Second((&mut wire).await) },
                ),
            )
            .await
            .unwrap()
            {
                Step::First(()) => {}
                Step::Second(result) => panic!("stream ended early: {result:?}"),
            }
            assert!(watch.current().1, "transport should be marked online");

            // Under 45 s of sleep, wake probe must keep the stream open and deliver later frames.
            clock.advance_wall_ms(20_000);
            probe.trigger();
            send.send(event("second")).await.unwrap();
            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(async { Step::First(recovery.recv().await) }, async {
                    Step::Second((&mut wire).await)
                }),
            )
            .await
            .unwrap()
            {
                Step::First(item) => {
                    assert!(matches!(
                        item.unwrap(),
                        Input::Workspace(1, WorkspaceEvent::MemoryChanged)
                    ));
                }
                Step::Second(result) => panic!("fresh stream closed on wake probe: {result:?}"),
            }

            // After 45 s of wall-clock sleep with frozen monotonic time, wake probe closes immediately.
            clock.advance_wall_ms(45_000);
            probe.trigger();
            let result = tokio::time::timeout(Duration::from_secs(2), wire)
                .await
                .expect("wake probe must close stale stream without waiting for check interval");
            assert_eq!(result.unwrap_err().to_string(), "event stream stale");
            assert!(
                !watch.current().1,
                "transport must be marked offline on stale close"
            );
        });
}

#[test]
fn native_stream_silence_expires_without_probe_while_heartbeats_keep_it_alive() {
    use futures_lite::StreamExt;
    enum Step<A, B> {
        First(A),
        Second(B),
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            let (out, recovery) = crate::bounded(8);
            let state = State::default();
            let (send, chunks) = crate::bounded(4);
            let (_probe, probes) = staleness::ProbeSource::local();
            let clock = FakeClock::new(15_000_000);
            let watchdog = Arc::new(staleness::Watchdog::with_clock(
                clock.clone(),
                staleness::STALE_THRESHOLD,
                Duration::from_millis(10),
            ));
            let mut wire = std::pin::pin!(native::read_frames_with(
                &backend,
                1,
                &out,
                &state,
                "stream-1",
                chunks.map(Ok),
                watchdog,
                probes,
            ));

            // Four 15 s SSE heartbeat comments (60 s total > 45 s threshold) keep the stream alive.
            let heartbeats = async {
                assert!(matches!(recovery.recv().await.unwrap(), Input::Opened(1)));
                for _ in 0..4 {
                    clock.advance_monotonic(Duration::from_secs(15));
                    clock.advance_wall_ms(15_000);
                    send.send(b": heartbeat\n\n".to_vec()).await.unwrap();
                    runtime::sleep(Duration::from_millis(15)).await;
                }
            };
            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(
                    async {
                        heartbeats.await;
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
                    panic!("active heartbeat stream expired early: {result:?}")
                }
            }

            // Once heartbeats stop for 45 s, periodic check expires the stream without any wake probe.
            clock.advance_monotonic(Duration::from_secs(45));
            clock.advance_wall_ms(45_000);
            let result = tokio::time::timeout(Duration::from_secs(2), wire)
                .await
                .expect("silent stream must expire at threshold without wake probe");
            assert_eq!(result.unwrap_err().to_string(), "event stream stale");
        });
}

#[test]
fn full_downstream_queue_past_45s_does_not_close_healthy_stream() {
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
            let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            let (out, recovery) = crate::bounded(1);
            let state = State::default();
            let (send, chunks) = crate::bounded(4);
            let clock = FakeClock::new(25_000_000);
            let (probe, probes) = staleness::ProbeSource::local();
            let watchdog = Arc::new(staleness::Watchdog::with_clock(
                clock.clone(),
                staleness::STALE_THRESHOLD,
                Duration::from_millis(10),
            ));
            let mut wire = std::pin::pin!(native::read_frames_with(
                &backend,
                1,
                &out,
                &state,
                "stream-backpressure",
                chunks.map(Ok),
                watchdog,
                probes,
            ));
            let event = format!("data: {}\n\n", json!({"type": "memory.changed"})).into_bytes();

            // Fill downstream queue `out` with Opened(1) and block route on sending `event`.
            send.send(event.clone()).await.unwrap();
            assert!(poll_once(&mut wire).await.is_none());
            assert!(out.is_full());

            // More than 45 s of local backpressure (with periodic ticks and wake probe) must not drop the stream.
            clock.advance_monotonic(Duration::from_secs(60));
            clock.advance_wall_ms(60_000);
            probe.trigger();
            runtime::sleep(Duration::from_millis(25)).await;
            assert!(
                poll_once(&mut wire).await.is_none(),
                "full downstream queue must pause staleness instead of closing a healthy stream"
            );

            // Draining `out` releases backpressure and restarts the silence deadline from zero.
            let drain = async {
                assert!(matches!(recovery.recv().await.unwrap(), Input::Opened(1)));
                assert!(matches!(
                    recovery.recv().await.unwrap(),
                    Input::Workspace(1, WorkspaceEvent::MemoryChanged)
                ));
            };
            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(
                    async {
                        drain.await;
                        Step::First(())
                    },
                    async { Step::Second((&mut wire).await) },
                ),
            )
            .await
            .unwrap()
            {
                Step::First(()) => {}
                Step::Second(result) => panic!("stream closed while draining queue: {result:?}"),
            }

            // Server stays responsive within the fresh 45 s window after backpressure clears.
            clock.advance_monotonic(Duration::from_secs(20));
            clock.advance_wall_ms(20_000);
            probe.trigger();
            send.send(event).await.unwrap();
            match tokio::time::timeout(
                Duration::from_secs(2),
                futures_lite::future::race(async { Step::First(recovery.recv().await) }, async {
                    Step::Second((&mut wire).await)
                }),
            )
            .await
            .unwrap()
            {
                Step::First(item) => {
                    assert!(matches!(
                        item.unwrap(),
                        Input::Workspace(1, WorkspaceEvent::MemoryChanged)
                    ));
                }
                Step::Second(result) => {
                    panic!("stream closed after backpressure cleared: {result:?}")
                }
            }

            // Now genuine server silence of 45 s without local backpressure closes the stream.
            clock.advance_monotonic(Duration::from_secs(45));
            clock.advance_wall_ms(45_000);
            probe.trigger();
            let result = tokio::time::timeout(Duration::from_secs(2), wire)
                .await
                .expect("stream must expire once genuinely silent after backpressure clears");
            assert_eq!(result.unwrap_err().to_string(), "event stream stale");
        });
}
