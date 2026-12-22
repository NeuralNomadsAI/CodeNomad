//! Public-HTTP session and message-head witness extraction and in-transaction SQLite verification.
use super::storage::{BEFORE_REVERT, storage_directory};
use rusqlite::Connection;
use serde_json::Value;

pub(super) const MESSAGE_HEAD_PREFIX_BYTES: usize = 64 * 1024;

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

/// Witness from `GET /api/session/{id}/message?limit=1&order=desc` on first binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MessageHeadWitness {
    Empty,
    Head { id: String, kind: String },
}

/// Extracts `MessageHeadWitness` from a full body or a truncated 64 KiB prefix of
/// `GET /api/session/{id}/message?limit=1&order=desc` without materializing large tool payloads.
pub(super) fn parse_message_head_prefix(bytes: &[u8], complete: bool) -> Option<MessageHeadWitness> {
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(err) if !complete && err.error_len().is_none() => std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()?,
        Err(_) => return None,
    };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if complete && let Ok(val) = serde_json::from_str::<Value>(text) {
        let rows = val.get("data").and_then(Value::as_array)?;
        let Some(first) = rows.first() else {
            return Some(MessageHeadWitness::Empty);
        };
        let id = first.get("id")?.as_str().filter(|s| !s.is_empty())?.to_owned();
        let kind = first.get("type")?.as_str().filter(|s| !s.is_empty())?.to_owned();
        return Some(MessageHeadWitness::Head { id, kind });
    }
    let b = text.as_bytes();
    let mut i = skip_ws(b, 0);
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let data_arr_start = loop {
        i = skip_ws(b, i);
        if b.get(i) == Some(&b',') {
            i = skip_ws(b, i + 1);
        }
        let (key, next) = parse_json_str(text, i)?;
        i = skip_ws(b, next);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        if key == "data" {
            break i;
        }
        i = skip_json_value(b, i)?;
    };
    if b.get(data_arr_start) != Some(&b'[') {
        return None;
    }
    i = skip_ws(b, data_arr_start + 1);
    if b.get(i) == Some(&b']') {
        return Some(MessageHeadWitness::Empty);
    }
    if b.get(i) != Some(&b'{') {
        return None;
    }
    i += 1;
    let (mut id, mut kind) = (None, None);
    while i < b.len() {
        i = skip_ws(b, i);
        if b.get(i) == Some(&b',') {
            i = skip_ws(b, i + 1);
        }
        if b.get(i) == Some(&b'}') {
            break;
        }
        let (key, next) = parse_json_str(text, i)?;
        i = skip_ws(b, next);
        if b.get(i) != Some(&b':') {
            return None;
        }
        i = skip_ws(b, i + 1);
        match key.as_str() {
            "id" if id.is_none() => {
                let (val, end) = parse_json_str(text, i)?;
                if !val.is_empty() {
                    id = Some(val);
                }
                i = end;
            }
            "type" if kind.is_none() => {
                let (val, end) = parse_json_str(text, i)?;
                if !val.is_empty() {
                    kind = Some(val);
                }
                i = end;
            }
            _ => i = skip_json_value(b, i)?,
        }
        if let (Some(id_v), Some(kind_v)) = (&id, &kind) {
            return Some(MessageHeadWitness::Head { id: id_v.clone(), kind: kind_v.clone() });
        }
    }
    id.zip(kind).map(|(id, kind)| MessageHeadWitness::Head { id, kind })
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

fn skip_json_str(b: &[u8], start: usize) -> Option<usize> {
    if b.get(start) != Some(&b'"') {
        return None;
    }
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

fn parse_json_str(text: &str, start: usize) -> Option<(String, usize)> {
    let end = skip_json_str(text.as_bytes(), start)?;
    Some((serde_json::from_str(&text[start..end]).ok()?, end))
}

fn skip_json_value(b: &[u8], start: usize) -> Option<usize> {
    let mut i = skip_ws(b, start);
    match *b.get(i)? {
        b'"' => skip_json_str(b, i),
        b'{' | b'[' => {
            let mut depth = 0usize;
            while i < b.len() {
                match b[i] {
                    b'"' => i = skip_json_str(b, i)?,
                    b'{' | b'[' => {
                        depth += 1;
                        i += 1;
                    }
                    b'}' | b']' => {
                        depth -= 1;
                        i += 1;
                        if depth == 0 {
                            return Some(i);
                        }
                    }
                    _ => i += 1,
                }
            }
            None
        }
        _ => {
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            (i > start).then_some(i)
        }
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

/// Verifies the newest-message witness inside the same SQLite read transaction.
/// For `Empty`, the staged revert boundary is applied so a session reverted at its first message
/// matches if the API hides reverted rows. For `Head`, existence of `(id, type)` in the session's
/// `session_message` rows is checked (matching OpenCode 2.6.7's unfiltered `/message` endpoint
/// while tolerating newer messages appended after the HTTP probe).
pub(super) fn verify_message_head(
    conn: &Connection,
    session_id: &str,
    boundary: Option<&str>,
    head: &MessageHeadWitness,
) -> Result<(), &'static str> {
    match head {
        MessageHeadWitness::Empty => {
            let where_clause =
                if boundary.is_some() { format!("session_id=?{BEFORE_REVERT}") } else { "session_id=?".into() };
            let sql = format!("SELECT EXISTS(SELECT 1 FROM session_message WHERE {where_clause})");
            let mut stmt = conn.prepare(&sql).map_err(|_| "head_check_sql")?;
            let exists: i64 = if let Some(b) = boundary {
                stmt.query_row(rusqlite::params![session_id, b], |r| r.get(0))
            } else {
                stmt.query_row(rusqlite::params![session_id], |r| r.get(0))
            }
            .map_err(|_| "head_check_query")?;
            if exists != 0 { Err("head_non_empty_mismatch") } else { Ok(()) }
        }
        MessageHeadWitness::Head { id, kind } => {
            let db_type: String = conn
                .query_row(
                    "SELECT type FROM session_message WHERE session_id=? AND id=?",
                    rusqlite::params![session_id, id],
                    |r| r.get(0),
                )
                .map_err(|_| "head_missing_in_db")?;
            if &db_type != kind { Err("head_type_mismatch") } else { Ok(()) }
        }
    }
}

/// Post-read upper bound check against the daemon's `placement.latest()` session record.
pub(super) fn check_after_updated(db_time_updated: i64, newest_session: &Value) -> bool {
    newest_session
        .get("time")
        .and_then(|t| t.get("updated"))
        .and_then(Value::as_i64)
        .is_some_and(|after| db_time_updated <= after)
}
