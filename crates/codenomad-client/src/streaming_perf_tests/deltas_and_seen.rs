use crate::{
    content::{self, Part, ReasoningEvent, TextEvent, TextFit, ToolFit},
    history::{self, RowTotals},
    recovery::Seen,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Instant};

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
