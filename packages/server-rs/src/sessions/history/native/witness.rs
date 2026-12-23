//! Public-HTTP session witness extraction and in-transaction SQLite verification.
use super::storage::storage_directory;
use rusqlite::Connection;
use serde_json::Value;

/// Fields extracted from the daemon's `GET /api/session/{id}` before the SQLite transaction.
#[derive(Clone, Debug)]
pub(super) struct SessionWitness {
    pub(super) id: String,
    pub(super) project_id: String,
    pub(super) directory: String,
    pub(super) workspace_id: Option<String>,
    pub(super) time_created: i64,
    pub(super) time_updated: i64,
    pub(super) revert_message_id: Option<String>,
}

impl SessionWitness {
    pub(super) fn from_placement_source(source: &Value) -> Option<Self> {
        let id = source["id"].as_str().filter(|s| !s.is_empty())?.to_owned();
        let project_id = source["projectID"].as_str().filter(|s| !s.is_empty())?.to_owned();
        let directory = source["location"]["directory"].as_str().filter(|s| !s.is_empty())?.to_owned();
        let workspace_id = match source["location"].get("workspaceID") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => return None,
        };
        let time = source.get("time")?.as_object()?;
        let time_created = time.get("created")?.as_i64()?;
        let time_updated = time.get("updated")?.as_i64()?;
        let revert_message_id = match source.get("revert") {
            None | Some(Value::Null) => None,
            Some(Value::Object(map)) => {
                Some(map.get("messageID").and_then(Value::as_str).filter(|s| !s.is_empty())?.to_owned())
            }
            _ => return None,
        };
        Some(Self { id, project_id, directory, workspace_id, time_created, time_updated, revert_message_id })
    }
}

/// Verifies `session_v2` inside the same SQLite read transaction against `SessionWitness`.
/// Returns `(revert_boundary_message_id, db_time_updated)` if all fields match and
/// `db_time_updated >= witness.time_updated`.
pub(super) fn verify_session_row(
    conn: &Connection,
    witness: &SessionWitness,
) -> Result<(Option<String>, i64), &'static str> {
    let dir = storage_directory(&witness.directory);
    let row = conn
        .query_row(
            "SELECT revert, time_created, time_updated FROM session_v2 \
             WHERE id=? AND directory=? AND project_id=? AND workspace_id IS ?",
            rusqlite::params![witness.id, dir, witness.project_id, witness.workspace_id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
        )
        .map_err(|_| "session_row_mismatch")?;
    let (db_revert_raw, db_created, db_updated) = row;
    if db_created != witness.time_created {
        return Err("session_identity_mismatch");
    }
    let db_revert_mid = match db_revert_raw {
        None => None,
        Some(raw) => {
            let v: Value = serde_json::from_str(&raw).map_err(|_| "session_revert_json")?;
            v.get("messageID").and_then(Value::as_str).map(str::to_owned)
        }
    };
    if db_revert_mid != witness.revert_message_id {
        return Err("session_revert_mismatch");
    }
    if db_updated < witness.time_updated {
        return Err("session_stale_db");
    }
    Ok((db_revert_mid, db_updated))
}

/// Post-read upper bound check against the daemon's `placement.latest()` session record.
pub(super) fn check_after_updated(db_time_updated: i64, newest_session: &Value) -> bool {
    newest_session
        .get("time")
        .and_then(|t| t.get("updated"))
        .and_then(Value::as_i64)
        .is_some_and(|after| db_time_updated <= after)
}
