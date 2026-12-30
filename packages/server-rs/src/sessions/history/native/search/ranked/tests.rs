use super::*;
use crate::sessions::history::native::storage::storage_directory;

const SCHEMA: &str = "
    CREATE TABLE session_v2(
        id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT,
        directory TEXT NOT NULL, title TEXT, revert TEXT,
        time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL
    );
    CREATE TABLE session_message(
        id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL,
        seq INTEGER NOT NULL, time_created INTEGER NOT NULL,
        time_updated INTEGER NOT NULL, data TEXT NOT NULL
    );
    CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
";

fn request(since: Option<&str>, token: Option<String>) -> Request {
    Request { query: "needle".into(), technical: false, since: since.map(str::to_owned), until: None, limit: 10, token }
}

#[test]
fn empty_location_skips_scan_while_keeping_horizon_and_date_checks() {
    let base = crate::fs_util::paths::canonicalize(crate::shared::test_dir("ranked-empty-scope")).unwrap();
    let (empty, populated) = (base.join("empty"), base.join("populated"));
    std::fs::create_dir_all(&empty).unwrap();
    std::fs::create_dir_all(&populated).unwrap();
    let empty_dir = empty.to_string_lossy().into_owned();
    let populated_dir = populated.to_string_lossy().into_owned();
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES('ses_other','prj_1',NULL,?,'Other',NULL,100,200)",
        [storage_directory(&populated_dir)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m1','ses_other','user',1,101,101,?)",
        [json!({ "time": { "created": 101 }, "text": "needle here" }).to_string()],
    )
    .unwrap();

    let scope = Scope { directory: empty_dir.clone(), project: "prj_1".into(), session: None };
    let req = request(None, None);
    let zero = read(&conn, false, &scope, &req, &|| false).unwrap();
    assert_eq!(zero["status"], "ranked");
    assert_eq!(zero["scanned"], 0);
    assert_eq!(zero["hits"], json!([]));
    assert!(zero["cursor"].is_null());

    conn.execute(
        "INSERT INTO session_v2 VALUES('ses_empty','prj_1',NULL,?,'Empty',NULL,100,200)",
        [storage_directory(&empty_dir)],
    )
    .unwrap();
    let empty_sessions = read(&conn, false, &scope, &req, &|| false).unwrap();
    assert_eq!(empty_sessions["status"], "ranked");
    assert_eq!(empty_sessions["scanned"], 0);
    assert_eq!(empty_sessions["hits"], json!([]));
    assert!(empty_sessions["cursor"].is_null());

    let binding = cursor::digest(&json!([
        scope.directory,
        scope.project,
        req.query,
        req.technical,
        req.since,
        req.until,
        req.limit
    ]));
    let stale =
        cursor::seal(&binding, &Continuation { through: 1, before: 1, examined: 0, sentinel: hex("deleted_message") })
            .unwrap();
    let restart = read(&conn, false, &scope, &request(None, Some(stale)), &|| false).unwrap();
    assert_eq!(restart["status"], "restart_required");

    assert!(read(&conn, false, &scope, &request(Some("2026-13-45"), None), &|| false).is_err());

    let _ = std::fs::remove_dir_all(&base);
}
