use super::{
    ReadingLane, demand,
    reader::{
        EXECUTION_SETTLEMENT_ATTEMPTS, Lane, REPAIR_COOLDOWN, Reader, SETTLEMENT_BACKOFF_MS,
        settlement_delay,
    },
    run_with_reading,
};
use crate::{
    backend::Backend,
    bounded, history,
    runtime::Instant,
    stream,
    transport::{Command, Event},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

mod regressions;
mod unread_window;

fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test);
}

fn sse_frame(kind: &str, data: Value) -> Vec<u8> {
    format!(
        "data: {}\n\n",
        json!({
            "instanceId": "workspace",
            "type": "instance.event",
            "event": { "type": kind, "data": data }
        })
    )
    .into_bytes()
}

fn status_frame(status: &str) -> Vec<u8> {
    format!(
        "data: {}\n\n",
        json!({
            "instanceId": "workspace",
            "type": "instance.eventStatus",
            "status": status
        })
    )
    .into_bytes()
}

async fn read_http_request(socket: &mut TcpStream) -> (String, Value) {
    let mut reader = BufReader::new(socket);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
        return (String::new(), Value::Null);
    }
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        let _ = reader.read_exact(&mut body).await;
    }
    let json_body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (request_line, json_body)
}

async fn write_http_response(socket: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
}

fn window_body(messages: Value, running: bool) -> String {
    json!({
        "status": "window",
        "latest": true,
        "running": running,
        "older": null,
        "newer": null,
        "messages": messages,
    })
    .to_string()
}

#[test]
fn settlement_backoff_spans_several_seconds_and_settles_late_running_tool_and_synthetic() {
    assert_eq!(SETTLEMENT_BACKOFF_MS, [100, 200, 400, 800, 1600, 2500]);
    let total_ms: u64 = SETTLEMENT_BACKOFF_MS.iter().sum();
    assert!(total_ms >= 5_000, "backoff must span several seconds");
    assert_eq!(settlement_delay(0), None);
    for (idx, &ms) in SETTLEMENT_BACKOFF_MS.iter().enumerate() {
        assert_eq!(
            settlement_delay((idx + 1) as u8),
            Some(Duration::from_millis(ms))
        );
    }
    assert_eq!(
        settlement_delay((SETTLEMENT_BACKOFF_MS.len() + 1) as u8),
        None
    );

    run(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let window_calls = Arc::new(AtomicUsize::new(0));
        let window_calls_srv = window_calls.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let window_calls_srv = window_calls_srv.clone();
                tokio::spawn(async move {
                    let (req, _) = read_http_request(&mut socket).await;
                    if req.contains("/session-history/window") {
                        let call = window_calls_srv.fetch_add(1, SeqCst) + 1;
                        // Calls 1..=4 stay running with an unsettled tool and missing synthetic;
                        // call 5 settles (beyond the old 3-retry cap).
                        let body = if call < 5 {
                            window_body(
                                json!([
                                    {"id": "u1", "type": "user", "text": "go"},
                                    {
                                        "id": "a1",
                                        "type": "assistant",
                                        "time": {"created": 1},
                                        "content": [
                                            {"type": "tool", "id": "call_1", "name": "bash", "state": {"status": "running"}}
                                        ]
                                    }
                                ]),
                                true,
                            )
                        } else {
                            window_body(
                                json!([
                                    {"id": "u1", "type": "user", "text": "go"},
                                    {
                                        "id": "a1",
                                        "type": "assistant",
                                        "time": {"created": 1, "completed": 2},
                                        "content": [
                                            {"type": "tool", "id": "call_1", "name": "bash", "state": {"status": "completed", "output": "ok"}}
                                        ]
                                    },
                                    {
                                        "id": "msg_syn1",
                                        "type": "synthetic",
                                        "text": "subagent done"
                                    }
                                ]),
                                false,
                            )
                        };
                        write_http_response(&mut socket, 200, &body).await;
                    } else if req.contains("/api/session/active") {
                        let call = window_calls_srv.load(SeqCst);
                        let body = if call < 5 {
                            json!({"data": [{"id": "session"}]}).to_string()
                        } else {
                            json!({"data": []}).to_string()
                        };
                        write_http_response(&mut socket, 200, &body).await;
                    } else {
                        write_http_response(&mut socket, 200, "{}").await;
                    }
                });
            }
        });

        let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
        backend.workspace = "workspace".into();
        backend.session = "session".into();
        let (_in_tx, rx) = bounded(4);
        let (out, events) = bounded(32);
        let wire = Arc::new(stream::State::default());
        wire.alive.store(true, SeqCst);
        wire.upstream.store(true, SeqCst);
        let wake: crate::Wake = Arc::new(|| {});

        let mut reader = Reader::new();
        reader.initial = false;
        reader.dirty = true;
        reader.quiet = Instant::now();
        reader.execution_settlement = EXECUTION_SETTLEMENT_ATTEMPTS;
        reader.owed_tools.insert(("a1".into(), "call_1".into()), 0);
        reader.owed_synthetics.insert("msg_syn1".into(), (0, 0));
        let mut connection_lost = false;

        let lane = Lane {
            backend: &backend,
            reading: None,
            rx: &rx,
            wire: &wire,
            out: &out,
            wake: &wake,
        };

        let (sync_tx, sync_rx) = bounded(4);
        let run_sync = async |reader: &mut Reader, connection_lost: &mut bool| {
            reader
                .sync(&lane, 1, true, connection_lost, &sync_tx)
                .await
                .unwrap();
            if reader.has_sync_flight() {
                let reply = sync_rx.recv().await.unwrap();
                reader
                    .finish_sync_read(&lane, 1, connection_lost, reply)
                    .await
                    .unwrap();
            }
        };

        for expected_ms in [100u64, 200, 400, 800] {
            let before = Instant::now();
            run_sync(&mut reader, &mut connection_lost).await;
            assert!(
                reader.dirty,
                "reader must remain dirty while unsettled at {expected_ms}ms step"
            );
            let scheduled = reader.quiet.saturating_duration_since(before);
            assert!(
                scheduled >= Duration::from_millis(expected_ms.saturating_sub(25))
                    && scheduled <= Duration::from_millis(expected_ms + 250),
                "expected ~{expected_ms}ms backoff, got {scheduled:?}"
            );
            assert!(reader.execution_settlement > 0);
            assert!(!reader.owed_tools.is_empty());
            assert!(!reader.owed_synthetics.is_empty());
            // Advance immediately without sleeping for deterministic execution.
            reader.quiet = Instant::now();
            while events.try_recv().is_ok() {}
        }

        // Attempt 5 settles execution, tool, and synthetic cleanly.
        run_sync(&mut reader, &mut connection_lost).await;
        assert!(!reader.dirty);
        assert_eq!(reader.execution_settlement, 0);
        assert!(reader.owed_tools.is_empty());
        assert!(reader.owed_synthetics.is_empty());
        assert!(reader.known.contains("msg_syn1"));

        // Fast-path: when already settled on attempt 1, zero retries are scheduled.
        reader.dirty = true;
        reader.quiet = Instant::now();
        reader.execution_settlement = EXECUTION_SETTLEMENT_ATTEMPTS;
        reader.owed_tools.insert(("a1".into(), "call_1".into()), 0);
        reader.owed_synthetics.insert("msg_syn1".into(), (0, 0));
        run_sync(&mut reader, &mut connection_lost).await;
        assert!(!reader.dirty);
        assert_eq!(reader.execution_settlement, 0);
        assert!(reader.owed_tools.is_empty());
        assert!(reader.owed_synthetics.is_empty());

        server.abort();
        let _ = server.await;
    });
}

#[test]
fn mid_turn_repair_uses_cooldown_instead_of_three_cap_and_single_row_resync_marks_dirty() {
    let mut reader = Reader::new();
    reader.dirty = false;

    let t0 = Instant::now();
    // 1st repair schedules immediately (100ms).
    assert!(reader.schedule_repair_at(t0, false));
    assert!(reader.dirty);
    assert_eq!(reader.quiet, t0 + Duration::from_millis(100));
    // Duplicate while dirty coalesces without moving quiet.
    assert!(!reader.schedule_repair_at(t0 + Duration::from_millis(20), false));
    assert_eq!(reader.quiet, t0 + Duration::from_millis(100));

    // Simulate sync completion, then 4 more repairs during the same long turn (> old cap of 3).
    let mut now = t0 + Duration::from_millis(150);
    for _ in 0..4 {
        reader.dirty = false;
        let prev_target = reader.last_repair_at.unwrap();
        assert!(reader.schedule_repair_at(now, false));
        assert!(reader.dirty);
        let expected = (prev_target + REPAIR_COOLDOWN).max(now + Duration::from_millis(100));
        assert_eq!(reader.quiet, expected);
        now = expected + Duration::from_millis(50);
    }

    // After cooldown expires naturally, repair schedules after 100ms again.
    reader.dirty = false;
    let later = reader.last_repair_at.unwrap() + REPAIR_COOLDOWN + Duration::from_millis(500);
    assert!(reader.schedule_repair_at(later, false));
    assert_eq!(reader.quiet, later + Duration::from_millis(100));

    // Resetting cooldown (idle/prompt/reconnect) restores immediate 100ms scheduling.
    reader.dirty = false;
    reader.last_repair_at = None;
    let reset_at = later + Duration::from_millis(120);
    assert!(reader.schedule_repair_at(reset_at, false));
    assert_eq!(reader.quiet, reset_at + Duration::from_millis(100));

    // request_latest_resync with resident.len() <= 1 must still mark dirty without trimming `first`.
    let row = Arc::new(
        history::decode_message(&json!({"id": "m1", "type": "assistant", "content": []})).unwrap(),
    );
    reader.replace_resident(vec![row.clone()]);
    reader.dirty = false;
    reader.last_repair_at = None;
    reader.request_latest_resync();
    assert!(
        reader.dirty,
        "single-row resident must still schedule dirty reconciliation"
    );

    // With resident.len() > 1, request_latest_resync schedules dirty and trims older rows.
    let row2 = Arc::new(
        history::decode_message(&json!({"id": "m2", "type": "assistant", "content": []})).unwrap(),
    );
    reader.replace_resident(vec![row, row2]);
    reader.dirty = false;
    reader.streaming_reconcile = true;
    reader.last_repair_at = None;
    reader.request_latest_resync();
    assert!(reader.dirty);
    assert!(!reader.streaming_reconcile);
}

#[test]
fn compaction_and_step_failed_events_reconcile_and_unpark_reader() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (sse_tx, sse_rx) = bounded(2);
            let mode = Arc::new(Mutex::new("initial".to_owned()));
            let mode_srv = mode.clone();

            let server = tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let sse_tx = sse_tx.clone();
                    let mode_srv = mode_srv.clone();
                    tokio::spawn(async move {
                        let (req, _) = read_http_request(&mut socket).await;
                        if req.contains("/api/events") {
                            let _ = socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await;
                            let _ = sse_tx.send(socket).await;
                        } else if req.contains("/session-history/window") {
                            let current = mode_srv.lock().unwrap().clone();
                            match current.as_str() {
                                "fail_permanent" => {
                                    write_http_response(
                                        &mut socket,
                                        200,
                                        r#"{"status":"window","latest":true,"messages":"bad"}"#,
                                    )
                                    .await;
                                }
                                "compacted" => {
                                    let body = window_body(
                                        json!([
                                            {"id": "u1", "type": "user", "text": "hello"},
                                            {"id": "cmp1", "type": "compaction", "summary": "compacted summary"}
                                        ]),
                                        false,
                                    );
                                    write_http_response(&mut socket, 200, &body).await;
                                }
                                "step_failed_recovered" => {
                                    let body = window_body(
                                        json!([
                                            {"id": "u1", "type": "user", "text": "hello"},
                                            {"id": "a_err", "type": "assistant", "time": {"created": 2, "completed": 3}, "content": [{"type": "text", "text": "after step failed"}]}
                                        ]),
                                        false,
                                    );
                                    write_http_response(&mut socket, 200, &body).await;
                                }
                                _ => {
                                    let body = window_body(
                                        json!([{"id": "u1", "type": "user", "text": "hello"}]),
                                        false,
                                    );
                                    write_http_response(&mut socket, 200, &body).await;
                                }
                            }
                        } else if req.contains("/api/session/active") {
                            write_http_response(&mut socket, 200, r#"{"data":[]}"#).await;
                        } else {
                            write_http_response(&mut socket, 200, "{}").await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, _events) = bounded(32);
            let (cmd_tx, cmd_rx) = bounded(8);
            let (demand_tx, demand_rx) = demand::open();
            let generation = demand_tx.publish(Some(demand::Target::Latest));
            let (reader_tx, reader_rx) = bounded(32);
            let reading = ReadingLane {
                demand: demand_rx,
                events: reader_tx,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: Default::default(),
            };
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(run_with_reading(
                backend,
                out,
                cmd_rx,
                wake,
                Some(reading),
            ));

            let mut sse = sse_rx.recv().await.unwrap();
            // 1. Wait for initial ReaderSync.
            loop {
                let (seen_gen, _, event) = reader_rx.recv().await.unwrap();
                if seen_gen == generation && matches!(event, Event::ReaderSync { .. }) {
                    break;
                }
            }

            // 2. session.compaction.ended reconciles and delivers the compaction row.
            *mode.lock().unwrap() = "compacted".into();
            sse.write_all(&sse_frame(
                "session.compaction.ended",
                json!({"sessionID": "session"}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();
            loop {
                let (_, _, event) = reader_rx.recv().await.unwrap();
                if let Event::ReaderSync { page, .. } = event
                    && page.rows.iter().any(|r| r.id == "cmp1")
                {
                    break;
                }
            }

            // 3. Park the reader via a non-transient read error triggered by compaction.started.
            *mode.lock().unwrap() = "fail_permanent".into();
            sse.write_all(&sse_frame(
                "session.compaction.started",
                json!({"sessionID": "session"}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();
            loop {
                let (_, _, event) = reader_rx.recv().await.unwrap();
                if matches!(event, Event::Failed(_)) {
                    break;
                }
            }

            // 4. Terminal session.step.failed must unpark the reader and reconcile the tail.
            *mode.lock().unwrap() = "step_failed_recovered".into();
            sse.write_all(&sse_frame(
                "session.step.failed",
                json!({"sessionID": "session", "assistantMessageID": "a_err"}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();
            loop {
                let (_, _, event) = reader_rx.recv().await.unwrap();
                if let Event::ReaderSync { page, .. } = event
                    && page.rows.iter().any(|r| r.id == "a_err")
                {
                    break;
                }
            }

            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("compaction and step.failed reconciliation test must complete");
    });
}

#[test]
fn upstream_available_triggers_immediate_sync_resets_cooldown_and_retries_transient_503() {
    let mut reader = Reader::new();
    reader.parked = true;
    reader.read_retries = 3;
    reader.last_repair_at = Some(Instant::now());
    reader.dirty = false;
    let before = Instant::now();
    reader.stream_opened(true);
    assert!(reader.dirty);
    assert!(!reader.parked);
    assert_eq!(reader.read_retries, 0);
    assert!(reader.last_repair_at.is_none());
    assert!(reader.quiet <= Instant::now() && reader.quiet >= before);

    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let (sse_tx, sse_rx) = bounded(2);
            let reconnect_503s = Arc::new(AtomicUsize::new(0));
            let reconnect_503s_srv = reconnect_503s.clone();
            let after_reconnect = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let after_reconnect_srv = after_reconnect.clone();

            let server = tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let sse_tx = sse_tx.clone();
                    let reconnect_503s_srv = reconnect_503s_srv.clone();
                    let after_reconnect_srv = after_reconnect_srv.clone();
                    tokio::spawn(async move {
                        let (req, _) = read_http_request(&mut socket).await;
                        if req.contains("/api/events") {
                            let _ = socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await;
                            let _ = sse_tx.send(socket).await;
                        } else if req.contains("/session-history/window") {
                            if after_reconnect_srv.load(SeqCst) {
                                let attempt = reconnect_503s_srv.fetch_add(1, SeqCst);
                                if attempt < 2 {
                                    write_http_response(&mut socket, 503, r#"{"error":"starting"}"#)
                                        .await;
                                } else {
                                    let body = window_body(
                                        json!([
                                            {"id": "u1", "type": "user", "text": "before"},
                                            {"id": "a_reconn", "type": "assistant", "time": {"created": 2, "completed": 3}, "content": [{"type": "text", "text": "after-restart"}]}
                                        ]),
                                        false,
                                    );
                                    write_http_response(&mut socket, 200, &body).await;
                                }
                            } else {
                                let body = window_body(
                                    json!([{"id": "u1", "type": "user", "text": "before"}]),
                                    false,
                                );
                                write_http_response(&mut socket, 200, &body).await;
                            }
                        } else if req.contains("/api/session/active") {
                            write_http_response(&mut socket, 200, r#"{"data":[]}"#).await;
                        } else {
                            write_http_response(&mut socket, 200, "{}").await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(32);
            let (cmd_tx, cmd_rx) = bounded(8);
            let (demand_tx, demand_rx) = demand::open();
            let _gen = demand_tx.publish(Some(demand::Target::Latest));
            let (reader_tx, reader_rx) = bounded(32);
            let reading = ReadingLane {
                demand: demand_rx,
                events: reader_tx,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: Default::default(),
            };
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(run_with_reading(
                backend,
                out,
                cmd_rx,
                wake,
                Some(reading),
            ));

            let mut sse = sse_rx.recv().await.unwrap();
            loop {
                let (_, _, event) = reader_rx.recv().await.unwrap();
                if matches!(event, Event::ReaderSync { .. }) {
                    break;
                }
            }

            // Simulate upstream disconnect, then reconnect with two transient 503s before 200 OK.
            sse.write_all(&status_frame("disconnected")).await.unwrap();
            sse.flush().await.unwrap();
            loop {
                if matches!(events.recv().await.unwrap(), Event::ConnectionLost) {
                    break;
                }
            }

            after_reconnect.store(true, SeqCst);
            sse.write_all(&status_frame("connected")).await.unwrap();
            sse.flush().await.unwrap();

            loop {
                let (_, _, event) = reader_rx.recv().await.unwrap();
                match event {
                    Event::Failed(_) => {
                        panic!("transient 503 after reconnect must retry without parking")
                    }
                    Event::ReaderSync { page, .. }
                        if page.rows.iter().any(|r| r.id == "a_reconn") =>
                    {
                        break;
                    }
                    _ => continue,
                }
            }
            assert!(
                reconnect_503s.load(SeqCst) >= 3,
                "expected 2 transient 503 retries followed by 200 OK"
            );

            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("reconnect 503 retry test must complete");
    });
}
