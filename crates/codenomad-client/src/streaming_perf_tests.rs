use crate::{
    backend::Backend,
    content::{self, Part, ReasoningEvent, TextEvent, TextFit, ToolFit},
    history::{self, RowTotals},
    recovery::{self, Seen},
    transport::{Command, Event},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

fn build_500_row_window() -> Vec<history::Row> {
    let mut rows = Vec::with_capacity(501);
    for i in 0..500 {
        let row = if i % 2 == 0 {
            history::decode_message(&json!({
                "id": format!("msg_{i:04}"),
                "type": "user",
                "text": format!("Prompt number {i} with some context text")
            }))
            .unwrap()
        } else {
            history::decode_message(&json!({
                "id": format!("msg_{i:04}"),
                "type": "assistant",
                "time": {"created": i as u64 * 10, "completed": i as u64 * 10 + 5},
                "content": [
                    {"type": "reasoning", "text": "Short reasoning step for prior turn"},
                    {"type": "text", "text": "Earlier assistant reply with prose."},
                    {"type": "tool", "id": format!("call_{i}"), "name": "read", "state": {
                        "status": "completed",
                        "input": {"filePath": "src/lib.rs"},
                        "content": [{"type": "text", "text": "file contents"}]
                    }}
                ]
            }))
            .unwrap()
        };
        rows.push(Arc::new(row));
    }
    let live = history::decode_message(&json!({
        "id": "msg_live",
        "type": "assistant",
        "time": {"created": 10_000},
        "content": [
            {"type": "text", "text": "Opening summary before calling tool.\n"},
            {"type": "tool", "id": "call_live", "name": "write", "state": {"status": "streaming", "input": ""}}
        ]
    }))
    .unwrap();
    rows.push(Arc::new(live));
    rows
}

#[test]
fn microbench_streaming_deltas_on_500_row_window() {
    let mut rows = build_500_row_window();
    let mut totals = RowTotals::of_rows(&rows);
    let live_idx = rows.len() - 1;

    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            live_idx,
            &TextEvent::Start { ordinal: Some(1) },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    assert_eq!(
        content::apply_reasoning_checked_with_totals(
            &mut rows,
            &mut totals,
            live_idx,
            &ReasoningEvent::Start {
                ordinal: 0,
                at: 10_001,
            },
        ),
        (TextFit::Applied, true)
    );

    let text_chunk = "token_chunk_with_some_markdown_words_12345 ";
    let t_text = Instant::now();
    for _ in 0..2_000 {
        let (fit, ok) = content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            live_idx,
            &TextEvent::Delta {
                ordinal: Some(1),
                text: text_chunk.into(),
            },
        )
        .unwrap();
        assert_eq!((fit, ok), (TextFit::Applied, true));
    }
    let text_elapsed = t_text.elapsed();

    let tool_chunk = "a".repeat(200);
    let tool_data = json!({"id": "call_live", "delta": tool_chunk});
    let t_tool = Instant::now();
    for _ in 0..500 {
        let (fit, ok) = content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            live_idx,
            "session.tool.input.delta",
            &tool_data,
            Some(10_002),
        );
        assert!(matches!(fit, ToolFit::Applied(_)) && ok);
    }
    let tool_elapsed = t_tool.elapsed();

    let reasoning_chunk = "thinking token ";
    let t_reasoning = Instant::now();
    for _ in 0..500 {
        let (fit, ok) = content::apply_reasoning_checked_with_totals(
            &mut rows,
            &mut totals,
            live_idx,
            &ReasoningEvent::Delta {
                ordinal: 0,
                text: reasoning_chunk.into(),
            },
        );
        assert_eq!((fit, ok), (TextFit::Applied, true));
    }
    let reasoning_elapsed = t_reasoning.elapsed();

    let seen_events: Vec<Value> = (0..2_000usize)
        .map(|i| {
            json!({
                "id": format!("evt_{i}"),
                "type": "session.text.delta",
                "created": 10_000 + i,
                "data": {"sessionID": "ses_bench", "assistantMessageID": "msg_live", "ordinal": 1, "text": text_chunk}
            })
        })
        .collect();
    let mut seen = Seen::new();
    let t_seen = Instant::now();
    for ev in &seen_events {
        assert!(seen.insert(ev));
    }
    let seen_elapsed = t_seen.elapsed();

    println!(
        "[microbench] 2000 text deltas: {:?} | 500 tool.input.deltas: {:?} | 500 reasoning deltas: {:?} | 2000 Seen::insert: {:?}",
        text_elapsed, tool_elapsed, reasoning_elapsed, seen_elapsed
    );

    assert_eq!(
        rows[live_idx].body,
        content::text_body(&rows[live_idx].parts)
    );
    assert_eq!(totals, RowTotals::of_rows(&rows));
    history::check(&rows).unwrap();
}

#[test]
fn incremental_multipart_body_and_totals_match_full_recomputation() {
    let mut rows = vec![Arc::new(
        history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "time": {"created": 100},
            "content": []
        }))
        .unwrap(),
    )];
    let mut totals = RowTotals::of_rows(&rows);

    let check_invariants = |rows: &[history::Row], totals: &RowTotals| {
        assert_eq!(rows[0].body, content::text_body(&rows[0].parts));
        assert_eq!(*totals, RowTotals::of_rows(rows));
        history::check(rows).unwrap();
    };

    // Part 0: text
    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            &TextEvent::Start { ordinal: Some(0) },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    check_invariants(&rows, &totals);
    for chunk in ["Hello ", "world ", "éàü!"] {
        assert_eq!(
            content::apply_text_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                &TextEvent::Delta {
                    ordinal: Some(0),
                    text: chunk.into(),
                },
            )
            .unwrap(),
            (TextFit::Applied, true)
        );
        check_invariants(&rows, &totals);
    }

    // Interleaved tool part
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.input.started",
        &json!({"id": "t1", "name": "read"}),
        Some(110),
    );
    assert!(matches!(fit, ToolFit::Applied(_)) && ok);
    check_invariants(&rows, &totals);

    // Part 1: empty text part -> Part 2: second multi-part text with deltas (explicit & None ordinals)
    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            &TextEvent::Start { ordinal: Some(1) },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    check_invariants(&rows, &totals);
    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            &TextEvent::Start { ordinal: Some(2) },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    check_invariants(&rows, &totals);

    for (ord, chunk) in [
        (Some(2), "After tool: "),
        (None, "streaming "),
        (Some(2), "multi-part "),
        (None, "reply."),
    ] {
        assert_eq!(
            content::apply_text_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                &TextEvent::Delta {
                    ordinal: ord,
                    text: chunk.into(),
                },
            )
            .unwrap(),
            (TextFit::Applied, true)
        );
        check_invariants(&rows, &totals);
    }
    assert_eq!(
        rows[0].body,
        "Hello world éàü!\n\nAfter tool: streaming multi-part reply."
    );

    // End shrinks part 2 -> totals and body stay exact.
    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            &TextEvent::End {
                ordinal: Some(2),
                text: "Final.".into(),
            },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    check_invariants(&rows, &totals);
    assert_eq!(rows[0].body, "Hello world éàü!\n\nFinal.");

    // Desynced row.body falls back cleanly to full text_body rebuild.
    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            &TextEvent::Start { ordinal: Some(3) },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    Arc::make_mut(&mut rows[0]).body = "corrupted".into();
    totals = RowTotals::of_rows(&rows);
    assert_eq!(
        content::apply_text_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            &TextEvent::Delta {
                ordinal: Some(3),
                text: "repaired".into(),
            },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    check_invariants(&rows, &totals);
    assert_eq!(rows[0].body, "Hello world éàü!\n\nFinal.\nrepaired");
}

#[test]
fn tool_input_delta_mutates_in_place_when_uniquely_owned_and_tracks_exact_bytes() {
    let mut rows = vec![Arc::new(
        history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "time": {"created": 100},
            "content": []
        }))
        .unwrap(),
    )];
    let mut totals = RowTotals::of_rows(&rows);

    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.input.started",
        &json!({"id": "w1", "name": "write"}),
        Some(100),
    );
    assert!(matches!(fit, ToolFit::Applied(_)) && ok);
    drop(fit);

    let initial_ptr = match &rows[0].parts[0] {
        Part::Tool(t) => Arc::as_ptr(t),
        _ => panic!("expected tool"),
    };

    for i in 0..200 {
        let data = json!({"id": "w1", "delta": format!("chunk-{i:03};")});
        let (fit, ok) = content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            "session.tool.input.delta",
            &data,
            Some(101),
        );
        assert!(matches!(fit, ToolFit::Applied(_)) && ok);
        drop(fit);
    }

    let final_ptr = match &rows[0].parts[0] {
        Part::Tool(t) => Arc::as_ptr(t),
        _ => panic!("expected tool"),
    };
    assert_eq!(
        initial_ptr, final_ptr,
        "uniquely owned Tool Arc should mutate in place without cloning"
    );
    assert_eq!(totals, RowTotals::of_rows(&rows));
    history::check(&rows).unwrap();
}

#[test]
fn seen_deduplicates_o1_distinguishes_shapes_and_evicts_after_256() {
    let mut seen = Seen::new();
    let a = json!({"type": "session.text.delta", "data": {"n": 1, "arr": ["ab", "c"]}});
    let b = json!({"type": "session.text.delta", "data": {"n": 1.0, "arr": ["ab", "c"]}});
    let c = json!({"type": "session.text.delta", "data": {"n": 1, "arr": ["a", "bc"]}});
    assert!(seen.insert(&a));
    assert!(!seen.insert(&a));
    assert!(seen.insert(&b));
    assert!(seen.insert(&c));

    // Push 256 more distinct entries to evict `a`, then `a` is accepted again.
    for i in 0..256 {
        assert!(seen.insert(&json!({"seq": i})));
    }
    assert!(seen.insert(&a));
}

#[test]
fn tool_settlement_classification_distinguishes_inline_complete_vs_backfill_needed() {
    let start_and_call = |row: &mut crate::Message, id: &str, name: &str| {
        let mut rows = vec![Arc::new(row.clone())];
        let mut totals = RowTotals::of_rows(&rows);
        assert!(matches!(
            content::apply_tool_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                "session.tool.input.started",
                &json!({"id": id, "name": name}),
                Some(1_000),
            ),
            (ToolFit::Applied(_), true)
        ));
        assert!(matches!(
            content::apply_tool_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                "session.tool.called",
                &json!({"id": id, "input": {"path": "a.rs"}}),
                Some(1_100),
            ),
            (ToolFit::Applied(_), true)
        ));
        *row = (*rows[0]).clone();
    };

    let base_row = || {
        history::decode_message(&json!({
            "id": "m1",
            "type": "assistant",
            "time": {"created": 900},
            "content": []
        }))
        .unwrap()
    };

    // 1. Complete inline success (text content + metadata < 256 KiB) -> Applied (no reload).
    let mut row = base_row();
    start_and_call(&mut row, "ok_text", "read");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({
            "id": "ok_text",
            "content": [{"type": "text", "text": "fn main() {}"}],
            "metadata": {"title": "a.rs"}
        }),
        Some(1_500),
    );
    assert!(ok);
    let ToolFit::Applied(tool) = fit else {
        panic!("complete inline tool must not request window reload");
    };
    assert_eq!(tool.status, "completed");
    assert_eq!(tool.output, "fn main() {}");
    assert_eq!(tool.ended, Some(1_500));
    assert_eq!(totals, RowTotals::of_rows(&rows));

    // 2. Complete inline success with empty content array -> Applied (no reload).
    let mut row = base_row();
    start_and_call(&mut row, "ok_empty", "bash");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({"id": "ok_empty", "content": []}),
        Some(1_600),
    );
    assert!(matches!(fit, ToolFit::Applied(_)) && ok);

    // 3. Complete inline failed -> Applied (no reload).
    let mut row = base_row();
    start_and_call(&mut row, "ok_fail", "bash");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.failed",
        &json!({"id": "ok_fail", "error": {"message": "exit 1"}}),
        Some(1_600),
    );
    assert!(matches!(fit, ToolFit::Applied(_)) && ok);

    // 4. Oversized text output (> 256 KiB) -> Settled (triggers reload).
    let mut row = base_row();
    start_and_call(&mut row, "big_out", "read");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({"id": "big_out", "content": [{"type": "text", "text": "x".repeat(260 * 1024)}]}),
        Some(1_700),
    );
    assert!(matches!(fit, ToolFit::Settled(_)) && ok);
    assert_eq!(totals, RowTotals::of_rows(&rows));

    // 5. Missing content / truncated / omitted / media file -> Settled (triggers reload).
    for (id, payload) in [
        ("no_content", json!({"id": "no_content"})),
        (
            "truncated",
            json!({"id": "truncated", "truncated": true, "content": [{"type": "text", "text": "head"}]}),
        ),
        (
            "omitted",
            json!({"id": "omitted", "omitted": 1, "content": [{"type": "text", "text": "head"}]}),
        ),
        (
            "media_file",
            json!({"id": "media_file", "content": [{"type": "file", "mime": "image/png", "uri": "file:///a.png"}]}),
        ),
    ] {
        let mut row = base_row();
        start_and_call(&mut row, id, "read");
        let mut rows = vec![Arc::new(row)];
        let mut totals = RowTotals::of_rows(&rows);
        let (fit, ok) = content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            "session.tool.success",
            &payload,
            Some(1_800),
        );
        assert!(
            matches!(fit, ToolFit::Settled(_)) && ok,
            "case {id} must request window backfill"
        );
    }

    // 6. Missed `called` (still streaming), oversized metadata, missing error, and execute without
    // final metadata after progress -> Settled (triggers reload).
    let mut row = base_row();
    let mut rows = vec![Arc::new(row.clone())];
    let mut totals = RowTotals::of_rows(&rows);
    assert!(matches!(
        content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            "session.tool.input.started",
            &json!({"id": "no_call", "name": "read"}),
            Some(1_000),
        ),
        (ToolFit::Applied(_), true)
    ));
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({"id": "no_call", "content": [{"type": "text", "text": "ok"}]}),
        Some(1_100),
    );
    assert!(matches!(fit, ToolFit::Settled(_)) && ok);

    start_and_call(&mut row, "big_meta", "bash");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({
            "id": "big_meta",
            "content": [{"type": "text", "text": "ok"}],
            "metadata": {"blob": "m".repeat(260 * 1024)}
        }),
        Some(1_900),
    );
    assert!(matches!(fit, ToolFit::Settled(_)) && ok);

    let mut row = base_row();
    start_and_call(&mut row, "no_err", "bash");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.failed",
        &json!({"id": "no_err"}),
        Some(1_900),
    );
    assert!(matches!(fit, ToolFit::Settled(_)) && ok);

    let mut row = base_row();
    start_and_call(&mut row, "exec_prog", "execute");
    let mut rows = vec![Arc::new(row)];
    let mut totals = RowTotals::of_rows(&rows);
    assert!(matches!(
        content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            "session.tool.progress",
            &json!({"id": "exec_prog", "metadata": {"toolCalls": [{"tool": "read", "status": "completed"}]}}),
            Some(1_500),
        ),
        (ToolFit::Applied(_), true)
    ));
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({"id": "exec_prog", "content": [{"type": "text", "text": "done"}]}),
        Some(1_900),
    );
    assert!(matches!(fit, ToolFit::Settled(_)) && ok);
}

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

#[test]
fn tool_failed_with_content_extracts_inline_text_and_backfills_when_needed() {
    let running_row = |id: &str, name: &str| {
        let mut rows = vec![Arc::new(
            history::decode_message(&json!({
                "id": "m1",
                "type": "assistant",
                "time": {"created": 900},
                "content": []
            }))
            .unwrap(),
        )];
        let mut totals = RowTotals::of_rows(&rows);
        assert!(matches!(
            content::apply_tool_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                "session.tool.input.started",
                &json!({"id": id, "name": name}),
                Some(1_000),
            ),
            (ToolFit::Applied(_), true)
        ));
        assert!(matches!(
            content::apply_tool_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                "session.tool.called",
                &json!({"id": id, "input": {"command": "false"}}),
                Some(1_100),
            ),
            (ToolFit::Applied(_), true)
        ));
        (rows, totals)
    };

    // Inline text content on failed tool preserves leading empty text item like content::decode.
    let (mut rows, mut totals) = running_row("f_inline", "bash");
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.failed",
        &json!({
            "id": "f_inline",
            "error": {"message": "exit 1"},
            "content": [{"type": "text", "text": ""}, {"type": "text", "text": "stderr line"}]
        }),
        Some(1_200),
    );
    assert!(ok);
    let ToolFit::Applied(tool) = fit else {
        panic!("inline failed tool with fitting text content should apply directly");
    };
    assert_eq!(tool.status, "error");
    assert_eq!(tool.error, "exit 1");
    assert_eq!(tool.output, "\nstderr line");
    assert_eq!(totals, RowTotals::of_rows(&rows));

    // Non-text content, oversized text content, or non-array content on failed tool must backfill.
    for (id, payload) in [
        (
            "f_file",
            json!({
                "id": "f_file",
                "error": {"message": "exit 1"},
                "content": [{"type": "file", "mime": "image/png", "uri": "file:///err.png"}]
            }),
        ),
        (
            "f_big",
            json!({
                "id": "f_big",
                "error": {"message": "exit 1"},
                "content": [{"type": "text", "text": "x".repeat(260 * 1024)}]
            }),
        ),
        (
            "f_raw",
            json!({"id": "f_raw", "error": {"message": "exit 1"}, "content": "raw"}),
        ),
    ] {
        let (mut rows, mut totals) = running_row(id, "bash");
        let (fit, ok) = content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            "session.tool.failed",
            &payload,
            Some(1_300),
        );
        assert!(
            matches!(fit, ToolFit::Settled(_)) && ok,
            "failed tool case {id} must request window backfill"
        );
        assert_eq!(totals, RowTotals::of_rows(&rows));
    }
}

#[test]
fn non_execute_tool_with_progress_metadata_backfills_when_terminal_omits_metadata() {
    let start_call = |id: &str, name: &str| {
        let mut rows = vec![Arc::new(
            history::decode_message(&json!({
                "id": "m1",
                "type": "assistant",
                "time": {"created": 900},
                "content": []
            }))
            .unwrap(),
        )];
        let mut totals = RowTotals::of_rows(&rows);
        assert!(matches!(
            content::apply_tool_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                "session.tool.input.started",
                &json!({"id": id, "name": name}),
                Some(1_000),
            ),
            (ToolFit::Applied(_), true)
        ));
        assert!(matches!(
            content::apply_tool_checked_with_totals(
                &mut rows,
                &mut totals,
                0,
                "session.tool.called",
                &json!({"id": id, "input": {"prompt": "work"}}),
                Some(1_100),
            ),
            (ToolFit::Applied(_), true)
        ));
        (rows, totals)
    };

    // A `task` tool that emitted progress metadata then finishes without metadata must backfill.
    let (mut rows, mut totals) = start_call("task_1", "task");
    assert!(matches!(
        content::apply_tool_checked_with_totals(
            &mut rows,
            &mut totals,
            0,
            "session.tool.progress",
            &json!({"id": "task_1", "metadata": {"status": "running"}}),
            Some(1_200),
        ),
        (ToolFit::Applied(_), true)
    ));
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({"id": "task_1", "content": [{"type": "text", "text": "done"}]}),
        Some(1_500),
    );
    assert!(matches!(fit, ToolFit::Settled(_)) && ok);
    assert_eq!(totals, RowTotals::of_rows(&rows));

    // A fast `read` tool without progress metadata finishes inline with Applied.
    let (mut rows, mut totals) = start_call("read_1", "read");
    let (fit, ok) = content::apply_tool_checked_with_totals(
        &mut rows,
        &mut totals,
        0,
        "session.tool.success",
        &json!({"id": "read_1", "content": [{"type": "text", "text": "contents"}]}),
        Some(1_300),
    );
    assert!(matches!(fit, ToolFit::Applied(_)) && ok);
    assert_eq!(totals, RowTotals::of_rows(&rows));
}
