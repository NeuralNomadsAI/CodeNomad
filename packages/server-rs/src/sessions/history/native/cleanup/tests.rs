//! A wrong revision, part position or trim boundary removes the wrong history, so these expected
//! values are what the plugin's functions answer on `fixture.sql`.
use super::{Plan, Selection, Source, Target, plan, preview, trim};
use rusqlite::Connection;
use serde_json::json;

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
