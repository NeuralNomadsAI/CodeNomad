use super::{
    binding::{CachedCandidate, EndpointKey, blobs_dir_from_env},
    binding_cache,
    media::{LimitCheck, check_and_normalize_json, check_limit},
    preview::{OutlinePreviewRequest, OutlinePreviewResult, read_outline_previews_in_tx},
    project::ReadError,
    storage::{MESSAGE_LIMIT, open_readonly, storage_directory},
    user_files::USER_FILE_BYTES,
    window::{NavigationTarget, WindowRequest, read_window_in_tx},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

const BASE_DDL: &str = "
CREATE TABLE session_v2(
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT,
  directory TEXT NOT NULL, revert TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL
);
CREATE TABLE session_message(
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL
);
CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
";

const SPLIT_DDL: &str = "
CREATE TABLE session_part(
  message_id TEXT NOT NULL, session_id TEXT NOT NULL, ordinal INTEGER NOT NULL,
  type TEXT NOT NULL, call_id TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL,
  data TEXT NOT NULL, PRIMARY KEY(message_id, ordinal)
);
";

const BLOB_DDL: &str = "
CREATE TABLE blob_v2(
  id TEXT PRIMARY KEY, session_id TEXT, hash TEXT NOT NULL, mime TEXT NOT NULL, bytes INTEGER NOT NULL
);
CREATE TABLE blob_ref_v2(
  session_id TEXT NOT NULL, message_id TEXT NOT NULL, blob_id TEXT NOT NULL, seq INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE blob(hash TEXT PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE blob_ref(session_id TEXT NOT NULL, message_id TEXT NOT NULL, hash TEXT NOT NULL);
";

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(label: &str) -> Self {
        let dir = crate::shared::test_dir(&format!("cn-native-win-{label}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dunce::canonicalize(&dir).unwrap())
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read_window(
    conn: &Connection,
    session_id: &str,
    target: NavigationTarget,
    reference_files: bool,
    boundary: Option<&str>,
    split: bool,
    blobs_dir: Option<&Path>,
) -> Result<Value, ReadError> {
    let req = WindowRequest { session_id: session_id.into(), target, reference_files };
    let bytes = read_window_in_tx(conn, &req, boundary, split, blobs_dir, &|| false)?;
    Ok(serde_json::from_slice(&bytes).unwrap())
}

#[test]
fn window_targets_latest_oldest_around_before_after_and_empty() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('empty','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    for seq in 0..250i64 {
        let kind = if seq % 2 == 0 { "user" } else { "assistant" };
        let data = json!({
            "time": { "created": 1000 + seq },
            "text": format!("msg-{seq}"),
            "priorGapUsage": { "cost": 1 },
            "priorGapAfter": "m0"
        });
        conn.execute(
            "INSERT INTO session_message VALUES(?,'s1',?,?,?,?,?)",
            rusqlite::params![format!("m{seq}"), kind, seq, 1000 + seq, 1000 + seq, data.to_string()],
        )
        .unwrap();
    }

    let latest = read_window(&conn, "s1", NavigationTarget::Latest, false, None, false, None).unwrap();
    assert_eq!(latest["status"], "window");
    let msgs = latest["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 200);
    assert_eq!(msgs[0]["id"], "m50");
    assert_eq!(msgs[199]["id"], "m249");
    assert_eq!(latest["older"], json!({ "kind": "before", "messageID": "m50" }));
    assert_eq!(latest["newer"], Value::Null);
    assert_eq!(latest["latest"], true);
    assert!(latest.get("userFiles").is_none());
    assert!(msgs[0].get("priorGapUsage").is_none());
    assert!(msgs[0].get("priorGapAfter").is_none());

    let oldest = read_window(&conn, "s1", NavigationTarget::Oldest, false, None, false, None).unwrap();
    let o_msgs = oldest["messages"].as_array().unwrap();
    assert_eq!(o_msgs.len(), 200);
    assert_eq!(o_msgs[0]["id"], "m0");
    assert_eq!(o_msgs[199]["id"], "m199");
    assert_eq!(oldest["older"], Value::Null);
    assert_eq!(oldest["newer"], json!({ "kind": "after", "messageID": "m199" }));
    assert_eq!(oldest["latest"], false);

    let around =
        read_window(&conn, "s1", NavigationTarget::Around { message_id: "m120".into() }, false, None, false, None)
            .unwrap();
    let a_msgs = around["messages"].as_array().unwrap();
    assert_eq!(a_msgs.len(), 200);
    assert_eq!(a_msgs[0]["id"], "m40");
    assert_eq!(a_msgs[80]["id"], "m120");
    assert_eq!(a_msgs[199]["id"], "m239");

    let before =
        read_window(&conn, "s1", NavigationTarget::Before { message_id: "m200".into() }, false, None, false, None)
            .unwrap();
    let b_msgs = before["messages"].as_array().unwrap();
    assert_eq!(b_msgs.len(), 200);
    assert_eq!(b_msgs[0]["id"], "m16");
    assert_eq!(b_msgs[184]["id"], "m200");
    assert_eq!(b_msgs[199]["id"], "m215");

    let after =
        read_window(&conn, "s1", NavigationTarget::After { message_id: "m30".into() }, false, None, false, None)
            .unwrap();
    let f_msgs = after["messages"].as_array().unwrap();
    assert_eq!(f_msgs.len(), 200);
    assert_eq!(f_msgs[0]["id"], "m15");
    assert_eq!(f_msgs[15]["id"], "m30");
    assert_eq!(f_msgs[199]["id"], "m214");

    let empty = read_window(&conn, "empty", NavigationTarget::Latest, true, None, false, None).unwrap();
    assert_eq!(
        empty,
        json!({
            "status": "window",
            "messages": [],
            "older": null,
            "newer": null,
            "resume": { "kind": "latest" },
            "latest": true,
            "userFiles": "reference-v1"
        })
    );
}

#[test]
fn window_missing_anchor_and_revert_boundary() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    for seq in 0..5i64 {
        conn.execute(
            "INSERT INTO session_message VALUES(?,'s1','user',?,?,?,?)",
            rusqlite::params![format!("m{seq}"), seq, seq, seq, json!({ "time": { "created": seq } }).to_string()],
        )
        .unwrap();
    }

    let missing =
        read_window(&conn, "s1", NavigationTarget::Around { message_id: "nope".into() }, false, None, false, None)
            .unwrap();
    assert_eq!(missing, json!({ "status": "blocked", "reason": "anchor_missing" }));

    // Reverted at m3: m0..m2 visible, m3/m4 hidden.
    let reverted = read_window(&conn, "s1", NavigationTarget::Latest, false, Some("m3"), false, None).unwrap();
    let ids: Vec<&str> = reverted["messages"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["m0", "m1", "m2"]);

    let hidden_anchor =
        read_window(&conn, "s1", NavigationTarget::Around { message_id: "m3".into() }, false, Some("m3"), false, None)
            .unwrap();
    assert_eq!(hidden_anchor, json!({ "status": "blocked", "reason": "anchor_missing" }));

    // Missing revert boundary row leaves the full sequence visible.
    let missing_boundary =
        read_window(&conn, "s1", NavigationTarget::Latest, false, Some("deleted_boundary"), false, None).unwrap();
    assert_eq!(missing_boundary["messages"].as_array().unwrap().len(), 5);

    // Completed assistant messages strip synthetic/ignored text parts and attach partIndex/ordinals;
    // active (incomplete) assistant messages keep all parts untouched.
    conn.execute(
        "INSERT INTO session_message VALUES('m_done','s1','assistant',6,6,6,?)",
        [json!({
            "time": { "created": 6, "completed": 7 },
            "hiddenTechnicalAfter": 1,
            "separatedAnswer": true,
            "priorTurnComplete": true,
            "continuationPartIndex": 2,
            "content": [
                { "type": "text", "text": "first" },
                { "type": "text", "text": "synth", "synthetic": true },
                { "type": "reasoning", "text": "thought" },
                { "type": "tool", "id": "c1", "name": "read", "state": { "status": "completed", "content": [] } },
                { "type": "text", "text": "after" }
            ]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m_live','s1','assistant',7,7,7,?)",
        [json!({
            "time": { "created": 7 },
            "content": [{ "type": "text", "text": "synth", "synthetic": true }]
        })
        .to_string()],
    )
    .unwrap();
    let stripped = read_window(&conn, "s1", NavigationTarget::Latest, false, None, false, None).unwrap();
    let msgs = stripped["messages"].as_array().unwrap();
    let done = &msgs[msgs.len() - 2];
    assert!(done.get("hiddenTechnicalAfter").is_none());
    assert!(done.get("separatedAnswer").is_none());
    assert!(done.get("priorTurnComplete").is_none());
    assert!(done.get("continuationPartIndex").is_none());
    assert_eq!(
        done["content"],
        json!([
            { "type": "text", "text": "first" },
            { "type": "reasoning", "text": "thought", "partIndex": 2, "reasoningRunOrdinal": 0 },
            { "type": "tool", "id": "c1", "name": "read", "state": { "status": "completed", "content": [] }, "partIndex": 3, "toolOrdinal": 0 },
            { "type": "text", "text": "after", "partIndex": 4, "textRunOrdinal": 1 }
        ])
    );
    let live = &msgs[msgs.len() - 1];
    assert_eq!(live["content"], json!([{ "type": "text", "text": "synth", "synthetic": true }]));
}

#[test]
fn window_and_preview_split_storage_and_invalid_parts() {
    let parts = [
        json!({ "type": "text", "text": "Split intro" }),
        json!({
            "type": "tool",
            "id": "call_1",
            "name": "read",
            "state": { "status": "completed", "title": "Read file", "content": [{ "type": "text", "text": "body" }] }
        }),
        json!({ "type": "text", "text": "Inline tail" }),
    ];

    let mut inline_win = Value::Null;
    let mut inline_prev = None;
    for split_count in [0usize, 2, 3] {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(BASE_DDL).unwrap();
        conn.execute_batch(SPLIT_DDL).unwrap();
        conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
        let env = json!({
            "time": { "created": 1, "completed": 2 },
            "metadata": { "k": true },
            "content": parts[split_count..]
        });
        conn.execute("INSERT INTO session_message VALUES('m1','s1','assistant',1,1,1,?)", [env.to_string()]).unwrap();
        for (i, part) in parts[..split_count].iter().enumerate() {
            let ptype = part["type"].as_str().unwrap();
            let call_id = if ptype == "tool" { part["id"].as_str() } else { None };
            conn.execute(
                "INSERT INTO session_part VALUES('m1','s1',?,?,?,?,?,?)",
                rusqlite::params![10 + (i as i64) * 7, ptype, call_id, 1, 1, part.to_string()],
            )
            .unwrap();
        }
        let win = read_window(&conn, "s1", NavigationTarget::Oldest, false, None, true, None).unwrap();
        let prev = read_outline_previews_in_tx(
            &conn,
            &OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec!["m1".into()] },
            None,
            true,
            &|| false,
        )
        .unwrap();
        if split_count == 0 {
            inline_win = win;
            inline_prev = Some(prev);
        } else {
            assert_eq!(win, inline_win);
            assert_eq!(Some(prev), inline_prev);
        }
    }

    // Invalid split part metadata -> `conflict` in window, `unsupported_storage` in outlinePreview.
    for sql in [
        "UPDATE session_part SET session_id='foreign' WHERE ordinal=17",
        "UPDATE session_part SET call_id='wrong' WHERE ordinal=17",
        "UPDATE session_part SET call_id='extra' WHERE ordinal=10",
        "UPDATE session_part SET type='reasoning' WHERE ordinal=10",
        "UPDATE session_message SET type='user' WHERE id='m1'",
        "UPDATE session_message SET data='{\"time\":{\"created\":1},\"content\":[\"scalar\"]}' WHERE id='m1'",
    ] {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(BASE_DDL).unwrap();
        conn.execute_batch(SPLIT_DDL).unwrap();
        conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
        let env = json!({ "time": { "created": 1, "completed": 2 }, "content": [parts[2].clone()] });
        conn.execute("INSERT INTO session_message VALUES('m1','s1','assistant',1,1,1,?)", [env.to_string()]).unwrap();
        conn.execute("INSERT INTO session_part VALUES('m1','s1',10,'text',NULL,1,1,?)", [parts[0].to_string()])
            .unwrap();
        conn.execute("INSERT INTO session_part VALUES('m1','s1',17,'tool','call_1',1,1,?)", [parts[1].to_string()])
            .unwrap();
        conn.execute_batch(sql).unwrap();

        let win = read_window(&conn, "s1", NavigationTarget::Oldest, false, None, true, None).unwrap();
        assert_eq!(win, json!({ "status": "blocked", "reason": "conflict" }), "sql={sql}");
        let prev = read_outline_previews_in_tx(
            &conn,
            &OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec!["m1".into()] },
            None,
            true,
            &|| false,
        )
        .unwrap();
        assert_eq!(prev, OutlinePreviewResult::Blocked { reason: "unsupported_storage" }, "sql={sql}");
    }
}

#[test]
fn window_media_v2_legacy_missing_and_blobs_dir_fallback() {
    let dir = TempDir::new("media");
    let blobs_dir = dir.0.join("blobs");
    fs::create_dir_all(&blobs_dir).unwrap();
    let db_path = dir.0.join("opencode.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute_batch(BLOB_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();

    let v2_bytes = b"v2-image-payload";
    let v2_hash = sha256_hex(v2_bytes);
    fs::write(blobs_dir.join(&v2_hash), v2_bytes).unwrap();
    let legacy_bytes = b"legacy-sqlite-payload";
    let legacy_hash = sha256_hex(legacy_bytes);
    let missing_hash = sha256_hex(b"gone-on-disk");

    conn.execute(
        "INSERT INTO blob_v2 VALUES('b1','s1',?,'image/png',?)",
        rusqlite::params![&v2_hash, v2_bytes.len() as i64],
    )
    .unwrap();
    conn.execute("INSERT INTO blob_v2 VALUES('b2','s1',?,'image/png',10)", [&missing_hash]).unwrap();
    conn.execute("INSERT INTO blob VALUES(?,?)", rusqlite::params![&legacy_hash, legacy_bytes.as_slice()]).unwrap();

    let tool_msg = json!({
        "time": { "created": 1, "completed": 2 },
        "content": [
            {
                "type": "tool",
                "id": "t1",
                "name": "read",
                "state": {
                    "status": "completed",
                    "content": [
                        { "type": "file", "mime": "image/png", "name": "ok.png", "uri": format!("media:{v2_hash}") },
                        { "type": "file", "mime": "image/png", "name": "gone.png", "uri": format!("media:{missing_hash}") },
                        { "type": "file", "mime": "image/png", "name": "old.png", "uri": format!("media:{legacy_hash}") }
                    ]
                }
            },
            {
                "type": "tool",
                "id": "t2",
                "name": "read",
                "state": {
                    "status": "running",
                    "content": [
                        { "type": "file", "mime": "image/png", "uri": format!("media:{v2_hash}") }
                    ]
                }
            }
        ]
    });
    let user_msg = json!({
        "time": { "created": 2 },
        "text": "attached",
        "files": [
            { "name": "v2.bin", "mime": "application/octet-stream", "uri": format!("media:{v2_hash}") },
            { "name": "gone.bin", "mime": "image/jpeg", "uri": format!("media:{missing_hash}") }
        ]
    });
    conn.execute("INSERT INTO session_message VALUES('m1','s1','assistant',1,1,1,?)", [tool_msg.to_string()]).unwrap();
    conn.execute("INSERT INTO session_message VALUES('m2','s1','user',2,2,2,?)", [user_msg.to_string()]).unwrap();

    let ro = open_readonly(&db_path).unwrap();
    let win = read_window(&ro, "s1", NavigationTarget::Latest, false, None, false, Some(&blobs_dir)).unwrap();
    assert_eq!(win["status"], "window");
    let c0 = &win["messages"][0]["content"][0]["state"]["content"];
    assert_eq!(c0[0]["uri"], format!("data:image/png;base64,{}", STANDARD.encode(v2_bytes)));
    assert_eq!(c0[1], json!({ "type": "text", "text": "[media unavailable: gone.png (image/png)]" }));
    assert_eq!(c0[2]["uri"], format!("data:image/png;base64,{}", STANDARD.encode(legacy_bytes)));
    // Non-settled tool stays untouched.
    assert_eq!(win["messages"][0]["content"][1]["state"]["content"][0]["uri"], format!("media:{v2_hash}"));

    let files = &win["messages"][1]["files"];
    assert_eq!(files[0]["data"], STANDARD.encode(v2_bytes));
    assert_eq!(files[0]["mime"], "application/octet-stream");
    assert!(files[0].get("uri").is_none());
    assert_eq!(files[1]["mime"], "text/plain");
    assert_eq!(files[1]["data"], STANDARD.encode("[media unavailable: gone.bin (image/jpeg)]"));

    // Missing blobs_dir with blob_v2 + media refs must fall back to plugin.
    let fb = read_window(&ro, "s1", NavigationTarget::Latest, false, None, false, None);
    assert_eq!(fb, Err(ReadError::Fallback("blobs_dir_unavailable")));
}

#[test]
fn window_reference_v1_user_files_and_64mib_budget() {
    let dir = TempDir::new("user-files");
    let blobs_dir = dir.0.join("blobs");
    fs::create_dir_all(&blobs_dir).unwrap();
    let db_path = dir.0.join("opencode.db");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute_batch(BLOB_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();

    let v2_bytes = b"owned-v2-bytes";
    let v2_hash = sha256_hex(v2_bytes);
    fs::write(blobs_dir.join(&v2_hash), v2_bytes).unwrap();
    let foreign_bytes = b"foreign-v2-bytes";
    let foreign_hash = sha256_hex(foreign_bytes);
    fs::write(blobs_dir.join(&foreign_hash), foreign_bytes).unwrap();
    let legacy_bytes = b"owned-legacy-bytes";
    let legacy_hash = sha256_hex(legacy_bytes);
    let inline_bytes = b"hello-inline-file";
    let inline_hash = sha256_hex(inline_bytes);

    conn.execute(
        "INSERT INTO blob_v2 VALUES('b_own','s1',?,'application/pdf',?)",
        rusqlite::params![&v2_hash, v2_bytes.len() as i64],
    )
    .unwrap();
    conn.execute("INSERT INTO blob_ref_v2 VALUES('s1','m0','b_own',0)", []).unwrap();
    conn.execute(
        "INSERT INTO blob_v2 VALUES('b_for','other',?,'application/pdf',?)",
        rusqlite::params![&foreign_hash, foreign_bytes.len() as i64],
    )
    .unwrap();
    conn.execute("INSERT INTO blob_ref_v2 VALUES('other','m0','b_for',0)", []).unwrap();
    conn.execute("INSERT INTO blob VALUES(?,?)", rusqlite::params![&legacy_hash, legacy_bytes.as_slice()]).unwrap();
    conn.execute("INSERT INTO blob_ref VALUES('s1','m0',?)", [&legacy_hash]).unwrap();

    let msg = json!({
        "time": { "created": 1 },
        "text": "files",
        "files": [
            { "name": "C:\\dir\\owned.pdf", "mime": "application/pdf", "uri": format!("media:{v2_hash}") },
            { "name": "/a/b/foreign.pdf", "mime": "application/pdf", "uri": format!("media:{foreign_hash}") },
            { "name": "legacy.bin", "mime": "", "uri": format!("media:{legacy_hash}") },
            { "name": "dir/", "mime": "text/plain", "data": STANDARD.encode(inline_bytes) },
            { "name": "ext.txt", "mime": "text/plain", "data": "", "source": { "type": "uri", "uri": "https://example.invalid/x" } },
            { "name": "badb64.txt", "mime": "text/plain", "data": "not valid base64!!!" }
        ]
    });
    conn.execute("INSERT INTO session_message VALUES('m0','s1','user',0,1,1,?)", [msg.to_string()]).unwrap();

    let ro = open_readonly(&db_path).unwrap();
    let win = read_window(&ro, "s1", NavigationTarget::Latest, true, None, false, Some(&blobs_dir)).unwrap();
    assert_eq!(win["status"], "window");
    assert_eq!(win["userFiles"], "reference-v1");
    assert_eq!(
        win["messages"][0]["files"],
        json!([
            { "name": "owned.pdf", "mime": "application/pdf", "source": { "type": "deferred", "sha256": v2_hash } },
            { "name": "foreign.pdf", "mime": "application/pdf", "source": { "type": "unavailable" } },
            { "name": "legacy.bin", "mime": "application/octet-stream", "source": { "type": "deferred", "sha256": legacy_hash } },
            { "mime": "text/plain", "source": { "type": "deferred", "sha256": inline_hash } },
            { "name": "ext.txt", "mime": "text/plain", "source": { "type": "unavailable" } },
            { "name": "badb64.txt", "mime": "text/plain", "source": { "type": "unavailable" } }
        ])
    );

    // Oversized blob (> 8 MiB) becomes unavailable.
    let big_bytes = vec![7u8; (USER_FILE_BYTES as usize) + 1];
    let big_hash = sha256_hex(&big_bytes);
    fs::write(blobs_dir.join(&big_hash), &big_bytes).unwrap();
    conn.execute(
        "INSERT INTO blob_v2 VALUES('b_big','s1',?,'application/octet-stream',?)",
        rusqlite::params![&big_hash, big_bytes.len() as i64],
    )
    .unwrap();
    conn.execute("INSERT INTO blob_ref_v2 VALUES('s1','m1','b_big',0)", []).unwrap();
    let big_msg = json!({
        "time": { "created": 2 },
        "files": [{ "name": "big.bin", "mime": "application/octet-stream", "uri": format!("media:{big_hash}") }]
    });
    conn.execute("INSERT INTO session_message VALUES('m1','s1','user',1,2,2,?)", [big_msg.to_string()]).unwrap();
    let win2 = read_window(&ro, "s1", NavigationTarget::Latest, true, None, false, Some(&blobs_dir)).unwrap();
    assert_eq!(
        win2["messages"][1]["files"],
        json!([{ "name": "big.bin", "mime": "application/octet-stream", "source": { "type": "unavailable" } }])
    );

    // 64 MiB raw USER_WINDOW_INPUT budget trims across latest / before / after / oldest / around.
    let mem_conn = Connection::open_in_memory().unwrap();
    mem_conn.execute_batch(BASE_DDL).unwrap();
    mem_conn.execute("INSERT INTO session_v2 VALUES('sb','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    let five_mb = STANDARD.encode(vec![27u8; 5 * 1024 * 1024]);
    let file = json!({ "mime": "application/octet-stream", "data": five_mb });
    let row_data = json!({ "time": { "created": 1 }, "files": [&file, &file, &file, &file] }).to_string();
    for i in 0..3i64 {
        mem_conn
            .execute(
                "INSERT INTO session_message VALUES(?,'sb','user',?,?,?,?)",
                rusqlite::params![format!("b{i}"), i, i, i, &row_data],
            )
            .unwrap();
    }
    let latest = read_window(&mem_conn, "sb", NavigationTarget::Latest, true, None, false, None).unwrap();
    let ids = |v: &Value| {
        v["messages"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(ids(&latest), vec!["b1", "b2"]);
    assert_eq!(latest["older"], json!({ "kind": "before", "messageID": "b1" }));
    let earlier =
        read_window(&mem_conn, "sb", NavigationTarget::Before { message_id: "b1".into() }, true, None, false, None)
            .unwrap();
    assert_eq!(ids(&earlier), vec!["b0", "b1"]);
    assert_eq!(earlier["newer"], json!({ "kind": "after", "messageID": "b1" }));
    let oldest = read_window(&mem_conn, "sb", NavigationTarget::Oldest, true, None, false, None).unwrap();
    assert_eq!(ids(&oldest), vec!["b0", "b1"]);
    let around =
        read_window(&mem_conn, "sb", NavigationTarget::Around { message_id: "b1".into() }, true, None, false, None)
            .unwrap();
    assert_eq!(ids(&around), vec!["b1", "b2"]);
}

#[test]
fn outline_preview_utf16_surrogate_cut_dedup_revert_and_oversized() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();

    // 4095 ASCII 'a' + 4-byte emoji (2 UTF-16 units) -> cut at 4095 without splitting surrogate pair.
    let text_4095_emoji = format!("{}😀tail", "a".repeat(4095));
    // 4094 ASCII 'b' + emoji -> fits exactly 4096 UTF-16 units.
    let text_4094_emoji = format!("{}😀tail", "b".repeat(4094));
    // Tool name with markdown chars stripped + emoji landing on 4095 boundary -> no trailing `**`.
    let tool_name_edge = format!("\\*`_{}😀", "c".repeat(4093));

    conn.execute(
        "INSERT INTO session_message VALUES('m1','s1','assistant',1,1,1,?)",
        [json!({
            "time": { "created": 1 },
            "text": text_4095_emoji,
            "content": [
                {
                    "type": "tool",
                    "name": tool_name_edge,
                    "state": {}
                }
            ]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m1_sep','s1','assistant',5,5,5,?)",
        [json!({
            "time": { "created": 5 },
            "content": [
                {
                    "type": "tool",
                    "name": tool_name_edge,
                    "state": { "title": "after-surrogate-cut" }
                }
            ]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m2','s1','assistant',2,2,2,?)",
        [json!({
            "time": { "created": 2 },
            "text": text_4094_emoji,
            "content": [
                { "type": "text", "text": "hidden-synth", "synthetic": 1 },
                { "type": "text", "text": "hidden-ign", "ignored": "yes" },
                { "type": "tool", "name": "ba*sh_", "state": { "title": "Run", "output": { "output": "ok" }, "content": [{ "type": "text", "text": "blk" }] } }
            ]
        })
        .to_string()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m3','s1','user',3,3,3,?)",
        [json!({ "time": { "created": 3 }, "text": "reverted-out" }).to_string()],
    )
    .unwrap();

    let req = OutlinePreviewRequest {
        session_id: "s1".into(),
        message_ids: vec!["m1".into(), "missing".into(), "m1".into(), "m2".into(), "m3".into()],
    };
    let res = read_outline_previews_in_tx(&conn, &req, Some("m3"), false, &|| false).unwrap();
    let OutlinePreviewResult::Previews { entries } = res else {
        panic!("expected previews");
    };
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, "m1");
    assert_eq!(entries[0].text.encode_utf16().count(), 4095);
    assert_eq!(entries[0].text, "a".repeat(4095));
    assert_eq!(entries[0].tools.encode_utf16().count(), 4095);
    assert_eq!(entries[0].tools, format!("**{}", "c".repeat(4093)));

    assert_eq!(entries[1].id, "m2");
    assert_eq!(entries[1].text.encode_utf16().count(), 4096);
    assert_eq!(entries[1].text, format!("{}😀", "b".repeat(4094)));
    assert_eq!(entries[1].tools, "**bash**\n\nRun\n\nok\n\nblk");

    // When a field follows a 4095-unit surrogate cut, `\n\n` contributes one `\n` to hit 4096.
    let sep_res = read_outline_previews_in_tx(
        &conn,
        &OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec!["m1_sep".into()] },
        None,
        false,
        &|| false,
    )
    .unwrap();
    let OutlinePreviewResult::Previews { entries: sep_entries } = sep_res else {
        panic!("expected previews");
    };
    assert_eq!(sep_entries[0].tools.encode_utf16().count(), 4096);
    assert_eq!(sep_entries[0].tools, format!("**{}\n", "c".repeat(4093)));

    // Message > 16 MiB blocks preview with unsupported_storage.
    let huge = format!("{{\"text\":\"{}\"}}", "x".repeat(MESSAGE_LIMIT as usize));
    conn.execute("INSERT INTO session_message VALUES('huge','s1','user',4,4,4,?)", [&huge]).unwrap();
    let blocked = read_outline_previews_in_tx(
        &conn,
        &OutlinePreviewRequest { session_id: "s1".into(), message_ids: vec!["huge".into()] },
        None,
        false,
        &|| false,
    )
    .unwrap();
    assert_eq!(blocked, OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
}

#[test]
fn size_limit_json_fidelity_and_blobs_dir_from_env() {
    let mut unsafe_int = json!({ "n": 9_007_199_254_740_992_i64 });
    assert_eq!(check_and_normalize_json(&mut unsafe_int), Err("unsafe_integer"));

    let mut norm = json!({ "a": 1.0, "b": -0.0, "c": 0.25 });
    assert_eq!(check_and_normalize_json(&mut norm), Ok(1));
    assert_eq!(serde_json::to_string(&norm).unwrap(), r#"{"a":1,"b":0,"c":0.25}"#);

    assert_eq!(check_limit(100, 100, 0), LimitCheck::Within);
    assert_eq!(check_limit(101, 100, 0), LimitCheck::Exceeded);
    assert_eq!(check_limit(95, 100, 1), LimitCheck::Ambiguous);
    assert_eq!(check_limit(105, 100, 1), LimitCheck::Ambiguous);
    assert_eq!(check_limit(50, 100, 1), LimitCheck::Within);
    assert_eq!(check_limit(150, 100, 1), LimitCheck::Exceeded);

    // Near MESSAGE_BYTES with a float falls back to plugin instead of guessing.
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,10,20)", []).unwrap();
    let pad_len = (MESSAGE_LIMIT as usize) - 60;
    let near_limit = json!({
        "time": { "created": 1 },
        "cost": 0.125,
        "text": "a".repeat(pad_len)
    });
    assert!(near_limit.to_string().len() < MESSAGE_LIMIT as usize);
    assert!(near_limit.to_string().len() + 24 > MESSAGE_LIMIT as usize);
    conn.execute("INSERT INTO session_message VALUES('m1','s1','assistant',1,1,1,?)", [near_limit.to_string()])
        .unwrap();
    let fb = read_window(&conn, "s1", NavigationTarget::Latest, false, None, false, None);
    assert_eq!(fb, Err(ReadError::Fallback("media_size_ambiguous")));

    // `blobs_dir_from_env` reads only from the daemon's env slice.
    let db = PathBuf::from(if cfg!(windows) { r"C:\custom\opencode.db" } else { "/custom/opencode.db" });
    let xdg = if cfg!(windows) { r"C:\xdg" } else { "/xdg" };
    let relocated_env =
        vec![("OPENCODE_DB".into(), db.to_string_lossy().into_owned()), ("XDG_DATA_HOME".into(), xdg.into())];
    assert_eq!(blobs_dir_from_env(&relocated_env, &db), Some(PathBuf::from(xdg).join("opencode").join("blobs")));
    let missing_home_env = vec![("OPENCODE_DB".into(), db.to_string_lossy().into_owned())];
    assert_eq!(blobs_dir_from_env(&missing_home_env, &db), None);
    let default_env: Vec<(String, String)> = Vec::new();
    assert_eq!(blobs_dir_from_env(&default_env, &db), Some(db.parent().unwrap().join("blobs")));
}

#[tokio::test]
async fn active_filter_never_takes_native_path_while_unfiltered_window_and_preview_do() {
    use crate::{App, Workspace, auth, files, opencode::Native, sessions, settings};
    use axum::{
        Json, Router,
        extract::{Request, State},
        http::{Method, StatusCode as Status},
        middleware::from_fn_with_state,
        response::{IntoResponse, Response},
        routing::any,
    };
    use tokio_util::sync::CancellationToken;
    use uuid::Uuid;

    let dir = TempDir::new("e2e-route");
    let workspace_dir = dir.0.join("repo");
    let config_dir = dir.0.join("config");
    let blobs_dir = dir.0.join("blobs");
    fs::create_dir_all(&workspace_dir).unwrap();
    fs::create_dir_all(&config_dir).unwrap();
    fs::create_dir_all(&blobs_dir).unwrap();
    let workspace_dir = dunce::canonicalize(&workspace_dir).unwrap();
    let root_str = workspace_dir.to_string_lossy().into_owned();

    let db_path = dir.0.join("opencode.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(BASE_DDL).unwrap();
        conn.execute(
            "INSERT INTO session_v2 VALUES('ses_1','prj_1',NULL,?,NULL,100,200)",
            [storage_directory(&root_str)],
        )
        .unwrap();
        let big_img = format!("data:image/png;base64,{}", "A".repeat(40 * 1024));
        conn.execute(
            "INSERT INTO session_message VALUES('m1','ses_1','user',1,101,101,?)",
            [json!({
                "time": { "created": 101 },
                "text": "hello native",
                "files": [{ "name": "a.txt", "mime": "text/plain", "data": STANDARD.encode(b"abc") }]
            })
            .to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_message VALUES('m2','ses_1','assistant',2,102,102,?)",
            [json!({
                "time": { "created": 102, "completed": 103 },
                "content": [
                    { "type": "text", "text": "native reply" },
                    { "type": "tool", "id": "t1", "name": "read", "state": { "status": "completed", "content": [{ "type": "file", "mime": "image/png", "uri": big_img }] } }
                ]
            })
            .to_string()],
        )
        .unwrap();
    }
    let canonical_db = dunce::canonicalize(&db_path).unwrap();

    struct MockState {
        root: String,
        filtered_rpc_calls: AtomicUsize,
        other_rpc_calls: AtomicUsize,
        revert: Mutex<Option<Value>>,
    }

    async fn fake_opencode(State(state): State<Arc<MockState>>, req: Request) -> Response {
        let method = req.method().clone();
        let path = req.uri().path().to_owned();
        if method == Method::GET && path == "/api/location" {
            return Json(json!({
                "directory": state.root,
                "project": { "id": "prj_1", "directory": state.root, "canonical": state.root }
            }))
            .into_response();
        }
        if method == Method::GET && path == "/api/worktree" {
            return Json(json!([{ "directory": state.root }])).into_response();
        }
        if method == Method::GET && path == "/api/session/ses_1" {
            let mut data = json!({
                "id": "ses_1",
                "projectID": "prj_1",
                "location": { "directory": state.root },
                "time": { "created": 100, "updated": 200 }
            });
            if let Some(rev) = state.revert.lock().unwrap().clone() {
                data["revert"] = rev;
            }
            return Json(json!({ "data": data })).into_response();
        }
        if method == Method::GET && path == "/api/session/ses_1/message" {
            return Json(json!({ "data": [{ "id": "m2", "type": "assistant" }] })).into_response();
        }
        if method == Method::GET && path == "/api/plugin" {
            return Json(json!({
                "location": { "directory": state.root },
                "data": [{ "id": "codenomad", "state": { "status": "active" } }]
            }))
            .into_response();
        }
        if method == Method::POST && path == "/api/rpc/codenomad.session-pruning/windowFilteredV1" {
            state.filtered_rpc_calls.fetch_add(1, Relaxed);
            return Json(json!({
                "output": {
                    "status": "window",
                    "messages": [{ "id": "m1", "type": "user", "time": { "created": 101 }, "text": "from-plugin-filtered" }],
                    "older": null,
                    "newer": null,
                    "resume": { "kind": "latest" },
                    "latest": true,
                    "userFiles": "reference-v1"
                }
            }))
            .into_response();
        }
        if method == Method::POST && path.starts_with("/api/rpc/codenomad.session-pruning/") {
            state.other_rpc_calls.fetch_add(1, Relaxed);
            return Status::INTERNAL_SERVER_ERROR.into_response();
        }
        Status::NOT_FOUND.into_response()
    }

    let state = Arc::new(MockState {
        root: root_str.clone(),
        filtered_rpc_calls: AtomicUsize::new(0),
        other_rpc_calls: AtomicUsize::new(0),
        revert: Mutex::new(None),
    });
    let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native_addr = native_listener.local_addr().unwrap();
    let pid = u64::from(std::process::id());
    let native = Native::test_connection_with_identity(native_addr, pid, "2.6.7");
    let native_task = tokio::spawn({
        let s = state.clone();
        async move {
            axum::serve(native_listener, Router::new().fallback(any(fake_opencode)).with_state(s)).await.unwrap();
        }
    });

    // Seed candidate path in the binding cache as `resolve_or_cached_candidate` would from daemon env.
    let ep_key = EndpointKey {
        url: format!("http://{native_addr}/"),
        pid,
        version: "2.6.7".into(),
        generation: native.generation(),
    };
    binding_cache()
        .lock()
        .unwrap()
        .set_candidate(ep_key, CachedCandidate::Resolved { db_path: canonical_db, blobs_dir: Some(blobs_dir) });

    let server_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_addr = server_listener.local_addr().unwrap();
    let auth = auth::Auth::new(auth::Settings {
        username: "fixture".into(),
        password: Some("secret-pass".into()),
        file: None,
        cookie: "codenomad_session".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(8);
    let settings = settings::Settings::new(settings::document::Location::resolve(
        config_dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(App::new(
        auth,
        server_addr.port(),
        dir.0.clone(),
        dir.0.clone(),
        false,
        settings,
        json!({}),
        native,
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    let ws_id = Uuid::new_v4();
    let now = crate::now();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id: ws_id,
        request_id: None,
        path: workspace_dir.clone(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: now.clone(),
        updated_at: now,
        location: json!({ "directory": root_str }),
        temporary: None,
    });
    let router = Router::new()
        .route("/api/workspaces/{id}/session-history/{action}", axum::routing::post(sessions::history::handle))
        .layer(from_fn_with_state(app.clone(), |mut req: Request, next: axum::middleware::Next| async move {
            req.extensions_mut().insert(auth::Principal(CancellationToken::new()));
            next.run(req).await
        }))
        .with_state(app.clone());
    let server_task = tokio::spawn(async move {
        axum::serve(server_listener, router).await.unwrap();
    });

    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let base = format!("http://{server_addr}/api/workspaces/{ws_id}/session-history");

    // 1. Unfiltered window with reference-v1 + deferred media runs natively (0 RPC calls).
    let win_resp: Value = client
        .post(format!("{base}/window"))
        .header("x-codenomad-user-files", "reference-v1")
        .header("x-codenomad-media", "deferred")
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(win_resp["status"], "window");
    assert_eq!(win_resp["userFiles"], "reference-v1");
    assert_eq!(win_resp["messages"][0]["files"][0]["source"]["type"], "deferred");
    let deferred_uri = win_resp["messages"][1]["content"][1]["state"]["content"][0]["uri"].as_str().unwrap();
    assert!(deferred_uri.starts_with("/api/workspaces/"), "deferred media rewrite must run on native window");
    assert_eq!(state.other_rpc_calls.load(Relaxed), 0);
    assert_eq!(state.filtered_rpc_calls.load(Relaxed), 0);

    // 2. outlinePreview runs natively (0 RPC calls).
    let prev_resp: Value = client
        .post(format!("{base}/outlinePreview"))
        .json(&json!({ "sessionID": "ses_1", "messageIDs": ["m1", "m2"] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(prev_resp["status"], "previews");
    assert_eq!(prev_resp["entries"][0]["text"], "hello native");
    assert_eq!(prev_resp["entries"][1]["text"], "native reply");
    assert_eq!(prev_resp["entries"][1]["tools"], "**read**");
    assert_eq!(state.other_rpc_calls.load(Relaxed), 0);

    // 3. Active window filter MUST bypass native and go straight to plugin `windowFilteredV1`.
    let filt_resp: Value = client
        .post(format!("{base}/window"))
        .header("x-codenomad-user-files", "reference-v1")
        .header("x-codenomad-window-filter", "tools=all")
        .json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filt_resp["status"], "window");
    assert_eq!(filt_resp["messages"][0]["text"], "from-plugin-filtered");
    assert_eq!(state.filtered_rpc_calls.load(Relaxed), 1);
    assert_eq!(state.other_rpc_calls.load(Relaxed), 0);

    server_task.abort();
    native_task.abort();
}
