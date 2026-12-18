use crate::{
    backend::Backend,
    content::Part,
    recovery,
    transport::{Command, Event},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

#[test]
fn inline_complete_tools_skip_window_reload_while_oversized_tool_backfills_once() {
    fn sse_frame(kind: &str, data: Value) -> Vec<u8> {
        format!(
            "data: {}\n\n",
            json!({
                "type": "instance.event",
                "instanceId": "workspace",
                "event": {"type": kind, "created": data["created"].as_u64().unwrap_or(100), "data": data}
            })
        )
        .into_bytes()
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(15), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let window_reads = Arc::new(AtomicUsize::new(0));
            let window_reads_srv = window_reads.clone();
            let big_output = Arc::new("Z".repeat(270 * 1024));
            let big_output_srv = big_output.clone();
            let (sse_tx, sse_rx) = crate::bounded(2);

            let server = tokio::spawn(async move {
                while let Ok((accepted, _)) = listener.accept().await {
                    let window_reads = window_reads_srv.clone();
                    let big_output = big_output_srv.clone();
                    let sse_tx = sse_tx.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(accepted);
                        let mut req = String::new();
                        if reader.read_line(&mut req).await.unwrap_or(0) == 0 {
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
                            if let Some(len) = line
                                .to_ascii_lowercase()
                                .strip_prefix("content-length:")
                            {
                                content_length = len.trim().parse().unwrap_or(0);
                            }
                        }
                        if content_length > 0 {
                            let mut body = vec![0u8; content_length];
                            let _ = reader.read_exact(&mut body).await;
                        }
                        let mut stream = reader.into_inner();
                        if req.contains("/api/events") {
                            stream
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n\r\n",
                                )
                                .await
                                .unwrap();
                            stream
                                .write_all(
                                    b"data: {\"type\":\"instance.event\",\"instanceId\":\"workspace\",\"event\":{\"type\":\"server.connected\",\"data\":{}}}\n\n",
                                )
                                .await
                                .unwrap();
                            stream.flush().await.unwrap();
                            let _ = sse_tx.send(stream).await;
                            return;
                        }
                        let body = if req.contains("/session-history/window") {
                            let count = window_reads.fetch_add(1, Ordering::SeqCst) + 1;
                            if count == 1 {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": []
                                })
                                .to_string()
                            } else {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": [{
                                        "id": "step_1",
                                        "type": "assistant",
                                        "time": {"created": 100},
                                        "content": [{
                                            "type": "tool",
                                            "id": "call_big",
                                            "name": "read",
                                            "time": {"ran": 500, "completed": 600},
                                            "state": {
                                                "status": "completed",
                                                "input": {"filePath": "big.log"},
                                                "content": [{"type": "text", "text": big_output.as_str()}]
                                            }
                                        }]
                                    }]
                                })
                                .to_string()
                            }
                        } else if req.starts_with("GET /api/workspaces/workspace/opencode/session/session ")
                        {
                            json!({"id": "session", "time": {"busy": 100}}).to_string()
                        } else if req.contains("/inbox") {
                            json!({"items": []}).to_string()
                        } else {
                            "{}".to_string()
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (ev_tx, ev_rx) = crate::bounded(256);
            let (cmd_tx, cmd_rx) = crate::bounded(16);
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(recovery::run(backend, ev_tx, cmd_rx, wake));

            let mut sse = sse_rx.recv().await.unwrap();

            // Wait for initial Sync (read #1).
            loop {
                if matches!(ev_rx.recv().await.unwrap(), Event::Sync(_)) {
                    break;
                }
            }
            assert_eq!(window_reads.load(Ordering::SeqCst), 1);

            // Start assistant step + replay 10 complete inline tools (< 256 KiB).
            sse.write_all(&sse_frame(
                "session.step.started",
                json!({"sessionID": "session", "assistantMessageID": "step_1", "created": 100}),
            ))
            .await
            .unwrap();
            for i in 0..10u64 {
                let call_id = format!("call_{i}");
                sse.write_all(&sse_frame(
                    "session.tool.input.started",
                    json!({"sessionID": "session", "assistantMessageID": "step_1", "id": call_id, "name": "read", "created": 200 + i * 10}),
                ))
                .await
                .unwrap();
                sse.write_all(&sse_frame(
                    "session.tool.called",
                    json!({"sessionID": "session", "assistantMessageID": "step_1", "id": call_id, "input": {"filePath": format!("f{i}.rs")}, "created": 201 + i * 10}),
                ))
                .await
                .unwrap();
                sse.write_all(&sse_frame(
                    "session.tool.success",
                    json!({"sessionID": "session", "assistantMessageID": "step_1", "id": call_id, "content": [{"type": "text", "text": format!("output-{i}")}], "created": 205 + i * 10}),
                ))
                .await
                .unwrap();
            }
            sse.flush().await.unwrap();

            let mut completed_inline = 0usize;
            while completed_inline < 10 {
                if let Event::Tool(_, tool) = ev_rx.recv().await.unwrap()
                    && tool.status == "completed"
                {
                    assert!(tool.output.starts_with("output-"));
                    completed_inline += 1;
                }
            }

            // Wait well beyond the 100 ms quiet timer: zero additional window reloads should occur.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(
                window_reads.load(Ordering::SeqCst),
                1,
                "10 complete inline tools must trigger 0 session-history/window reloads"
            );

            // Now send 1 oversized tool (> 256 KiB) -> must trigger exactly 1 window backfill.
            sse.write_all(&sse_frame(
                "session.tool.input.started",
                json!({"sessionID": "session", "assistantMessageID": "step_1", "id": "call_big", "name": "read", "created": 500}),
            ))
            .await
            .unwrap();
            sse.write_all(&sse_frame(
                "session.tool.called",
                json!({"sessionID": "session", "assistantMessageID": "step_1", "id": "call_big", "input": {"filePath": "big.log"}, "created": 501}),
            ))
            .await
            .unwrap();
            sse.write_all(&sse_frame(
                "session.tool.success",
                json!({"sessionID": "session", "assistantMessageID": "step_1", "id": "call_big", "content": [{"type": "text", "text": big_output.as_str()}], "created": 600}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();

            loop {
                if let Event::Sync(page) = ev_rx.recv().await.unwrap()
                    && page.rows.iter().any(|r| {
                        r.parts.iter().any(|p| matches!(p, Part::Tool(t) if t.id == "call_big" && t.output.len() == big_output.len()))
                    })
                {
                    break;
                }
            }
            assert_eq!(
                window_reads.load(Ordering::SeqCst),
                2,
                "oversized tool must trigger exactly 1 backfill reload"
            );

            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("inline vs oversized tool SSE test timed out");
    });
}
