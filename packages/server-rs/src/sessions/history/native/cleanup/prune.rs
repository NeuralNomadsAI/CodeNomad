//! The technical prune (`transaction.ts`): removes tool and reasoning parts of one answer, or of
//! many in short locks, and leaves the plugin's receipts.
use super::{
    super::{
        media::BlobStorage,
        search::Stored,
        storage::{MAX_PARTS, detect_split_storage, verify_base_schema},
        window_rows::{bytes_expr, parts_sql},
    },
    Selection, Source, Target, file_ref, gate, hex, is_hex64, is_id, mask_for_writing, plan, tool_items,
    unmask_lone_surrogates,
};
use rusqlite::{Connection, OptionalExtension, Params, params, types::Value as Sql};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::Path,
    time::{Duration, Instant},
};

/// `storageKey("pruning/receipt/")`: the plugin's own rows, so a retry is answered whichever of
/// the two did the work.
pub(super) const RECEIPTS: &str = "plugin:0063006f00640065006e006f006d00610064:pruning/receipt/";
/// The blob files writes have freed and not deleted yet, one `kv` row each, so that none is lost.
const FREED: &str = "codenomad/freed-blob/";
/// One lock of a batch.
const SLICE_BYTES: i64 = 16 * 1024 * 1024;
const SLICE_TIME: Duration = Duration::from_millis(40);
/// Lets a write OpenCode is waiting to make go between two locks.
const BETWEEN_SLICES: Duration = Duration::from_millis(30);
/// How long a batch leaves the lock free after a slow slice.
const AFTER_SLOW: Duration = Duration::from_millis(500);

/// What to remove from one answer.
pub(super) struct Request<'a> {
    pub(super) message: &'a str,
    /// Revision of the content the user saw.
    pub(super) revision: &'a str,
    pub(super) selection: Selection<'a>,
    /// Tool and reasoning parts a batch candidate expects.
    pub(super) counts: (Option<usize>, Option<usize>),
}

pub(super) fn blocked(reason: &str) -> Value {
    json!({ "status": "blocked", "reason": reason })
}

/// `PRUNE_BATCH_MAX`.
const BATCH: usize = 512;

/// `pruneRequestSchema`, `pruneAllRequestSchema` and one batch candidate: what the plugin refuses
/// before it opens anything.
fn valid(session: &str, request: &Request<'_>) -> bool {
    let selected = match request.selection {
        Selection::Indexes(indexes) => {
            !indexes.is_empty()
                && indexes.iter().all(|index| *index <= 100_000)
                && indexes.iter().collect::<HashSet<_>>().len() == indexes.len()
        }
        Selection::All => true,
        Selection::Only(only) => matches!(only, "tool" | "reasoning"),
    };
    selected && is_id(session) && is_id(request.message) && is_hex64(request.revision)
}

/// The plugin's `prune` and `pruneAll` RPCs.
pub(super) fn message(
    conn: &mut Connection,
    marker: &gate::Marker,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    request: &Request<'_>,
) -> Value {
    if !valid(target.session, request) {
        return blocked("unavailable");
    }
    match gate::locked(conn, marker, target, |conn| apply(conn, target, blobs_dir, request)) {
        Ok(result) => {
            reclaim(conn, blobs_dir);
            result
        }
        Err(reason) => blocked(reason),
    }
}

/// `pruneBoundBatchMessages`: one result per request, in order.
pub(super) fn batch(
    conn: &mut Connection,
    marker: &gate::Marker,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    requests: &[Request<'_>],
) -> Vec<Value> {
    let named: HashSet<&str> = requests.iter().map(|request| request.message).collect();
    if requests.len() > BATCH || named.len() != requests.len() || !requests.iter().all(|one| valid(target.session, one))
    {
        return vec![blocked("unavailable"); requests.len()];
    }
    let results = slices(requests.len(), |done| {
        let left = &requests[done..];
        gate::timed(conn, marker, target, gate::HELD, |conn| slice(conn, target, blobs_dir, left))
    });
    if results.iter().any(|result| result["status"] == "pruned") {
        reclaim(conn, blobs_dir);
    }
    results
}

/// Takes `total` requests slice by slice. `slice` is given how many are done, and returns the next
/// results and whether it held the lock past its limit.
pub(super) fn slices(
    total: usize,
    mut slice: impl FnMut(usize) -> (Result<Vec<Value>, &'static str>, bool),
) -> Vec<Value> {
    let mut results = Vec::with_capacity(total);
    // Slices in a row that held the lock past its limit. Two end the batch.
    let mut slow = 0;
    while results.len() < total {
        if slow == 2 {
            results.resize(total, blocked("maintenance_required"));
            break;
        }
        // After a slow one, OpenCode's waiting writes pass first.
        if slow > 0 {
            std::thread::sleep(AFTER_SLOW);
        } else if !results.is_empty() {
            std::thread::sleep(BETWEEN_SLICES);
        }
        let (done, over) = slice(results.len());
        slow = if over { slow + 1 } else { 0 };
        match done {
            Ok(done) => results.extend(done),
            // Out of time, so rolled back whole: once more.
            Err("maintenance_required") if slow == 1 => {}
            Err(reason) => results.resize(total, blocked(reason)),
        }
    }
    results
}

/// Whole messages under one lock, each behind a savepoint so that a refused one rolls back alone.
pub(super) fn slice(
    conn: &Connection,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    requests: &[Request<'_>],
) -> Result<Vec<Value>, &'static str> {
    let bytes = if detect_split_storage(conn).map_err(|_| "unsupported_storage")? {
        bytes_expr(true)
    } else {
        "octet_length(raw.data)".into()
    };
    let size = format!("SELECT {bytes} FROM session_message raw WHERE session_id=?1 AND id=?2");
    let started = Instant::now();
    let mut read = 0;
    let mut done = Vec::new();
    for request in requests {
        conn.execute_batch("SAVEPOINT prune_item").map_err(gate::reason)?;
        read += conn
            .query_row(&size, params![target.session, request.message], |row| row.get::<_, i64>(0))
            .optional()
            .map_err(gate::reason)?
            .unwrap_or(0);
        let applied = apply(conn, target, blobs_dir, request);
        if let Err(reason) = applied {
            // Busy or stopped: not this message's fault, so the slice ends. Without its transaction,
            // later messages would be written unfenced.
            if reason == "maintenance_required" || conn.is_autocommit() {
                return Err(reason);
            }
            conn.execute_batch("ROLLBACK TO SAVEPOINT prune_item").map_err(gate::reason)?;
        }
        conn.execute_batch("RELEASE SAVEPOINT prune_item").map_err(gate::reason)?;
        done.push(applied.unwrap_or_else(blocked));
        if read >= SLICE_BYTES || started.elapsed() >= SLICE_TIME {
            break;
        }
    }
    Ok(done)
}

/// `canonicalContent` of the request, which names its receipt.
fn receipt_key(session: &str, request: &Request<'_>) -> String {
    let text = |value: &str| Value::from(value).to_string();
    let (message, revision, session) = (text(request.message), text(request.revision), text(session));
    let tail = format!("\"revision\":{revision},\"sessionID\":{session}}}");
    let named = match &request.selection {
        Selection::Indexes(indexes) => {
            let mut indexes = indexes.to_vec();
            indexes.sort_unstable();
            format!("{{\"indexes\":{},\"messageID\":{message},{tail}", json!(indexes))
        }
        Selection::Only(only) => format!("{{\"messageID\":{message},\"only\":{},{tail}", text(only)),
        Selection::All => format!("{{\"allTechnical\":true,\"messageID\":{message},{tail}"),
    };
    format!("{RECEIPTS}{}", hex(Sha256::digest(named.as_bytes()).as_slice()))
}

/// `applyPruneInTransaction`. `Err` is the `blocked` reason, and the caller rolls back.
fn apply(
    conn: &Connection,
    target: &Target<'_>,
    blobs_dir: Option<&Path>,
    request: &Request<'_>,
) -> Result<Value, &'static str> {
    let unsupported = "unsupported_storage";
    let key = receipt_key(target.session, request);
    let receipt: Option<Sql> = conn
        .query_row("SELECT value FROM kv WHERE key=?1", [&key], |row| row.get(0))
        .optional()
        .map_err(gate::reason)?;
    if let Some(Sql::Text(receipt)) = receipt {
        let stored: Value = serde_json::from_str(&receipt).map_err(|_| unsupported)?;
        let revision = stored["revision"].as_str().filter(|hash| super::super::media::is_hex64(hash));
        let removed = stored["removedCount"].as_u64().filter(|count| *count > 0);
        let (Some("pruned"), Some(revision), Some(removed)) = (stored["status"].as_str(), revision, removed) else {
            return Err(unsupported);
        };
        if stored["messageID"].as_str() != Some(request.message) {
            return Err(unsupported);
        }
        return Ok(json!({
            "status": "pruned", "messageID": request.message, "revision": revision, "removedCount": removed
        }));
    }
    verify_base_schema(conn).map_err(|_| unsupported)?;
    let split = detect_split_storage(conn).map_err(|_| unsupported)?;
    let never = || false;
    let source = Source { conn, split, blobs_dir, cancelled: &never };
    let planned = plan(&source, target, request.message, request.revision, &request.selection, request.counts)
        .map_err(|_| unsupported)??;
    let inline: String = conn
        .query_row(
            "SELECT data FROM session_message WHERE session_id=?1 AND id=?2",
            params![target.session, request.message],
            |row| row.get(0),
        )
        .map_err(|_| "conflict")?;
    // Read before the parts go: only a message naming a blob has references to release.
    let named = named_blobs(conn, split, target.session, request.message, &inline, &planned.indexes)?;
    let in_parts = if split { remove_parts(conn, target.session, request.message, &planned.indexes)? } else { 0 };
    let mut paths: Vec<usize> = planned.indexes.iter().filter_map(|index| index.checked_sub(in_parts)).collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    // `json_remove` leaves what is kept as it is stored; later positions go first, so earlier ones
    // hold.
    let mut content = String::from("data");
    for chunk in paths.chunks(500) {
        let removed: String = chunk.iter().map(|at| format!(",'$.content[{at}]'")).collect();
        content = format!("json_remove({content}{removed})");
    }
    if paths.is_empty() {
        content = "json_remove(data)".into();
    }
    // Written even when only split parts went: it reindexes the message.
    let changed = conn
        .execute(
            &format!("UPDATE session_message SET data={content} WHERE session_id=?1 AND id=?2 AND data=?3"),
            params![target.session, request.message, inline],
        )
        .map_err(gate::reason)?;
    if changed != 1 {
        return Err("conflict");
    }
    release(conn, blobs_dir, target.session, request.message, &named)?;
    let result = json!({
        "status": "pruned", "messageID": request.message, "revision": planned.revision,
        "removedCount": planned.indexes.len()
    });
    // In the order the plugin writes them. Hashes, counts and IDs only, never removed content.
    let receipt = format!(
        "{{\"status\":\"pruned\",\"messageID\":{},\"revision\":\"{}\",\"removedCount\":{}}}",
        Value::from(request.message),
        planned.revision,
        planned.indexes.len()
    );
    let now = jiff::Timestamp::now().as_millisecond();
    let stored = conn
        .execute("INSERT INTO kv(key,value,time_created,time_updated) VALUES(?1,?2,?3,?3)", params![key, receipt, now])
        .map_err(gate::reason)?;
    // A trigger's RAISE(IGNORE) would drop the receipt silently; never commit without it.
    if stored != 1 {
        return Err(unsupported);
    }
    Ok(result)
}

/// The blobs only the removed parts name (`releaseDroppedMedia`).
fn named_blobs(
    conn: &Connection,
    split: bool,
    session: &str,
    message: &str,
    inline: &str,
    removed: &[usize],
) -> Result<Vec<String>, &'static str> {
    let unsupported = "unsupported_storage";
    let mut parts = if split { Some(conn.prepare(&parts_sql()).map_err(gate::reason)?) } else { None };
    let never = || false;
    let stored = Stored::read(parts.as_mut(), session, "assistant", message, inline, mask_for_writing, &never)
        .map_err(|_| unsupported)?
        .ok_or(unsupported)?;
    let Some(mut data) = stored.value_within(conn, usize::MAX).map_err(|_| unsupported)? else {
        return Err(unsupported);
    };
    let refs: HashSet<String> = tool_items(&mut data).filter_map(|item| file_ref(item)).map(|(hash, _)| hash).collect();
    if refs.is_empty() {
        return Ok(Vec::new());
    }
    if let super::Js::Obj(entries) = &mut data
        && let Some((_, super::Js::Arr(content))) = entries.iter_mut().find(|(key, _)| key == "content")
    {
        let removed: HashSet<usize> = removed.iter().copied().collect();
        let mut at = 0;
        content.retain(|_| {
            at += 1;
            !removed.contains(&(at - 1))
        });
    }
    let mut kept = String::new();
    data.stringify(&mut kept);
    let kept = unmask_lone_surrogates(kept);
    Ok(refs.into_iter().filter(|hash| !kept.contains(&format!("media:{hash}"))).collect())
}

/// Removes the split parts at `indexes`; the others keep their ordinals. Returns how many content
/// positions the split parts took.
fn remove_parts(conn: &Connection, session: &str, message: &str, indexes: &[usize]) -> Result<usize, &'static str> {
    let ordinals = conn
        .prepare("SELECT ordinal FROM session_part WHERE message_id=?1 AND session_id=?2 ORDER BY ordinal LIMIT ?3")
        .and_then(|mut stmt| {
            let rows = stmt.query_map(params![message, session, MAX_PARTS + 1], |row| row.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(gate::reason)?;
    if ordinals.len() > MAX_PARTS as usize {
        return Err("unsupported_storage");
    }
    let mut remove = conn
        .prepare("DELETE FROM session_part WHERE message_id=?1 AND session_id=?2 AND ordinal=?3")
        .map_err(gate::reason)?;
    let selected: HashSet<usize> = indexes.iter().copied().collect();
    for (_, ordinal) in ordinals.iter().enumerate().filter(|(index, _)| selected.contains(index)) {
        if remove.execute(params![message, session, ordinal]).map_err(gate::reason)? != 1 {
            return Err("unsupported_storage");
        }
    }
    Ok(ordinals.len())
}

/// Drops the message's references to `hashes`, then the blobs nothing else keeps, as native
/// `syncRefs` does.
fn release(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    session: &str,
    message: &str,
    hashes: &[String],
) -> Result<(), &'static str> {
    if hashes.is_empty() {
        return Ok(());
    }
    let storage = media(conn, blobs_dir)?;
    let done: rusqlite::Result<()> = (|| {
        if storage.v2_blob && storage.v2_ref {
            let mut unlinked = HashSet::new();
            for hash in hashes {
                unlinked.extend(returned(
                    conn,
                    "DELETE FROM blob_ref_v2 WHERE session_id=?1 AND message_id=?2 \
                     AND blob_id IN (SELECT id FROM blob_v2 WHERE hash=?3) RETURNING blob_id",
                    [session, message, hash],
                )?);
            }
            collect_v2(conn, &unlinked)?;
        }
        if storage.blob && storage.ref_table {
            for hash in hashes {
                conn.execute(
                    "DELETE FROM blob_ref WHERE session_id=?1 AND message_id=?2 AND hash=?3",
                    [session, message, hash],
                )?;
                conn.execute(COLLECT, [hash])?;
            }
        }
        Ok(())
    })();
    done.map_err(gate::reason)
}

/// `releaseTrimmedMedia`: drops the references of the messages `removed` selects (session `?1`,
/// before `?2`), then the blobs nothing else keeps.
pub(super) fn release_removed(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    session: &str,
    before: i64,
    removed: &str,
) -> Result<(), &'static str> {
    let storage = media(conn, blobs_dir)?;
    let refs = |table: &str, column: &str| {
        format!(
            "DELETE FROM {table} WHERE session_id=?1 AND message_id IN \
             (SELECT id FROM session_message WHERE {removed}) RETURNING {column}"
        )
    };
    let done: rusqlite::Result<()> = (|| {
        if storage.v2_blob && storage.v2_ref {
            let unlinked = returned(conn, &refs("blob_ref_v2", "blob_id"), params![session, before])?;
            collect_v2(conn, &unlinked.into_iter().collect())?;
        }
        if storage.blob && storage.ref_table {
            for hash in returned(conn, &refs("blob_ref", "hash"), params![session, before])? {
                conn.execute(COLLECT, [hash])?;
            }
        }
        Ok(())
    })();
    done.map_err(gate::reason)
}

/// A legacy blob no reference keeps.
const COLLECT: &str = "DELETE FROM blob WHERE hash=?1 AND NOT EXISTS (SELECT 1 FROM blob_ref WHERE hash=?1)";

/// The media tables a write releases from, refused where the plugin refuses them.
fn media(conn: &Connection, blobs_dir: Option<&Path>) -> Result<BlobStorage, &'static str> {
    let never = || false;
    let storage = BlobStorage::inspect(conn, blobs_dir, &never).map_err(|_| "unsupported_storage")?;
    if storage.v2_unsupported || storage.legacy_unsupported || (storage.v2_blob && storage.blobs_dir.is_none()) {
        return Err("unsupported_storage");
    }
    Ok(storage)
}

/// The first column of every row a `RETURNING` statement gives.
fn returned(conn: &Connection, sql: &str, values: impl Params) -> rusqlite::Result<Vec<String>> {
    conn.prepare(sql)?.query_map(values, |row| row.get(0))?.collect()
}

/// Deletes the blobs of `ids` that no reference keeps, and lists their files as [`FREED`].
fn collect_v2(conn: &Connection, ids: &HashSet<String>) -> rusqlite::Result<()> {
    let now = jiff::Timestamp::now().as_millisecond();
    for id in ids {
        for hash in returned(
            conn,
            "DELETE FROM blob_v2 WHERE id=?1 AND NOT EXISTS (SELECT 1 FROM blob_ref_v2 WHERE blob_id=?1) \
             RETURNING hash",
            [id],
        )? {
            conn.execute(
                "INSERT OR IGNORE INTO kv(key,value,time_created,time_updated) VALUES(?1,'true',?2,?2)",
                params![format!("{FREED}{hash}"), now],
            )?;
        }
    }
    Ok(())
}

/// Deletes the files listed as [`FREED`], by this write or an earlier one, each under a brief lock
/// and only while no row names it, as OpenCode's `BlobStore.reclaim` does. A file that stays is
/// listed until a later write.
pub(super) fn reclaim(conn: &Connection, blobs_dir: Option<&Path>) {
    let never = || false;
    let storage =
        BlobStorage::inspect(conn, blobs_dir, &never).ok().filter(|media| media.v2_blob && !media.v2_unsupported);
    let Some(dir) = storage.and_then(|media| media.blobs_dir) else {
        return;
    };
    // `0` follows `/`: every key under the prefix.
    let listed = returned(conn, "SELECT key FROM kv WHERE key>?1 AND key<?2", [FREED, "codenomad/freed-blob0"]);
    let mut done = Vec::new();
    for key in listed.unwrap_or_default() {
        if conn.execute_batch("BEGIN IMMEDIATE").is_err() {
            break;
        }
        let hash = &key[FREED.len()..];
        // Checked under the lock: a reference that came back keeps its file.
        let gone = match conn.query_row("SELECT 1 FROM blob_v2 WHERE hash=?1", [hash], |_| Ok(())).optional() {
            Ok(Some(())) => true,
            Ok(None) => !super::super::media::is_hex64(hash) || delete_file(&dir.join(hash)),
            Err(_) => false,
        };
        let _ = conn.execute_batch("ROLLBACK");
        if gone {
            done.push(key);
        }
    }
    if !done.is_empty() {
        let _ =
            conn.execute("DELETE FROM kv WHERE key IN (SELECT value FROM json_each(?1))", [json!(done).to_string()]);
    }
}

/// Whether no file is left at `file`.
fn delete_file(file: &Path) -> bool {
    // Stored blobs are read-only, which Windows does not delete.
    #[cfg(windows)]
    #[allow(clippy::permissions_set_readonly_false)]
    if let Ok(metadata) = std::fs::metadata(file) {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(false);
        let _ = std::fs::set_permissions(file, permissions);
    }
    match std::fs::remove_file(file) {
        Ok(()) => true,
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}
