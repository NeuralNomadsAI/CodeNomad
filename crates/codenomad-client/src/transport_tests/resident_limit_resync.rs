use super::run;
use crate::bounded;
use serde_json::json;

#[test]
fn live_text_and_reasoning_crossing_resident_limit_resync_without_killing_transport() {
    use crate::{
        backend::Backend,
        content::{Part, ReasoningEvent, TextEvent, TextFit, TextProvenance},
        transport::{Command, Event},
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let sse_connections = Arc::new(AtomicUsize::new(0));
            let latest_reads = Arc::new(AtomicUsize::new(0));
            let settled = Arc::new(AtomicBool::new(false));
            let sse_count = sse_connections.clone();
            let latest_count = latest_reads.clone();
            let settled_flag = settled.clone();
            // 4 completed rows × ~2.09 MiB resident bytes each (~8.36 MiB, ~24 KiB shy of 8 MiB MAX_BYTES).
            let filler = Arc::new("x".repeat(1_045_000));
            let filler_srv = filler.clone();
            let (sse_tx, sse_rx) = bounded(2);
            let server = tokio::spawn(async move {
                while let Ok((accepted, _)) = listener.accept().await {
                    let sse_count = sse_count.clone();
                    let latest_count = latest_count.clone();
                    let settled_flag = settled_flag.clone();
                    let sse_tx = sse_tx.clone();
                    let filler_srv = filler_srv.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(accepted);
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0
                                || line == "\r\n"
                            {
                                break;
                            }
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut req_body = vec![0u8; content_length];
                        if content_length > 0 {
                            let _ = reader.read_exact(&mut req_body).await;
                        }
                        let req_json: serde_json::Value =
                            serde_json::from_slice(&req_body).unwrap_or_default();
                        let mut socket = reader.into_inner();
                        if request_line.contains("/api/events") {
                            sse_count.fetch_add(1, Ordering::SeqCst);
                            if socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await
                                .is_ok()
                            {
                                let _ = sse_tx.send(socket).await;
                            }
                        } else if request_line.contains("/session-history/window") {
                            // Only shed filler rows when the client asks for `latest` (proving
                            // `reader.first` was cleared rather than re-requesting `pad_1`).
                            let is_latest = req_json["target"]["kind"] == "latest";
                            let n = if is_latest {
                                latest_count.fetch_add(1, Ordering::SeqCst)
                            } else {
                                0
                            };
                            let body = if settled_flag.load(Ordering::SeqCst) {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": false,
                                    "older": {"kind": "before", "messageID": "reply_live"},
                                    "newer": null,
                                    "messages": [
                                        {"id": "reply_live", "type": "assistant", "time": {"created": 9, "completed": 10}, "content": [{"type": "text", "text": "authoritative full reply"}]}
                                    ]
                                })
                                .to_string()
                            } else if !is_latest || n == 0 {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": [
                                        {"id": "pad_1", "type": "assistant", "time": {"created": 1, "completed": 2}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "pad_2", "type": "assistant", "time": {"created": 3, "completed": 4}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "pad_3", "type": "assistant", "time": {"created": 5, "completed": 6}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "pad_4", "type": "assistant", "time": {"created": 7, "completed": 8}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "reply_live", "type": "assistant", "time": {"created": 9}, "content": []}
                                    ]
                                })
                                .to_string()
                            } else {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": {"kind": "before", "messageID": "reply_live"},
                                    "newer": null,
                                    "messages": [
                                        {"id": "reply_live", "type": "assistant", "time": {"created": 9}, "content": [{"type": "text", "text": "trimmed resync"}]}
                                    ]
                                })
                                .to_string()
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        } else {
                            let body = json!({}).to_string();
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (cmd_tx, cmd_rx) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(async move {
                crate::recovery::run_with_reading(backend, out, cmd_rx, wake, None).await
            });

            let mut sse = sse_rx.recv().await.unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::Sync(page) if page.rows.len() == 5 => break,
                    Event::ConnectionLost | Event::Failed(_) => {
                        panic!("initial load must not fail or disconnect")
                    }
                    _ => continue,
                }
            }

            let sse_frame = |kind: &str, data: serde_json::Value| -> Vec<u8> {
                format!(
                    "data: {}\n\n",
                    json!({
                        "instanceId": "workspace",
                        "type": "instance.event",
                        "event": { "type": kind, "data": data }
                    })
                )
                .into_bytes()
            };

            // Send an initial prefix, an overflowing 32 KiB delta that crosses MAX_BYTES, and then
            // a smaller delta: the smaller delta must be dropped (never emitted across the gap),
            // and the transport must clear `reader.first` to resync a trimmed `latest` window.
            let overflow = "y".repeat(32 * 1024);
            for frame in [
                sse_frame(
                    "session.text.started",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0, "delta": "ok-prefix"}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0, "delta": overflow}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0, "delta": "SMALL_AFTER_GAP"}),
                ),
            ] {
                sse.write_all(&frame).await.unwrap();
            }
            sse.flush().await.unwrap();

            let synced = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed(_) => {
                        panic!(
                            "text delta crossing MAX_BYTES must resync instead of killing transport"
                        )
                    }
                    Event::Text(_, TextEvent::Delta { text, .. })
                        if text == "SMALL_AFTER_GAP" =>
                    {
                        panic!("smaller delta after rolled-back gap must be dropped, not emitted")
                    }
                    Event::Sync(page) if page.rows.len() == 1 && page.rows[0].id == "reply_live" => {
                        break page.rows;
                    }
                    _ => continue,
                }
            };
            assert_eq!(synced[0].body, "trimmed resync");
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);

            // End the turn and verify owed settlement replaces the fragment with authoritative text.
            settled.store(true, Ordering::SeqCst);
            sse.write_all(&sse_frame(
                "session.execution.succeeded",
                json!({"sessionID": "session", "created": 10}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();

            let settled_rows = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed(_) => {
                        panic!("settlement must not disconnect transport")
                    }
                    Event::Sync(page) if !page.running => break page.rows,
                    _ => continue,
                }
            };
            assert_eq!(settled_rows[0].body, "authoritative full reply");
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);

            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("resident limit resync test must complete");
    });

    // Direct unit checks for gapped rollback invariants on Text Start/Delta/End and Reasoning Start/Delta/End.
    let near_limit = || -> Vec<crate::history::Row> {
        let big = "r".repeat(1_045_000);
        let mut rows: Vec<crate::history::Row> = (0..4)
            .map(|i| {
                Arc::new(
                    crate::history::decode_message(&json!({
                        "id": format!("pad_{i}"),
                        "type": "assistant",
                        "time": {"created": i, "completed": i + 1},
                        "content": [{"type": "text", "text": big.as_str()}]
                    }))
                    .unwrap(),
                )
            })
            .collect();
        rows.push(Arc::new(
            crate::history::decode_message(&json!({
                "id": "live",
                "type": "assistant",
                "time": {"created": 10},
                "content": []
            }))
            .unwrap(),
        ));
        rows
    };

    // 1. Text Delta rollback marks fragment bounded so a later smaller delta drops, and End rollback stays bounded.
    let mut rows = near_limit();
    let last = rows.len() - 1;
    assert_eq!(
        crate::content::apply_text_checked(&mut rows, last, &TextEvent::Start { ordinal: Some(0) })
            .unwrap(),
        (TextFit::Applied, true)
    );
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: Some(0),
                text: "pre-".into(),
            },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    let (_, ok) = crate::content::apply_text_checked(
        &mut rows,
        last,
        &TextEvent::Delta {
            ordinal: Some(0),
            text: "y".repeat(32 * 1024),
        },
    )
    .unwrap();
    assert!(!ok, "overflowing text delta must roll back");
    assert_eq!(rows[last].body, "pre-");
    assert!(matches!(
        &rows[last].parts[0],
        Part::Text(t) if t.bounded && t.provenance == TextProvenance::Partial
    ));
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: Some(0),
                text: "tiny".into(),
            },
        )
        .unwrap(),
        (TextFit::Drop, true),
        "smaller delta after rollback must be dropped, never appended across the gap"
    );
    let (_, end_ok) = crate::content::apply_text_checked(
        &mut rows,
        last,
        &TextEvent::End {
            ordinal: Some(0),
            text: "z".repeat(32 * 1024),
        },
    )
    .unwrap();
    assert!(
        !end_ok,
        "overflowing text End must roll back and stay bounded"
    );
    assert_eq!(rows[last].body, "pre-");
    assert!(crate::history::check(&rows).is_ok());

    // 2. Text Start{ordinal:None} rollback marks preceding fragment bounded so ordinal-None deltas drop.
    let mut rows = near_limit();
    let last = rows.len() - 1;
    assert_eq!(
        crate::content::apply_text_checked(&mut rows, last, &TextEvent::Start { ordinal: None })
            .unwrap(),
        (TextFit::Applied, true)
    );
    let current_bytes: usize = rows
        .iter()
        .map(|r| crate::history::row_resident_bytes(r))
        .sum();
    let slack = crate::history::MAX_BYTES.saturating_sub(current_bytes);
    let fill = (slack.saturating_sub(8)) / 2;
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: None,
                text: "a".repeat(fill),
            },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    let (_, start_ok) =
        crate::content::apply_text_checked(&mut rows, last, &TextEvent::Start { ordinal: None })
            .unwrap();
    assert!(!start_ok, "Start crossing MAX_BYTES must roll back");
    assert_eq!(rows[last].parts.len(), 1);
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: None,
                text: "x".into(),
            },
        )
        .unwrap(),
        (TextFit::Drop, true),
        "ordinal-None delta after Start rollback must not append onto the previous fragment"
    );

    // 3. Reasoning Start crossing MAX_BYTES rolls back cleanly instead of failing history::check.
    let mut rows = near_limit();
    let current_bytes: usize = rows
        .iter()
        .map(|r| crate::history::row_resident_bytes(r))
        .sum();
    let slack = crate::history::MAX_BYTES.saturating_sub(current_bytes);
    if slack > 16 {
        let pad_len = (slack - 8) / 2;
        Arc::make_mut(rows.last_mut().unwrap()).body = "p".repeat(pad_len * 2);
    }
    assert!(crate::history::check(&rows).is_ok());
    let (fit, ok) = crate::content::apply_reasoning_checked(
        &mut rows,
        "live",
        &ReasoningEvent::Start { ordinal: 0, at: 11 },
    );
    assert_eq!(fit, TextFit::Applied);
    assert!(!ok, "reasoning start crossing MAX_BYTES must roll back");
    assert!(rows.last().unwrap().parts.is_empty());
    assert!(crate::history::check(&rows).is_ok());

    // 4. Reasoning Delta rollback marks the part bounded so a subsequent smaller delta returns
    //    (TextFit::Drop, true) and transport emits no Event::Reasoning across the gap; a fitting
    //    End clears bounded and closes cleanly.
    let mut rows = near_limit();
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::Start { ordinal: 0, at: 11 },
        ),
        (TextFit::Applied, true)
    );
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::Delta {
                ordinal: 0,
                text: "pre-thought".into(),
            },
        ),
        (TextFit::Applied, true)
    );
    // Push resident bytes just over MAX_BYTES to force the next reasoning Delta to fail check()
    // and roll back, then restore slack before sending a smaller follow-up Delta.
    let saved_body = rows.last().unwrap().body.clone();
    Arc::make_mut(rows.last_mut().unwrap()).body = "b".repeat(64 * 1024);
    let (fit, ok) = crate::content::apply_reasoning_checked(
        &mut rows,
        "live",
        &ReasoningEvent::Delta {
            ordinal: 0,
            text: "LARGE_GAP_THOUGHT".into(),
        },
    );
    assert_eq!(fit, TextFit::Applied);
    assert!(!ok, "overflowing reasoning delta must roll back");
    Arc::make_mut(rows.last_mut().unwrap()).body = saved_body;
    assert!(crate::history::check(&rows).is_ok());
    assert!(matches!(
        &rows.last().unwrap().parts[0],
        Part::Reasoning(r)
            if r.text == "pre-thought"
                && r.bounded
                && r.provenance == TextProvenance::Partial
                && r.units > r.retained_units
    ));
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::Delta {
                ordinal: 0,
                text: "SMALL_AFTER_GAP".into(),
            },
        ),
        (TextFit::Drop, true),
        "smaller reasoning delta after rollback must be dropped so transport does not emit it to UI"
    );
    assert!(matches!(
        &rows.last().unwrap().parts[0],
        Part::Reasoning(r) if r.text == "pre-thought" && r.bounded
    ));
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::End {
                ordinal: 0,
                at: 12,
                text: "pre-thought + full".into(),
            },
        ),
        (TextFit::Applied, true),
        "fitting End must clear bounded and close the reasoning fragment"
    );
    assert!(matches!(
        &rows.last().unwrap().parts[0],
        Part::Reasoning(r)
            if r.text == "pre-thought + full"
                && !r.bounded
                && r.provenance == TextProvenance::Closed
    ));

    // 5. End-to-end SSE: after reasoning Start rolls back at MAX_BYTES, a trailing reasoning delta
    //    emits no Event::Reasoning while resync settles cleanly on the same SSE connection.
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let sse_connections = Arc::new(AtomicUsize::new(0));
            let latest_reads = Arc::new(AtomicUsize::new(0));
            let sse_count = sse_connections.clone();
            let latest_count = latest_reads.clone();
            let pad = Arc::new("r".repeat(1_048_000));
            let part_sz = std::mem::size_of::<Part>();
            let live_pad_len =
                (crate::history::MAX_BYTES - 4 * 2 * pad.len() - 5 * part_sz - 16) / 2;
            let live_pad = Arc::new("x".repeat(live_pad_len));
            let pad_srv = pad.clone();
            let live_pad_srv = live_pad.clone();
            let (sse_tx, sse_rx) = bounded(2);
            let server = tokio::spawn(async move {
                while let Ok((accepted, _)) = listener.accept().await {
                    let sse_count = sse_count.clone();
                    let latest_count = latest_count.clone();
                    let sse_tx = sse_tx.clone();
                    let pad_srv = pad_srv.clone();
                    let live_pad_srv = live_pad_srv.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(accepted);
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0
                                || line == "\r\n"
                            {
                                break;
                            }
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut req_body = vec![0u8; content_length];
                        if content_length > 0 {
                            let _ = reader.read_exact(&mut req_body).await;
                        }
                        let req_json: serde_json::Value =
                            serde_json::from_slice(&req_body).unwrap_or_default();
                        let mut socket = reader.into_inner();
                        if request_line.contains("/api/events") {
                            sse_count.fetch_add(1, Ordering::SeqCst);
                            if socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await
                                .is_ok()
                            {
                                let _ = sse_tx.send(socket).await;
                            }
                        } else if request_line.contains("/session-history/window") {
                            let is_latest = req_json["target"]["kind"] == "latest";
                            let n = if is_latest {
                                latest_count.fetch_add(1, Ordering::SeqCst)
                            } else {
                                0
                            };
                            let body = if !is_latest || n == 0 {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": [
                                        {"id": "p1", "type": "assistant", "time": {"created": 1, "completed": 2}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "p2", "type": "assistant", "time": {"created": 3, "completed": 4}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "p3", "type": "assistant", "time": {"created": 5, "completed": 6}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "p4", "type": "assistant", "time": {"created": 7, "completed": 8}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "live_r", "type": "assistant", "time": {"created": 9}, "content": [{"type": "text", "text": live_pad_srv.as_str()}]}
                                    ]
                                })
                                .to_string()
                            } else {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": false,
                                    "older": {"kind": "before", "messageID": "live_r"},
                                    "newer": null,
                                    "messages": [
                                        {"id": "live_r", "type": "assistant", "time": {"created": 9, "completed": 10}, "content": [
                                            {"type": "reasoning", "text": "settled reasoning", "time": {"created": 9, "completed": 10}}
                                        ]}
                                    ]
                                })
                                .to_string()
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        } else {
                            let body = json!({}).to_string();
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (cmd_tx, cmd_rx) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(async move {
                crate::recovery::run_with_reading(backend, out, cmd_rx, wake, None).await
            });
            let mut sse = sse_rx.recv().await.unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::Sync(page) if page.rows.len() == 5 => break,
                    Event::ConnectionLost | Event::Failed(_) => panic!("initial load failed"),
                    _ => continue,
                }
            }
            let sse_frame = |kind: &str, data: serde_json::Value| -> Vec<u8> {
                format!(
                    "data: {}\n\n",
                    json!({
                        "instanceId": "workspace",
                        "type": "instance.event",
                        "event": { "type": kind, "created": 9, "data": data }
                    })
                )
                .into_bytes()
            };
            for frame in [
                sse_frame(
                    "session.reasoning.started",
                    json!({"sessionID": "session", "assistantMessageID": "live_r", "ordinal": 0}),
                ),
                sse_frame(
                    "session.reasoning.delta",
                    json!({"sessionID": "session", "assistantMessageID": "live_r", "ordinal": 0, "delta": "SMALL_REASONING_AFTER_GAP"}),
                ),
            ] {
                sse.write_all(&frame).await.unwrap();
            }
            sse.flush().await.unwrap();
            let synced = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed(_) => {
                        panic!("reasoning rollback must not kill transport")
                    }
                    Event::Reasoning(_, _) => {
                        panic!("rolled-back reasoning and trailing delta must not emit Event::Reasoning")
                    }
                    Event::Sync(page) if page.rows.len() == 1 && page.rows[0].id == "live_r" => {
                        break page.rows;
                    }
                    _ => continue,
                }
            };
            assert!(matches!(
                &synced[0].parts[0],
                Part::Reasoning(r) if r.text == "settled reasoning" && !r.bounded
            ));
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);
            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("SSE reasoning resident limit test must complete");
    });
}
