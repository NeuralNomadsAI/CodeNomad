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

#[test]
fn prebuilt_terms_match_single_read_and_keep_cursor_precedence() {
    let base = crate::shared::test_dir("ranked-prebuilt-terms");
    let (populated, empty) = (base.join("populated"), base.join("empty"));
    std::fs::create_dir_all(&populated).unwrap();
    std::fs::create_dir_all(&empty).unwrap();
    let populated_dir = populated.to_string_lossy().into_owned();
    let empty_dir = empty.to_string_lossy().into_owned();
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES('ses_pop','prj_1',NULL,?,'Pop',NULL,100,200)",
        [storage_directory(&populated_dir)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m1','ses_pop','user',1,101,101,?)",
        [json!({ "time": { "created": 101 }, "text": "needle here" }).to_string()],
    )
    .unwrap();

    let pop_scope = Scope { directory: populated_dir, project: "prj_1".into(), session: None };
    let empty_scope = Scope { directory: empty_dir, project: "prj_1".into(), session: None };

    let needle_req = request(None, None);
    let needle_terms = Terms::new(&needle_req.query, needle_req.technical);
    let pop = read_with_terms(&conn, false, &pop_scope, &needle_req, &needle_terms, &|| false).unwrap();
    assert_eq!(pop["hits"].as_array().unwrap().len(), 1);
    assert_eq!(pop, read(&conn, false, &pop_scope, &needle_req, &|| false).unwrap());
    assert_eq!(
        read_with_terms(&conn, false, &empty_scope, &needle_req, &needle_terms, &|| false).unwrap(),
        read(&conn, false, &empty_scope, &needle_req, &|| false).unwrap()
    );

    let blank_req = Request { query: "!".into(), technical: false, since: None, until: None, limit: 10, token: None };
    let blank_terms = Terms::new(&blank_req.query, blank_req.technical);
    assert!(blank_terms.as_ref().unwrap().is_none());
    assert_eq!(
        read_with_terms(&conn, false, &pop_scope, &blank_req, &blank_terms, &|| false).unwrap(),
        read(&conn, false, &pop_scope, &blank_req, &|| false).unwrap()
    );

    let bad_cursor_req = Request { token: Some("foreign-cursor".into()), ..blank_req };
    assert!(matches!(
        read_with_terms(&conn, false, &pop_scope, &bad_cursor_req, &blank_terms, &|| false),
        Err(ReadError::Fallback("search_foreign_cursor"))
    ));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn ranked_slice_caps_batch_duration_stops_on_restart_and_honors_cancel() {
    use super::super::{RankedBatchParams, RankedTarget, read_ranked_slice};
    use std::cell::Cell;

    let base = crate::shared::test_dir("ranked-slice-controls");
    let (populated, empty) = (base.join("populated"), base.join("empty"));
    let missing = base.join("missing");
    std::fs::create_dir_all(&populated).unwrap();
    std::fs::create_dir_all(&empty).unwrap();
    let populated_dir = populated.to_string_lossy().into_owned();
    let empty_dir = empty.to_string_lossy().into_owned();
    let missing_dir = missing.to_string_lossy().into_owned();

    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute(
        "INSERT INTO session_v2 VALUES('ses_pop','prj_1',NULL,?,'Pop',NULL,100,200)",
        [storage_directory(&populated_dir)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_message VALUES('m1','ses_pop','user',1,101,101,?)",
        [json!({ "time": { "created": 101 }, "text": "needle here" }).to_string()],
    )
    .unwrap();

    let params = RankedBatchParams { query: "needle".into(), technical: false, since: None, until: None, limit: 10 };
    let built = Terms::new(&params.query, params.technical);
    let targets = vec![
        RankedTarget { directory: populated_dir.clone(), project: "prj_1".into(), token: None },
        RankedTarget { directory: empty_dir.clone(), project: "prj_1".into(), token: None },
    ];

    // 1. Duration cap yields after completing at least one target and matches an uncapped run.
    let uncapped =
        read_ranked_slice(&conn, false, &params, &targets, &built, std::time::Duration::from_secs(60), &|| false)
            .unwrap();
    assert_eq!(uncapped.consumed, 2);
    assert!(uncapped.stopped);
    let first =
        read_ranked_slice(&conn, false, &params, &targets, &built, std::time::Duration::ZERO, &|| false).unwrap();
    assert_eq!(first.consumed, 1);
    assert!(!first.stopped);
    assert_eq!(first.outputs.len(), 1);
    let second =
        read_ranked_slice(&conn, false, &params, &targets[1..], &built, std::time::Duration::ZERO, &|| false).unwrap();
    assert_eq!(second.consumed, 1);
    assert!(second.stopped);
    assert_eq!(second.outputs.len(), 1);
    let mut combined = first.outputs;
    combined.extend(second.outputs);
    assert_eq!(combined, uncapped.outputs);

    // 2. A non-ranked status (`restart_required`) stops before touching later targets.
    let binding = cursor::digest(&json!([
        populated_dir,
        "prj_1",
        params.query,
        params.technical,
        params.since,
        params.until,
        params.limit
    ]));
    let stale =
        cursor::seal(&binding, &Continuation { through: 1, before: 1, examined: 0, sentinel: hex("deleted_message") })
            .unwrap();
    let restart_targets = vec![
        RankedTarget { directory: populated_dir, project: "prj_1".into(), token: Some(stale) },
        RankedTarget { directory: missing_dir.clone(), project: "prj_1".into(), token: None },
    ];
    let stopped =
        read_ranked_slice(&conn, false, &params, &restart_targets, &built, std::time::Duration::from_secs(60), &|| {
            false
        })
        .unwrap();
    assert_eq!(stopped.consumed, 1);
    assert!(stopped.stopped);
    assert_eq!(stopped.outputs.len(), 1);
    assert_eq!(stopped.outputs[0]["status"], "restart_required");

    // 3. Cancellation between targets aborts before `Ownership::new` runs on the missing directory.
    let cancel_targets = vec![
        RankedTarget { directory: empty_dir, project: "prj_1".into(), token: None },
        RankedTarget { directory: missing_dir, project: "prj_1".into(), token: None },
    ];
    let calls = Cell::new(0usize);
    let cancel_fn = || {
        let n = calls.get();
        calls.set(n + 1);
        n >= 1
    };
    let err = read_ranked_slice(
        &conn,
        false,
        &params,
        &cancel_targets,
        &built,
        std::time::Duration::from_secs(60),
        &cancel_fn,
    );
    assert!(matches!(err, Err(ReadError::Cancelled)));
    assert_eq!(calls.get(), 2);

    let _ = std::fs::remove_dir_all(&base);
}
