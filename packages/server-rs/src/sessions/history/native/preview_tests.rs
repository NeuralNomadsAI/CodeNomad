use super::{
    preview::{OutlinePreviewRequest, OutlinePreviewResult, read_outline_previews_in_tx},
    preview_parse::{BoundedPreview, PREVIEW_UTF16_LIMIT, PreviewBudget, truncate_utf16},
    storage::MESSAGE_LIMIT,
    window_tests::{BASE_DDL, SPLIT_DDL},
};
use rusqlite::Connection;
use serde_json::json;

fn setup_conn(split: bool) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    if split {
        conn.execute_batch(SPLIT_DDL).unwrap();
    }
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,1,1)", []).unwrap();
    conn
}

fn preview(conn: &Connection, id: &str, boundary: Option<&str>, split: bool) -> (String, String) {
    let req = OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec![id.into()] };
    let OutlinePreviewResult::Previews { entries } =
        read_outline_previews_in_tx(conn, &req, boundary, split, &|| false).unwrap()
    else {
        panic!("expected previews for {id}");
    };
    assert_eq!(entries.len(), 1);
    (entries[0].text.clone(), entries[0].tools.clone())
}

#[test]
fn subagent_preview_pairs_background_reports_inline_and_split() {
    for split in [false, true] {
        let conn = setup_conn(split);
        let launch_parts = json!([
            {
                "type": "tool",
                "id": "call-bg-1",
                "name": "subagent",
                "time": { "ran": 10 },
                "state": {
                    "status": "completed",
                    "input": { "prompt": "Audit \"auth\" flow" },
                    "metadata": { "sessionID": "child_a", "status": "running" },
                    "content": [{ "type": "text", "text": "Launch acknowledgement" }]
                }
            },
            {
                "type": "tool",
                "id": "call-bg-2",
                "name": "opencode_task",
                "time": { "ran": 15 },
                "state": {
                    "status": "completed",
                    "input": { "prompt": "Legacy check" },
                    "metadata": { "sessionId": "child_b", "status": "running" },
                    "output": "Another launch ack"
                }
            }
        ]);
        if split {
            conn.execute(
                "INSERT INTO session_message VALUES('m1','s1','assistant',1,10,10,?)",
                [json!({ "time": { "created": 10 }, "content": [{}, {}] }).to_string()],
            )
            .unwrap();
            for (ord, part) in launch_parts.as_array().unwrap().iter().enumerate() {
                conn.execute(
                    "INSERT INTO session_part VALUES('m1','s1',?,'tool',?,10,10,?)",
                    rusqlite::params![ord as i64, part["id"].as_str().unwrap(), part.to_string()],
                )
                .unwrap();
            }
        } else {
            conn.execute(
                "INSERT INTO session_message VALUES('m1','s1','assistant',1,10,10,?)",
                [json!({ "time": { "created": 10 }, "content": launch_parts }).to_string()],
            )
            .unwrap();
        }

        // Before reports arrive: prompt only, never the launch acknowledgement.
        let (_, pending_tools) = preview(&conn, "m1", None, split);
        assert!(pending_tools.contains("**Prompt**\n\nAudit \"auth\" flow"));
        assert!(pending_tools.contains("**Prompt**\n\nLegacy check"));
        assert!(!pending_tools.contains("Launch acknowledgement"));
        assert!(!pending_tools.contains("Another launch ack"));

        // Key order puts "text" before "time" to verify deferred timestamp attachment.
        let modern_report = "{\"text\":\"<background-result kind=\\\"subagent\\\" sessionID=\\\"child_a\\\" state=\\\"completed\\\" description=\\\"desc\\\">\\nFound 2 bugs\\n</background-result>\",\"time\":{\"created\":20}}";
        let legacy_report = json!({
            "time": { "created": 25 },
            "content": [{ "type": "text", "text": "<subagent sessionID=\"child_b\" state=\"completed\">\nAll green\n</subagent>" }]
        })
        .to_string();
        conn.execute("INSERT INTO session_message VALUES('r1','s1','synthetic',2,20,20,?)", [modern_report]).unwrap();
        conn.execute("INSERT INTO session_message VALUES('r2','s1','synthetic',3,25,25,?)", [legacy_report]).unwrap();

        let (_, tools) = preview(&conn, "m1", None, split);
        assert!(tools.contains("**Prompt**\n\nAudit \"auth\" flow\n\n**Output**\n\nFound 2 bugs"), "{tools}");
        assert!(tools.contains("**Prompt**\n\nLegacy check\n\n**Output**\n\nAll green"), "{tools}");
        assert!(!tools.contains("Launch acknowledgement"));
        assert!(!tools.contains("Another launch ack"));

        // Revert boundary before r2 hides legacy_report while keeping modern_report.
        let (_, reverted) = preview(&conn, "m1", Some("r2"), split);
        assert!(reverted.contains("Found 2 bugs"), "{reverted}");
        assert!(!reverted.contains("All green"), "{reverted}");
    }
}

#[test]
fn subagent_preview_skips_oversized_reports_and_handles_foreground_and_errors() {
    let conn = setup_conn(false);
    let oversized_pad = "x".repeat(MESSAGE_LIMIT as usize + 64);
    conn.execute(
        "INSERT INTO session_message VALUES('m1','s1','assistant',1,10,10,?)",
        [json!({
            "time": { "created": 10 },
            "content": [
                {
                    "type": "tool",
                    "id": "bg-over",
                    "name": "subagent",
                    "state": {
                        "status": "completed",
                        "input": { "prompt": "Wait for huge report" },
                        "metadata": { "sessionID": "child_big", "status": "running" },
                        "content": [{ "type": "text", "text": "Ignored ack" }]
                    }
                },
                {
                    "type": "tool",
                    "id": "fg-ok",
                    "name": "task",
                    "state": {
                        "status": "completed",
                        "input": { "prompt": "Summarize" },
                        "output": "Short summary"
                    }
                },
                {
                    "type": "tool",
                    "id": "fg-err",
                    "name": "subagent",
                    "state": {
                        "status": "error",
                        "input": { "prompt": "Run failing check" },
                        "error": { "message": "Timed out" }
                    }
                }
            ]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('r-big','s1','synthetic',2,20,20,?)",
        [format!("{{\"time\":{{\"created\":20}},\"text\":\"<background-result kind=\\\"subagent\\\" sessionID=\\\"child_big\\\" state=\\\"completed\\\">\\n{oversized_pad}\\n</background-result>\"}}")],
    )
    .unwrap();

    let (_, tools) = preview(&conn, "m1", None, false);
    assert!(tools.contains("**Prompt**\n\nWait for huge report"));
    assert!(!tools.contains("Ignored ack"));
    assert!(tools.contains("**Prompt**\n\nSummarize\n\n**Output**\n\nShort summary"));
    assert!(tools.contains("**Prompt**\n\nRun failing check\n\n**Output**\n\nTimed out"));
}

#[test]
fn subagent_preview_separates_reused_child_boundaries_and_reserves_output_budget() {
    let conn = setup_conn(false);
    let long_prompt = "🚀".repeat(PREVIEW_UTF16_LIMIT);
    conn.execute(
        "INSERT INTO session_message VALUES('m1','s1','assistant',1,10,30,?)",
        [json!({
            "time": { "created": 10 },
            "content": [
                {
                    "type": "tool",
                    "id": "l1",
                    "name": "opencode_task",
                    "time": { "ran": 10 },
                    "state": {
                        "status": "completed",
                        "input": { "prompt": "First pass" },
                        "metadata": { "sessionId": "child_same", "status": "running" }
                    }
                },
                {
                    "type": "tool",
                    "id": "l2",
                    "name": "opencode_task",
                    "time": { "ran": 30 },
                    "state": {
                        "status": "completed",
                        "input": { "prompt": long_prompt },
                        "metadata": { "sessionId": "child_same", "status": "running" }
                    }
                }
            ]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('r1','s1','synthetic',2,20,20,?)",
        [json!({
            "time": { "created": 20 },
            "text": "<subagent sessionID=\"child_same\" state=\"completed\">\nFirst report\n</subagent>"
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('r2','s1','synthetic',3,40,40,?)",
        [json!({
            "time": { "created": 40 },
            "text": "<subagent sessionID=\"child_same\" state=\"completed\">\nSecond report\n</subagent>"
        })
        .to_string()],
    )
    .unwrap();

    let (_, tools) = preview(&conn, "m1", None, false);
    assert!(tools.contains("**Prompt**\n\nFirst pass\n\n**Output**\n\nFirst report"), "{tools}");
    assert!(tools.contains("**Output**\n\nSecond report"), "{tools}");
    assert!(tools.encode_utf16().count() <= PREVIEW_UTF16_LIMIT);
}

#[test]
fn bounded_preview_and_truncate_respect_ascii_and_utf16_limits() {
    let exact = "a".repeat(PREVIEW_UTF16_LIMIT);
    let over = "a".repeat(PREVIEW_UTF16_LIMIT + 10);
    let ascii_then_emoji = format!("{exact}😀");
    let straddles = format!("{}😀", "a".repeat(PREVIEW_UTF16_LIMIT - 1));
    assert_eq!(truncate_utf16(&exact, PREVIEW_UTF16_LIMIT), exact);
    assert_eq!(truncate_utf16(&over, PREVIEW_UTF16_LIMIT), exact);
    assert_eq!(truncate_utf16(&ascii_then_emoji, PREVIEW_UTF16_LIMIT), exact);
    assert_eq!(truncate_utf16(&straddles, PREVIEW_UTF16_LIMIT), "a".repeat(PREVIEW_UTF16_LIMIT - 1));

    let mut preview = BoundedPreview::default();
    preview.append(&straddles);
    assert_eq!(preview.utf16_len, PREVIEW_UTF16_LIMIT - 1);
    assert_eq!(preview.buf, "a".repeat(PREVIEW_UTF16_LIMIT - 1));
    preview.append("x");
    assert_eq!(preview.utf16_len, PREVIEW_UTF16_LIMIT);
    assert!(preview.buf.ends_with('\n') && !preview.buf.ends_with("\n\n"));

    let mut emoji_after = BoundedPreview::default();
    emoji_after.append(&ascii_then_emoji);
    assert_eq!(emoji_after.buf, exact);
    assert_eq!(emoji_after.utf16_len, PREVIEW_UTF16_LIMIT);
}

#[test]
fn preview_budget_matches_separator_emoji_and_tail_kept() {
    let mut budget = PreviewBudget::default();
    assert!(!budget.take(""));
    assert!(budget.take(&format!("{}😀", "a".repeat(PREVIEW_UTF16_LIMIT - 1))));
    assert_eq!(budget.utf16_len, PREVIEW_UTF16_LIMIT - 1);
    assert!(!budget.exhausted());
    assert!(budget.take("x"));
    assert_eq!(budget.utf16_len, PREVIEW_UTF16_LIMIT);
    assert!(!budget.exhausted());
    assert!(budget.take("y"));
    assert!(budget.exhausted());
    assert!(!budget.take("z"));
}

#[test]
fn subagent_preview_separates_cross_message_reused_child_inline_and_split() {
    for split in [false, true] {
        let conn = setup_conn(split);
        let p1 = json!({
            "type": "tool",
            "id": "l1",
            "name": "subagent",
            "time": { "ran": 10 },
            "state": {
                "status": "completed",
                "input": { "prompt": "First turn" },
                "metadata": { "sessionID": "child_cross", "status": "running" }
            }
        });
        let p2 = json!({
            "type": "tool",
            "id": "l2",
            "name": "subagent",
            "time": { "ran": 30 },
            "state": {
                "status": "completed",
                "input": { "prompt": "Second turn" },
                "metadata": { "sessionID": "child_cross", "status": "running" }
            }
        });
        if split {
            conn.execute(
                "INSERT INTO session_message VALUES('m1','s1','assistant',1,10,10,?)",
                [json!({ "time": { "created": 10 }, "content": [{}] }).to_string()],
            )
            .unwrap();
            conn.execute("INSERT INTO session_part VALUES('m1','s1',0,'tool','l1',10,10,?)", [p1.to_string()]).unwrap();
            conn.execute(
                "INSERT INTO session_message VALUES('m2','s1','assistant',3,30,30,?)",
                [json!({ "time": { "created": 30 }, "content": [{}] }).to_string()],
            )
            .unwrap();
            conn.execute("INSERT INTO session_part VALUES('m2','s1',0,'tool','l2',30,30,?)", [p2.to_string()]).unwrap();
        } else {
            conn.execute(
                "INSERT INTO session_message VALUES('m1','s1','assistant',1,10,10,?)",
                [json!({ "time": { "created": 10 }, "content": [p1] }).to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO session_message VALUES('m2','s1','assistant',3,30,30,?)",
                [json!({ "time": { "created": 30 }, "content": [p2] }).to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO session_message VALUES('r1','s1','synthetic',2,20,20,?)",
            [json!({
                "time": { "created": 20 },
                "text": "<background-result kind=\"subagent\" sessionID=\"child_cross\" state=\"completed\">\nFirst result\n</background-result>"
            })
            .to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_message VALUES('r2','s1','synthetic',4,40,40,?)",
            [json!({
                "time": { "created": 40 },
                "text": "<background-result kind=\"subagent\" sessionID=\"child_cross\" state=\"completed\">\nSecond result\n</background-result>"
            })
            .to_string()],
        )
        .unwrap();

        let (_, m1_tools) = preview(&conn, "m1", None, split);
        assert!(m1_tools.contains("First result") && !m1_tools.contains("Second result"), "{m1_tools}");
        let (_, m2_tools) = preview(&conn, "m2", None, split);
        assert!(m2_tools.contains("Second result") && !m2_tools.contains("First result"), "{m2_tools}");
    }
}

#[test]
fn subagent_preview_edge_cases_timestamps_ids_errors_and_budget() {
    let conn = setup_conn(true);
    let oversized_id = "c".repeat(300);
    let long_prompt = "p".repeat(PREVIEW_UTF16_LIMIT);
    let long_output = "o".repeat(PREVIEW_UTF16_LIMIT);
    let msg = json!({
        "content": [
            {
                "type": "tool",
                "id": "no-ts",
                "name": "subagent",
                "state": {
                    "status": "completed",
                    "input": { "prompt": "No timestamp" },
                    "metadata": { "sessionID": "child_nots", "status": "running" }
                }
            },
            {
                "type": "tool",
                "id": "bad-id",
                "name": "subagent",
                "time": { "ran": 10 },
                "state": {
                    "status": "completed",
                    "input": { "prompt": "Bad id blocks fallback" },
                    "metadata": { "sessionId": oversized_id, "sessionID": "child_fallback", "status": "running" },
                    "content": [{ "type": "text", "text": "Ack must stay hidden" }]
                }
            },
            {
                "type": "tool",
                "id": "empty-camel",
                "name": "subagent",
                "time": { "ran": 10 },
                "state": {
                    "status": "completed",
                    "input": { "prompt": "Empty camel falls back" },
                    "metadata": { "sessionId": "", "sessionID": "child_fallback", "status": "running" }
                }
            },
            {
                "type": "tool",
                "id": "err-str",
                "name": "subagent",
                "state": {
                    "status": "error",
                    "input": { "prompt": "Plain error" },
                    "error": "Boom"
                }
            },
            {
                "type": "tool",
                "id": "dup-state",
                "name": "subagent",
                "state": {
                    "status": "error",
                    "input": { "prompt": "Stale prompt" },
                    "error": "Stale error"
                }
            }
        ]
    });
    // Raw JSON with duplicate `"state": null` reset on dup-state.
    let dup_raw = r#"{"type":"tool","id":"dup-state","name":"subagent","state":{"status":"error","input":{"prompt":"Old"},"error":"OldErr"},"state":null}"#;
    conn.execute("INSERT INTO session_message VALUES('m1','s1','assistant',1,10,10,?)", [msg.to_string()]).unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('r-nots','s1','synthetic',2,20,20,?)",
        [json!({
            "time": { "created": 20 },
            "text": "<background-result kind=\"subagent\" sessionID=\"child_nots\" state=\"completed\">\nUnrelated\n</background-result>"
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('r-fb','s1','synthetic',3,20,20,?)",
        [json!({
            "time": { "created": 20 },
            "text": "<background-result kind=\"subagent\" sessionID=\"child_fallback\" state=\"completed\">\nFallback report\n</background-result>"
        })
        .to_string()],
    )
    .unwrap();
    // Oversized synthetic row in split storage is skipped cleanly.
    let oversized_pad = "x".repeat(MESSAGE_LIMIT as usize + 64);
    conn.execute(
        "INSERT INTO session_message VALUES('r-big','s1','synthetic',4,25,25,?)",
        [format!("{{\"time\":{{\"created\":25}},\"text\":\"<background-result kind=\\\"subagent\\\" sessionID=\\\"child_fallback\\\" state=\\\"completed\\\">\\n{oversized_pad}\\n</background-result>\"}}")],
    )
    .unwrap();
    let (_, tools) = preview(&conn, "m1", None, true);
    assert!(tools.contains("**Prompt**\n\nNo timestamp") && !tools.contains("Unrelated"), "{tools}");
    assert!(tools.contains("Bad id blocks fallback") && !tools.contains("Ack must stay hidden"), "{tools}");
    assert!(tools.contains("**Prompt**\n\nEmpty camel falls back\n\n**Output**\n\nFallback report"), "{tools}");
    assert!(tools.contains("**Prompt**\n\nPlain error\n\n**Output**\n\nBoom"), "{tools}");

    // Duplicate state reset clears previous state cleanly.
    conn.execute(
        "INSERT INTO session_message VALUES('m-dup','s1','assistant',5,30,30,?)",
        [format!("{{\"time\":{{\"created\":30}},\"content\":[{dup_raw}]}}")],
    )
    .unwrap();
    let (_, dup_tools) = preview(&conn, "m-dup", None, true);
    assert!(!dup_tools.contains("OldErr") && !dup_tools.contains("Old"), "{dup_tools}");

    // Long-prompt foreground subagent leaves room in ContentArraySeed for a following tool.
    conn.execute(
        "INSERT INTO session_message VALUES('m-mix','s1','assistant',6,40,40,?)",
        [json!({
            "time": { "created": 40 },
            "content": [
                {
                    "type": "tool",
                    "id": "fg-long",
                    "name": "task",
                    "state": {
                        "status": "completed",
                        "input": { "prompt": long_prompt },
                        "output": "Short result"
                    }
                },
                {
                    "type": "tool",
                    "id": "after-tool",
                    "name": "bash",
                    "state": { "status": "completed", "title": "Followup", "output": "ok" }
                }
            ]
        })
        .to_string()],
    )
    .unwrap();
    let (_, mix_tools) = preview(&conn, "m-mix", None, false);
    assert!(mix_tools.contains("Short result"), "{mix_tools}");
    assert!(mix_tools.contains("**bash**"), "second tool must not be dropped: {mix_tools}");

    // Empty-prompt subagent with long output fills Output up to 4096 UTF-16 units.
    conn.execute(
        "INSERT INTO session_message VALUES('m-empty-p','s1','assistant',7,50,50,?)",
        [json!({
            "time": { "created": 50 },
            "content": [
                {
                    "type": "tool",
                    "id": "fg-empty-p",
                    "name": "subagent",
                    "state": {
                        "status": "completed",
                        "input": { "prompt": "" },
                        "output": long_output
                    }
                }
            ]
        })
        .to_string()],
    )
    .unwrap();
    let (_, empty_p_tools) = preview(&conn, "m-empty-p", None, false);
    assert!(empty_p_tools.starts_with("**Output**\n\n"));
    assert_eq!(empty_p_tools.encode_utf16().count(), PREVIEW_UTF16_LIMIT);
}
