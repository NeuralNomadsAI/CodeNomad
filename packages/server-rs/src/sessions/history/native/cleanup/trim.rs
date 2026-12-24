//! The history a trim removes (`trim.ts`): one newest-first walk that digests the exact stored
//! bodies and finds the oldest message kept.
use super::{ReadError, Source, Target, hex, storage_directory};
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Stored bytes of history a trim keeps.
const KEEP_BYTES: i64 = 64 * 1024 * 1024;
const MAX_ROW_BYTES: i64 = 512 * 1024 * 1024;
const MAX_SEQ: i64 = 9_007_199_254_740_991;

/// The oldest message a trim keeps.
pub(super) struct Boundary {
    pub(super) keep_id: String,
    pub(super) seq: i64,
    /// The digest of the history once the trim has run.
    pub(super) retained: Sha256,
}

pub(super) struct Snapshot {
    /// Digest of the whole history, as stored.
    pub(super) revision: String,
    /// Messages before the boundary that a trim removes, without the `idle` markers.
    pub(super) count: u64,
    pub(super) markers: u64,
    pub(super) boundary: Option<Boundary>,
    /// SQL condition, on `session_message`, for the rows a trim keeps wherever they are.
    pub(super) protect: String,
}

/// The reply of the plugin's `previewTrim` RPC.
pub(super) fn preview(source: &Source<'_>, target: &Target<'_>) -> Result<Value, ReadError> {
    let owned = source
        .conn
        .query_row(
            "SELECT 1 FROM session_v2 WHERE id=?1 AND directory=?2 AND project_id=?3 AND workspace_id IS NULL",
            params![target.session, storage_directory(target.directory), target.project],
            |_| Ok(()),
        )
        .optional()
        .map_err(|_| source.failed("trim_session_query"))?;
    if owned.is_none() {
        return Ok(json!({ "status": "blocked", "reason": "unavailable" }));
    }
    let Snapshot { revision, count, boundary, .. } = snapshot(source, target.session)?;
    let keep = boundary.filter(|_| count > 0).map(|boundary| boundary.keep_id);
    Ok(json!({ "status": "preview", "revision": revision, "count": count, "keepID": keep }))
}

/// OpenCode renders the epoch baseline plus these chronological changes. Older epochs have already
/// folded their notices into the current baseline.
fn protected(conn: &Connection, last_idle: i64) -> rusqlite::Result<String> {
    let epochs = conn
        .query_row("SELECT 1 FROM sqlite_schema WHERE name='instruction_state' AND type='table'", [], |_| Ok(()))
        .optional()?;
    let epoch = if epochs.is_some() {
        "coalesce((SELECT i.epoch_start FROM instruction_state i WHERE i.session_id=session_message.session_id),0)"
    } else {
        "0"
    };
    Ok(format!(
        "CASE WHEN type='system' AND seq>={epoch} THEN json_extract(data,'$.metadata.notice') IS 'instructions' \
         WHEN type='shell' THEN json_extract(data,'$.time.completed') IS NULL OR json_extract(data,'$.status') IS 'running' \
         WHEN type='idle' THEN seq={last_idle} ELSE 0 END"
    ))
}

/// The last `idle` marker, and whether turns are the busy periods those markers close
/// (OpenCode's `session/diff.ts`). A fork can stop before its first one.
fn turns(conn: &Connection, session: &str) -> rusqlite::Result<(i64, bool)> {
    let last: Option<i64> =
        conn.query_row("SELECT max(seq) FROM session_message WHERE session_id=? AND type='idle'", [session], |row| {
            row.get(0)
        })?;
    if last.is_some() {
        return Ok((last.unwrap_or(-1), true));
    }
    let forks = conn
        .query_row("SELECT 1 FROM pragma_table_info('session_v2') WHERE name='fork_session_id'", [], |_| Ok(()))
        .optional()?;
    let forked = forks.is_some()
        && conn
            .query_row("SELECT 1 FROM session_v2 WHERE id=? AND fork_session_id IS NOT NULL", [session], |_| Ok(()))
            .optional()?
            .is_some();
    Ok((-1, forked))
}

/// The exact stored bytes of a `data` column.
fn body(column: &str) -> String {
    format!(
        "CASE WHEN typeof({column})='text' AND octet_length({column})<={MAX_ROW_BYTES} THEN CAST({column} AS BLOB) END"
    )
}

/// A value as `JSON.stringify` writes it in a row's digest header.
fn scalar(row: &Row<'_>, at: usize) -> Option<Value> {
    match row.get_ref(at).ok()? {
        ValueRef::Null => Some(Value::Null),
        // An ordinal, which the plugin's reads refuse beyond 2^53 - 1.
        ValueRef::Integer(value) => (0..=MAX_SEQ).contains(&value).then(|| value.into()),
        ValueRef::Text(value) => std::str::from_utf8(value).ok().map(Value::from),
        ValueRef::Real(_) | ValueRef::Blob(_) => None,
    }
}

struct Walk {
    hash: Sha256,
    bytes: i64,
    boundary: Option<Boundary>,
}

impl Walk {
    /// Adds one stored body. Only the retained suffix needs a size.
    fn append(&mut self, body: &[u8], mut header: Vec<Value>, marker: bool, protected: bool) {
        if !marker && self.bytes < KEEP_BYTES {
            self.bytes += body.len() as i64;
        }
        header.push(body.len().into());
        let header = Value::Array(header).to_string();
        self.hash.update(&header);
        self.hash.update(body);
        if protected && let Some(boundary) = &mut self.boundary {
            boundary.retained.update(&header);
            boundary.retained.update(body);
        }
    }
}

/// Keeps the whole turn crossing [`KEEP_BYTES`] and any earlier turns that retained compactions
/// need. Call inside one transaction.
pub(super) fn snapshot(source: &Source<'_>, session: &str) -> Result<Snapshot, ReadError> {
    let conn = source.conn;
    let failed = |_: rusqlite::Error| source.failed("trim_query");
    let invalid = || ReadError::Fallback("trim_unsupported_row");
    let (last_idle, grouped) = turns(conn, session).map_err(failed)?;
    let protect = protected(conn, last_idle).map_err(failed)?;
    let data = body("data");
    let mut parts = if source.split {
        let sql = format!(
            "SELECT session_id,ordinal,type,call_id,{data} FROM session_part WHERE message_id=? ORDER BY ordinal"
        );
        Some(conn.prepare(&sql).map_err(failed)?)
    } else {
        None
    };
    let mut opening = conn
        .prepare(
            "SELECT min(seq) FROM session_message WHERE session_id=?1 AND seq>coalesce((\
             SELECT max(seq) FROM session_message WHERE session_id=?1 AND type='idle' AND seq<?2),-1)",
        )
        .map_err(failed)?;
    let mut rows = conn
        .prepare(&format!(
            "SELECT id,seq,type,{data},{protect},\
             CASE WHEN type='compaction' AND json_extract(data,'$.status')='completed' THEN \
               (SELECT anchor.seq FROM session_message anchor WHERE anchor.session_id=session_message.session_id \
                 AND anchor.id=json_extract(session_message.data,'$.metadata.keepID')) END \
             FROM session_message WHERE session_id=? ORDER BY seq DESC"
        ))
        .map_err(failed)?;
    let mut walk = Walk { hash: Sha256::new(), bytes: 0, boundary: None };
    walk.hash.update(json!([session, KEEP_BYTES]).to_string());
    let (mut count, mut markers) = (0u64, 0u64);
    let (mut previous, mut required) = (i64::MAX, i64::MAX);
    let mut rows = rows.query([session]).map_err(failed)?;
    while let Some(row) = rows.next().map_err(failed)? {
        if (source.cancelled)() {
            return Err(ReadError::Cancelled);
        }
        let id: String = row.get(0).map_err(failed)?;
        let seq: i64 = row.get(1).map_err(failed)?;
        let kind: String = row.get(2).map_err(failed)?;
        if !(0..=MAX_SEQ).contains(&seq) || seq >= previous {
            return Err(invalid());
        }
        previous = seq;
        let kept: bool = row.get::<_, Option<bool>>(4).map_err(failed)?.unwrap_or(false);
        // A summary reconstructs recent text from keepID through the summary. Following anchors
        // while walking backwards also covers nested windows.
        if walk.boundary.is_none()
            && let Some(anchor) = row.get::<_, Option<i64>>(5).map_err(failed)?
        {
            required = required.min(anchor);
        }
        if walk.boundary.is_some() && !kept {
            if kind == "idle" { markers += 1 } else { count += 1 }
        }
        let ValueRef::Blob(bytes) = row.get_ref(3).map_err(failed)? else { return Err(invalid()) };
        walk.append(
            bytes,
            vec!["message".into(), id.clone().into(), seq.into(), kind.clone().into()],
            kind == "idle",
            kept,
        );
        if let Some(parts) = &mut parts {
            let mut parts = parts.query([id.as_str()]).map_err(failed)?;
            while let Some(part) = parts.next().map_err(failed)? {
                if (source.cancelled)() {
                    return Err(ReadError::Cancelled);
                }
                if part.get::<_, String>(0).map_err(failed)? != session {
                    return Err(invalid());
                }
                let mut header = vec![Value::from("part")];
                for at in 1..4 {
                    header.push(scalar(part, at).ok_or_else(invalid)?);
                }
                let ValueRef::Blob(bytes) = part.get_ref(4).map_err(failed)? else { return Err(invalid()) };
                walk.append(bytes, header, false, kept);
            }
        }
        if walk.boundary.is_none() && walk.bytes >= KEEP_BYTES && seq <= required && (grouped || kind == "user") {
            // The first input after idle can be synthetic, followed by user steering.
            if grouped {
                required = opening.query_row(params![session, seq], |row| row.get(0)).map_err(failed)?;
            }
            if !grouped || seq == required {
                walk.boundary = Some(Boundary { keep_id: id, seq, retained: walk.hash.clone() });
            }
        }
    }
    Ok(Snapshot { revision: hex(&walk.hash.finalize()), count, markers, boundary: walk.boundary, protect })
}
