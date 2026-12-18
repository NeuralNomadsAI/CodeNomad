use crate::{
    content::{self, ToolFit},
    history::{self, RowTotals},
};
use serde_json::json;
use std::sync::Arc;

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
