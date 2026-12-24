//! A write that goes through when it should not removes history OpenCode is using, or edits
//! another database.
use super::{
    super::binding::{EndpointKey, FileIdentity},
    Target,
    gate::{Marker, locked, opened},
};
use rusqlite::Connection;

/// Each audited layout, with one session a write may touch and the value OpenCode stored for it.
fn database(layout: &str) -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    build(&conn, layout);
    conn
}

fn build(conn: &Connection, layout: &str) {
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
}

/// Removes the message, as a job would, and says whether it is still there afterwards.
fn attempt(conn: &mut Connection, value: &str) -> (Result<(), &'static str>, i64) {
    let marker =
        Marker { value: value.into(), revision: 7, unchanged: Box::new(|| true), contended: Default::default() };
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
        assert_eq!(attempt(&mut database(layout), "fresh"), (Ok(()), 0));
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
        let mut conn = database(LAYOUTS[0]);
        conn.execute_batch(change).unwrap();
        assert_eq!(attempt(&mut conn, "fresh"), (Err(reason), 1), "{change}");
    }
}

#[test]
fn a_failed_job_is_rolled_back() {
    let mut conn = database(LAYOUTS[0]);
    let marker =
        Marker { value: "fresh".into(), revision: 7, unchanged: Box::new(|| true), contended: Default::default() };
    let target = Target { session: "s", directory: "/repo", project: "p" };
    let done: Result<(), _> = locked(&mut conn, &marker, &target, |conn| {
        conn.execute("DELETE FROM session_message", []).unwrap();
        Err("conflict")
    });
    assert_eq!(done, Err("conflict"));
    // OpenCode went away while the job ran.
    let gone = Marker { unchanged: Box::new(|| false), ..marker };
    let done = locked(&mut conn, &gone, &target, |conn| {
        conn.execute("DELETE FROM session_message", []).map_err(super::gate::reason)
    });
    assert_eq!(done, Err("unavailable"));
    let left: i64 = conn.query_row("SELECT count(*) FROM session_message", [], |row| row.get(0)).unwrap();
    assert_eq!(left, 1);
}

#[test]
fn a_job_that_holds_the_lock_too_long_is_stopped_and_rolled_back() {
    let mut conn = database(LAYOUTS[0]);
    let marker =
        Marker { value: "fresh".into(), revision: 7, unchanged: Box::new(|| true), contended: Default::default() };
    let target = Target { session: "s", directory: "/repo", project: "p" };
    let done: Result<(), _> = locked(&mut conn, &marker, &target, |conn| {
        conn.execute("DELETE FROM session_message", []).unwrap();
        let endless = "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM c) SELECT count(*) FROM c";
        // A caller that does not look at the failure still reports time.
        conn.query_row(endless, [], |_| Ok(())).map_err(|_| "unsupported_storage")
    });
    assert_eq!(done, Err("maintenance_required"));
    // A reason found after the limit, by nothing the limit stopped, is kept.
    let done: Result<(), _> = locked(&mut conn, &marker, &target, |_| {
        std::thread::sleep(super::gate::HELD);
        Err("not_deletable")
    });
    assert_eq!(done, Err("not_deletable"));
    let left: i64 = conn.query_row("SELECT count(*) FROM session_message", [], |row| row.get(0)).unwrap();
    assert_eq!(left, 1);
}

/// The same checks on a database file, opened as a write opens it.
#[test]
fn a_file_is_written_only_while_it_is_the_one_opencode_writes() {
    // A unique name, and `create_dir` fails where something already sits.
    // nosemgrep: rust.lang.security.temp-dir.temp-dir
    let dir = std::env::temp_dir().join(format!("codenomad-gate-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("opencode.db");
    let create = || {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL").unwrap();
        build(&conn, LAYOUTS[0]);
    };
    create();
    // A live process, as the daemon's is.
    let endpoint = EndpointKey {
        url: dir.to_string_lossy().into_owned(),
        pid: u64::from(std::process::id()),
        version: "2.6.7".into(),
        generation: 0,
    };
    let open = |revision: i64| {
        let marker =
            Marker { value: "fresh".into(), revision, unchanged: Box::new(|| true), contended: Default::default() };
        opened(&path, &FileIdentity::read(&path).unwrap(), &endpoint, &marker)
    };
    assert_eq!(open(8).err(), Some("maintenance_required"));

    let mut conn = open(7).unwrap();
    // OpenCode claims the session on its own connection.
    let opencode = Connection::open(&path).unwrap();
    opencode.execute("UPDATE session_v2 SET time_suspended=1", []).unwrap();
    assert_eq!(attempt(&mut conn, "fresh"), (Err("maintenance_required"), 1));
    // The Missions head table is gone and its triggers stay.
    opencode.execute_batch("UPDATE session_v2 SET time_suspended=NULL; DROP TABLE codenomad_mission_head_v1").unwrap();
    assert_eq!(attempt(&mut conn, "fresh"), (Err("unsupported_storage"), 1));
    drop((conn, opencode));

    // Another file, holding the same value, takes its place while the same daemon runs.
    std::fs::rename(&path, dir.join("moved.db")).unwrap();
    create();
    assert_eq!(open(7).err(), Some("unsupported_storage"));
    std::fs::remove_dir_all(&dir).ok();
}
