//! A wrong revision, part position or trim boundary removes the wrong history, so these expected
//! values are what the plugin's functions answer on `fixture.sql`.
use super::{Plan, Selection, Source, Target, list, plan, preview, trim};
use rusqlite::Connection;
use serde_json::{Value, json};

const ANSWER: &str = "3a5a2239ceb5a64e0d619eb9441a17b6ba32a173271bbf9775daf8efcb2eb5b1";
const SPLIT: &str = "c1044101135bbc675432897fbac5a5aea8e7d6de3f23f3f363e2d5b69d2772d1";

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(include_str!("fixture.sql")).unwrap();
    conn
}

fn never() -> bool {
    false
}

fn source(conn: &Connection) -> Source<'_> {
    Source { conn, split: true, blobs_dir: None, cancelled: &never }
}

fn session(session: &str) -> Target<'_> {
    Target { session, directory: "/repo", project: "p" }
}

#[test]
fn previews_and_plans_are_the_plugins() {
    let conn = database();
    let (source, target) = (source(&conn), session("s"));
    let parts = |parts: &[(usize, &str, usize)]| {
        parts
            .iter()
            .map(|(index, kind, bytes)| json!({ "index": index, "type": kind, "bytes": bytes }))
            .collect::<Vec<_>>()
    };
    let expected = [
        ("answer", ANSWER, parts(&[(1, "reasoning", 119), (2, "reasoning", 71), (3, "tool", 205), (4, "tool", 242)])),
        ("split", SPLIT, parts(&[(0, "reasoning", 51), (1, "tool", 94)])),
    ];
    for (id, revision, parts) in expected {
        assert_eq!(
            preview(&source, &target, id).unwrap(),
            json!({ "status": "preview", "revision": revision, "liveMutation": true, "parts": parts }),
            "{id}"
        );
    }
    for (id, reason) in [("running", "not_deletable"), ("prompt", "unavailable")] {
        assert_eq!(preview(&source, &target, id).unwrap(), json!({ "status": "blocked", "reason": reason }), "{id}");
    }

    let planned = |id: &str, revision: &str, selection: Selection<'_>| {
        plan(&source, &target, id, revision, &selection, (None, None)).unwrap()
    };
    let kept = |indexes: &[usize], revision: &str| -> Result<Plan, &str> {
        Ok(Plan { indexes: indexes.to_vec(), revision: revision.into() })
    };
    assert_eq!(
        planned("answer", ANSWER, Selection::All),
        kept(&[1, 2, 3, 4], "caaf633c78ec462a102bf24096be9dc48f68cd179dcc3c85a69e6faa2501ed3d")
    );
    assert_eq!(
        planned("answer", ANSWER, Selection::Only("tool")),
        kept(&[3, 4], "79cead2953b4e11f8c02ac0c3f227295e832f4a16194cf73394a25b47494aa9e")
    );
    assert_eq!(
        planned("split", SPLIT, Selection::Indexes(&[1])),
        kept(&[1], "05615a775f2571778a3b55d7abe750a03be7c5eebc1779175d833cc383b7d861")
    );
    assert_eq!(planned("split", ANSWER, Selection::All), Err("conflict"));
    assert_eq!(planned("answer", ANSWER, Selection::Indexes(&[0])), Err("not_deletable"));
    assert_eq!(planned("split", SPLIT, Selection::Indexes(&[1, 1])), Err("not_deletable"));
}

/// Undone answers are cleaned too; a running tool, an oversized answer and a reply still arriving
/// are skipped.
#[test]
fn a_prune_s_list_is_the_plugins() {
    let conn = database();
    conn.execute_batch(
        r#"UPDATE session_v2 SET revert='{"messageID":"split"}' WHERE id='s';
        INSERT INTO session_message VALUES
          ('plain','s','assistant',6,1,1,'{"time":{"completed":2},"content":[{"type":"text","text":"x"}]}'),
          ('streaming','s','assistant',7,1,1,'{"time":{},"content":[{"type":"reasoning","text":"so far"}]}');"#,
    )
    .unwrap();
    let huge =
        format!(r#"{{"time":{{"completed":2}},"content":[{{"type":"reasoning","text":"{}"}}]}}"#, "x".repeat(16 << 20));
    conn.execute("INSERT INTO session_message VALUES('huge','s','assistant',5,1,1,?1)", [huge]).unwrap();
    let candidate = |id: &str, revision: &str, count: u64| json!({ "messageID": id, "revision": revision, "toolCount": count, "reasoningCount": count });
    assert_eq!(
        list::page(&source(&conn), &session("s"), None).unwrap(),
        json!({
            "status": "page", "scanned": 6, "tools": 4, "reasoning": 4, "skipped": 3, "hits": [],
            "candidates": [candidate("answer", ANSWER, 2), candidate("split", SPLIT, 1)], "cursor": null,
            "sessions": [{ "sessionID": "s", "directory": "/repo", "scanned": 6, "tools": 4, "reasoning": 4,
                "skipped": 3 }]
        })
    );
}

/// A missed page would leave answers uncleaned without a word.
#[test]
fn a_prune_s_list_goes_on_over_pages_up_to_where_it_began() {
    let conn = database();
    let insert = |from: u32, to: u32| {
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT ?1 UNION ALL SELECT i+1 FROM n WHERE i<?2) \
             INSERT INTO session_message SELECT 'long'||i,'t','assistant',1000+i,1,1, \
             '{\"time\":{\"completed\":2},\"content\":[{\"type\":\"reasoning\",\"text\":\"x\"}]}' FROM n",
            [from, to],
        )
        .unwrap();
    };
    insert(1, 1500);
    let (mut found, mut pages, mut cursor) = (Vec::new(), 0, None::<String>);
    loop {
        let page = list::page(&source(&conn), &session("t"), cursor.as_deref()).unwrap();
        // What the client reads of one reply.
        assert!(page.to_string().len() < 256 * 1024);
        let candidates = page["candidates"].as_array().unwrap();
        assert!(candidates.len() <= 1024);
        found.extend(candidates.iter().map(|candidate| candidate["messageID"].clone()));
        pages += 1;
        if pages == 1 {
            insert(1501, 1501);
        }
        let Value::String(next) = &page["cursor"] else { break };
        cursor = Some(next.clone());
    }
    assert!(pages > 1);
    assert_eq!(found, (1..=1500).map(|i| json!(format!("long{i}"))).collect::<Vec<_>>());
}

/// Neither would be hashed as the browser hashes it, and nothing would show it.
#[test]
fn a_text_or_a_key_that_cannot_be_written_back_is_left_to_the_plugin() {
    let conn = database();
    let answer = |part: &str| format!(r#"{{"time":{{"completed":2}},"content":[{part}]}}"#);
    for (seq, id, part) in [
        (100, "mark", r#"{"type":"reasoning","text":"\ufdd0d800"}"#),
        (101, "key", r#"{"type":"reasoning","text":"x","\ud800":1}"#),
    ] {
        conn.execute(
            "INSERT INTO session_message VALUES(?1,'s','assistant',?2,1,1,?3)",
            rusqlite::params![id, seq, answer(part)],
        )
        .unwrap();
        assert!(preview(&source(&conn), &session("s"), id).is_err(), "{id}");
    }
}

#[test]
fn a_trim_keeps_what_the_plugin_keeps() {
    let conn = database();
    let check = |revision: &str, count: u64, keep: &str| {
        assert_eq!(
            trim::preview(&source(&conn), &session("t")).unwrap(),
            json!({ "status": "preview", "revision": revision, "count": count, "keepID": keep })
        );
    };
    check("02208b24649b15424c19b340f35c9e7bf43a885fcdad53f1420448a92209a5c4", 3, "a");
    conn.execute("DELETE FROM session_message WHERE id='summary'", []).unwrap();
    check("47d4e82646a9deaa7c0e8555fd4b671e7d0199ecc8006b10845e61cb5f03ccf9", 5, "b");
    conn.execute("INSERT INTO session_message VALUES('idle','t','idle',45,1,1,'{}')", []).unwrap();
    check("10235dee2a8c0ea3ce208ffbd6567e3b1e1508e7ddafb1dee599efa23256b05b", 3, "a");
}
