use super::*;

#[test]
fn estimate_row_height_adapts_across_message_shapes_and_stays_stable() {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;

    // Empty transcript delegates to theme baseline (`None`).
    assert_eq!(estimate_row_height(&s, &s.messages), None);

    // Tall Markdown + fenced code window estimates near row height while staying conservative.
    s.messages = (0..40).map(bench_markdown_message).collect();
    let bench_est = estimate_row_height(&s, &s.messages)
        .expect("tall Markdown window should produce an elevated estimate");
    assert!(
        (320.0..=448.0).contains(&bench_est),
        "bench estimate should scale for tall Markdown/code rows, got {bench_est}"
    );

    // An in-progress streaming message does not jitter the estimate, even when a completed
    // optimistic steer user message follows it and subsequent deltas grow the assistant text.
    let streaming_tail: crate::history::Row = crate::history::decode_message(&json!({
        "id": "streaming-tail",
        "type": "assistant",
        "content": [{"type": "text", "text": "x"}]
    }))
    .unwrap()
    .into();
    s.messages.push(streaming_tail);
    assert_eq!(estimate_row_height(&s, &s.messages), Some(bench_est));
    // A steer follow-up appends a completed user row after an unfinished assistant; growing the
    // unfinished assistant across a bucket boundary must not move the estimate.
    let ten_line_msg = |i: usize| -> crate::history::Row {
        let text = (0..10)
            .map(|l| format!("Line {l} of message {i}."))
            .collect::<Vec<_>>()
            .join("\n");
        crate::history::decode_message(&json!({
            "id": format!("steer-base-{i:03}"),
            "type": "assistant",
            "time": {"created": i as u64, "completed": (i + 1) as u64},
            "content": [{"type": "text", "text": text}]
        }))
        .unwrap()
        .into()
    };
    s.messages = (0..16).map(ten_line_msg).collect();
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "streaming-tail",
            "type": "assistant",
            "content": [{"type": "text", "text": "x"}]
        }))
        .unwrap()
        .into(),
    );
    s.messages.push(
        crate::history::decode_message(&json!({
            "id": "steer-user",
            "type": "user",
            "time": {"created": 42},
            "text": "Please also tighten the error handling."
        }))
        .unwrap()
        .into(),
    );
    let before_delta = estimate_row_height(&s, &s.messages);
    let streaming_idx = s.messages.len() - 2;
    assert!(!s.messages[streaming_idx].completed);
    s.messages[streaming_idx] = crate::history::decode_message(&json!({
        "id": "streaming-tail",
        "type": "assistant",
        "content": [{
            "type": "text",
            "text": format!("## Updated stream\n\n```rust\n{}\n```", "let v = 1;\n".repeat(40))
        }]
    }))
    .unwrap()
    .into();
    let after_delta = estimate_row_height(&s, &s.messages);
    assert_eq!(
        before_delta, after_delta,
        "text deltas into an unfinished assistant preceding a steer follow-up must not move the estimate"
    );

    // An empty unfinished assistant between completed `read` rows initially merges all four `read`
    // rows into one group; when that assistant receives its first text delta and splits the group,
    // the estimate must remain unchanged.
    let mut split_rows: Vec<_> = (0..12).map(bench_markdown_message).collect();
    split_rows.extend((12..14).map(hidden_tool_only_message));
    let split_live_idx = split_rows.len();
    split_rows.push(
        crate::history::decode_message(&json!({
            "id": "split-live",
            "type": "assistant",
            "content": []
        }))
        .unwrap()
        .into(),
    );
    split_rows.extend((15..17).map(hidden_tool_only_message));
    s.messages = split_rows;
    s.revision += 1;
    let before_split = estimate_row_height(&s, &s.messages);
    assert!(
        Groups::project(&s).get(15, 0).is_some_and(|c| !c.first),
        "before first text delta, the four read rows must project into one group"
    );
    s.messages[split_live_idx] = crate::history::decode_message(&json!({
        "id": "split-live",
        "type": "assistant",
        "content": [{"type": "text", "text": "Splitting the exploration group."}]
    }))
    .unwrap()
    .into();
    s.revision += 1;
    assert!(
        Groups::project(&s).get(15, 0).is_some_and(|c| c.first),
        "after first text delta, the trailing read rows must split into a new group"
    );
    assert_eq!(
        before_split,
        estimate_row_height(&s, &s.messages),
        "splitting a cross-message group via an unfinished row's first text delta must not change the estimate"
    );

    // Blank Markdown lines, link reference definitions, and HTML comments must not inflate a short
    // paragraph into a tall estimate.
    s.messages = (0..20).map(|i| blank_padded_short_message(i, 64)).collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "short paragraphs padded with blank lines must stay on the theme baseline"
    );
    s.messages = (0..20)
        .map(|i| link_def_padded_short_message(i, 45))
        .collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "short paragraphs preceded by Markdown link definitions must stay on the theme baseline"
    );
    s.messages = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("html-comment-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [{
                    "type": "text",
                    "text": format!("<!--\n{}-->\nShort paragraph {i}.", "hidden line\n".repeat(40))
                }]
            }))
            .unwrap()
            .into()
        })
        .collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "short paragraphs padded with HTML comments must stay on the theme baseline"
    );

    // Dense multi-part messages (two 1 KiB text parts per row, or leading 1 KiB spaces followed
    // by a second non-empty text part) must never exhaust the scan budget into a sparse estimate.
    let multi_part_dense: Vec<crate::history::Row> = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("dense-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "text", "text": "a".repeat(1_024)},
                    {"type": "text", "text": "b".repeat(1_024)}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    s.messages = multi_part_dense;
    let dense_est = estimate_row_height(&s, &s.messages)
        .expect("dense multi-part rows should produce an elevated estimate");
    assert!(
        dense_est >= 192.0,
        "multi-part dense messages must not look sparse, got {dense_est}"
    );

    let padded_uninspected: Vec<crate::history::Row> = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("pad-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "text", "text": " ".repeat(1_024)},
                    {"type": "text", "text": "Visible follow-up paragraph."}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    s.messages = padded_uninspected;
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "uninspected text after a full row budget must fall back to theme baseline"
    );

    // One tall Markdown row followed by 15 whitespace-only rows exceeding the 1 KiB scan limit
    // must treat the unknown tail rows as unconfirmed and keep Rune's 32-row pinned floor.
    let mut mixed_unknown = vec![bench_markdown_message(0)];
    mixed_unknown.extend((1..16).map(|i| whitespace_only_message(i, 2_048)));
    s.messages = mixed_unknown;
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "unknown tail rows after one tall row must not disable the pinned minimum"
    );

    // Per-row disclosure toggles must not mutate the estimate (avoiding O(N) prefix-sum resets).
    s.messages = (0..40).map(mixed_rich_message).collect();
    let tool_key = "tool-mixed-00038:7:edit-38";
    let before_toggle = estimate_row_height(&s, &s.messages);
    assert!(
        before_toggle.is_some_and(|h| h >= 128.0),
        "mixed rich window should produce an elevated estimate, got {before_toggle:?}"
    );
    let was_expanded = s.transcript_display.expanded(tool_key, true);
    Display::set_expanded(&mut s, tool_key, !was_expanded);
    assert_ne!(
        s.transcript_display.expanded(tool_key, true),
        was_expanded,
        "set_expanded must change the tool card's actual disclosure state"
    );
    let after_toggle = estimate_row_height(&s, &s.messages);
    assert_eq!(
        before_toggle, after_toggle,
        "per-row disclosure toggle must not change row height estimate"
    );

    // Truncated whitespace prefix followed by visible Markdown stays unknown (`None`),
    // preserving Rune's 32-row pinned floor.
    let leading_space_md: Vec<crate::history::Row> = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("leadws-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "text", "text": format!("{}## Visible heading after 1 KiB spaces", " ".repeat(1_200))}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    s.messages = leading_space_md;
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "truncated whitespace prefix must fall back to theme baseline"
    );

    // Multi-message group continuations stay unconfirmed (`None`) even under global expanded
    // group visibility, because a locally collapsed group renders continuation rows at 0 px.
    crate::settings::fixture_transcript(
        &mut s,
        json!({
            "toolGroupVisibility": "expanded",
            "toolCallExpansionDefaults": {
                "tools": { "edit": "expanded" }
            }
        }),
    );
    assert_eq!(
        crate::settings::transcript_mode(&s, crate::settings::TranscriptRow::Groups),
        "expanded"
    );
    s.messages = (0..20)
        .map(|i| {
            crate::history::decode_message(&json!({
                "id": format!("grp-{i:03}"),
                "type": "assistant",
                "time": {"created": i as u64, "completed": (i + 1) as u64},
                "content": [
                    {"type": "tool", "id": format!("read-{i}"), "name": "read", "state": {"status": "completed", "input": {"filePath": format!("src/g_{i}.rs")}, "content": [{"type": "text", "text": "line\n".repeat(10)}]}}
                ]
            }))
            .unwrap()
            .into()
        })
        .collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "group continuation rows must stay on the theme baseline so local collapse stays safe"
    );

    // Ungrouped expanded tool-only rows also stay on the theme baseline because individual cards
    // may be locally collapsed or single-line.
    s.messages = (0..20).map(collapsed_tool_only_message).collect();
    assert_eq!(
        estimate_row_height(&s, &s.messages),
        None,
        "single-tool rows must not over-estimate above the theme baseline"
    );

    // Single-part and multi-part whitespace tails both fall back safely to `None` in O(1) work.
    s.messages = (0..200)
        .map(|i| whitespace_only_message(i, 4_096))
        .collect();
    assert_eq!(estimate_row_height(&s, &s.messages), None);
    let huge_spaces_row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "ws-huge",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": (0..64).map(|_| json!({"type": "text", "text": " ".repeat(4_096)})).collect::<Vec<_>>()
    }))
    .unwrap()
    .into();
    s.messages = vec![huge_spaces_row; 200];
    assert_eq!(estimate_row_height(&s, &s.messages), None);

    // Detached historical windows stay on the theme baseline regardless of window length.
    s.history_detached = true;
    for len in [181usize, 200] {
        s.messages = (0..len).map(mixed_rich_message).collect();
        assert_eq!(estimate_row_height(&s, &s.messages), None);
    }
}
