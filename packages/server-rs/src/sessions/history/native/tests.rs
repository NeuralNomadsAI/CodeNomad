use super::{
    binding::{
        BindingCache, CachedCandidate, EndpointKey, FileIdentity, channel_from_version, database_path_from_env,
        is_lasting_fallback, is_local_absolute_str, validate_local_regular_file,
    },
    layout::{LayoutMode, OutlineRequest, OutlineResult},
    project::{ReadError, read_outline_in_tx},
    storage::{MAX_SAFE_INTEGER, StorageError, detect_split_storage, open_readonly, verify_base_schema},
    witness::{
        MessageHeadWitness, SessionWitness, check_after_updated, parse_message_head_prefix, verify_message_head,
        verify_session_row,
    },
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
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

fn temp_db_path(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cn-native-outline-test-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("opencode.db")
}

fn populate_edge_fixture(conn: &Connection, split: bool) {
    conn.execute_batch(BASE_DDL).unwrap();
    if split {
        conn.execute_batch(SPLIT_DDL).unwrap();
    }
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,100,200)", []).unwrap();

    let add = |seq: i64, kind: &str, env: Value, parts: Vec<Value>, split_prefix: usize, ord_step: i64| {
        let id = format!("m{seq}");
        if kind == "assistant" && split {
            let mut obj = env.as_object().unwrap().clone();
            obj.insert("content".into(), Value::Array(parts[split_prefix..].to_vec()));
            conn.execute(
                "INSERT INTO session_message VALUES(?,'s1',?,?,?,?,?)",
                rusqlite::params![&id, kind, seq, 100 + seq, 150 + seq, Value::Object(obj).to_string()],
            )
            .unwrap();
            for (i, part) in parts[..split_prefix].iter().enumerate() {
                let ptype = part["type"].as_str().unwrap();
                let call_id = if ptype == "tool" { part["id"].as_str() } else { None };
                conn.execute(
                    "INSERT INTO session_part VALUES(?,'s1',?,?,?,?,?,?)",
                    rusqlite::params![
                        &id,
                        (i as i64) * ord_step,
                        ptype,
                        call_id,
                        100 + seq,
                        150 + seq + (i as i64),
                        part.to_string(),
                    ],
                )
                .unwrap();
            }
        } else if kind == "assistant" {
            let mut obj = env.as_object().unwrap().clone();
            obj.insert("content".into(), Value::Array(parts));
            conn.execute(
                "INSERT INTO session_message VALUES(?,'s1',?,?,?,?,?)",
                rusqlite::params![&id, kind, seq, 100 + seq, 150 + seq, Value::Object(obj).to_string()],
            )
            .unwrap();
        } else {
            conn.execute(
                "INSERT INTO session_message VALUES(?,'s1',?,?,?,?,?)",
                rusqlite::params![&id, kind, seq, 100 + seq, 150 + seq, env.to_string()],
            )
            .unwrap();
        }
    };

    let all_spaces = "\t\n\x0b\x0c\r \u{0085}\u{00a0}\u{1680}\u{2000}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}";
    let a255 = "a".repeat(255);
    add(1, "user", json!({"text": "hi"}), vec![], 0, 1);
    let m2 = vec![
        json!({"type": "text", "text": ""}),
        json!({"type": "text", "text": all_spaces}),
        json!({"type": "text", "text": "\u{feff}"}),
        json!({"type": "reasoning", "text": all_spaces}),
        json!({"type": "reasoning", "text": "\u{feff}"}),
        json!({"type": "text", "text": "hidden", "synthetic": true}),
        json!({"type": "text", "text": "ignored", "ignored": true}),
    ];
    add(2, "assistant", json!({"time": {"created": 2, "completed": 3}}), m2.clone(), m2.len(), 1);
    let m3 = vec![
        json!({"type": "text", "text": "active-synth", "synthetic": true}),
        json!({"type": "text", "text": "active-ign", "ignored": true}),
    ];
    add(3, "assistant", json!({"time": {"created": 3}}), m3.clone(), m3.len(), 1);
    let m4 = vec![
        json!({"type": "tool", "id": "c1"}),
        json!({"type": "tool", "id": "c2", "name": 7, "tool": "fb.🧪"}),
        json!({"type": "tool", "id": "c3", "name": format!("{a255}🧪")}),
        json!({"type": "tool", "id": "c4", "name": "🧪".repeat(129)}),
    ];
    add(4, "assistant", json!({"time": {"created": 4, "completed": 5}}), m4, 2, 7);
    let m5 = vec![json!({"type": "tool", "id": "e1", "name": ""}), json!({"type": "tool", "id": "e2", "name": "grep"})];
    add(5, "assistant", json!({"time": {"created": 5, "completed": 6}}), m5.clone(), m5.len(), 1);
    let mut m6 = vec![json!({"type": "text", "text": "ok"}); 1002];
    m6.push(json!({"type": "tool", "id": "g1", "name": "read"}));
    add(6, "assistant", json!({"time": {"created": 6, "completed": 7}}), m6, 500, 1);
    let mut m7 = vec![json!({"type": "tool", "id": "t1", "name": "read"})];
    m7.extend(std::iter::repeat_n(json!({"type": "text", "text": ""}), 499));
    m7.push(json!({"type": "tool", "id": "t2", "name": "edit"}));
    m7.push(json!({"type": "reasoning", "text": "mid"}));
    m7.extend(std::iter::repeat_n(json!({"type": "text", "text": ""}), 499));
    m7.push(json!({"type": "tool", "id": "t3", "name": "grep"}));
    add(7, "assistant", json!({"time": {"created": 7, "completed": 8}}), m7.clone(), m7.len(), 1);

    conn.execute("INSERT INTO session_v2 VALUES('s_rev','p1',NULL,'/repo','{\"messageID\":\"r3\"}',100,200)", [])
        .unwrap();
    for i in 1..=4i64 {
        conn.execute(
            "INSERT INTO session_message VALUES(?,'s_rev','assistant',?,?,?,?)",
            rusqlite::params![
                format!("r{i}"),
                i,
                100 + i,
                150 + i,
                json!({"time": {"created": i, "completed": i + 1}, "content": [{"type": "text", "text": format!("v{i}")}]})
                    .to_string(),
            ],
        )
        .unwrap();
    }
}

#[test]
fn outline_matches_recorded_plugin_results_in_inline_and_split_layouts() {
    let a255 = "a".repeat(255);
    let e128 = "🧪".repeat(128);
    let expected_cases = [
        (
            false,
            "s1",
            None,
            LayoutMode::Basic,
            r#"{"status":"outline","entries":[{"id":"m1","seq":1,"type":"user","tools":0,"reasoning":0,"text":0},{"id":"m2","seq":2,"type":"assistant","tools":0,"reasoning":2,"text":1},{"id":"m3","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":2},{"id":"m4","seq":4,"type":"assistant","tools":4,"reasoning":0,"text":0,"toolName":"fb.🧪"},{"id":"m5","seq":5,"type":"assistant","tools":2,"reasoning":0,"text":0,"toolName":""},{"id":"m6","seq":6,"type":"assistant","tools":1,"reasoning":0,"text":1002,"toolName":"read"},{"id":"m7","seq":7,"type":"assistant","tools":3,"reasoning":1,"text":0,"toolName":"read"}],"checkpoints":[{"after":-1,"through":7,"digest":"5a75c4fc990f30a637c1d26c0d8873ddd53312eee7204ad56a24c8f63fe5ea21","changed":true}],"total":7,"cursor":null}"#.to_owned(),
        ),
        (
            false,
            "s1",
            None,
            LayoutMode::Layout,
            r#"{"status":"outline","entries":[{"id":"m1","seq":1,"type":"user","tools":0,"reasoning":0,"text":0},{"id":"m2","seq":2,"type":"assistant","tools":0,"reasoning":2,"text":1,"layout":"TR"},{"id":"m3","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":2,"layout":"T"},{"id":"m4","seq":4,"type":"assistant","tools":4,"reasoning":0,"text":0,"toolName":"fb.🧪","layout":"XXXX"},{"id":"m5","seq":5,"type":"assistant","tools":2,"reasoning":0,"text":0,"toolName":"","layout":"XX"},{"id":"m6","seq":6,"type":"assistant","tools":1,"reasoning":0,"text":1002,"toolName":"read","layout":"T-TX","omitted":{"reasoning":0,"text":0,"continues":true}},{"id":"m7","seq":7,"type":"assistant","tools":3,"reasoning":1,"text":0,"toolName":"read","layout":"X-X","omitted":{"reasoning":1,"text":0,"continues":false}}],"checkpoints":[{"after":-1,"through":7,"digest":"931eba1325ab12a89fed60b9f26a08114d102cc19eb61f945a2e447df01d5cbf","changed":true}],"total":7,"cursor":null}"#.to_owned(),
        ),
        (
            false,
            "s1",
            None,
            LayoutMode::Tools,
            format!(
                r#"{{"status":"outline","entries":[{{"id":"m1","seq":1,"type":"user","tools":0,"reasoning":0,"text":0}},{{"id":"m2","seq":2,"type":"assistant","tools":0,"reasoning":2,"text":1,"layout":"TR"}},{{"id":"m3","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":2,"layout":"T"}},{{"id":"m4","seq":4,"type":"assistant","tools":4,"reasoning":0,"text":0,"toolName":"fb.🧪","layout":"XXXX","toolNames":["","fb.🧪","{a255}","{e128}"]}},{{"id":"m5","seq":5,"type":"assistant","tools":2,"reasoning":0,"text":0,"toolName":"","layout":"XX","toolNames":["","grep"]}},{{"id":"m6","seq":6,"type":"assistant","tools":1,"reasoning":0,"text":1002,"toolName":"read","layout":"T-TX","omitted":{{"reasoning":0,"text":0,"continues":true}}}},{{"id":"m7","seq":7,"type":"assistant","tools":3,"reasoning":1,"text":0,"toolName":"read","layout":"X-X","omitted":{{"reasoning":1,"text":0,"continues":false}},"toolNames":["read","grep"]}}],"checkpoints":[{{"after":-1,"through":7,"digest":"efe39afd21302b413d0a1d27d8c558f132a6643a4c4ac4dd8910c2581ac6159f","changed":true}}],"total":7,"cursor":null}}"#
            ),
        ),
        (
            false,
            "s_rev",
            Some("r3"),
            LayoutMode::Tools,
            r#"{"status":"outline","entries":[{"id":"r1","seq":1,"type":"assistant","tools":0,"reasoning":0,"text":1,"layout":"T"},{"id":"r2","seq":2,"type":"assistant","tools":0,"reasoning":0,"text":1,"layout":"T"}],"checkpoints":[{"after":-1,"through":2,"digest":"c0e7b3d1b3f81f374750b5fd143558353bc4bc0f1cb2ea0c6804bbfbdeab3561","changed":true}],"total":2,"cursor":null}"#.to_owned(),
        ),
        (
            true,
            "s1",
            None,
            LayoutMode::Basic,
            r#"{"status":"outline","entries":[{"id":"m1","seq":1,"type":"user","tools":0,"reasoning":0,"text":0},{"id":"m2","seq":2,"type":"assistant","tools":0,"reasoning":2,"text":1},{"id":"m3","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":2},{"id":"m4","seq":4,"type":"assistant","tools":4,"reasoning":0,"text":0,"toolName":"fb.🧪"},{"id":"m5","seq":5,"type":"assistant","tools":2,"reasoning":0,"text":0,"toolName":""},{"id":"m6","seq":6,"type":"assistant","tools":1,"reasoning":0,"text":1002,"toolName":"read"},{"id":"m7","seq":7,"type":"assistant","tools":3,"reasoning":1,"text":0,"toolName":"read"}],"checkpoints":[{"after":-1,"through":7,"digest":"d513e7d9227d55f9681bbb7901c38c12ebe6a9c82b7f204ed8569713129f7f6a","changed":true}],"total":7,"cursor":null}"#.to_owned(),
        ),
        (
            true,
            "s1",
            None,
            LayoutMode::Layout,
            r#"{"status":"outline","entries":[{"id":"m1","seq":1,"type":"user","tools":0,"reasoning":0,"text":0},{"id":"m2","seq":2,"type":"assistant","tools":0,"reasoning":2,"text":1,"layout":"TR"},{"id":"m3","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":2,"layout":"T"},{"id":"m4","seq":4,"type":"assistant","tools":4,"reasoning":0,"text":0,"toolName":"fb.🧪","layout":"XXXX"},{"id":"m5","seq":5,"type":"assistant","tools":2,"reasoning":0,"text":0,"toolName":"","layout":"XX"},{"id":"m6","seq":6,"type":"assistant","tools":1,"reasoning":0,"text":1002,"toolName":"read","layout":"T-TX","omitted":{"reasoning":0,"text":0,"continues":true}},{"id":"m7","seq":7,"type":"assistant","tools":3,"reasoning":1,"text":0,"toolName":"read","layout":"X-X","omitted":{"reasoning":1,"text":0,"continues":false}}],"checkpoints":[{"after":-1,"through":7,"digest":"da6e891f9bd74143b1133cf6be706e64f20246d282b3491a0681ba0d9c74763f","changed":true}],"total":7,"cursor":null}"#.to_owned(),
        ),
        (
            true,
            "s1",
            None,
            LayoutMode::Tools,
            format!(
                r#"{{"status":"outline","entries":[{{"id":"m1","seq":1,"type":"user","tools":0,"reasoning":0,"text":0}},{{"id":"m2","seq":2,"type":"assistant","tools":0,"reasoning":2,"text":1,"layout":"TR"}},{{"id":"m3","seq":3,"type":"assistant","tools":0,"reasoning":0,"text":2,"layout":"T"}},{{"id":"m4","seq":4,"type":"assistant","tools":4,"reasoning":0,"text":0,"toolName":"fb.🧪","layout":"XXXX","toolNames":["","fb.🧪","{a255}","{e128}"]}},{{"id":"m5","seq":5,"type":"assistant","tools":2,"reasoning":0,"text":0,"toolName":"","layout":"XX","toolNames":["","grep"]}},{{"id":"m6","seq":6,"type":"assistant","tools":1,"reasoning":0,"text":1002,"toolName":"read","layout":"T-TX","omitted":{{"reasoning":0,"text":0,"continues":true}}}},{{"id":"m7","seq":7,"type":"assistant","tools":3,"reasoning":1,"text":0,"toolName":"read","layout":"X-X","omitted":{{"reasoning":1,"text":0,"continues":false}},"toolNames":["read","grep"]}}],"checkpoints":[{{"after":-1,"through":7,"digest":"cee87d3f4189b4f920410a8e98eb887da10fef2d13f7a15e731115effaa9694b","changed":true}}],"total":7,"cursor":null}}"#
            ),
        ),
        (
            true,
            "s_rev",
            Some("r3"),
            LayoutMode::Tools,
            r#"{"status":"outline","entries":[{"id":"r1","seq":1,"type":"assistant","tools":0,"reasoning":0,"text":1,"layout":"T"},{"id":"r2","seq":2,"type":"assistant","tools":0,"reasoning":0,"text":1,"layout":"T"}],"checkpoints":[{"after":-1,"through":2,"digest":"c0e7b3d1b3f81f374750b5fd143558353bc4bc0f1cb2ea0c6804bbfbdeab3561","changed":true}],"total":2,"cursor":null}"#.to_owned(),
        ),
    ];

    for (split, sid, boundary, mode, expected) in expected_cases {
        let conn = Connection::open_in_memory().unwrap();
        populate_edge_fixture(&conn, split);
        verify_base_schema(&conn).unwrap();
        assert_eq!(detect_split_storage(&conn), Ok(split));
        let req = OutlineRequest { session_id: sid.to_owned(), cursor: None, start_after: -1, known: Vec::new(), mode };
        let actual = read_outline_in_tx(&conn, &req, boundary, split, &|| false).unwrap();
        assert_eq!(serde_json::to_string(&actual).unwrap(), expected, "split={split} sid={sid} mode={mode:?}");
    }
}

#[test]
fn rejects_stale_wrong_restored_and_replaced_databases_while_allowing_live_appends() {
    let db_path = temp_db_path("binding");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,100,250)", []).unwrap();
    conn.execute("INSERT INTO session_message VALUES('m1','s1','user',1,110,120,'{\"text\":\"hi\"}')", []).unwrap();
    conn.execute("INSERT INTO session_message VALUES('m2','s1','assistant',2,130,250,'{\"content\":[]}')", []).unwrap();
    drop(conn);

    let (canon, file_id) = validate_local_regular_file(&db_path).unwrap();
    let ro = open_readonly(&canon).unwrap();
    // Real OpenCode 2.6.7 Session.Info shape has no `slug`.
    let mut witness = SessionWitness::from_placement_source(&json!({
        "id": "s1",
        "projectID": "p1",
        "location": { "directory": "/repo" },
        "time": { "created": 100, "updated": 200 }
    }))
    .unwrap();

    // Live append advanced DB time_updated from 200 to 250; after-read sees 260 -> accepted.
    let (boundary, db_updated) = verify_session_row(&ro, &witness).unwrap();
    assert_eq!(boundary, None);
    assert_eq!(db_updated, 250);
    assert!(check_after_updated(db_updated, &json!({"time": {"updated": 260}})));
    assert!(
        verify_message_head(&ro, "s1", None, &MessageHeadWitness::Head { id: "m1".into(), kind: "user".into() })
            .is_ok()
    );

    // Staged revert on the first message: Empty passes when boundary hides all rows, fails without boundary.
    assert!(verify_message_head(&ro, "s1", Some("m1"), &MessageHeadWitness::Empty).is_ok());
    assert_eq!(verify_message_head(&ro, "s1", None, &MessageHeadWitness::Empty), Err("head_non_empty_mismatch"));

    // Restored backup / stale copy / wrong identity or directory -> rejected.
    assert!(!check_after_updated(db_updated, &json!({"time": {"updated": 240}})));
    witness.time_updated = 300;
    assert_eq!(verify_session_row(&ro, &witness), Err("session_stale_db"));
    witness.time_updated = 200;

    let mut wrong_created = witness.clone();
    wrong_created.time_created = 99;
    assert_eq!(verify_session_row(&ro, &wrong_created), Err("session_identity_mismatch"));

    let mut wrong_dir = witness.clone();
    wrong_dir.directory = "/other-repo".into();
    assert_eq!(verify_session_row(&ro, &wrong_dir), Err("session_row_mismatch"));

    assert_eq!(
        verify_message_head(&ro, "s1", None, &MessageHeadWitness::Head { id: "m99".into(), kind: "assistant".into() }),
        Err("head_missing_in_db")
    );
    assert_eq!(
        verify_message_head(&ro, "s1", None, &MessageHeadWitness::Head { id: "m1".into(), kind: "assistant".into() }),
        Err("head_type_mismatch")
    );
    drop(ro);

    // Replacing the file changes file identity and invalidates the binding cache; lasting vs transient causes.
    let mut cache = BindingCache::default();
    let ep = EndpointKey { url: "http://127.0.0.1:4000/".into(), pid: 42, version: "2.6.7".into(), generation: 1 };
    cache.insert(ep.clone(), canon.clone(), file_id.clone());
    assert!(cache.contains(&ep, &canon, &file_id));
    cache.set_candidate(ep.clone(), CachedCandidate::LastingFallback("unknown_session_schema"));
    assert_eq!(cache.candidate(&ep), Some(CachedCandidate::LastingFallback("unknown_session_schema")));
    assert!(is_lasting_fallback("unknown_session_schema") && !is_lasting_fallback("sqlite_open_error"));

    let replacement = db_path.with_file_name("replacement.db");
    std::fs::copy(&db_path, &replacement).unwrap();
    std::fs::remove_file(&db_path).unwrap();
    std::fs::rename(&replacement, &db_path).unwrap();
    let new_id = FileIdentity::read(&canon).unwrap();
    assert!(new_id != file_id && !cache.contains(&ep, &canon, &new_id));
    let _ = std::fs::remove_dir_all(db_path.parent().unwrap());
}

#[test]
fn resolves_candidate_paths_and_refuses_non_local_rooted_or_bad_channels() {
    assert_eq!(channel_from_version("2.6.7").as_deref(), Some("latest"));
    assert_eq!(channel_from_version("v2.6.7+abc").as_deref(), Some("latest"));
    assert_eq!(channel_from_version("2.6.7-beta.2").as_deref(), Some("beta"));
    assert_eq!(channel_from_version("0.0.0-canary-123").as_deref(), Some("canary"));
    for bad_ver in ["", "dev", "custom", "2.6", "2.6.7.1", "2.6.7-", "2.6.x"] {
        assert_eq!(channel_from_version(bad_ver), None, "must reject version {bad_ver:?}");
    }

    let root = if cfg!(windows) { r"C:\Users\alice\data" } else { "/home/alice/data" };
    let home = if cfg!(windows) { r"C:\Users\alice" } else { "/home/alice" };
    let env = vec![("XDG_DATA_HOME".to_owned(), root.to_owned()), ("USERPROFILE".to_owned(), home.to_owned())];
    assert_eq!(database_path_from_env(&env, "latest"), Some(PathBuf::from(root).join("opencode").join("opencode.db")));
    assert_eq!(
        database_path_from_env(&env, "canary"),
        Some(PathBuf::from(root).join("opencode").join("opencode-canary.db"))
    );

    // Set non-local XDG_DATA_HOME must refuse, never fall back to HOME.
    for bad_xdg in [r"\\server\share\xdg", r"\\wsl$\Ubuntu\xdg", "relative/xdg"] {
        let e = vec![
            ("XDG_DATA_HOME".into(), bad_xdg.into()),
            ("USERPROFILE".into(), home.into()),
            ("HOME".into(), home.into()),
        ];
        assert_eq!(database_path_from_env(&e, "latest"), None, "must refuse XDG_DATA_HOME={bad_xdg}");
    }

    // Rooted, drive-relative, UNC, WSL, and :memory: OPENCODE_DB must refuse, never join onto data.
    for bad_db in [":memory:", r"\rooted.db", "C:drive-rel.db", r"\\server\share\a.db", r"\\wsl$\U\a.db"] {
        let e = vec![("XDG_DATA_HOME".into(), root.into()), ("OPENCODE_DB".into(), bad_db.into())];
        assert_eq!(database_path_from_env(&e, "latest"), None, "must refuse OPENCODE_DB={bad_db}");
    }
    // A leading slash is only rooted on Windows, but a full absolute path on Unix.
    let slash_db = vec![("XDG_DATA_HOME".into(), root.into()), ("OPENCODE_DB".into(), "/rooted.db".into())];
    let expected = (!cfg!(windows)).then(|| PathBuf::from("/rooted.db"));
    assert_eq!(database_path_from_env(&slash_db, "latest"), expected);
    let rel_db = vec![("XDG_DATA_HOME".into(), root.into()), ("OPENCODE_DB".into(), "custom.db".into())];
    assert_eq!(database_path_from_env(&rel_db, "latest"), Some(PathBuf::from(root).join("opencode").join("custom.db")));
    assert!(!is_local_absolute_str("relative/opencode.db"));
}

#[test]
fn handles_malformed_bounds_and_fallback_distinctly_from_blocked() {
    let unknown = Connection::open_in_memory().unwrap();
    unknown.execute_batch("CREATE TABLE session_v2(id TEXT PRIMARY KEY);").unwrap();
    assert_eq!(verify_base_schema(&unknown), Err(StorageError::Fallback("unknown_session_schema")));

    let mk = |split: bool| -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(BASE_DDL).unwrap();
        if split {
            c.execute_batch(SPLIT_DDL).unwrap();
        }
        c.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,100,200)", []).unwrap();
        c
    };
    let req = OutlineRequest {
        session_id: "s1".into(),
        cursor: None,
        start_after: -1,
        known: Vec::new(),
        mode: LayoutMode::Tools,
    };

    // Split malformed call_id -> blocked/unsupported_storage (matching plugin).
    let c = mk(true);
    c.execute("INSERT INTO session_message VALUES('m1','s1','assistant',1,100,200,'{\"time\":{\"created\":1},\"content\":[]}')", []).unwrap();
    c.execute("INSERT INTO session_part VALUES('m1','s1',0,'tool','wrong_id',100,200,'{\"type\":\"tool\",\"id\":\"real_id\",\"name\":\"read\"}')", []).unwrap();
    assert!(matches!(
        read_outline_in_tx(&c, &req, None, true, &|| false),
        Ok(OutlineResult::Blocked { reason: "unsupported_storage" })
    ));

    // Inline invalid JSON, object-typed content, REAL time_updated, out-of-bounds id/seq -> Fallback (not blocked).
    for (sql, split) in [
        ("INSERT INTO session_message VALUES('m1','s1','assistant',1,100,200,'{bad')", false),
        (
            "INSERT INTO session_message VALUES('m1','s1','assistant',1,100,200,'{\"content\":{\"b\":{\"type\":\"text\",\"text\":\"x\"}}}')",
            false,
        ),
        ("INSERT INTO session_message VALUES('m1','s1','user',1,100,1.5,'{\"text\":\"x\"}')", false),
        ("INSERT INTO session_message VALUES('','s1','user',1,100,200,'{\"text\":\"x\"}')", false),
    ] {
        let db = mk(split);
        db.execute(sql, []).unwrap();
        assert!(
            matches!(read_outline_in_tx(&db, &req, None, split, &|| false), Err(ReadError::Fallback(_))),
            "expected fallback for {sql}"
        );
    }
    let db_seq = mk(false);
    db_seq
        .execute(
            "INSERT INTO session_message VALUES('m1','s1','user',?,100,200,'{\"text\":\"x\"}')",
            [MAX_SAFE_INTEGER + 1],
        )
        .unwrap();
    assert!(matches!(read_outline_in_tx(&db_seq, &req, None, false, &|| false), Err(ReadError::Fallback(_))));

    // Split JSON rejected by serde_json (lone UTF-16 surrogate in parsed text) but valid in SQLite -> Fallback (not blocked).
    let db_surr = mk(true);
    db_surr
        .execute(
            "INSERT INTO session_message VALUES('m1','s1','assistant',1,100,200,?)",
            [r#"{"content":[{"type":"text","text":"\uD800"}]}"#],
        )
        .unwrap();
    assert_eq!(
        read_outline_in_tx(&db_surr, &req, None, true, &|| false).unwrap_err(),
        ReadError::Fallback("serde_json_mismatch")
    );

    // Truncated >64 KiB newest-message prefix still extracts id & type (even cut mid-UTF-8).
    let prefix =
        format!(r#"{{"data":[{{"id":"msg_big","type":"assistant","content":[{{"text":"{}"#, "é".repeat(40_000));
    assert_eq!(
        parse_message_head_prefix(&prefix.as_bytes()[..65_535], false),
        Some(MessageHeadWitness::Head { id: "msg_big".into(), kind: "assistant".into() })
    );
    assert_eq!(parse_message_head_prefix(br#"{"data":[]}"#, true), Some(MessageHeadWitness::Empty));
}

#[test]
fn cancels_in_progress_scan_deterministically_and_interrupts_sqlite() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(BASE_DDL).unwrap();
    conn.execute("INSERT INTO session_v2 VALUES('s1','p1',NULL,'/repo',NULL,100,200)", []).unwrap();
    conn.execute_batch("BEGIN").unwrap();
    for seq in 1..=1500i64 {
        conn.execute(
            "INSERT INTO session_message VALUES(?,'s1','assistant',?,?,?,'{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}')",
            rusqlite::params![format!("m{seq}"), seq, seq, seq],
        )
        .unwrap();
    }
    conn.execute_batch("COMMIT").unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let checks = AtomicUsize::new(0);
    let handle = conn.get_interrupt_handle();
    let (tx_start, rx_start) = mpsc::channel::<()>();
    let (tx_done, rx_done) = mpsc::channel::<()>();
    let cancel_bg = Arc::clone(&cancel);
    let interrupter = std::thread::spawn(move || {
        rx_start.recv().unwrap();
        cancel_bg.store(true, Ordering::SeqCst);
        handle.interrupt();
        tx_done.send(()).unwrap();
    });

    let req = OutlineRequest {
        session_id: "s1".into(),
        cursor: None,
        start_after: -1,
        known: Vec::new(),
        mode: LayoutMode::Tools,
    };
    let res = read_outline_in_tx(&conn, &req, None, false, &|| {
        let n = checks.fetch_add(1, Ordering::Relaxed) + 1;
        if n == 25 {
            tx_start.send(()).unwrap();
            rx_done.recv().unwrap();
        }
        cancel.load(Ordering::SeqCst)
    });
    interrupter.join().unwrap();
    assert!(matches!(res, Err(ReadError::Cancelled)));
    assert!(checks.load(Ordering::Relaxed) < 1500, "scan must abort mid-flight, not after finishing all rows");
}
