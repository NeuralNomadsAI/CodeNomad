use crate::{
    Message,
    content::{self, Part, TextEvent, TextFit, TextProvenance},
    history,
    transport::Event,
    wire,
};
use serde_json::{Value, json};

fn row(parts: Value) -> Message {
    history::decode_message(
        &json!({"id":"assistant","type":"assistant","time":{"created":1},"content":parts}),
    )
    .unwrap()
}
fn tool() -> Value {
    json!({"type":"tool","id":"read_one","name":"read","state":{"status":"completed","content":[{"type":"text","text":"passive result"}]}})
}
fn event(kind: &str, ordinal: usize, text: &str) -> TextEvent {
    let native = json!({"type":format!("session.text.{kind}"),"data":{
        "sessionID":"session","assistantMessageID":"assistant","ordinal":ordinal,"text":text,"delta":text}});
    let Some(Event::Text(id, event)) = wire::decode_native(&native) else {
        panic!("native text event")
    };
    assert_eq!(id, "assistant");
    event
}
#[test]
fn text_after_a_native_tool_streams_into_the_parts_and_the_body() {
    let mut live = row(json!([{"type":"text","text":"Before","native":{}},tool()]));
    assert_eq!(
        content::apply_text(&mut live, &event("started", 1, "")).unwrap(),
        TextFit::Applied
    );
    for suffix in ["After ", "MKAA000008K"] {
        assert_eq!(
            content::apply_text(&mut live, &event("delta", 1, suffix)).unwrap(),
            TextFit::Applied
        );
    }
    assert_eq!(live.body, "Before\nAfter MKAA000008K");
    assert!(
        matches!(&live.parts[..],[Part::Text(a),Part::Tool(_),Part::Text(b)]
        if a.text=="Before"&&b.text=="After MKAA000008K")
    );
    let page = vec![row(
        json!([{"type":"text","text":"Before","native":{}},tool(),{"type":"text","text":""}]),
    )];
    let mut page = page
        .into_iter()
        .map(std::sync::Arc::new)
        .collect::<Vec<_>>();
    content::merge_page(&[live.into()], &mut page).unwrap();
    assert_eq!(page[0].body, "Before\nAfter MKAA000008K");
    assert_eq!(
        content::apply_text(
            std::sync::Arc::make_mut(&mut page[0]),
            &event("delta", 1, " continues")
        )
        .unwrap(),
        TextFit::Applied
    );
    assert_eq!(page[0].body, "Before\nAfter MKAA000008K continues");
}
#[test]
fn an_open_shorter_page_preserves_the_live_fragment_and_its_native_neighbours() {
    let live = row(
        json!([{"type":"text","text":"Before MKAA000008K"},tool(),{"type":"text","text":"After"}]),
    );
    let page = vec![row(json!([{"type":"text","text":"Before "},tool()]))];
    let mut page = page
        .into_iter()
        .map(std::sync::Arc::new)
        .collect::<Vec<_>>();
    content::merge_page(&[live.into()], &mut page).unwrap();
    assert_eq!(page[0].body, "Before MKAA000008K\nAfter");
    assert!(
        matches!(&page[0].parts[..],[Part::Text(_),Part::Tool(_),Part::Text(t)] if t.text=="After")
    );
    let mut unrelated = vec![std::sync::Arc::new(row(
        json!([{"type":"text","text":"Authoritative replacement"}]),
    ))];
    content::merge_page(
        &[row(json!([{"type":"text","text":"Old text"}])).into()],
        &mut unrelated,
    )
    .unwrap();
    assert_eq!(unrelated[0].body, "Authoritative replacement");
}
#[test]
fn partial_pages_owe_settlement_and_full_text_endings_resolve_duplicates() {
    let mut live = row(json!([{"type":"text","text":"Prefix"}]));
    assert!(matches!(&live.parts[0],Part::Text(t) if t.provenance==TextProvenance::Partial));
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, " repeated")).unwrap(),
        TextFit::Settlement
    );
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, " new")).unwrap(),
        TextFit::Applied
    );
    assert_eq!(
        content::apply_text(&mut live, &event("ended", 0, "Confirmed native text")).unwrap(),
        TextFit::Applied
    );
    assert_eq!(live.body, "Confirmed native text");
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, " replay")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(live.body, "Confirmed native text");
}
#[test]
fn ordinal_gaps_and_redeliveries_never_edit_another_fragment() {
    let mut live =
        row(json!([{"type":"text","text":"First"},tool(),{"type":"text","text":"Second"}]));
    let initial = live.clone();
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, " late")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(
        content::apply_text(&mut live, &event("started", 1, "")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 2, " missing start")).unwrap(),
        TextFit::Repair
    );
    assert_eq!(live, initial);
}
#[test]
fn committed_page_content_can_shorten_or_remove_live_text() {
    let live = row(
        json!([{"type":"text","text":"Long live text"},tool(),{"type":"text","text":"Other text"}]),
    );
    let terminal = history::decode_message(
        &json!({"id":"assistant","type":"assistant","time":{"created":1,"completed":2},
        "content":[{"type":"text","text":"Final"}]}),
    )
    .unwrap();
    let mut terminal = std::sync::Arc::new(terminal);
    content::merge_page(&[live.into()], std::slice::from_mut(&mut terminal)).unwrap();
    assert_eq!(terminal.body, "Final");
    assert_eq!(terminal.parts.len(), 1);
    assert!(matches!(&terminal.parts[0],Part::Text(t) if t.provenance==TextProvenance::Closed));
}
#[test]
fn native_and_state_commit_text_while_an_unmarked_nonempty_page_is_partial() {
    for (field, value) in [
        ("native", json!({"item":"committed"})),
        ("state", json!({})),
    ] {
        let mut part = json!({"type":"text","text":"Committed"});
        part[field] = value;
        let message = row(json!([part]));
        assert!(matches!(&message.parts[0],Part::Text(t) if t.provenance==TextProvenance::Closed));
    }
    assert!(
        matches!(&row(json!([{"type":"text","text":"Partial"}])).parts[0],Part::Text(t) if t.provenance==TextProvenance::Partial)
    );
    assert!(
        matches!(&row(json!([{"type":"text","text":""}])).parts[0],Part::Text(t) if t.provenance==TextProvenance::Live)
    );
}
#[test]
fn absent_ordinals_keep_the_sdk_latest_fragment_contract_and_bounds_are_atomic() {
    let mut live = row(json!([]));
    content::apply_text(&mut live, &TextEvent::Start { ordinal: None }).unwrap();
    content::apply_text(
        &mut live,
        &TextEvent::Delta {
            ordinal: None,
            text: "first".into(),
        },
    )
    .unwrap();
    content::apply_text(
        &mut live,
        &TextEvent::End {
            ordinal: None,
            text: "final".into(),
        },
    )
    .unwrap();
    assert_eq!(live.body, "final");
    let prior = live.clone();
    assert!(
        content::apply_text(
            &mut live,
            &TextEvent::Start {
                ordinal: Some(usize::MAX)
            }
        )
        .is_err()
    );
    assert_eq!(live, prior);
    assert_eq!(
        content::apply_text(
            &mut live,
            &TextEvent::End {
                ordinal: Some(0),
                text: "x".repeat(256 * 1024 + 1)
            }
        )
        .unwrap(),
        TextFit::Settlement
    );
    assert_eq!(live.body.len(), 256 * 1024);
    assert!(
        matches!(&live.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial && t.text.len() == 256 * 1024)
    );
}

#[test]
fn live_delta_crossing_256k_bounds_on_utf8_boundary_marks_partial_and_drops_trailing_deltas() {
    let mut live = row(json!([]));
    assert_eq!(
        content::apply_text(&mut live, &event("started", 0, "")).unwrap(),
        TextFit::Applied
    );
    // Leave exactly 2 bytes before the 256 KiB ceiling so a 4-byte emoji cannot fit.
    let prefix = "a".repeat(256 * 1024 - 2);
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, &prefix)).unwrap(),
        TextFit::Applied
    );
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, "🦀é!")).unwrap(),
        TextFit::Settlement
    );
    assert_eq!(live.body, prefix);
    assert!(
        matches!(&live.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial && t.text == prefix)
    );
    // A subsequent 1-byte ASCII delta must NOT stitch past the dropped multi-byte char.
    assert_eq!(
        content::apply_text(&mut live, &event("delta", 0, "!")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(live.body, prefix);
    assert!(matches!(&live.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial));

    // A mid-stream history page carrying the exact truncated prefix must preserve `bounded`
    // so a following short delta still drops instead of stitching past the omitted codepoint.
    let mut page_equal = std::sync::Arc::new(
        history::decode_message(&json!({
            "id": "assistant",
            "type": "assistant",
            "time": {"created": 1},
            "content": [{"type": "text", "text": prefix}]
        }))
        .unwrap(),
    );
    content::merge_page(
        &[live.clone().into()],
        std::slice::from_mut(&mut page_equal),
    )
    .unwrap();
    let mut merged = (*page_equal).clone();
    assert_eq!(
        content::apply_text(&mut merged, &event("delta", 0, "!")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(merged.body, prefix);
    assert!(matches!(&merged.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial));

    // A partial UTF-8 prefix of a delta that crosses 256 KiB keeps complete codepoints only.
    let mut partial_fit = row(json!([]));
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("started", 0, "")).unwrap(),
        TextFit::Applied
    );
    let prefix3 = "b".repeat(256 * 1024 - 3);
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("delta", 0, &prefix3)).unwrap(),
        TextFit::Applied
    );
    // "é" (2 bytes) fits in 3 bytes; "🦀" (4 bytes) does not fit in the remaining 1 byte.
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("delta", 0, "é🦀tail")).unwrap(),
        TextFit::Settlement
    );
    assert_eq!(partial_fit.body, format!("{prefix3}é"));
    assert_eq!(partial_fit.body.len(), 256 * 1024 - 1);
    assert!(
        matches!(&partial_fit.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial)
    );

    // Starting a second fragment when 1 byte remains fits the "\n" separator (exact 256 KiB),
    // its first delta hits the zero-room ceiling without error, and a third fragment starts exhausted.
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("started", 1, "")).unwrap(),
        TextFit::Applied
    );
    assert_eq!(partial_fit.body.len(), 256 * 1024);
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("delta", 1, "overflow")).unwrap(),
        TextFit::Settlement
    );
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("delta", 1, "more")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(
        content::apply_text(&mut partial_fit, &event("started", 2, "")).unwrap(),
        TextFit::Settlement
    );
    assert!(matches!(
        &partial_fit.parts[..],
        [Part::Text(a), Part::Text(b), Part::Text(c)]
            if a.provenance == TextProvenance::Partial
                && b.provenance == TextProvenance::Partial
                && b.text.is_empty()
                && c.provenance == TextProvenance::Partial
                && c.text.is_empty()
    ));
}

#[test]
fn oversized_live_end_bounds_utf8_with_partial_provenance_while_history_stays_fail_closed() {
    let mut live = row(json!([]));
    assert_eq!(
        content::apply_text(&mut live, &event("started", 0, "")).unwrap(),
        TextFit::Applied
    );
    // 256 KiB - 1 bytes of 'a', then a 4-byte emoji + tail: floor_char_boundary keeps 256 KiB - 1.
    let oversized_end = format!("{}🦀tail", "a".repeat(256 * 1024 - 1));
    assert_eq!(
        content::apply_text(&mut live, &event("ended", 0, &oversized_end)).unwrap(),
        TextFit::Settlement
    );
    assert_eq!(live.body.len(), 256 * 1024 - 1);
    assert!(live.body.chars().all(|c| c == 'a'));
    assert!(matches!(&live.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial));

    // Completed history page reconciles the full text (within history::MAX_BYTES) as Closed.
    let mut authoritative = std::sync::Arc::new(
        history::decode_message(&json!({
            "id": "assistant",
            "type": "assistant",
            "time": {"created": 1, "completed": 2},
            "content": [{"type": "text", "text": oversized_end}]
        }))
        .unwrap(),
    );
    content::merge_page(&[live.into()], std::slice::from_mut(&mut authoritative)).unwrap();
    assert_eq!(authoritative.body, oversized_end);
    assert!(
        matches!(&authoritative.parts[0], Part::Text(t) if t.provenance == TextProvenance::Closed)
    );

    // An oversized End matching an already-Closed history fragment does not shrink or reopen it.
    let mut closed_row = (*authoritative).clone();
    assert_eq!(
        content::apply_text(&mut closed_row, &event("ended", 0, &oversized_end)).unwrap(),
        TextFit::Applied
    );
    assert_eq!(closed_row.body, oversized_end);
    assert!(
        matches!(&closed_row.parts[0], Part::Text(t) if t.provenance == TextProvenance::Closed)
    );

    // An oversized End extending a >256 KiB Partial history prefix does not shrink what is already shown.
    let mut partial_history = history::decode_message(&json!({
        "id": "assistant",
        "type": "assistant",
        "time": {"created": 1},
        "content": [{"type": "text", "text": oversized_end}]
    }))
    .unwrap();
    let extended_end = format!("{oversized_end}more");
    assert_eq!(
        content::apply_text(&mut partial_history, &event("ended", 0, &extended_end)).unwrap(),
        TextFit::Settlement
    );
    assert_eq!(partial_history.body, oversized_end);
    assert!(
        matches!(&partial_history.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial)
    );

    // History decode_message and history::check remain strictly fail-closed above MAX_BYTES (8 MiB).
    let huge = "x".repeat(history::MAX_BYTES + 1);
    assert!(
        history::decode_message(&json!({
            "id": "huge",
            "type": "assistant",
            "time": {"created": 1, "completed": 2},
            "content": [{"type": "text", "text": huge}]
        }))
        .is_err()
    );
    let mut overflow_row = row(json!([]));
    overflow_row.body = huge;
    assert!(history::check(&[std::sync::Arc::new(overflow_row)]).is_err());
}

#[test]
fn in_place_text_and_tool_input_deltas_and_single_pass_part_bytes_match_semantics() {
    // Single-text fast path + multi-text fallback path
    let mut single = row(json!([]));
    assert_eq!(
        content::apply_text(&mut single, &event("started", 0, "")).unwrap(),
        TextFit::Applied
    );
    for i in 0..200 {
        let chunk = format!("chunk-{i:03} ");
        assert_eq!(
            content::apply_text(&mut single, &event("delta", 0, &chunk)).unwrap(),
            TextFit::Applied
        );
    }
    let expected: String = (0..200).map(|i| format!("chunk-{i:03} ")).collect();
    assert_eq!(single.body, expected);
    assert!(matches!(&single.parts[..], [Part::Text(t)] if t.text == expected));

    // Multi-part row exercises all part_bytes counters and matches individual accessors.
    let mixed = history::decode_message(&json!({
        "id": "mixed",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": [
            {"type": "reasoning", "text": "thinking deeply"},
            {"type": "text", "text": "final answer"},
            {"type": "tool", "id": "t1", "name": "read", "state": {"status": "completed", "content": [{"type": "text", "text": "tool out"}]}},
            {"type": "shell", "id": "s1", "command": "echo hi", "output": "hi\n"},
            {"type": "subagent_report", "child": "ses-1", "state": "completed", "body": "done"},
            {"type": "system", "description": "sys note"},
            {"type": "skill", "id": "sk1", "skillID": "skill-a", "name": "Skill A"},
            {"type": "file", "id": "f1", "mime": "text/plain", "name": "a.txt"}
        ]
    }))
    .unwrap();
    let pb = content::part_bytes(&mixed.parts);
    assert_eq!(pb.bytes, content::bytes(&mixed.parts));
    assert_eq!(pb.reasoning, content::reasoning_bytes(&mixed.parts));
    assert_eq!(pb.attachment, content::attachment_bytes(&mixed.parts));
    assert_eq!(pb.media, content::media_bytes(&mixed.parts));
    assert_eq!(pb.tool_text, content::tool_text_bytes(&mixed.parts));
    history::check(&[std::sync::Arc::new(mixed)]).unwrap();
}

#[test]
fn content_equal_open_page_keeps_text_closed_after_end() {
    let mut live = row(json!([{"type":"text","text":"done"}]));
    let mut stale = [live.clone().into()];
    content::apply_text(&mut live, &event("ended", 0, "done")).unwrap();
    content::merge_page(&[live.into()], &mut stale).unwrap();
    let merged = std::sync::Arc::make_mut(&mut stale[0]);
    assert_eq!(
        content::apply_text(merged, &event("delta", 0, " replay")).unwrap(),
        TextFit::Drop
    );
    assert_eq!(merged.body, "done");
}

#[test]
fn content_equal_open_page_keeps_reasoning_end_time() {
    let mut live = [row(json!([{"type":"reasoning","text":"done","time":{"created":1}}])).into()];
    let mut stale = live.clone();
    let end = content::ReasoningEvent::End {
        ordinal: 0,
        at: 2,
        text: "done".into(),
    };
    assert_eq!(
        content::apply_reasoning(&mut live, "assistant", &end),
        TextFit::Applied
    );
    content::merge_page(&live, &mut stale).unwrap();
    assert!(matches!(&stale[0].parts[0], Part::Reasoning(r)
        if r.completed == Some(2) && r.provenance == TextProvenance::Closed));
}

#[test]
fn content_unnumbered_delta_cannot_change_completed_history() {
    let mut settled = history::decode_message(&json!({
        "id":"assistant","type":"assistant","time":{"created":1,"completed":2},
        "content":[{"type":"text","text":"done"}]
    }))
    .unwrap();
    let delta = TextEvent::Delta {
        ordinal: None,
        text: "!".into(),
    };
    content::apply_text(&mut settled, &delta).unwrap();
    assert_eq!(settled.body, "done");
}

fn only_tool(message: &Message) -> &content::Tool {
    let [Part::Tool(tool)] = &message.parts[..] else {
        panic!("expected one tool")
    };
    tool
}

fn tool_event(rows: &mut [history::Row], kind: &str, data: Value) {
    let mut totals = history::RowTotals::of_rows(rows);
    let (_, fits) =
        content::apply_tool_checked_with_totals(rows, &mut totals, 0, kind, &data, Some(2));
    assert!(fits);
}

#[test]
fn content_streaming_page_without_input_keeps_live_arguments() {
    let mut live = [row(json!([])).into()];
    tool_event(
        &mut live,
        "session.tool.input.started",
        json!({"id":"t","name":"bash"}),
    );
    let delta = "session.tool.input.delta";
    tool_event(&mut live, delta, json!({"id":"t","delta":"{\"command\":"}));
    let part = json!({"type":"tool","id":"t","name":"bash","state":{"status":"streaming"}});
    let mut page = [row(json!([part])).into()];
    content::merge_page(&live, &mut page).unwrap();
    tool_event(&mut page, delta, json!({"id":"t","delta":"\"fixture\"}"}));
    assert_eq!(only_tool(&page[0]).input, r#"{"command":"fixture"}"#);
}

#[test]
fn content_stale_pending_page_cannot_restart_a_settled_tool() {
    let mut pending = tool();
    pending["state"] = json!({"status":"pending"});
    let mut page = [row(json!([pending])).into()];
    content::merge_page(&[row(json!([tool()])).into()], &mut page).unwrap();
    assert_eq!(only_tool(&page[0]).output, "passive result");
    assert_eq!(only_tool(&page[0]).status, "completed");
}

#[test]
fn content_child_tool_stays_within_its_share_after_dropping_input() {
    let cap = 16 * 1024;
    let message = row(json!([{"type":"tool","id":"t","name":"execute","state":{
        "status":"completed","input":{"code":"x".repeat(cap)},
        "content":[{"type":"text","text":"y".repeat(cap)}]
    }}]));
    let retained = only_tool(&message).with_budget(cap).retained_bytes();
    assert!(retained <= cap, "retained {retained} > {cap}");
}

#[test]
fn content_tool_input_does_not_splice_across_a_rejected_delta() {
    let mut live = [row(json!([])).into()];
    tool_event(
        &mut live,
        "session.tool.input.started",
        json!({"id":"t","name":"write"}),
    );
    let body = "x".repeat(256 * 1024);
    for delta in ["{\"content\":\"", body.as_str(), "\"}"] {
        tool_event(
            &mut live,
            "session.tool.input.delta",
            json!({"id":"t","delta":delta}),
        );
    }
    let shown = only_tool(&live[0]).input.as_str().unwrap();
    assert!(format!("{{\"content\":\"{body}\"}}").starts_with(shown));
}

#[test]
fn content_trimmed_execute_diff_never_shows_a_previous_edit_with_identical_stats() {
    let metadata = |status: &str, patch: &str| {
        json!({
            "toolCalls":[{"tool":"edit","status":"completed"},{"tool":"edit","status":status}],
            "files":[{"file":"a.rs","status":"modified","additions":1,"deletions":1,"patch":patch}]
        })
    };
    let old = "@@ -1 +1 @@\n-old\n+first\n";
    let part = json!({"type":"tool","id":"t","name":"execute","state":{
        "status":"running","input":{"code":"run()"},"metadata":metadata("running", old)
    }});
    let mut live = [row(json!([part])).into()];
    let mut stale = live.clone();
    let new = format!("@@ -1 +1 @@\n-old\n+{}\n", "x".repeat(256 * 1024));
    let progress = json!({"id":"t","metadata":metadata("completed", &new)});
    tool_event(&mut live, "session.tool.progress", progress);
    content::merge_page(&live, &mut stale).unwrap();
    let merged = &only_tool(&stale[0]).metadata;
    assert_eq!(merged["toolCalls"][1]["status"], "completed");
    assert_ne!(merged["files"][0]["patch"].as_str(), Some(old));
}

#[test]
fn content_live_tool_images_share_one_message_budget() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    // A one-pixel GIF with a 100 KiB comment, below the per-event limit.
    let mut gif = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff\x21\xfe".to_vec();
    for _ in 0..400 {
        gif.push(255);
        gif.extend_from_slice(&[b'x'; 255]);
    }
    gif.extend_from_slice(b"\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;");
    let uri = format!("data:image/gif;base64,{}", STANDARD.encode(gif));
    let calls = ["a", "b"].map(|id| {
        json!({"type":"tool","name":"read","id":id,"time":{"ran":1},"state":{"status":"running"}})
    });
    let mut live = [row(json!(calls)).into()];
    for id in ["a", "b"] {
        let data = json!({"id":id,"content":[{"type":"file","mime":"image/gif","uri":uri}]});
        tool_event(&mut live, "session.tool.success", data);
    }
    let mut retained = 0;
    for part in &live[0].parts {
        let Part::Tool(t) = part else { panic!("tool") };
        assert_eq!(t.status, "completed");
        for picture in &t.pictures {
            if let content::PictureSource::Inline(data) = &picture.source {
                retained += data.len();
            }
        }
    }
    assert!((1..=256 * 1024).contains(&retained), "retained {retained}");
}

#[test]
fn review_fragments_lost_unnumbered_start_protects_previous_text_through_end() {
    let mut parts = vec![json!({"type":"reasoning","text":""}); 999];
    parts.push(json!({"type":"text","text":"before"}));
    let mut rows = [row(Value::Array(parts)).into()];
    let mut totals = history::RowTotals::of_rows(&rows);
    let mut apply = |kind: &str, data: Value| {
        let native = json!({"type":format!("session.text.{kind}"),"data":data});
        let Some(Event::Text(_, event)) = wire::decode_native(&native) else {
            panic!("expected native text event")
        };
        let (fit, _) =
            content::apply_text_checked_with_totals(&mut rows, &mut totals, 0, &event).unwrap();
        (fit, rows[0].body.clone())
    };
    let start = apply("started", json!({"assistantMessageID":"assistant"}));
    assert_eq!(start.0, TextFit::Repair);
    let delta = apply(
        "delta",
        json!({"assistantMessageID":"assistant","delta":"new"}),
    );
    let end = apply(
        "ended",
        json!({"assistantMessageID":"assistant","text":"new text"}),
    );
    assert_eq!([delta.1.as_str(), end.1.as_str()], ["before", "before"]);
}

#[test]
fn review_fragments_equal_pending_input_keeps_streaming_deltas() {
    let mut live = [row(json!([])).into()];
    tool_event(
        &mut live,
        "session.tool.input.started",
        json!({"id":"t","name":"read"}),
    );
    let delta = "session.tool.input.delta";
    let prefix = r#"{"filePath":"#;
    tool_event(&mut live, delta, json!({"id":"t","delta":prefix}));
    assert_eq!(only_tool(&live[0]).input, prefix);
    let part =
        json!({"type":"tool","id":"t","name":"read","state":{"status":"pending","input":prefix}});
    let mut page = [row(json!([part])).into()];
    content::merge_page(&live, &mut page).unwrap();
    tool_event(&mut page, delta, json!({"id":"t","delta":"\"a.rs\"}"}));
    assert_eq!(only_tool(&page[0]).input, r#"{"filePath":"a.rs"}"#);
}

#[test]
fn merge_page_needed_and_indexed_merge_preserve_live_rows_without_duplicates() {
    let completed = history::decode_message(&json!({
        "id": "m_done",
        "type": "assistant",
        "time": {"created": 1, "completed": 2},
        "content": [{"type": "text", "text": "finished"}]
    }))
    .unwrap();
    let user_row = history::decode_message(&json!({
        "id": "m_user",
        "type": "user",
        "time": {"created": 1},
        "text": "hello"
    }))
    .unwrap();
    let other_row = history::decode_message(&json!({
        "id": "m_other",
        "type": "assistant",
        "time": {"created": 3},
        "content": [{"type": "text", "text": "other"}]
    }))
    .unwrap();

    let completed_arc: history::Row = completed.into();
    let user_arc: history::Row = user_row.into();
    let other_arc: history::Row = other_row.into();

    // Empty live, completed-only, user-only, or disjoint rows never require cloning for merge.
    assert!(!content::merge_page_needed(&[], &[completed_arc.clone()]));
    assert!(!content::merge_page_needed(
        &[completed_arc.clone(), user_arc.clone()],
        &[completed_arc.clone(), user_arc.clone()]
    ));
    assert!(!content::merge_page_needed(
        &[other_arc.clone()],
        &[completed_arc.clone()]
    ));

    // Overlapping incomplete assistant row triggers merge and preserves live streaming text.
    let live_streaming: history::Row =
        row(json!([{"type": "text", "text": "live progress"}])).into();
    let stale_page_row: history::Row = row(json!([{"type": "text", "text": "live "}])).into();
    let live = vec![completed_arc.clone(), live_streaming];
    let mut page = vec![user_arc.clone(), stale_page_row, completed_arc.clone()];
    assert!(content::merge_page_needed(&live, &page));
    content::merge_page(&live, &mut page).unwrap();
    assert_eq!(page.len(), 3);
    assert_eq!(page[0].id, "m_user");
    assert_eq!(page[1].id, "assistant");
    assert_eq!(page[1].body, "live progress");
    assert_eq!(page[2].id, "m_done");
    assert_eq!(page[2].body, "finished");
}

#[test]
fn merge_page_with_empty_live_still_validates_page_invariants() {
    let dup: history::Row = row(json!([{"type": "text", "text": "hello"}])).into();
    let mut dup_page = vec![dup.clone(), dup];
    assert!(content::merge_page(&[], &mut dup_page).is_err());

    let mut huge = row(json!([]));
    huge.body = "x".repeat(history::MAX_BYTES + 1);
    let mut huge_page = vec![std::sync::Arc::new(huge)];
    assert!(content::merge_page(&[], &mut huge_page).is_err());

    let mut valid_page = vec![row(json!([{"type": "text", "text": "ok"}])).into()];
    content::merge_page(&[], &mut valid_page).unwrap();
    assert_eq!(valid_page[0].body, "ok");
}

#[test]
fn lazy_merge_probe_text_body_and_tool_output_match_empty_parts() {
    let incomplete = |id: &str| -> history::Row {
        let mut msg = row(json!([{"type": "text", "text": "x"}]));
        msg.id = id.into();
        msg.completed = false;
        msg.into()
    };
    let live = vec![incomplete("target")];
    let page = vec![
        incomplete("m0"),
        incomplete("m1"),
        incomplete("m2"),
        incomplete("m3"),
        incomplete("m4"),
        incomplete("target"),
    ];
    assert!(content::merge_page_needed(&live, &page));
    assert!(!content::merge_page_needed(&live, &page[..5]));

    let text_part = |t: &str| {
        content::Part::Text(content::Text::new(
            None,
            t.into(),
            content::TextProvenance::Closed,
        ))
    };
    assert_eq!(content::text_body(&[]), "");
    assert_eq!(content::text_body(&[text_part("")]), "");
    assert_eq!(
        content::text_body(&[text_part("a"), text_part(""), text_part("b")]),
        "a\n\nb"
    );

    let parts = content::decode(&json!({
        "type": "assistant",
        "id": "m_tool",
        "content": [{
            "type": "tool",
            "id": "call_1",
            "name": "bash",
            "state": {
                "status": "completed",
                "content": [
                    {"type": "text", "text": "first"},
                    {"type": "other", "text": "ignored"},
                    {"type": "text", "text": ""},
                    {"type": "text", "text": "last"}
                ]
            }
        }]
    }))
    .unwrap();
    let [content::Part::Tool(tool)] = parts.as_slice() else {
        panic!("expected tool")
    };
    assert_eq!(tool.output, "first\n\nlast");
    assert_eq!(content::tool_text_bytes(&parts), "first\n\nlast".len());
}
