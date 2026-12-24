//! A trim removes whole exchanges for good: these rows, digests and receipts are what the
//! plugin's `trimTransaction` writes on `fixture.sql`.
use super::{
    Selection, Source, Target,
    gate::Marker,
    list, prune,
    trim::{self, Request, history, walk, write},
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const BEFORE: &str = "14fb322c6d440af7df44b9ea42876429c676b73765090b8ff781a5c45aa661f7";
const AFTER: &str = "977f3949a203b0faea7e9a528c4b539b76f0191d379933ebb34b2a52d7141c78";
const RECEIPT: &str = "plugin:0063006f00640065006e006f006d00610064:pruning/receipt/\
                       a5f3bd4bd3efad524f1aa065417ca67204819e689d4ec77f27bc3676252be6ff";
const KEPT: &str = "shell,rules,a,reply,b,body80,body90,body100,body110,body120,body130,body140,body150,summary";
const CONFIRMED: Request<'static> = Request { keep_id: "a", count: 3, revision: BEFORE };
/// Parts go with their message. Renaming a table into place would open the `temp` database, which
/// the fence refuses.
const CASCADE: &str = "CREATE TABLE held AS SELECT * FROM session_part; DROP TABLE session_part;
     CREATE TABLE session_part(message_id TEXT NOT NULL REFERENCES session_message(id) ON DELETE CASCADE,
       session_id TEXT NOT NULL, ordinal INTEGER NOT NULL, type TEXT NOT NULL, call_id TEXT,
       time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL,
       PRIMARY KEY(message_id, ordinal));
     INSERT INTO session_part SELECT * FROM held; DROP TABLE held;";

/// The fixture with what a write requires, its parts as `session_part` has them.
fn build(conn: &Connection, cascade: bool) {
    // As a write connection sets it.
    conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
    conn.execute_batch(include_str!("fixture.sql")).unwrap();
    conn.execute_batch(if cascade { CASCADE } else { "" }).unwrap();
    conn.execute_batch(
        "INSERT INTO session_part VALUES('old','t',0,'text',NULL,1,1,'{\"type\":\"text\",\"text\":\"gone\"}');
         ALTER TABLE session_v2 ADD COLUMN time_suspended INTEGER;
         ALTER TABLE session_v2 ADD COLUMN time_compacting INTEGER;
         CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY, owner_id TEXT);
         CREATE TABLE event(aggregate_id TEXT);
         CREATE TABLE space(space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL,
           PRIMARY KEY(space, key));
         CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT, time_created INTEGER, time_updated INTEGER);
         INSERT INTO space VALUES('codenomad.database-proof','write','fresh',7);
         INSERT INTO event_sequence VALUES('t', NULL);",
    )
    .unwrap();
}

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    build(&conn, true);
    conn
}

fn marker() -> Marker {
    Marker { value: "fresh".into(), revision: 7, unchanged: Box::new(|| true), contended: Default::default() }
}

const TARGET: Target<'static> = Target { session: "t", directory: "/repo", project: "p" };

fn trim_it(conn: &mut Connection, dir: Option<&Path>, request: &Request<'_>) -> Value {
    history(conn, &marker(), &TARGET, dir, request)
}

fn done() -> Value {
    json!({ "status": "pruned", "messageID": "a", "removedCount": 3, "revision": AFTER })
}

fn blocked(reason: &str) -> Value {
    json!({ "status": "blocked", "reason": reason })
}

fn text(conn: &Connection, sql: &str) -> Option<String> {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

/// The messages of the trimmed session and every split part.
fn left(conn: &Connection) -> (String, String) {
    let ids = "SELECT group_concat(id) FROM (SELECT id FROM session_message WHERE session_id='t' ORDER BY seq)";
    let parts = "SELECT group_concat(message_id) FROM (SELECT message_id FROM session_part ORDER BY 1)";
    (text(conn, ids).unwrap(), text(conn, parts).unwrap())
}

/// A unique directory: `create_dir` fails where something already sits.
fn directory() -> PathBuf {
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let dir = std::env::temp_dir().join(format!("codenomad-trim-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn a_trim_writes_what_the_plugin_writes() {
    let mut conn = database();
    assert_eq!(trim_it(&mut conn, None, &CONFIRMED), done());
    assert_eq!(left(&conn), (KEPT.to_owned(), "reply,split,split".to_owned()));
    let receipt = text(&conn, "SELECT key || '=' || value FROM kv").unwrap();
    assert_eq!(receipt, format!("{RECEIPT}=\"{AFTER}\""));
    // A retry is answered from the receipt, and a new preview sees what it says.
    assert_eq!(trim_it(&mut conn, None, &CONFIRMED), done());
    let never = || false;
    let source = Source { conn: &conn, split: true, blobs_dir: None, cancelled: &never };
    let preview = trim::preview(&source, &TARGET).unwrap();
    assert_eq!((&preview["revision"], &preview["count"]), (&json!(AFTER), &json!(0)));
    // A cleanup lists the technical parts only now, once history is gone: both must still go through.
    conn.execute_batch(
        "UPDATE session_message SET data='{\"content\":[]}' WHERE id LIKE 'body%';
         INSERT INTO session_message VALUES('new','t','assistant',210,1,1,
           '{\"time\":{\"completed\":2},\"content\":[{\"type\":\"reasoning\",\"text\":\"x\"}]}');",
    )
    .unwrap();
    let source = Source { conn: &conn, split: true, blobs_dir: None, cancelled: &never };
    let listed = list::page(&source, &TARGET, None).unwrap()["candidates"].clone();
    let revision = listed[0]["revision"].as_str().unwrap();
    let request = prune::Request { message: "new", revision, selection: Selection::All, counts: (Some(0), Some(1)) };
    assert_eq!(prune::message(&mut conn, &marker(), &TARGET, None, &request)["status"], "pruned");
}

#[test]
fn a_refused_trim_leaves_the_history() {
    let other = |keep_id, count, revision| Request { keep_id, count, revision };
    let cases = [
        // Not what the preview showed.
        ("", other("b", 3, BEFORE), "conflict"),
        ("", other("a", 4, BEFORE), "conflict"),
        ("", other("a", 3, AFTER), "conflict"),
        // Refused by the plugin's request schema.
        ("", other("a", 0, BEFORE), "unavailable"),
        ("", other("", 3, BEFORE), "unavailable"),
        ("", other("a", 3, "A"), "unavailable"),
        ("UPDATE session_message SET data='{\"content\":[1]}' WHERE id='reply'", CONFIRMED, "conflict"),
        // A key the plugin does not list.
        (
            "CREATE TABLE extra(m TEXT REFERENCES session_message(id) ON DELETE CASCADE)",
            CONFIRMED,
            "unsupported_storage",
        ),
        (
            "DROP TABLE kv; CREATE TABLE kv(key TEXT, value TEXT, time_created INTEGER CHECK(0), time_updated INTEGER)",
            CONFIRMED,
            "unsupported_storage",
        ),
    ];
    for (change, request, reason) in cases {
        let mut conn = database();
        conn.execute_batch(change).unwrap();
        let before = left(&conn);
        assert_eq!(trim_it(&mut conn, None, &request), blocked(reason), "{change}");
        assert_eq!(left(&conn), before, "{change}");
    }
    // Parts that would stay behind their message.
    let mut conn = Connection::open_in_memory().unwrap();
    build(&conn, false);
    let before = left(&conn);
    assert_eq!(trim_it(&mut conn, None, &CONFIRMED), blocked("unsupported_storage"));
    assert_eq!(left(&conn), before);
}

#[test]
fn a_trim_stopped_before_its_commit_leaves_the_history_and_can_be_asked_again() {
    let mut conn = database();
    let before = left(&conn);
    // The last check before `COMMIT`, after the deletes.
    let gone = Marker { unchanged: Box::new(|| false), ..marker() };
    assert_eq!(history(&mut conn, &gone, &TARGET, None, &CONFIRMED), blocked("unavailable"));
    assert_eq!(left(&conn), before);
    assert_eq!(text(&conn, "SELECT group_concat(key) FROM kv"), None);
    assert_eq!(trim_it(&mut conn, None, &CONFIRMED), done());
}

/// A walk made before the lock must not be used once anything was committed after it.
#[test]
fn a_commit_made_since_the_walk_has_it_made_again() {
    let dir = directory();
    let path = dir.join("opencode.db");
    let mut ours = Connection::open(&path).unwrap();
    ours.execute_batch("PRAGMA journal_mode=WAL").unwrap();
    build(&ours, true);
    let walked = walk(&ours, &TARGET).unwrap();
    // A kept message changes: the rows the walk would remove are still the same.
    let other = Connection::open(&path).unwrap();
    other.execute("UPDATE session_message SET data='{\"content\":[1]}' WHERE id='reply'", []).unwrap();
    let before = left(&ours);
    assert_eq!(write(&mut ours, &marker(), &TARGET, None, &CONFIRMED, walked, false), Ok(None));
    assert_eq!(left(&ours), before);
    // The last attempt walks again under the lock: this walk still shows what was confirmed, so only
    // a new one can see the change.
    other.execute("UPDATE session_message SET data='{\"content\":[]}' WHERE id='reply'", []).unwrap();
    let walked = walk(&ours, &TARGET).unwrap();
    other.execute("UPDATE session_message SET data='{\"content\":[2]}' WHERE id='reply'", []).unwrap();
    assert_eq!(write(&mut ours, &marker(), &TARGET, None, &CONFIRMED, walked, true), Err("conflict"));
    assert_eq!(left(&ours), before);
    drop((ours, other));
    std::fs::remove_dir_all(&dir).ok();
}

/// A commit that lands between the walk and the lock has the trim walk again and refuse.
#[test]
fn a_trim_overtaken_by_a_commit_walks_again() {
    let dir = directory();
    let path = dir.join("opencode.db");
    let mut ours = Connection::open(&path).unwrap();
    ours.execute_batch("PRAGMA journal_mode=WAL").unwrap();
    ours.busy_timeout(Duration::from_secs(5)).unwrap();
    build(&ours, true);
    let before = left(&ours);
    let other = Connection::open(&path).unwrap();
    // Uncommitted while the first walk reads, so that walk matches what was confirmed.
    other
        .execute_batch("BEGIN IMMEDIATE; UPDATE session_message SET data='{\"content\":[1]}' WHERE id='reply'")
        .unwrap();
    let commit = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        other.execute_batch("COMMIT").unwrap();
    });
    assert_eq!(trim_it(&mut ours, None, &CONFIRMED), blocked("conflict"));
    commit.join().unwrap();
    assert_eq!(left(&ours), before);
    drop(ours);
    std::fs::remove_dir_all(&dir).ok();
}

/// `idle` markers go with the exchanges they close, without being counted as messages.
#[test]
fn idle_markers_go_with_the_exchanges() {
    let marked = "INSERT INTO session_message VALUES('done','t','idle',25,1,1,'{}'),('end','t','idle',210,1,1,'{}')";
    // With and without messages to remove beside the marker.
    for (change, count) in [("", 2), ("DELETE FROM session_message WHERE id IN ('old','obsolete')", 0)] {
        let mut conn = database();
        conn.execute_batch(marked).unwrap();
        conn.execute_batch(change).unwrap();
        let before = left(&conn);
        let never = || false;
        let source = Source { conn: &conn, split: true, blobs_dir: None, cancelled: &never };
        let preview = trim::preview(&source, &TARGET).unwrap();
        assert_eq!(preview["count"], json!(count));
        let revision = preview["revision"].as_str().unwrap().to_owned();
        let request = Request { keep_id: "rules", count, revision: &revision };
        let answer = trim_it(&mut conn, None, &request);
        if count == 0 {
            assert_eq!(answer, blocked("unavailable"));
            assert_eq!(left(&conn), before);
        } else {
            assert_eq!((&answer["status"], &answer["removedCount"]), (&json!("pruned"), &json!(count)));
            let kept = left(&conn).0;
            assert!(kept.starts_with("shell,rules,") && kept.ends_with(",summary,end"), "{kept}");
        }
    }
}

/// A receipt dropped without an error would leave a retry unanswered.
#[test]
fn a_receipt_silently_dropped_rolls_the_trim_back() {
    let table = "DROP TABLE kv; CREATE TABLE kv(key TEXT PRIMARY KEY, value TEXT, time_created INTEGER,
         time_updated INTEGER, one INTEGER DEFAULT 1 UNIQUE ON CONFLICT IGNORE)";
    // Without the other row, the same table takes the receipt.
    for (row, expected) in [("", done()), ("INSERT INTO kv(key) VALUES('other')", blocked("unsupported_storage"))] {
        let mut conn = database();
        conn.execute_batch(table).unwrap();
        conn.execute_batch(row).unwrap();
        let before = left(&conn);
        assert_eq!(trim_it(&mut conn, None, &CONFIRMED), expected);
        assert_eq!(left(&conn) == before, !row.is_empty());
    }
}

/// Past its limit under the lock, a trim removes nothing, however far it got.
#[test]
fn a_trim_past_its_time_under_the_lock_leaves_the_history() {
    let mut conn = database();
    let before = left(&conn);
    conn.update_hook(Some(|_, _: &str, table: &str, _| {
        if table == "kv" {
            std::thread::sleep(Duration::from_millis(4100));
        }
    }))
    .unwrap();
    assert_eq!(trim_it(&mut conn, None, &CONFIRMED), blocked("maintenance_required"));
    assert_eq!(left(&conn), before);
    assert_eq!(text(&conn, "SELECT group_concat(key) FROM kv"), None);
}

/// A blob still named by a kept message or by another conversation must survive.
#[test]
fn media_still_named_elsewhere_survives_a_trim() {
    let dir = directory();
    let hash = |letter: &str| letter.repeat(64);
    let (kept, shared, gone) = (hash("1"), hash("2"), hash("3"));
    let mut conn = database();
    conn.execute_batch(
        "CREATE TABLE blob_v2(id TEXT PRIMARY KEY, session_id TEXT, hash TEXT NOT NULL, mime TEXT NOT NULL,
           bytes INTEGER NOT NULL);
         CREATE TABLE blob_ref_v2(session_id TEXT NOT NULL, message_id TEXT NOT NULL,
           blob_id TEXT NOT NULL REFERENCES blob_v2(id), seq INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE session_asset(session_id TEXT, message_id TEXT,
           blob_id TEXT REFERENCES blob_v2(id) ON DELETE SET NULL);",
    )
    .unwrap();
    for (id, hash) in [("kept", &kept), ("shared", &shared), ("gone", &gone)] {
        conn.execute("INSERT INTO blob_v2 VALUES(?1,'t',?2,'image/png',1)", params![id, hash]).unwrap();
        std::fs::write(dir.join(hash), [0]).unwrap();
    }
    // `old` is removed, `a` is kept, `s` is another conversation.
    conn.execute_batch(
        "INSERT INTO blob_ref_v2 VALUES('t','old','kept',0),('t','a','kept',0),('t','old','shared',0),
           ('s','answer','shared',0),('t','old','gone',0);
         INSERT INTO session_asset VALUES('t','old','gone'),('t','a','kept');",
    )
    .unwrap();
    // The same in the older tables, where `aaaa…` is also another conversation's.
    let legacy = "a".repeat(64);
    conn.execute("INSERT INTO blob_ref VALUES('t','old',?1)", [&legacy]).unwrap();
    conn.execute("INSERT INTO blob VALUES(?1, x'00')", [&gone]).unwrap();
    conn.execute("INSERT INTO blob_ref VALUES('t','old',?1)", [&gone]).unwrap();

    assert_eq!(trim_it(&mut conn, Some(&dir), &CONFIRMED), done());
    let files = [&kept, &shared, &gone].map(|hash| dir.join(hash).exists());
    assert_eq!(files, [true, true, false]);
    let rows = |sql: &str| text(&conn, sql).unwrap();
    assert_eq!(rows("SELECT group_concat(id) FROM (SELECT id FROM blob_v2 ORDER BY 1)"), "kept,shared");
    assert_eq!(rows("SELECT group_concat(message_id) FROM session_asset"), "a");
    assert_eq!(
        rows("SELECT group_concat(message_id) FROM (SELECT message_id FROM blob_ref_v2 ORDER BY 1)"),
        "a,answer"
    );
    assert_eq!(rows("SELECT group_concat(hash) FROM blob"), legacy);
    std::fs::remove_dir_all(&dir).ok();
}

/// What lets the walk be done before the lock: inside the write transaction, `data_version` shows a
/// commit another connection made since the value was read.
#[test]
fn data_version_under_the_lock_shows_a_commit_made_since_the_walk() {
    let dir = directory();
    let path = dir.join("opencode.db");
    let ours = Connection::open(&path).unwrap();
    ours.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x); INSERT INTO t VALUES(1)").unwrap();
    let other = Connection::open(&path).unwrap();
    let commit = || other.execute("INSERT INTO t VALUES(2)", []).unwrap();
    let version = || ours.query_row("PRAGMA data_version", [], |row| row.get::<_, i64>(0)).unwrap();
    let rows = || ours.query_row("SELECT count(*) FROM t", [], |row| row.get::<_, i64>(0)).unwrap();
    let locked = || {
        ours.execute_batch("BEGIN IMMEDIATE").unwrap();
        let seen = version();
        ours.execute_batch("ROLLBACK").unwrap();
        seen
    };

    // Nothing committed: the walk is still true.
    let before = version();
    ours.execute_batch("BEGIN").unwrap();
    assert_eq!(rows(), 1);
    ours.execute_batch("ROLLBACK").unwrap();
    assert_eq!(locked(), before);
    // A commit after the walk.
    commit();
    assert_ne!(locked(), before);
    // A commit while the walk still reads the older snapshot.
    let before = version();
    ours.execute_batch("BEGIN").unwrap();
    assert_eq!(rows(), 2);
    commit();
    assert_eq!(rows(), 2);
    ours.execute_batch("ROLLBACK").unwrap();
    assert_ne!(locked(), before);

    drop((ours, other));
    std::fs::remove_dir_all(&dir).ok();
}
