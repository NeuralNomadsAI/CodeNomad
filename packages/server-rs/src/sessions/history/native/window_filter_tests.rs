use super::{
    layout::{LayoutMode, OutlineRequest, OutlineResult},
    preview::{OutlinePreviewRequest, OutlinePreviewResult, read_outline_previews_in_tx},
    project::{ReadError, read_outline_in_tx},
    storage::MESSAGE_LIMIT,
    window::{NavigationTarget, WindowRequest, read_window_in_tx},
    window_filter::WindowFilter,
    window_tests::{BASE_DDL, SPLIT_DDL},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::cell::Cell;

fn database(split: bool) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    if split {
        conn.execute_batch(SPLIT_DDL).unwrap();
    }
    conn
}

fn insert(conn: &Connection, seq: i64, kind: &str, data: Value) {
    conn.execute(
        "INSERT INTO session_message VALUES(?,'s1',?,?,?,?,?)",
        rusqlite::params![format!("m{seq}"), kind, seq, seq, seq, data.to_string()],
    )
    .unwrap();
}

fn hide_all() -> WindowFilter {
    WindowFilter::from_json(&json!({ "hideAllTools": true, "hideReasoning": true, "hideSystem": true })).unwrap()
}

fn read(
    conn: &Connection,
    target: NavigationTarget,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, ReadError> {
    let req = WindowRequest { session_id: "s1".into(), target, reference_files: false, filter: Some(hide_all()) };
    let bytes = read_window_in_tx(conn, &req, None, split, None, cancelled)?;
    Ok(serde_json::from_slice(&bytes).unwrap())
}

fn step(content: Value) -> Value {
    json!({
        "time": { "created": 1, "completed": 2 },
        "tokens": { "input": 5, "output": 7, "reasoning": 0, "cache": { "read": 0, "write": 0 } },
        "cost": 0.25,
        "content": content,
    })
}

fn tool(id: &str) -> Value {
    json!({ "type": "tool", "id": id, "name": "shell", "state": { "status": "completed" } })
}

fn ids(window: &Value) -> Vec<&str> {
    window["messages"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect()
}

#[test]
fn hidden_parts_leave_native_ordinals_and_their_usage_behind() {
    let conn = database(false);
    insert(&conn, 1, "user", json!({ "time": { "created": 1 }, "text": "q" }));
    let first = json!([{ "type": "reasoning", "text": "think" }, tool("t1"), { "type": "text", "text": "answer" }]);
    insert(&conn, 2, "assistant", step(first));
    insert(&conn, 3, "system", json!({ "time": { "created": 1 } }));
    insert(&conn, 4, "assistant", step(json!([tool("t2")])));
    insert(&conn, 5, "assistant", step(json!([{ "type": "text", "text": "done" }])));

    let window = read(&conn, NavigationTarget::Latest, false, &|| false).unwrap();
    assert_eq!(ids(&window), ["m1", "m2", "m5"]);
    assert_eq!(
        window["messages"][1]["content"],
        json!([{ "type": "text", "text": "answer", "partIndex": 2, "textRunOrdinal": 0 }])
    );
    assert_eq!(window["messages"][2]["priorTurnUsage"]["tokens"]["output"], 7);
    assert_eq!(window["messages"][2]["priorTurnUsage"]["cost"], 0.25);
    assert_eq!((&window["older"], &window["newer"]), (&Value::Null, &Value::Null));
}

#[test]
fn a_filter_matching_nothing_stops_at_the_scan_cap_and_keeps_a_way_back() {
    let conn = database(false);
    conn.execute_batch("BEGIN").unwrap();
    insert(&conn, 0, "user", json!({ "time": { "created": 1 } }));
    for seq in 1..=16_390 {
        insert(&conn, seq, "system", json!({ "time": { "created": seq } }));
    }

    let latest = read(&conn, NavigationTarget::Latest, false, &|| false).unwrap();
    assert_eq!(latest["messages"], json!([{ "id": "m7", "type": "idle", "time": { "created": 7 } }]));
    assert_eq!(latest["older"], json!({ "kind": "before", "messageID": "m7" }));
    let before = read(&conn, NavigationTarget::Before { message_id: "m7".into() }, false, &|| false).unwrap();
    assert_eq!(ids(&before), ["m0", "m7"]);

    let calls = Cell::new(0);
    let cancelled = || {
        calls.set(calls.get() + 1);
        calls.get() > 100
    };
    assert!(matches!(read(&conn, NavigationTarget::Latest, false, &cancelled), Err(ReadError::Cancelled)));
}

#[test]
fn split_parts_decide_visibility_and_are_stripped() {
    let conn = database(true);
    let envelope = json!({ "time": { "created": 1, "completed": 2 }, "content": [] });
    insert(&conn, 1, "assistant", envelope.clone());
    insert(&conn, 2, "assistant", envelope);
    let parts = [("m1", 0, tool("t1")), ("m1", 1, json!({ "type": "text", "text": "ok" })), ("m2", 0, tool("t2"))];
    for (message, ordinal, data) in parts {
        conn.execute(
            "INSERT INTO session_part VALUES(?,'s1',?,?,?,1,1,?)",
            rusqlite::params![message, ordinal, data["type"].as_str(), data["id"].as_str(), data.to_string()],
        )
        .unwrap();
    }

    let window = read(&conn, NavigationTarget::Latest, true, &|| false).unwrap();
    assert_eq!(ids(&window), ["m1"]);
    assert_eq!(
        window["messages"][0]["content"],
        json!([{ "type": "text", "text": "ok", "partIndex": 1, "textRunOrdinal": 0 }])
    );
}

#[test]
fn an_oversized_reply_keeps_its_place_and_leaves_the_others_readable() {
    for split in [false, true] {
        let conn = database(split);
        let huge = json!({ "type": "text", "text": "x".repeat(MESSAGE_LIMIT as usize) });
        let done = json!({ "type": "text", "text": "done" });
        insert(&conn, 1, "user", json!({ "time": { "created": 1 }, "text": "q" }));
        insert(&conn, 2, "assistant", step(if split { json!([]) } else { json!([huge]) }));
        if split {
            conn.execute("INSERT INTO session_part VALUES('m2','s1',0,'text',NULL,1,1,?)", [huge.to_string()]).unwrap();
        }
        insert(&conn, 3, "user", json!({ "time": { "created": 1 }, "text": "again" }));
        insert(&conn, 4, "assistant", step(json!([done])));
        insert(&conn, 5, "user", json!({ "time": { "created": 1 }, "text": "undone" }));
        let shown = ["m1", "m2", "m3", "m4"];

        for filter in [None, Some(hide_all())] {
            for reference_files in [false, true] {
                let req = WindowRequest {
                    session_id: "s1".into(),
                    target: NavigationTarget::Latest,
                    reference_files,
                    filter,
                };
                let bytes = read_window_in_tx(&conn, &req, Some("m5"), split, None, &|| false).unwrap();
                let window: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(ids(&window), shown, "split={split} filtered={}", filter.is_some());
                let oversized = &window["messages"][1];
                assert_eq!(oversized["tooLarge"], true);
                assert!(oversized.get("content").is_none());
                assert_eq!(oversized["time"], json!({ "created": 1, "completed": 2 }));
                assert_eq!(window["messages"][3]["content"][0]["text"], "done");
            }
        }

        let req = OutlineRequest {
            session_id: "s1".into(),
            cursor: None,
            start_after: -1,
            known: Vec::new(),
            mode: LayoutMode::Tools,
        };
        let OutlineResult::Outline { entries, .. } =
            read_outline_in_tx(&conn, &req, Some("m5"), split, &|| false).unwrap()
        else {
            panic!("outline blocked, split={split}");
        };
        assert_eq!(entries.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), shown);

        let req = OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec!["m2".into(), "m4".into()] };
        let OutlinePreviewResult::Previews { entries } =
            read_outline_previews_in_tx(&conn, &req, Some("m5"), split, &|| false).unwrap()
        else {
            panic!("previews blocked, split={split}");
        };
        assert_eq!(entries.iter().map(|entry| entry.text.as_str()).collect::<Vec<_>>(), ["", "done"]);
    }
}

#[test]
fn an_outline_stops_reading_parts_once_their_sum_passes_the_limit() {
    let conn = database(true);
    insert(&conn, 1, "assistant", step(json!([])));
    let part = json!({ "type": "text", "text": "x".repeat(MESSAGE_LIMIT as usize / 3) }).to_string();
    for ordinal in 0..3 {
        conn.execute(
            "INSERT INTO session_part VALUES('m1','s1',?,'text',NULL,1,1,?)",
            rusqlite::params![ordinal, part],
        )
        .unwrap();
    }
    // Another session's part, past the limit: reading it would block the whole outline.
    conn.execute("INSERT INTO session_part VALUES('m1','s2',3,'text',NULL,1,1,'{\"type\":\"text\"}')", []).unwrap();

    let req = OutlineRequest {
        session_id: "s1".into(),
        cursor: None,
        start_after: -1,
        known: Vec::new(),
        mode: LayoutMode::Tools,
    };
    let OutlineResult::Outline { entries, .. } = read_outline_in_tx(&conn, &req, None, true, &|| false).unwrap() else {
        panic!("outline blocked");
    };
    assert_eq!(entries.iter().map(|entry| (entry.id.as_str(), entry.text)).collect::<Vec<_>>(), [("m1", 1)]);
}

#[test]
fn filtered_windows_redistribute_unused_budget_near_edges_without_duplicates() {
    let conn = database(false);
    // Odd seqs are visible text steps; even seqs are hidden tool steps.
    for seq in 1..=500i64 {
        let data = if seq % 2 == 1 {
            step(json!([{ "type": "text", "text": "ok" }]))
        } else {
            step(json!([tool(&format!("t{seq}"))]))
        };
        insert(&conn, seq, "assistant", data);
    }

    for (target, first, last, has_older, has_newer) in [
        (NavigationTarget::After { message_id: "m489".into() }, "m101", "m499", true, false),
        (NavigationTarget::After { message_id: "m9".into() }, "m1", "m399", false, true),
        (NavigationTarget::Before { message_id: "m9".into() }, "m1", "m399", false, true),
        (NavigationTarget::Before { message_id: "m489".into() }, "m101", "m499", true, false),
        (NavigationTarget::Around { message_id: "m499".into() }, "m101", "m499", true, false),
        (NavigationTarget::Around { message_id: "m9".into() }, "m1", "m399", false, true),
    ] {
        let label = format!("{target:?}");
        let w = read(&conn, target, false, &|| false).unwrap();
        let shown = ids(&w);
        assert_eq!(shown.len(), 200, "{label}");
        assert_eq!(shown.first().copied(), Some(first), "{label}");
        assert_eq!(shown.last().copied(), Some(last), "{label}");
        let unique: std::collections::HashSet<_> = shown.iter().copied().collect();
        assert_eq!(unique.len(), shown.len(), "duplicate IDs in {label}");
        assert_eq!(!w["older"].is_null(), has_older, "{label}");
        assert_eq!(!w["newer"].is_null(), has_newer, "{label}");
    }
}

#[test]
fn filtered_after_does_not_redistribute_when_forward_side_hits_scan_cap() {
    let conn = database(false);
    for seq in 1..=30i64 {
        insert(&conn, seq, "assistant", step(json!([{ "type": "text", "text": "before" }])));
    }
    insert(&conn, 31, "assistant", step(json!([{ "type": "text", "text": "anchor" }])));
    let cap = super::window_scan::FILTER_MAX_SCAN as i64;
    for seq in 32..=(31 + cap + 20) {
        insert(&conn, seq, "assistant", step(json!([tool(&format!("t{seq}"))])));
    }
    let w = read(&conn, NavigationTarget::After { message_id: "m31".into() }, false, &|| false).unwrap();
    let shown = ids(&w);
    // 16 rows ending at m31 plus 1 hidden boundary shell holding the newer cursor.
    assert_eq!(shown.len(), 17, "shown len={}", shown.len());
    assert_eq!(shown[0], "m16");
    assert_eq!(shown[15], "m31");
    assert!(!w["older"].is_null());
    assert!(!w["newer"].is_null());
}
