//! A trim (`trim.ts`): one newest-first walk that digests the exact stored bodies and finds the
//! oldest message kept, then one transaction that removes what is older.
use super::{
    super::storage::detect_split_storage, ReadError, Source, Target, audit, gate, hex, is_hex64, is_id, prune,
    storage_directory,
};
use rusqlite::{Connection, OptionalExtension, Row, params, types::Value as Sql, types::ValueRef};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};

/// How long a trim may hold the lock, its walk included when it has to be made there: under the
/// 5 s OpenCode's own writes wait. Past it the whole trim rolls back.
const HELD: Duration = Duration::from_secs(4);
/// Walks made before the lock before one is made under it.
const WALKS: usize = 3;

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

/// What the user confirmed from a preview.
pub(super) struct Request<'a> {
    pub(super) keep_id: &'a str,
    pub(super) count: u64,
    pub(super) revision: &'a str,
}

/// A walk made before the lock, and the connection's `data_version` before it.
pub(super) struct Walked {
    version: i64,
    snapshot: Result<Snapshot, &'static str>,
}

/// The plugin's `trimHistory` RPC.
pub(super) fn history(
    conn: &mut Connection,
    marker: &gate::Marker,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    request: &Request<'_>,
) -> Value {
    // `trimInput`: what the plugin refuses before it opens anything.
    let valid = is_id(target.session)
        && is_id(request.keep_id)
        && is_hex64(request.revision)
        && (1..=MAX_SEQ as u64).contains(&request.count);
    if !valid {
        return prune::blocked("unavailable");
    }
    let mut walks = 0;
    loop {
        walks += 1;
        let done = walk(conn, target)
            .and_then(|walked| write(conn, marker, target, blobs_dir, request, walked, walks == WALKS));
        match done {
            Ok(Some(result)) => return result,
            Ok(None) => {}
            Err(reason) => return prune::blocked(reason),
        }
    }
}

/// Reads the history before the lock, so that it is not held for that.
pub(super) fn walk(conn: &Connection, target: &Target<'_>) -> Result<Walked, &'static str> {
    let version = data_version(conn)?;
    conn.execute_batch("BEGIN").map_err(gate::reason)?;
    let snapshot = read(conn, target);
    conn.execute_batch("ROLLBACK").map_err(gate::reason)?;
    Ok(Walked { version, snapshot })
}

/// Changes, on one connection, when any other one commits.
fn data_version(conn: &Connection) -> Result<i64, &'static str> {
    conn.query_row("PRAGMA data_version", [], |row| row.get(0)).map_err(gate::reason)
}

fn read(conn: &Connection, target: &Target<'_>) -> Result<Snapshot, &'static str> {
    let unsupported = "unsupported_storage";
    let split = detect_split_storage(conn).map_err(|_| unsupported)?;
    let never = || false;
    let source = Source { conn, split, blobs_dir: None, cancelled: &never };
    snapshot(&source, target.session).map_err(|_| unsupported)
}

/// `trimTransaction`. `None` when another connection committed since the walk, which can then be
/// made again: the `last` one is made under the lock instead, as the plugin does.
pub(super) fn write(
    conn: &mut Connection,
    marker: &gate::Marker,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    request: &Request<'_>,
    walked: Walked,
    last: bool,
) -> Result<Option<Value>, &'static str> {
    let done = gate::timed(conn, marker, target, HELD, |conn| {
        let key = receipt_key(target.session, request);
        if let Some(revision) = receipt(conn, &key)? {
            return Ok(Some((pruned(request, &revision), Vec::new())));
        }
        let split = detect_split_storage(conn).map_err(|_| "unsupported_storage")?;
        if !audit::trim_cascades(conn, split).map_err(gate::reason)? {
            return Err("unsupported_storage");
        }
        // Read under the write lock, it says whether anything was committed since the walk.
        let current = data_version(conn)? == walked.version;
        if !current && !last {
            return Ok(None);
        }
        let snapshot = if current { walked.snapshot } else { read(conn, target) }?;
        remove(conn, target, blobs_dir, request, snapshot, &key).map(Some)
    });
    Ok(done.0?.map(|(result, released)| {
        prune::reclaim(conn, blobs_dir, &released);
        result
    }))
}

fn pruned(request: &Request<'_>, revision: &str) -> Value {
    json!({
        "status": "pruned", "messageID": request.keep_id, "removedCount": request.count, "revision": revision
    })
}

fn receipt_key(session: &str, request: &Request<'_>) -> String {
    let named = json!(["trim", session, request.keep_id, request.count, request.revision]).to_string();
    format!("{}{}", prune::RECEIPTS, hex(Sha256::digest(named.as_bytes()).as_slice()))
}

/// The digest a trim left behind, when this one already ran.
fn receipt(conn: &Connection, key: &str) -> Result<Option<String>, &'static str> {
    let stored: Option<Sql> = conn
        .query_row("SELECT value FROM kv WHERE key=?1", [key], |row| row.get(0))
        .optional()
        .map_err(gate::reason)?;
    let Some(stored) = stored else { return Ok(None) };
    let digest = match stored {
        Sql::Text(text) => serde_json::from_str::<String>(&text).ok().filter(|digest| is_hex64(digest)),
        _ => None,
    };
    digest.map(Some).ok_or("unsupported_storage")
}

/// Removes what the walk found older than what is kept, and leaves the receipt. Returns the reply
/// and the blob files it may have freed.
fn remove(
    conn: &Connection,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    request: &Request<'_>,
    snapshot: Snapshot,
    key: &str,
) -> Result<(Value, Vec<String>), &'static str> {
    let unsupported = "unsupported_storage";
    let boundary = snapshot
        .boundary
        .filter(|boundary| {
            boundary.keep_id == request.keep_id
                && snapshot.revision == request.revision
                && snapshot.count == request.count
        })
        .ok_or("conflict")?;
    let removed = format!("session_id=?1 AND seq<?2 AND NOT ({})", snapshot.protect);
    let assets = conn
        .query_row("SELECT 1 FROM sqlite_schema WHERE name='session_asset' AND type='table'", [], |_| Ok(()))
        .optional()
        .map_err(gate::reason)?;
    if assets.is_some() {
        let columns: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info('session_asset') WHERE name IN ('session_id','message_id')",
                [],
                |row| row.get(0),
            )
            .map_err(gate::reason)?;
        if columns != 2 {
            return Err(unsupported);
        }
        let sql = format!(
            "DELETE FROM session_asset WHERE session_id=?1 AND message_id IN \
             (SELECT id FROM session_message WHERE {removed})"
        );
        conn.execute(&sql, params![target.session, boundary.seq]).map_err(gate::reason)?;
    }
    let released = prune::release_removed(conn, blobs_dir, target.session, boundary.seq, &removed)?;
    let deleted = conn
        .execute(&format!("DELETE FROM session_message WHERE {removed}"), params![target.session, boundary.seq])
        .map_err(gate::reason)?;
    if deleted as u64 != snapshot.count + snapshot.markers {
        return Err("conflict");
    }
    let retained = hex(boundary.retained.finalize().as_slice());
    let now = jiff::Timestamp::now().as_millisecond();
    let stored = conn
        .execute(
            "INSERT INTO kv(key,value,time_created,time_updated) VALUES(?1,?2,?3,?3)",
            params![key, Value::from(retained.as_str()).to_string(), now],
        )
        .map_err(gate::reason)?;
    // A trigger's RAISE(IGNORE) would drop the receipt silently; never commit without it.
    if stored != 1 {
        return Err(unsupported);
    }
    Ok((pruned(request, &retained), released))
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
