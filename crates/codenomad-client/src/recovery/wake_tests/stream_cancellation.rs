use super::super::{Input, authentication::close_for_authentication};
use super::{counter_waker, read_request_line, run};
use crate::{backend::Backend, bounded, stream};
use std::{
    future::Future,
    pin::pin,
    sync::{Arc, atomic::Ordering::SeqCst},
    task::Context,
    time::Duration,
};
use tokio::io::{AsyncWriteExt, BufReader};

#[test]
fn stream_cancel_and_stop_waiters_notify_waker_synchronously() {
    let state = stream::State::default();
    let (tx, rx) = bounded(1);
    let (wakes, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    let mut cancelled = pin!(state.wait_cancelled(&tx));
    assert!(cancelled.as_mut().poll(&mut cx).is_pending());
    assert_eq!(wakes.0.load(SeqCst), 0);
    state.cancel();
    assert!(wakes.0.load(SeqCst) >= 1, "cancel() must notify the waker");
    assert!(cancelled.as_mut().poll(&mut cx).is_ready());
    drop(rx);

    let state = stream::State::default();
    let (tx, rx) = bounded(1);
    let (wakes, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    let mut closed = pin!(state.wait_cancelled(&tx));
    assert!(closed.as_mut().poll(&mut cx).is_pending());
    assert_eq!(wakes.0.load(SeqCst), 0);
    drop(rx);
    assert!(
        wakes.0.load(SeqCst) >= 1,
        "dropping receiver must notify the waker"
    );
    assert!(closed.as_mut().poll(&mut cx).is_ready());

    let idle = stream::State::default();
    let (_, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    assert!(pin!(idle.wait_stopped()).poll(&mut cx).is_ready());

    let running = stream::State::default();
    running.running.store(true, SeqCst);
    let (events_tx, events_rx) = bounded(1);
    let (wakes, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    let mut auth_close = pin!(close_for_authentication(&running, &events_tx));
    assert!(auth_close.as_mut().poll(&mut cx).is_pending());
    assert!(running.is_cancelled());
    assert_eq!(wakes.0.load(SeqCst), 0);
    drop(events_rx);
    assert!(
        wakes.0.load(SeqCst) >= 1,
        "closing Event receiver must wake close_for_authentication"
    );
    assert!(auth_close.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn cancelling_during_stalled_attestation_stops_stream_immediately() {
    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());

            // 1. Explicit state.cancel() while /api/meta stalls.
            let backend = Backend::unauthenticated(&base).unwrap();
            backend.client.require_attestation();
            let (out, inbox) = bounded(4);
            let state = Arc::new(stream::State::default());
            stream::start(backend, 1, out, state.clone());
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let req = read_request_line(&mut reader).await;
            assert!(
                req.starts_with("GET /api/meta "),
                "unexpected request: {req}"
            );

            state.cancel();
            state.wait_stopped().await;
            assert!(!state.running.load(SeqCst));
            assert!(!state.alive.load(SeqCst));
            assert!(state.version.load(SeqCst) > 0);
            assert!(matches!(inbox.recv().await.unwrap(), Input::Closed(1)));
            drop(reader);

            // 2. Dropping the Input receiver while /api/meta stalls.
            let backend = Backend::unauthenticated(&base).unwrap();
            backend.client.require_attestation();
            let (out, inbox) = bounded(4);
            let state = Arc::new(stream::State::default());
            stream::start(backend, 2, out, state.clone());
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let req = read_request_line(&mut reader).await;
            assert!(
                req.starts_with("GET /api/meta "),
                "unexpected request: {req}"
            );

            drop(inbox);
            state.wait_stopped().await;
            assert!(!state.running.load(SeqCst));
            assert!(!state.alive.load(SeqCst));
            assert!(state.version.load(SeqCst) > 0);
        })
        .await
        .expect("attestation cancellation timed out");
    });
}

#[test]
fn close_for_authentication_cancels_live_stream_without_polling() {
    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let backend =
                Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
            let (in_tx, in_rx) = bounded(4);
            let (ev_tx, _ev_rx) = bounded(4);
            let wire = Arc::new(stream::State::default());
            stream::start(backend, 3, in_tx, wire.clone());

            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let req = read_request_line(&mut reader).await;
            assert!(req.starts_with("GET /api/events?"));
            reader
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            assert!(matches!(in_rx.recv().await.unwrap(), Input::Opened(3)));
            assert!(wire.running.load(SeqCst));

            close_for_authentication(&wire, &ev_tx).await;
            assert!(!wire.running.load(SeqCst));
            assert!(!wire.alive.load(SeqCst));
            assert!(wire.version.load(SeqCst) > 0);
            assert!(matches!(in_rx.recv().await.unwrap(), Input::Closed(3)));
        })
        .await
        .expect("authentication close timed out");
    });
}
