//! A write that goes through when it should not removes history OpenCode is using, or edits
//! another database.
use super::{
    Target,
    gate::{Marker, locked},
};
use rusqlite::Connection;

/// Each audited layout, with one session a write may touch and the value OpenCode stored for it.
fn database(layout: &str) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(layout).unwrap();
    conn.execute_batch(
        "CREATE TABLE event_sequence(aggregate_id TEXT PRIMARY KEY, owner_id TEXT);
         CREATE TABLE event(aggregate_id TEXT);
         CREATE TABLE space(space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL,
           PRIMARY KEY(space, key));
         INSERT INTO space VALUES('codenomad.database-proof','write','fresh',7);
         INSERT INTO session_v2(id, directory, project_id) VALUES('s','/repo','p');
         INSERT INTO event_sequence VALUES('s', NULL);
         INSERT INTO session_message VALUES('m','s','user',1,1,1,'{\"text\":\"kept words\"}');",
    )
    .unwrap();
    conn
}

/// Removes the message, as a job would, and says whether it is still there afterwards.
fn attempt(conn: &Connection, value: &str) -> (Result<(), &'static str>, i64) {
    let marker = Marker { value: value.into(), revision: 7 };
    let target = Target { session: "s", directory: "/repo", project: "p" };
    let done = locked(conn, &marker, &target, |conn| {
        conn.execute("DELETE FROM session_message WHERE id='m'", []).map(drop).map_err(super::gate::reason)
    });
    let left = conn.query_row("SELECT count(*) FROM session_message", [], |row| row.get(0)).unwrap();
    (done, left)
}

const LAYOUTS: [&str; 2] = [include_str!("audited_compact.sql"), include_str!("audited_text.sql")];

#[test]
fn a_write_goes_through_on_either_audited_index() {
    for layout in LAYOUTS {
        assert_eq!(attempt(&database(layout), "fresh"), (Ok(()), 0));
    }
}

#[test]
fn a_write_is_refused_and_leaves_the_history() {
    let cases = [
        // Another database, or another server's value.
        ("UPDATE space SET value='other'", "maintenance_required"),
        ("UPDATE session_v2 SET time_suspended=1", "maintenance_required"),
        ("UPDATE session_v2 SET time_compacting=1", "maintenance_required"),
        ("UPDATE session_v2 SET revert='{}'", "maintenance_required"),
        ("UPDATE session_v2 SET directory='/other'", "not_deletable"),
        ("UPDATE session_v2 SET workspace_id='w'", "not_deletable"),
        ("UPDATE event_sequence SET owner_id='peer'", "unsupported_storage"),
        ("INSERT INTO event VALUES('s')", "unsupported_storage"),
        ("DELETE FROM event_sequence", "unsupported_storage"),
        ("CREATE TRIGGER extra AFTER DELETE ON session_message BEGIN SELECT 1; END", "unsupported_storage"),
        ("DROP TRIGGER session_search_message_delete", "unsupported_storage"),
        ("DROP VIEW session_search_source", "unsupported_storage"),
        ("CREATE TABLE session_search_extra(id)", "unsupported_storage"),
    ];
    for (change, reason) in cases {
        let conn = database(LAYOUTS[0]);
        conn.execute_batch(change).unwrap();
        assert_eq!(attempt(&conn, "fresh"), (Err(reason), 1), "{change}");
    }
}

#[test]
fn a_failed_job_is_rolled_back() {
    let conn = database(LAYOUTS[0]);
    let marker = Marker { value: "fresh".into(), revision: 7 };
    let target = Target { session: "s", directory: "/repo", project: "p" };
    let done: Result<(), _> = locked(&conn, &marker, &target, |conn| {
        conn.execute("DELETE FROM session_message", []).unwrap();
        Err("conflict")
    });
    assert_eq!(done, Err("conflict"));
    let left: i64 = conn.query_row("SELECT count(*) FROM session_message", [], |row| row.get(0)).unwrap();
    assert_eq!(left, 1);
}
