use super::super::{Input, ReadingLane, demand, reader::Reader, transport::next_input};
use super::{counter_waker, read_request_line, run};
use crate::{
    backend::Backend,
    bounded, stream,
    transport::{Command, Event},
};
use std::{
    future::Future,
    pin::pin,
    sync::{Arc, atomic::Ordering::SeqCst},
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

#[test]
fn next_input_wakes_on_demand_and_guards_all_spin_windows() {
    let (tx, rx) = bounded(4);
    let (demand_tx, observer) = demand::open();
    let (events, _snapshots) = bounded(1);
    let reading = ReadingLane {
        demand: observer,
        events,
        connection: Default::default(),
        on_session_deleted: None,
        revoked: Default::default(),
    };

    // Idle wait notifies the waker synchronously when demand changes.
    let (wakes, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(next_input(&rx, Some(&reading), 0, true, None));
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    assert_eq!(wakes.0.load(SeqCst), 0);
    let gen1 = demand_tx.publish(Some(demand::Target::Latest));
    assert!(wakes.0.load(SeqCst) >= 1, "demand change must notify waker");
    assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Ready(None)));

    // Dropping Demand while the reader is active wakes next_input once so Reader::demand can
    // release the window and deactivate, after which next_input stays Pending (no spin).
    let (ev_tx, _ev_rx) = bounded(1);
    let wire = stream::State::observing_preferences(ev_tx, Arc::new(|| {}));
    wire.upstream.store(true, SeqCst);
    let mut reader = Reader::new();
    reader.demand(Some(&reading));
    assert!(reader.active_reader && reader.dirty);
    assert!(reader.next_sync_at(true, &wire, Some(&reading)).is_some());

    let (wakes, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    let mut drop_wake = pin!(next_input(
        &rx,
        Some(&reading),
        gen1,
        reader.active_reader,
        None
    ));
    assert!(drop_wake.as_mut().poll(&mut cx).is_pending());
    assert_eq!(wakes.0.load(SeqCst), 0);
    drop(demand_tx);
    assert!(
        wakes.0.load(SeqCst) >= 1,
        "dropping Demand while active must wake next_input once"
    );
    assert!(matches!(
        drop_wake.as_mut().poll(&mut cx),
        Poll::Ready(None)
    ));
    assert!(reader.next_sync_at(true, &wire, Some(&reading)).is_none());
    reader.demand(Some(&reading));
    assert!(!reader.active_reader && !reader.dirty);

    let (wakes, waker) = counter_waker();
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(next_input(
        &rx,
        Some(&reading),
        gen1,
        reader.active_reader,
        None
    ));
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    assert_eq!(wakes.0.load(SeqCst), 0);
    tx.try_send(Input::Opened(1)).unwrap();
    assert!(wakes.0.load(SeqCst) >= 1, "rx send must notify waker");
    assert!(matches!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Some(Input::Opened(1)))
    ));

    // next_sync_at returns None once stream or placement is closed (no spin before Closed/Moved).
    let (ev_tx, _ev_rx) = bounded(1);
    let wire = stream::State::observing_preferences(ev_tx, Arc::new(|| {}));
    wire.upstream.store(true, SeqCst);
    let reader = Reader::new();
    assert!(reader.next_sync_at(true, &wire, None).is_some());
    wire.close_stream();
    assert!(reader.next_sync_at(true, &wire, None).is_none());

    let (ev_tx, _ev_rx) = bounded(1);
    let wire = stream::State::observing_preferences(ev_tx, Arc::new(|| {}));
    wire.upstream.store(true, SeqCst);
    assert!(reader.next_sync_at(true, &wire, None).is_some());
    wire.close_placement();
    assert!(reader.next_sync_at(true, &wire, None).is_none());
}

#[test]
fn dropping_demand_during_active_sync_stops_sync_without_spinning() {
    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();

            let (out, events) = bounded(16);
            let (commands, input) = bounded(4);
            let (demand_tx, observer) = demand::open();
            let (content, _snapshots) = bounded(8);

            let task = tokio::spawn(crate::transport::run_backend_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                ReadingLane {
                    demand: observer,
                    events: content,
                    connection: Default::default(),
                    on_session_deleted: None,
                    revoked: Default::default(),
                },
            ));

            let (socket, _) = listener.accept().await.unwrap();
            let mut sse = BufReader::new(socket);
            let req = read_request_line(&mut sse).await;
            assert!(req.contains("connectionId=hub-1"), "got {req}");
            sse.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            // Reader is active by default; accept the initial history request and stall it.
            let (socket, _) = listener.accept().await.unwrap();
            let mut stalled_history = BufReader::new(socket);
            let req = read_request_line(&mut stalled_history).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window"),
                "unexpected request: {req}"
            );

            // Drop Demand while the history read is in flight: must abort the request (EOF on
            // server socket) and stay idle (no retry spin).
            drop(demand_tx);
            let mut probe = [0u8; 1];
            let read =
                tokio::time::timeout(Duration::from_secs(2), stalled_history.read(&mut probe))
                    .await
                    .expect("stalled history socket must close when Demand drops")
                    .unwrap();
            assert_eq!(read, 0, "aborted history request should reach EOF");
            assert!(
                tokio::time::timeout(Duration::from_millis(50), listener.accept())
                    .await
                    .is_err(),
                "dropped Demand must not trigger repeated sync attempts"
            );

            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
            drop(stalled_history);
            drop(sse);
        })
        .await
        .expect("dropped demand test timed out");
    });
}

#[test]
fn recovery_transport_wakes_immediately_on_demand_and_retry_after_drop() {
    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();

            let (out, events) = bounded(16);
            let (commands, input) = bounded(4);
            let (demand_tx, observer) = demand::open();
            let (content, snapshots) = bounded(8);
            demand_tx.publish(None);

            let task = tokio::spawn(crate::transport::run_backend_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                ReadingLane {
                    demand: observer,
                    events: content,
                    connection: Default::default(),
                    on_session_deleted: None,
                    revoked: Default::default(),
                },
            ));

            // 1. Open SSE epoch 1 while reader demand is suspended.
            let (socket, _) = listener.accept().await.unwrap();
            let mut sse1 = BufReader::new(socket);
            let req = read_request_line(&mut sse1).await;
            assert!(req.contains("connectionId=hub-1"), "got {req}");
            sse1.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            // 2. Resume reader demand -> history fetch starts without waiting for a poll tick.
            demand_tx.publish(Some(demand::Target::Latest));
            let (socket, _) = listener.accept().await.unwrap();
            let mut history = BufReader::new(socket);
            let req = read_request_line(&mut history).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window"),
                "unexpected history request: {req}"
            );
            let body =
                r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[]}"#;
            history
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            let mut status = BufReader::new(socket);
            let req = read_request_line(&mut status).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session"),
                "unexpected status request: {req}"
            );
            let status_body = r#"{"id":"session","time":{}}"#;
            status
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{status_body}",
                        status_body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let (_, _, ev) = snapshots.recv().await.unwrap();
            assert!(matches!(ev, Event::ReaderSync { .. }));
            let (socket, _) = listener.accept().await.unwrap();
            let mut inbox = BufReader::new(socket);
            let req = read_request_line(&mut inbox).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session/inbox"),
                "unexpected inbox request: {req}"
            );
            let inbox_body = r#"{"data":[]}"#;
            inbox
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{inbox_body}",
                        inbox_body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            let (_, _, ev) = snapshots.recv().await.unwrap();
            assert!(matches!(
                ev,
                Event::Inbox {
                    authoritative: true,
                    ..
                }
            ));

            // 3. Drop SSE twice so automatic backoff is 1000 ms; Command::Retry must wake
            // reconnect well before that automatic backoff.
            drop(sse1);
            while !matches!(events.recv().await.unwrap(), Event::ConnectionLost) {}
            let (socket, _) = listener.accept().await.unwrap();
            drop(socket);
            while !matches!(events.recv().await.unwrap(), Event::Reconnecting) {}
            commands.send(Command::Retry).await.unwrap();
            let (socket, _) = tokio::time::timeout(Duration::from_millis(450), listener.accept())
                .await
                .expect("Command::Retry must bypass the 1000 ms automatic backoff")
                .unwrap();
            let mut sse3 = BufReader::new(socket);
            let req = read_request_line(&mut sse3).await;
            assert!(req.contains("connectionId=hub-3"), "got {req}");

            // 4. Close exits cleanly.
            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
            drop(sse3);
        })
        .await
        .expect("recovery transport wake test timed out");
    });
}
