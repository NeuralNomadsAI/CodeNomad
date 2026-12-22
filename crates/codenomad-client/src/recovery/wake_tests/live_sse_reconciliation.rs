use super::super::{ReadingLane, demand};
use super::run;
use crate::{
    backend::Backend,
    bounded,
    transport::{Command, Event},
};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

async fn read_request_with_body(
    stream: &mut BufReader<tokio::net::TcpStream>,
) -> Option<(String, String)> {
    let mut first = String::new();
    if stream.read_line(&mut first).await.unwrap() == 0 {
        return None;
    }
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_len = value.trim().parse().unwrap_or(0);
        }
    }
    let body = if content_len > 0 {
        let mut raw = vec![0u8; content_len];
        stream.read_exact(&mut raw).await.unwrap();
        String::from_utf8(raw).unwrap()
    } else {
        String::new()
    };
    Some((first, body))
}

async fn write_json(stream: &mut BufReader<tokio::net::TcpStream>, body: &str) {
    stream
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
}

async fn accept_window(
    listener: &tokio::net::TcpListener,
) -> (BufReader<tokio::net::TcpStream>, String, String) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(socket);
        let Some((req, body)) = read_request_with_body(&mut stream).await else {
            // A fenced read can drop its connection before sending the request.
            continue;
        };
        if req.starts_with("GET /workspaces/workspace/instance/api/session/session/inbox") {
            write_json(&mut stream, r#"{"data":[]}"#).await;
            continue;
        }
        return (stream, req, body);
    }
}

#[test]
fn latest_resumes_live_updates_while_the_reply_keeps_streaming() {
    async fn send_frame(stream: &mut BufReader<tokio::net::TcpStream>, frame: &serde_json::Value) {
        stream
            .get_mut()
            .write_all(format!("data: {frame}\n\n").as_bytes())
            .await
            .unwrap();
    }

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend = Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(32);
            let (commands, input) = bounded(4);
            let (request, observer) = demand::open();
            let (content, snapshots) = bounded(8);
            request.publish(None);
            let task = tokio::spawn(crate::transport::run_backend_reading(
                backend, out, input, Arc::new(|| {}), ReadingLane {
                    demand: observer, events: content, connection: Default::default(),
                    on_session_deleted: None, revoked: Default::default(),
                },
            ));

            let (socket, _) = listener.accept().await.unwrap();
            let mut sse = BufReader::new(socket);
            read_request_with_body(&mut sse).await.unwrap();
            sse.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await.unwrap();
            send_frame(&mut sse, &serde_json::json!({
                "type":"instance.eventStatus","instanceId":"workspace","status":"connected"
            })).await;
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            let generation = request.publish(Some(demand::Target::JumpLatest));
            let latest = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"tail","type":"assistant","content":[{"type":"text","text":"AB"}]}]}"#;
            {
                let (mut window, route, body) = accept_window(&listener).await;
                assert!(route.contains("session-history/window") && body.contains("\"kind\":\"latest\""));
                send_frame(&mut sse, &serde_json::json!({
                    "type":"instance.event","instanceId":"workspace","event":{
                        "id":"delta","type":"session.text.delta","data":{
                            "sessionID":"session","assistantMessageID":"tail","delta":"B"
                        }
                    }
                })).await;
                tokio::time::sleep(Duration::from_millis(75)).await;
                write_json(&mut window, latest).await;
                let (mut native, route, _) = accept_window(&listener).await;
                assert!(route.contains("/api/session/session/message?"), "got {route}");
                write_json(&mut native, r#"{"data":[{"id":"tail","type":"assistant","content":[{"type":"text","text":"AB"}]}]}"#).await;
                let (seen_generation, event) = loop {
                    let (generation, _, event) = snapshots.recv().await.unwrap();
                    if !matches!(event, Event::Inbox { .. }) {
                        break (generation, event);
                    }
                };
                let Event::ReaderNavigation { page, fence, preview: true, .. } = event else {
                    panic!("expected display-only tail, got {event:?}");
                };
                assert_eq!(seen_generation, generation);
                assert!(fence.is_current());
                assert_eq!(page.rows[0].body, "AB");
            }
            // "B" arrived during the window read, "C" arrives during the status read.
            let (mut status, route, _) = accept_window(&listener).await;
            assert!(route.starts_with("GET /workspaces/workspace/instance/api/session/session"), "got {route}");
            let delta = |id: &str, text: &str| serde_json::json!({
                "type":"instance.event","instanceId":"workspace","event":{
                    "id":id,"type":"session.text.delta","data":{
                        "sessionID":"session","assistantMessageID":"tail","delta":text
                    }
                }
            });
            send_frame(&mut sse, &delta("during-status", "C")).await;
            tokio::time::sleep(Duration::from_millis(75)).await;
            write_json(&mut status, r#"{"id":"session","time":{"busy":4,"idle":2}}"#).await;
            let page = loop {
                match snapshots.recv().await.unwrap().2 {
                    Event::Inbox { .. } => {}
                    Event::ReaderNavigation { page, fence, preview: false, .. } => {
                        assert!(fence.is_current());
                        break page;
                    }
                    other => panic!("expected the live tail to be admitted, got {other:?}"),
                }
            };
            assert_eq!(page.rows[0].body, "AB");
            assert!(page.running);
            // "B" is already in the window; "C" and later text arrive live, once, in order.
            send_frame(&mut sse, &delta("next", "D")).await;
            for expected in ["C", "D"] {
                let event = loop {
                    match snapshots.recv().await.unwrap().2 {
                        Event::Inbox { .. } => {}
                        event => break event,
                    }
                };
                assert!(
                    matches!(&event, Event::Text(id, crate::content::TextEvent::Delta { text, .. })
                        if id == "tail" && text == expected),
                    "expected {expected}, got {event:?}"
                );
            }
            drop(commands);
            task.abort();
        }).await.unwrap();
    });
}

#[test]
fn resuming_historical_around_admits_once_across_concurrent_permission_and_fences_revert() {
    use crate::transport::WorkspaceEvent;

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();

            let (out, events) = bounded(32);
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

            // 1. Open SSE while suspended.
            let (socket, _) = listener.accept().await.unwrap();
            let mut sse = BufReader::new(socket);
            let (req, _) = read_request_with_body(&mut sse).await.unwrap();
            assert!(req.contains("connectionId=hub-1"), "got {req}");
            sse.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            // 2. Resume on a historical anchor and hold the HTTP window response while a
            // permission.asked event and a redundant connected status replay arrive on SSE.
            demand_tx.publish(Some(demand::Target::Around("message-00413".into())));
            let (mut around_req, req, body) = accept_window(&listener).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window"),
                "unexpected request: {req}"
            );
            assert!(
                body.contains("\"kind\":\"around\"") && body.contains("\"message-00413\""),
                "expected around request for message-00413, got {body}"
            );

            let sse_burst = concat!(
                "data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"workspace\",\"status\":\"connected\"}\n\n",
                "data: {\"type\":\"instance.event\",\"instanceId\":\"workspace\",\"event\":{\"id\":\"evt_perm\",\"type\":\"permission.asked\",\"data\":{\"sessionID\":\"session\",\"permissionID\":\"permission-after-reopens\",\"action\":\"read\"}}}\n\n",
            );
            sse.get_mut().write_all(sse_burst.as_bytes()).await.unwrap();
            sse.get_mut().flush().await.unwrap();
            // Sleep past two 25 ms fence polling ticks to prove Fence::History keeps the read alive.
            tokio::time::sleep(Duration::from_millis(75)).await;

            let historical_page = r#"{"status":"window","latest":false,"older":{"kind":"before","messageID":"message-00413"},"newer":{"kind":"after","messageID":"message-00413"},"messages":[{"id":"message-00413","type":"user","text":"anchored row"}]}"#;
            write_json(&mut around_req, historical_page).await;

            let (mut status, req, _) = accept_window(&listener).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session"),
                "unexpected status request: {req}"
            );
            write_json(&mut status, r#"{"id":"session","time":{}}"#).await;

            let (_, _, ev) = snapshots.recv().await.unwrap();
            match ev {
                Event::ReaderSync { page, .. } => {
                    assert_eq!(page.rows.len(), 1);
                    assert_eq!(page.rows[0].id, "message-00413");
                    assert!(page.newer.is_some());
                }
                other => panic!("expected historical ReaderSync, got {other:?}"),
            }

            let mut saw_permission = false;
            let mut saw_upstream_ready = false;
            while !(saw_permission && saw_upstream_ready) {
                match events.recv().await.unwrap() {
                    Event::Workspace(WorkspaceEvent::SessionRequest { form: false, id })
                        if id == "permission-after-reopens" =>
                    {
                        saw_permission = true;
                    }
                    Event::UpstreamReady => saw_upstream_ready = true,
                    _ => {}
                }
            }

            // Drain any inbox sync for 300 ms (past the 200 ms retry delay) and verify no second
            // around window request is issued.
            let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
            while let Ok(Ok((socket, _))) = tokio::time::timeout_at(deadline, listener.accept()).await
            {
                let mut extra = BufReader::new(socket);
                let Some((req, body)) = read_request_with_body(&mut extra).await else {
                    continue;
                };
                if req.starts_with("GET /workspaces/workspace/instance/api/session/session/inbox") {
                    write_json(&mut extra, r#"{"data":[]}"#).await;
                } else {
                    panic!(
                        "unexpected duplicate history request after historical around resume: {req} {body}"
                    );
                }
            }

            // 3. An Around target landing on the live tail (newer: null) must still reject a
            // snapshot invalidated by a concurrent live delta and re-read cleanly.
            while snapshots.try_recv().is_ok() {}
            demand_tx.publish(None);
            demand_tx.publish(Some(demand::Target::Around("message-00599".into())));
            let (mut tail_req, req, body) = accept_window(&listener).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window")
                    && body.contains("\"kind\":\"around\"")
                    && body.contains("\"message-00599\""),
                "unexpected tail around request: {req} {body}"
            );
            let live_delta = "data: {\"type\":\"instance.event\",\"instanceId\":\"workspace\",\"event\":{\"id\":\"evt_live\",\"type\":\"session.step.started\",\"data\":{\"sessionID\":\"session\",\"assistantMessageID\":\"message-00600\"}}}\n\n";
            sse.get_mut().write_all(live_delta.as_bytes()).await.unwrap();
            sse.get_mut().flush().await.unwrap();
            // Let the SSE task receive the live event and bump wire.version before answering HTTP.
            tokio::time::sleep(Duration::from_millis(40)).await;
            let stale_tail = r#"{"status":"window","latest":true,"older":{"kind":"before","messageID":"message-00599"},"newer":null,"messages":[{"id":"message-00599","type":"user","text":"tail row"}]}"#;
            write_json(&mut tail_req, stale_tail).await;
            let (mut status, req, _) = accept_window(&listener).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session"),
                "unexpected status request: {req}"
            );
            write_json(&mut status, r#"{"id":"session","time":{}}"#).await;
            // Must NOT admit stale tail snapshot; retries around after the 200 ms quiet delay.
            let (mut retry_tail, req, body) = accept_window(&listener).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window")
                    && body.contains("\"kind\":\"around\"")
                    && body.contains("\"message-00599\""),
                "expected retry around request for invalidated live tail, got {req} {body}"
            );
            while let Ok((_, _, ev)) = snapshots.try_recv() {
                assert!(
                    !matches!(ev, Event::ReaderSync { .. }),
                    "stale live-tail snapshot must not have been admitted: {ev:?}"
                );
            }
            let fresh_tail = r#"{"status":"window","latest":true,"older":{"kind":"before","messageID":"message-00599"},"newer":null,"messages":[{"id":"message-00599","type":"user","text":"tail row"},{"id":"message-00600","type":"assistant","content":[{"type":"text","text":"live reply"}]}]}"#;
            write_json(&mut retry_tail, fresh_tail).await;
            let (mut status, req, _) = accept_window(&listener).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session"),
                "unexpected status request: {req}"
            );
            write_json(&mut status, r#"{"id":"session","time":{}}"#).await;
            loop {
                if let Event::ReaderSync { page, .. } = snapshots.recv().await.unwrap().2 {
                    assert_eq!(page.rows.len(), 2);
                    assert_eq!(page.rows[1].id, "message-00600");
                    break;
                }
            }

            // 4. A real history boundary (session.revert.committed) arriving during an in-flight
            // Target::Around read must still abort the read immediately and switch to Latest.
            demand_tx.publish(None);
            demand_tx.publish(Some(demand::Target::Around("message-00413".into())));
            let (mut fenced_around, req, body) = accept_window(&listener).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window")
                    && body.contains("\"kind\":\"around\""),
                "unexpected request: {req} {body}"
            );

            let revert = "data: {\"type\":\"instance.event\",\"instanceId\":\"workspace\",\"event\":{\"id\":\"evt_rev\",\"type\":\"session.revert.committed\",\"data\":{\"sessionID\":\"session\",\"to\":\"message-00400\"}}}\n\n";
            sse.get_mut().write_all(revert.as_bytes()).await.unwrap();
            sse.get_mut().flush().await.unwrap();

            let mut probe = [0u8; 1];
            let read = tokio::time::timeout(Duration::from_secs(2), fenced_around.read(&mut probe))
                .await
                .expect("revert boundary must abort in-flight historical around read")
                .unwrap();
            assert_eq!(read, 0, "aborted around request should reach EOF");
            while !matches!(events.recv().await.unwrap(), Event::HistoryInvalidated) {}

            // Next window read after revert must be Latest, not the stale Around target.
            let (latest_req, req, body) = accept_window(&listener).await;
            assert!(
                req.starts_with("POST /api/workspaces/workspace/session-history/window")
                    && body.contains("\"kind\":\"latest\""),
                "expected latest read after revert, got {req} {body}"
            );

            drop(demand_tx);
            drop(latest_req);
            drop(fenced_around);
            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
            drop(sse);
        })
        .await
        .expect("historical around resume test timed out");
    });
}

#[test]
fn hot_streaming_session_installs_window_without_abort_livelock_and_reconciles_on_finish() {
    use std::sync::atomic::AtomicUsize;

    async fn send_frame(stream: &mut BufReader<tokio::net::TcpStream>, frame: &serde_json::Value) {
        stream
            .get_mut()
            .write_all(format!("data: {frame}\n\n").as_bytes())
            .await
            .unwrap();
        stream.get_mut().flush().await.unwrap();
    }

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (commands, input) = bounded(4);
            let (demand_tx, observer) = demand::open();
            let (content, snapshots) = bounded(32);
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

            let (socket, _) = listener.accept().await.unwrap();
            let mut sse = BufReader::new(socket);
            read_request_with_body(&mut sse).await.unwrap();
            sse.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            send_frame(
                &mut sse,
                &serde_json::json!({
                    "type": "instance.eventStatus",
                    "instanceId": "workspace",
                    "status": "connected"
                }),
            )
            .await;
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            // Switch to a hot session (Target::Latest) while deltas arrive every 20 ms during a
            // 100 ms window read.
            let generation = demand_tx.publish(Some(demand::Target::Latest));
            let window_requests = Arc::new(AtomicUsize::new(0));
            let (mut window_sock, route, body) = accept_window(&listener).await;
            window_requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            assert!(
                route.contains("session-history/window") && body.contains("\"kind\":\"latest\""),
                "unexpected request: {route} {body}"
            );

            // Stream 4 deltas while the HTTP window read is in flight (~100 ms total).
            for (idx, chunk) in ["B", "C", "D", "E"].iter().enumerate() {
                send_frame(
                    &mut sse,
                    &serde_json::json!({
                        "type": "instance.event",
                        "instanceId": "workspace",
                        "event": {
                            "id": format!("evt_overlap_{idx}"),
                            "type": "session.text.delta",
                            "data": {
                                "sessionID": "session",
                                "assistantMessageID": "msg_live",
                                "delta": chunk
                            }
                        }
                    }),
                )
                .await;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }

            // Answer the SAME in-flight HTTP request (proving it was NOT cancelled by deltas)
            // and its accompanying session status read.
            write_json(
                &mut window_sock,
                r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"msg_user","type":"user","text":"hello"},{"id":"msg_live","type":"assistant","content":[{"type":"text","text":"ABCDE"}]}]}"#,
            )
            .await;
            let (mut status_sock, req, _) = accept_window(&listener).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session"),
                "unexpected status request: {req}"
            );
            write_json(&mut status_sock, r#"{"id":"session","time":{"busy":10}}"#).await;

            let (mut native, route, _) = accept_window(&listener).await;
            assert!(route.contains("/api/session/session/message?"), "got {route}");
            write_json(&mut native, r#"{"data":[{"id":"msg_live","type":"assistant","content":[{"type":"text","text":"ABCDE"}]}]}"#).await;
            // Reader must immediately install the full window via ReaderSync without looping.
            let sync_page = loop {
                let (seen_gen, _, ev) = snapshots.recv().await.unwrap();
                if matches!(ev, Event::Inbox { .. }) {
                    continue;
                }
                assert_eq!(seen_gen, generation);
                match ev {
                    Event::ReaderSync { page, .. } => break page,
                    other => panic!("expected immediate ReaderSync on hot session, got {other:?}"),
                }
            };
            assert_eq!(sync_page.rows.len(), 2);
            assert_eq!(sync_page.rows[1].body, "ABCDE");
            assert_eq!(window_requests.load(std::sync::atomic::Ordering::SeqCst), 1);

            // A post-install live delta must flow immediately without duplicating the overlap
            // deltas ("B".."E") that were already present in the SQLite snapshot.
            send_frame(
                &mut sse,
                &serde_json::json!({
                    "type": "instance.event",
                    "instanceId": "workspace",
                    "event": {
                        "id": "evt_after_1",
                        "type": "session.text.delta",
                        "data": {
                            "sessionID": "session",
                            "assistantMessageID": "msg_live",
                            "delta": "F"
                        }
                    }
                }),
            )
            .await;
            loop {
                let (_, _, ev) = snapshots.recv().await.unwrap();
                if matches!(ev, Event::Inbox { .. }) {
                    continue;
                }
                match ev {
                    Event::Text(id, crate::content::TextEvent::Delta { text, .. }) => {
                        assert_eq!(id, "msg_live");
                        assert_eq!(text, "F");
                        break;
                    }
                    other => panic!("expected live post-install delta 'F', got {other:?}"),
                }
            }

            // When execution finishes, a single quiescent reconcile runs and settles cleanly.
            send_frame(
                &mut sse,
                &serde_json::json!({
                    "type": "instance.event",
                    "instanceId": "workspace",
                    "event": {
                        "id": "evt_done",
                        "type": "session.execution.succeeded",
                        "data": { "sessionID": "session" }
                    }
                }),
            )
            .await;
            let (mut final_window, req, _) = accept_window(&listener).await;
            assert!(req.contains("session-history/window"));
            write_json(
                &mut final_window,
                r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"msg_user","type":"user","text":"hello"},{"id":"msg_live","type":"assistant","time":{"completed":20},"content":[{"type":"text","text":"ABCDEF"}]}]}"#,
            )
            .await;
            let (mut final_status, _, _) = accept_window(&listener).await;
            write_json(
                &mut final_status,
                r#"{"id":"session","time":{"busy":10,"idle":20}}"#,
            )
            .await;
            loop {
                let (_, _, ev) = snapshots.recv().await.unwrap();
                if let Event::ReaderSync { page, .. } = ev {
                    assert_eq!(page.rows[1].body, "ABCDEF");
                    assert!(!page.running);
                    break;
                }
            }

            drop(demand_tx);
            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
            drop(sse);
        })
        .await
        .expect("hot streaming session test timed out");
    });
}

#[test]
fn streaming_sync_with_empty_assistant_snapshot_preserves_overlap_deltas() {
    async fn send_frame(stream: &mut BufReader<tokio::net::TcpStream>, frame: &serde_json::Value) {
        stream
            .get_mut()
            .write_all(format!("data: {frame}\n\n").as_bytes())
            .await
            .unwrap();
        stream.get_mut().flush().await.unwrap();
    }

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (commands, input) = bounded(4);
            let (demand_tx, observer) = demand::open();
            let (content, snapshots) = bounded(32);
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

            let (socket, _) = listener.accept().await.unwrap();
            let mut sse = BufReader::new(socket);
            read_request_with_body(&mut sse).await.unwrap();
            sse.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            send_frame(
                &mut sse,
                &serde_json::json!({
                    "type": "instance.eventStatus",
                    "instanceId": "workspace",
                    "status": "connected"
                }),
            )
            .await;
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            let generation = demand_tx.publish(Some(demand::Target::Latest));
            let (mut window_sock, route, body) = accept_window(&listener).await;
            assert!(
                route.contains("session-history/window") && body.contains("\"kind\":\"latest\""),
                "unexpected request: {route} {body}"
            );

            // Queue overlap deltas while the HTTP window read is in flight (stamp < v <= live_version):
            // - msg_persisted already has persisted text "AB", so its overlap delta "B" must drop.
            // - msg_live has empty persisted text and no reasoning yet, so its overlap deltas must apply.
            for event in [
                serde_json::json!({
                    "id": "evt_persisted_overlap",
                    "type": "session.text.delta",
                    "data": {
                        "sessionID": "session",
                        "assistantMessageID": "msg_persisted",
                        "ordinal": 0,
                        "delta": "B"
                    }
                }),
                serde_json::json!({
                    "id": "evt_empty_chunk0",
                    "type": "session.text.delta",
                    "data": {
                        "sessionID": "session",
                        "assistantMessageID": "msg_live",
                        "ordinal": 0,
                        "delta": "Chunk0 "
                    }
                }),
                serde_json::json!({
                    "id": "evt_reasoning_start",
                    "type": "session.reasoning.started",
                    "created": 11,
                    "data": {
                        "sessionID": "session",
                        "assistantMessageID": "msg_live",
                        "ordinal": 0
                    }
                }),
                serde_json::json!({
                    "id": "evt_reasoning_chunk0",
                    "type": "session.reasoning.delta",
                    "data": {
                        "sessionID": "session",
                        "assistantMessageID": "msg_live",
                        "ordinal": 0,
                        "delta": "Reason0"
                    }
                }),
            ] {
                send_frame(
                    &mut sse,
                    &serde_json::json!({
                        "type": "instance.event",
                        "instanceId": "workspace",
                        "event": event
                    }),
                )
                .await;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;

            write_json(
                &mut window_sock,
                r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"msg_user","type":"user","text":"hello"},{"id":"msg_persisted","type":"assistant","content":[{"type":"text","text":"AB"}]},{"id":"msg_live","type":"assistant","content":[{"type":"text","text":""}]}]}"#,
            )
            .await;
            let (mut status_sock, req, _) = accept_window(&listener).await;
            assert!(
                req.starts_with("GET /workspaces/workspace/instance/api/session/session"),
                "unexpected status request: {req}"
            );
            write_json(&mut status_sock, r#"{"id":"session","time":{"busy":10}}"#).await;

            let (mut native, route, _) = accept_window(&listener).await;
            assert!(route.contains("/api/session/session/message?"), "got {route}");
            write_json(&mut native, r#"{"data":[]}"#).await;
            let sync_page = loop {
                let (seen_gen, _, ev) = snapshots.recv().await.unwrap();
                if matches!(ev, Event::Inbox { .. }) {
                    continue;
                }
                assert_eq!(seen_gen, generation);
                match ev {
                    Event::ReaderSync { page, .. } => break page,
                    other => panic!("expected ReaderSync, got {other:?}"),
                }
            };
            assert_eq!(sync_page.rows.len(), 3);
            assert_eq!(sync_page.rows[1].body, "AB");
            assert_eq!(sync_page.rows[2].body, "");

            // Chunk0 and Reason0 from the overlap window must render immediately, while
            // msg_persisted's overlapping "B" is suppressed.
            async fn next_non_inbox(snapshots: &crate::Receiver<(u64, u64, Event)>) -> Event {
                loop {
                    let (_, _, ev) = snapshots.recv().await.unwrap();
                    if !matches!(ev, Event::Inbox { .. }) {
                        return ev;
                    }
                }
            }
            match next_non_inbox(&snapshots).await {
                Event::Text(id, crate::content::TextEvent::Delta { ordinal, text }) => {
                    assert_eq!(id, "msg_live");
                    assert_eq!(ordinal, Some(0));
                    assert_eq!(text, "Chunk0 ");
                }
                other => panic!("expected preserved overlap text chunk 'Chunk0 ', got {other:?}"),
            }
            match next_non_inbox(&snapshots).await {
                Event::Reasoning(id, crate::content::ReasoningEvent::Start { ordinal, at }) => {
                    assert_eq!(id, "msg_live");
                    assert_eq!(ordinal, 0);
                    assert_eq!(at, 11);
                }
                other => panic!("expected reasoning start, got {other:?}"),
            }
            match next_non_inbox(&snapshots).await {
                Event::Reasoning(id, crate::content::ReasoningEvent::Delta { ordinal, text }) => {
                    assert_eq!(id, "msg_live");
                    assert_eq!(ordinal, 0);
                    assert_eq!(text, "Reason0");
                }
                other => panic!("expected preserved overlap reasoning 'Reason0', got {other:?}"),
            }

            // Post-overlap deltas continue flowing normally.
            send_frame(
                &mut sse,
                &serde_json::json!({
                    "type": "instance.event",
                    "instanceId": "workspace",
                    "event": {
                        "id": "evt_after_overlap",
                        "type": "session.text.delta",
                        "data": {
                            "sessionID": "session",
                            "assistantMessageID": "msg_live",
                            "ordinal": 0,
                            "delta": "Chunk1"
                        }
                    }
                }),
            )
            .await;
            match next_non_inbox(&snapshots).await {
                Event::Text(id, crate::content::TextEvent::Delta { ordinal, text }) => {
                    assert_eq!(id, "msg_live");
                    assert_eq!(ordinal, Some(0));
                    assert_eq!(text, "Chunk1");
                }
                other => panic!("expected post-overlap delta 'Chunk1', got {other:?}"),
            }

            drop(demand_tx);
            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
            drop(sse);
        })
        .await
        .expect("empty assistant overlap test timed out");
    });
}
