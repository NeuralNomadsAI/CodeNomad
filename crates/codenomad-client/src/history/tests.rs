use super::{
    MAX_BYTES,
    bounds::{bound_message, reasoning_bytes},
    decode_target, row_resident_bytes,
};

#[test]
fn reasoning_heavy_windows_keep_the_tail_and_restore_the_requested_anchor() {
    use serde_json::json;
    let text = "R".repeat(90 * 1024);
    let rows: Vec<_> = (0..100)
        .map(|i| {
            json!({
                "id":format!("step-{i}"), "type":"assistant", "time":{"completed":i},
                "content":[{"type":"reasoning","text":text},{"type":"text","text":"Reply"}]
            })
        })
        .collect();
    let payload = json!({"status":"window","latest":true,"messages":rows});
    let latest = decode_target(payload.clone(), &json!({"kind":"latest"})).unwrap();
    assert_eq!(latest.rows.last().unwrap().id, "step-99");
    assert!(latest.older.is_some() && latest.newer.is_none());
    assert!(reasoning_bytes(&latest.rows) <= MAX_BYTES && latest.rows.len() < 100);
    let anchored = decode_target(payload, &json!({"kind":"around","messageID":"step-50"})).unwrap();
    let saved = anchored
        .rows
        .iter()
        .find(|row| row.id == "step-50")
        .unwrap();
    assert!(matches!(&saved.parts[0], crate::content::Part::Reasoning(part) if part.text == text));
    assert!(anchored.older.is_some() && anchored.newer.is_some());
    assert!(reasoning_bytes(&anchored.rows) <= MAX_BYTES);
}

#[test]
fn shell_messages_decode_into_structured_shell_parts_and_preserve_hidden_rows() {
    use crate::content::Part;
    use serde_json::json;

    let payload = json!({
        "status": "window",
        "latest": true,
        "messages": [
            {
                "id": "shell-running",
                "type": "shell",
                "shellID": "shl_running",
                "command": "sleep 30",
                "status": "running",
                "time": { "created": 1000 }
            },
            {
                "id": "shell-success",
                "type": "shell",
                "shellID": "shl_success",
                "command": "echo SHELL_MODE_OK",
                "status": "exited",
                "exit": 0,
                "output": { "output": "SHELL_MODE_OK\n", "cursor": 14, "size": 14, "truncated": false },
                "time": { "created": 2000, "completed": 2200 }
            },
            {
                "id": "shell-failed",
                "type": "shell",
                "shellID": "shl_failed",
                "command": "grep missing /tmp/x",
                "status": "exited",
                "exit": 2,
                "output": { "output": "grep: /tmp/x: No such file\n" },
                "time": { "created": 3000, "completed": 3400 }
            },
            {
                "id": "shell-killed",
                "type": "shell",
                "command": "long-task",
                "status": "killed",
                "time": { "created": 4000, "completed": 4100 }
            },
            {
                "id": "shell-timeout",
                "type": "shell",
                "command": "hang",
                "status": "timeout",
                "output": { "output": "partial\n" },
                "time": { "created": 5000, "completed": 6000 }
            },
            { "id": "hid-syn", "type": "synthetic", "text": "internal notice" },
            { "id": "hid-idle", "type": "idle" },
            { "id": "hid-skill", "type": "skill", "text": "skill payload" }
        ]
    });

    let page = decode_target(payload, &json!({"kind": "latest"})).unwrap();
    assert_eq!(page.rows.len(), 8);

    let running = &page.rows[0];
    assert_eq!(running.role, "shell");
    assert!(!running.completed);
    let [Part::Shell(shell)] = running.parts.as_slice() else {
        panic!("expected Part::Shell on running shell row");
    };
    assert_eq!(shell.command, "sleep 30");
    assert_eq!(shell.status, "running");
    assert_eq!(shell.exit, None);
    assert_eq!(shell.output, None);
    assert_eq!(shell.created, Some(1000));
    assert_eq!(shell.completed, None);
    let running_tool = shell.as_tool(&running.id, None);
    assert_eq!(running_tool.name, "shell");
    assert_eq!(running_tool.status, "running");
    assert_eq!(running_tool.part_index, None);
    assert_eq!(running_tool.input, json!({"command": "sleep 30"}));
    assert_eq!(running_tool.metadata, json!({}));

    let success = &page.rows[1];
    assert!(success.completed);
    let [Part::Shell(shell)] = success.parts.as_slice() else {
        panic!("expected Part::Shell on succeeded shell row");
    };
    assert_eq!(shell.exit, Some(0));
    assert_eq!(shell.output.as_deref(), Some("SHELL_MODE_OK\n"));
    let ok_tool = shell.as_tool(&success.id, None);
    assert_eq!(ok_tool.status, "completed");
    assert_eq!(ok_tool.output, "SHELL_MODE_OK\n");
    assert_eq!(ok_tool.metadata["output"], "SHELL_MODE_OK\n");
    assert_eq!(ok_tool.started, Some(2000));
    assert_eq!(ok_tool.ended, Some(2200));

    let failed = &page.rows[2];
    assert!(failed.completed);
    let [Part::Shell(shell)] = failed.parts.as_slice() else {
        panic!("expected Part::Shell on failed shell row");
    };
    assert_eq!(shell.exit, Some(2));
    let err_tool = shell.as_tool(&failed.id, Some("Command exited with code 2".into()));
    assert_eq!(err_tool.status, "error");
    assert_eq!(err_tool.error, "Command exited with code 2");
    assert_eq!(err_tool.output, "");
    assert_eq!(err_tool.metadata["output"], "grep: /tmp/x: No such file\n");

    let killed = &page.rows[3];
    assert!(killed.completed);
    assert!(matches!(killed.parts.as_slice(), [Part::Shell(s)] if s.status == "killed"));

    let timed_out = &page.rows[4];
    assert!(timed_out.completed);
    assert!(matches!(
        timed_out.parts.as_slice(),
        [Part::Shell(s)] if s.status == "timeout" && s.output.as_deref() == Some("partial\n")
    ));

    // Normal hidden rows never decode into Part::Shell.
    for row in &page.rows[5..] {
        assert!(
            !row.parts.iter().any(|p| matches!(p, Part::Shell(_))),
            "non-shell row {} must not decode Part::Shell",
            row.role
        );
    }

    // Bounding a shell row preserves its body and truncates Part::Shell cleanly within budget.
    let bounded = bound_message(success, 512);
    assert_eq!(bounded.role, "shell");
    assert!(!bounded.body.is_empty());
    assert!(row_resident_bytes(&bounded) <= 512);
}

#[test]
fn stored_size_and_retained_bytes_match_without_mutating_rows() {
    use serde_json::json;
    for row in [
        json!({
            "id": "msg_1",
            "type": "assistant",
            "content": [{"type": "text", "id": "inner_id", "text": "hello"}],
            "time": {"created": 1}
        }),
        json!({
            "id": "msg_2",
            "content": [{"type": "text", "text": "only id"}]
        }),
        json!({
            "type": "user",
            "text": "only type"
        }),
        json!({
            "content": [{"type": "text", "text": "neither"}]
        }),
    ] {
        let mut without_identity = row.clone();
        let map = without_identity.as_object_mut().unwrap();
        map.remove("id");
        map.remove("type");
        let expected = serde_json::to_vec(&without_identity).unwrap().len();
        assert_eq!(super::decode::stored_size(&row).unwrap(), expected);
        assert_eq!(row["content"], without_identity["content"]);
    }
    assert!(super::decode::stored_size(&json!(["not-an-object"])).is_err());

    let page = super::decode(json!({
        "status": "window",
        "latest": true,
        "messages": [
            {
                "id": "m_1",
                "type": "assistant",
                "time": {"created": 1, "completed": 2},
                "content": [
                    {"type": "reasoning", "text": "thinking"},
                    {"type": "text", "text": "answer"},
                    {
                        "type": "tool",
                        "id": "call_1",
                        "name": "read",
                        "state": {
                            "status": "completed",
                            "input": {"path": "a.rs"},
                            "content": [{"type": "text", "text": "file body"}]
                        }
                    }
                ]
            },
            {
                "id": "m_2",
                "type": "shell",
                "command": "echo hi",
                "status": "completed",
                "output": {"output": "hi\n"}
            }
        ]
    }))
    .unwrap();
    let expected_retained = page.rows.iter().fold(0usize, |total, row| {
        total.saturating_add(
            size_of::<crate::Message>()
                + row.id.len()
                + row.role.len()
                + row.body.len()
                + crate::content::bytes(&row.parts)
                + crate::content::tool_text_bytes(&row.parts)
                + crate::content::media_bytes(&row.parts),
        )
    });
    assert_eq!(super::retained_bytes(&page.rows), expected_retained);
}
