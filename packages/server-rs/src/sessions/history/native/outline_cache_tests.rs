//! A conversation held from an earlier read answers exactly like a read of the database.
use super::{
    binding::{EndpointKey, FileIdentity},
    layout::{LayoutMode, OutlineRequest},
    outline_cache::{self, Held, Source},
    project::read_outline_held,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

struct Db(Connection);

impl Db {
    /// `turns` of one prompt and one completed step with a tool call: sequences 3k+1 and 3k+2.
    fn new(turns: usize) -> Self {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL,
               seq INTEGER NOT NULL, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL);
             CREATE UNIQUE INDEX seq_idx ON session_message(session_id, seq);
             CREATE TABLE session_part(message_id TEXT NOT NULL, session_id TEXT NOT NULL, ordinal INTEGER NOT NULL,
               type TEXT NOT NULL, call_id TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL,
               data TEXT NOT NULL, PRIMARY KEY(message_id, ordinal));
             CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY, seq INTEGER NOT NULL, owner_id TEXT);
             CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT, time_created INTEGER, time_updated INTEGER);
             INSERT INTO event_sequence VALUES('s', 0, NULL);",
        )
        .unwrap();
        let db = Self(conn);
        db.0.execute_batch("BEGIN").unwrap();
        for _ in 0..turns {
            db.add("user", json!({"text": "go"}));
            let step = db.add("assistant", json!({"time": {"created": 1, "completed": 2}, "content": []}));
            db.part(step, 0, "tool", "read");
        }
        db.0.execute_batch("COMMIT").unwrap();
        db
    }

    /// OpenCode advances the sequence with every row it writes.
    fn event(&self) -> i64 {
        self.0.query_row("UPDATE event_sequence SET seq=seq+1 RETURNING seq", [], |r| r.get(0)).unwrap()
    }

    fn add(&self, kind: &str, data: Value) -> i64 {
        let seq = self.event();
        self.0
            .execute(
                "INSERT INTO session_message VALUES(?,'s',?,?,?,?,?)",
                params![format!("m{seq}"), kind, seq, seq, seq, data.to_string()],
            )
            .unwrap();
        seq
    }

    fn part(&self, message: i64, ordinal: i64, kind: &str, value: &str) {
        let call = (kind == "tool").then(|| format!("c{message}_{ordinal}"));
        let data = match &call {
            Some(id) => json!({"type": "tool", "id": id, "name": value}),
            None => json!({"type": kind, "text": value}),
        };
        self.0
            .execute(
                "INSERT OR REPLACE INTO session_part VALUES(?,'s',?,?,?,1,?,?)",
                params![format!("m{message}"), ordinal, kind, call, self.event(), data.to_string()],
            )
            .unwrap();
    }

    fn delete(&self, predicate: &str) {
        self.0.execute_batch(&format!("DELETE FROM session_message WHERE {predicate}")).unwrap();
        self.0
            .execute_batch("DELETE FROM session_part WHERE message_id NOT IN (SELECT id FROM session_message)")
            .unwrap();
    }

    fn receipt(&self, name: &str) {
        let plugin: String = "codenomad".chars().map(|c| format!("{:04x}", c as u32)).collect();
        self.0
            .execute("INSERT INTO kv VALUES(?,'{}',1,1)", [format!("plugin:{plugin}:pruning/receipt/{name}")])
            .unwrap();
    }

    fn page(&self, held: &mut Held, boundary: Option<&str>, cursor: Value) -> Value {
        let req = OutlineRequest {
            session_id: "s".into(),
            cursor: serde_json::from_value(cursor).unwrap(),
            start_after: -1,
            known: Vec::new(),
            mode: LayoutMode::Tools,
        };
        serde_json::to_value(read_outline_held(&self.0, &req, boundary, true, held, &|| false).unwrap()).unwrap()
    }

    fn walk(&self, held: &mut Held, boundary: Option<&str>) -> Vec<Value> {
        let mut pages = vec![self.page(held, boundary, Value::Null)];
        while !pages.last().unwrap()["cursor"].is_null() {
            let cursor = pages.last().unwrap()["cursor"].clone();
            pages.push(self.page(held, boundary, cursor));
        }
        pages
    }

    /// Reads with what is held and from nothing, and requires the same answer.
    #[track_caller]
    fn same(&self, held: &mut Held, boundary: Option<&str>) -> Vec<Value> {
        let kept = self.walk(held, boundary);
        assert_eq!(kept, self.walk(&mut Held::default(), boundary));
        kept
    }
}

fn entries(pages: &[Value]) -> usize {
    pages.iter().map(|p| p["entries"].as_array().unwrap().len()).sum()
}

#[test]
fn a_reopening_reads_only_what_is_new() {
    let db = Db::new(200);
    let mut held = Held::default();
    db.walk(&mut held, None);
    // Unreadable now: a read that touched this old step again would fail.
    db.0.execute("UPDATE session_message SET data='{' WHERE id='m2'", []).unwrap();
    assert_eq!(entries(&db.walk(&mut held, None)), 400);
    db.add("user", json!({"text": "more"}));
    let pages = db.walk(&mut held, None);
    assert_eq!((entries(&pages), pages[0]["total"].as_i64()), (401, Some(401)));
}

#[test]
fn new_streaming_and_compacted_messages_are_read() {
    let db = Db::new(200);
    let mut held = Held::default();
    db.same(&mut held, None);
    let step = db.add("assistant", json!({"time": {"created": 1}, "content": []}));
    db.same(&mut held, None);
    db.part(step, 0, "text", "");
    db.same(&mut held, None);
    db.part(step, 0, "text", "written");
    db.part(step, 1, "tool", "bash");
    db.same(&mut held, None);
    // Queued rows after the live step do not settle it.
    for _ in 0..100 {
        db.add("synthetic", json!({"text": "queued"}));
    }
    db.same(&mut held, None);
    db.part(step, 2, "tool", "grep");
    db.same(&mut held, None);
    db.add("compaction", json!({"status": "running"}));
    db.add("location-switched", json!({}));
    db.same(&mut held, None);
}

#[test]
fn committed_and_staged_reverts_and_deletions_are_seen() {
    let db = Db::new(200);
    let mut held = Held::default();
    db.same(&mut held, None);
    // Staged: the boundary and what follows are hidden.
    db.event();
    assert_eq!(entries(&db.same(&mut held, Some("m451"))), 300);
    db.event();
    assert_eq!(entries(&db.same(&mut held, None)), 400);
    // Committed near the end, then deep inside the held rows.
    for boundary in [390, 40] {
        db.delete(&format!("seq >= {boundary}"));
        db.event();
        db.same(&mut held, None);
        db.add("user", json!({"text": "again"}));
        db.same(&mut held, None);
    }
    // Removed from the middle.
    db.delete("seq = 7");
    db.event();
    db.same(&mut held, None);
}

#[test]
fn a_prune_or_trim_of_old_messages_is_seen() {
    let db = Db::new(200);
    let mut held = Held::default();
    db.same(&mut held, None);
    db.0.execute("DELETE FROM session_part WHERE message_id='m2'", []).unwrap();
    db.receipt("prune");
    assert_eq!(db.same(&mut held, None)[0]["entries"][1]["tools"], 0);
    db.delete("seq < 50");
    db.receipt("trim");
    db.same(&mut held, None);
}

#[test]
fn a_row_past_the_requested_end_is_not_read() {
    let db = Db::new(0);
    for _ in 0..10 {
        db.add("user", json!({"text": "go"}));
    }
    // Parts on a user message are storage the reader refuses.
    let refused = db.add("user", json!({"text": "refused"}));
    db.part(refused, 0, "text", "x");
    let cursor = json!({"after": -1, "through": 10});
    let page = db.page(&mut Held::default(), None, cursor.clone());
    assert_eq!(page["status"], "outline");
    let mut held = Held::default();
    assert_eq!(db.page(&mut held, None, cursor.clone()), page);
    assert_eq!(db.page(&mut held, None, cursor), page);

    // A horizon past the newest row claims nothing that arrives later.
    let db = Db::new(200);
    let mut held = Held::default();
    db.page(&mut held, None, json!({"after": -1, "through": 1000}));
    db.add("user", json!({"text": "later"}));
    db.same(&mut held, None);
}

#[test]
fn pages_of_one_walk_follow_writes_between_them() {
    let db = Db::new(20_000);
    let mut held = Held::default();
    let first = db.page(&mut held, None, Value::Null);
    let cursor = first["cursor"].clone();
    db.add("user", json!({"text": "during"}));
    assert_eq!(db.page(&mut held, None, cursor.clone()), db.page(&mut Held::default(), None, cursor.clone()));
    // The later page was kept too: its old step is not read again.
    db.0.execute("UPDATE session_message SET data='{' WHERE id='m29999'", []).unwrap();
    db.page(&mut held, None, cursor);
}

#[test]
fn rows_are_held_per_database_and_only_where_it_can_prove_them() {
    let file = |label: &str| {
        let path = crate::shared::test_dir(label).join("opencode.db");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "x").unwrap();
        Source {
            endpoint: EndpointKey { url: "http://127.0.0.1:1/".into(), pid: 1, version: "2".into(), generation: 1 },
            file_id: FileIdentity::read(&path).unwrap(),
            path,
        }
    };
    let (first, replaced) = (file("outline-cache-a"), file("outline-cache-b"));
    let db = Db::new(3);
    let held_rows =
        |source: &Source| outline_cache::with_held(source.clone(), "s", LayoutMode::Tools, |held| held.rows().len());
    outline_cache::with_held(first.clone(), "s", LayoutMode::Tools, |held| db.walk(held, None));
    assert_eq!(held_rows(&first), 6);
    assert_eq!(held_rows(&replaced), 0);
    outline_cache::forget(&first.endpoint, &first.path);
    assert_eq!(held_rows(&first), 0);
    // Another file under the same path: the rows of the previous one are let go.
    outline_cache::with_held(first.clone(), "s", LayoutMode::Tools, |held| db.walk(held, None));
    std::fs::rename(&first.path, first.path.with_extension("old")).unwrap();
    std::fs::write(&first.path, "y").unwrap();
    let renewed = Source { file_id: FileIdentity::read(&first.path).unwrap(), ..first.clone() };
    assert_eq!(held_rows(&renewed), 0);
    assert_eq!(held_rows(&first), 0);
    // A database without an event sequence proves nothing.
    db.0.execute_batch("DROP TABLE event_sequence").unwrap();
    outline_cache::with_held(first.clone(), "s", LayoutMode::Tools, |held| db.walk(held, None));
    assert_eq!(held_rows(&first), 0);
}

#[test]
fn pruning_receipt_bounds_match_utf16_hex_plugin_key() {
    let plugin: String = "codenomad".chars().map(|c| format!("{:04x}", c as u32)).collect();
    let prefix = format!("plugin:{plugin}:pruning/receipt");
    assert_eq!(outline_cache::PRUNING_RECEIPT_START, format!("{prefix}/"));
    assert_eq!(outline_cache::PRUNING_RECEIPT_END, format!("{prefix}0"));
}
