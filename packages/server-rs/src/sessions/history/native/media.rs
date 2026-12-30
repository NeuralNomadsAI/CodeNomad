//! Read-only media blob projection and JSON serialization-fidelity helpers.
use super::{binding::validate_local_blobs_dir, storage::MAX_SAFE_INTEGER};
use crate::fs_util::nofollow::{handle_identity, open_nofollow};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::{Map, Number, Value};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io,
    path::{Path, PathBuf},
};

const BATCH: usize = 500;
/// Worst-case serialized byte-length difference between `serde_json` (`ryu`) and V8
/// `JSON.stringify` per non-integer finite `f64` (e.g. `1e20` = 4 vs 21 bytes).
const FLOAT_LENGTH_SLACK: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LimitCheck {
    Within,
    Exceeded,
    Ambiguous,
}

/// Checks `measured` against `limit`, flagging an ambiguity band proportional to the number of
/// non-integer floats so borderline size decisions are refused.
pub(super) fn check_limit(measured: usize, limit: usize, float_count: usize) -> LimitCheck {
    let slack = float_count.saturating_mul(FLOAT_LENGTH_SLACK);
    if measured > limit {
        if measured.saturating_sub(slack) <= limit { LimitCheck::Ambiguous } else { LimitCheck::Exceeded }
    } else if measured.saturating_add(slack) > limit {
        LimitCheck::Ambiguous
    } else {
        LimitCheck::Within
    }
}

/// Validates that a `serde_json::Value` round-trips identically with JS `JSON.parse`/`JSON.stringify`
/// (rejecting unsafe integers outside ±(2^53 - 1) and non-finite floats, normalizing integer-valued
/// floats such as `1.0` and `-0.0` to integers) and counts remaining non-integer `f64` values.
pub(super) fn check_and_normalize_json(value: &mut Value) -> Result<usize, &'static str> {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => Ok(0),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&i) { Ok(0) } else { Err("unsafe_integer") }
            } else if let Some(u) = n.as_u64() {
                if u <= MAX_SAFE_INTEGER as u64 { Ok(0) } else { Err("unsafe_integer") }
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err("non_finite_float");
                }
                if f == 0.0 {
                    *n = Number::from(0i64);
                    return Ok(0);
                }
                if f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER as f64 {
                    *n = Number::from(f as i64);
                    return Ok(0);
                }
                Ok(1)
            } else {
                Err("unsupported_number")
            }
        }
        Value::Array(items) => {
            let mut floats = 0usize;
            for item in items {
                floats = floats.saturating_add(check_and_normalize_json(item)?);
            }
            Ok(floats)
        }
        Value::Object(map) => {
            let mut floats = 0usize;
            for v in map.values_mut() {
                floats = floats.saturating_add(check_and_normalize_json(v)?);
            }
            Ok(floats)
        }
    }
}

struct ByteCounter(usize);
impl io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn json_byte_len(value: &Value) -> Result<usize, &'static str> {
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, value).map_err(|_| "json_measure_error")?;
    Ok(counter.0)
}

/// Byte length of `text` encoded as a JSON string, without serializing plain text.
pub(super) fn json_str_byte_len(text: &str) -> Result<usize, &'static str> {
    if text.bytes().all(|b| b >= 0x20 && b != b'"' && b != b'\\') {
        return Ok(text.len().saturating_add(2));
    }
    let mut counter = ByteCounter(0);
    serde_json::to_writer(&mut counter, text).map_err(|_| "json_measure_error")?;
    Ok(counter.0)
}

pub(super) fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn ref_hash(uri: Option<&Value>) -> Option<&str> {
    let rest = uri?.as_str()?.strip_prefix("media:")?;
    is_hex64(rest).then_some(rest)
}

pub(super) fn is_file_ref(file: &Value) -> bool {
    file.as_object().is_some_and(|o| o.get("mime").is_some_and(Value::is_string) && ref_hash(o.get("uri")).is_some())
}

pub(super) fn is_tool_file_ref(item: &Value) -> bool {
    item.as_object().is_some_and(|o| {
        o.get("type").and_then(Value::as_str) == Some("file")
            && o.get("mime").is_some_and(Value::is_string)
            && o.get("name").is_none_or(Value::is_string)
            && ref_hash(o.get("uri")).is_some()
    })
}

pub(super) fn settled_tool_content(part: &Value) -> Option<&Vec<Value>> {
    let obj = part.as_object()?;
    if obj.get("type").and_then(Value::as_str) != Some("tool") {
        return None;
    }
    let state = obj.get("state")?.as_object()?;
    if !matches!(state.get("status").and_then(Value::as_str), Some("completed" | "error")) {
        return None;
    }
    state.get("content")?.as_array()
}

pub(super) fn base64_len(bytes: u64) -> u64 {
    bytes.div_ceil(3).saturating_mul(4)
}

/// The decoded length of canonical standard base64, checked without decoding it.
pub(super) fn base64_decoded_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let padding = bytes.iter().rev().take(2).take_while(|&&b| b == b'=').count();
    let body = &bytes[..bytes.len() - padding];
    if !body.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
        return None;
    }
    // The bits that padding leaves unused in the last character must be zero.
    let zeroed: &[u8] = match padding {
        0 => return Some(bytes.len() / 4 * 3),
        1 => b"AEIMQUYcgkosw048",
        _ => b"AQgw",
    };
    zeroed.contains(body.last()?).then(|| bytes.len() / 4 * 3 - padding)
}

fn unavailable_text(mime: &str, name: Option<&Value>) -> String {
    match name.and_then(Value::as_str) {
        Some(n) => format!("[media unavailable: {n} ({mime})]"),
        None => format!("[media unavailable: {mime}]"),
    }
}

pub(super) fn inline_file_value(file: &Map<String, Value>, base64: Option<&str>) -> Value {
    let mut out = Map::with_capacity(file.len() + 1);
    for (k, v) in file {
        if k != "uri" {
            out.insert(k.clone(), v.clone());
        }
    }
    match base64 {
        Some(b64) => {
            out.insert("data".into(), Value::String(b64.to_owned()));
        }
        None => {
            let mime = file.get("mime").and_then(Value::as_str).unwrap_or("");
            let msg = unavailable_text(mime, file.get("name"));
            out.insert("data".into(), Value::String(STANDARD.encode(msg.as_bytes())));
            out.insert("mime".into(), Value::String("text/plain".into()));
        }
    }
    Value::Object(out)
}

pub(super) fn inline_tool_item_value(item: &Map<String, Value>, base64: Option<&str>) -> Value {
    match base64 {
        Some(b64) => {
            let mut out = item.clone();
            let mime = item.get("mime").and_then(Value::as_str).unwrap_or("");
            out.insert("uri".into(), Value::String(format!("data:{mime};base64,{b64}")));
            Value::Object(out)
        }
        None => {
            let mime = item.get("mime").and_then(Value::as_str).unwrap_or("");
            let mut out = Map::with_capacity(2);
            out.insert("type".into(), Value::String("text".into()));
            out.insert("text".into(), Value::String(unavailable_text(mime, item.get("name"))));
            Value::Object(out)
        }
    }
}

pub(super) struct BlobStorage {
    pub(super) blob: bool,
    pub(super) ref_table: bool,
    pub(super) legacy_unsupported: bool,
    pub(super) v2_blob: bool,
    pub(super) v2_ref: bool,
    pub(super) v2_unsupported: bool,
    pub(super) blobs_dir: Option<PathBuf>,
}

impl BlobStorage {
    pub(super) fn inspect(
        conn: &Connection,
        blobs_dir: Option<&Path>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Self, MediaError> {
        let map_sql =
            |cause: &'static str| if cancelled() { MediaError::Cancelled } else { MediaError::Fallback(cause) };
        let columns = |table: &str| -> Result<HashSet<String>, MediaError> {
            let mut stmt =
                conn.prepare("SELECT name FROM pragma_table_info(?)").map_err(|_| map_sql("blob_schema_prepare"))?;
            let rows = stmt
                .query_map(rusqlite::params![table], |r| r.get::<_, String>(0))
                .map_err(|_| map_sql("blob_schema_query"))?;
            rows.collect::<Result<HashSet<_>, _>>().map_err(|_| map_sql("blob_schema_step"))
        };
        let blob_cols = columns("blob")?;
        let ref_cols = columns("blob_ref")?;
        let v2_blob_cols = columns("blob_v2")?;
        let v2_ref_cols = columns("blob_ref_v2")?;

        let blob = blob_cols.contains("hash") && blob_cols.contains("data");
        let ref_table = ref_cols.contains("session_id") && ref_cols.contains("message_id") && ref_cols.contains("hash");
        let v2_blob = v2_blob_cols.contains("id") && v2_blob_cols.contains("hash");
        let v2_ref =
            v2_ref_cols.contains("session_id") && v2_ref_cols.contains("message_id") && v2_ref_cols.contains("blob_id");

        Ok(Self {
            blob,
            ref_table,
            legacy_unsupported: (!blob_cols.is_empty() || !ref_cols.is_empty()) && (!blob || !ref_table),
            v2_blob,
            v2_ref,
            v2_unsupported: (!v2_blob_cols.is_empty() || !v2_ref_cols.is_empty()) && (!v2_blob || !v2_ref),
            blobs_dir: blobs_dir.and_then(validate_local_blobs_dir),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DiskBlobStat {
    Size(u64),
    Missing,
    Fallback(&'static str),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum DiskBlobRead {
    Bytes(Vec<u8>),
    Missing,
    Fallback(&'static str),
}

pub(super) enum DiskBlobOpen {
    File(File, u64),
    Missing,
    Fallback(&'static str),
}

/// Opens `<blobs_dir>/<hash>` once without following a link at the entry and without blocking on
/// a FIFO, verifies on the opened handle that it is a regular file, and reads its size from that
/// handle. Any link, non-regular entry, or non-NotFound I/O error gives no answer.
pub(super) fn open_disk_blob_handle(blobs_dir: &Path, hash: &str) -> DiskBlobOpen {
    if !is_hex64(hash) {
        return DiskBlobOpen::Missing;
    }
    let path = blobs_dir.join(hash);
    let file = match open_nofollow(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return DiskBlobOpen::Missing,
        Err(_) => return DiskBlobOpen::Fallback("blob_open_failed"),
    };
    let (held, regular) = match handle_identity(&file) {
        Ok(v) => v,
        Err(_) => return DiskBlobOpen::Fallback("blob_stat_failed"),
    };
    if !regular {
        return DiskBlobOpen::Fallback("blob_non_regular");
    }
    DiskBlobOpen::File(file, held.size)
}

pub(super) fn stat_disk_blob(blobs_dir: &Path, hash: &str) -> DiskBlobStat {
    match open_disk_blob_handle(blobs_dir, hash) {
        DiskBlobOpen::File(_, size) => DiskBlobStat::Size(size),
        DiskBlobOpen::Missing => DiskBlobStat::Missing,
        DiskBlobOpen::Fallback(cause) => DiskBlobStat::Fallback(cause),
    }
}

pub(super) fn read_disk_blob(blobs_dir: &Path, hash: &str, limit: u64) -> DiskBlobRead {
    use std::io::Read;
    let (file, size) = match open_disk_blob_handle(blobs_dir, hash) {
        DiskBlobOpen::File(f, sz) => (f, sz),
        DiskBlobOpen::Missing => return DiskBlobRead::Missing,
        DiskBlobOpen::Fallback(cause) => return DiskBlobRead::Fallback(cause),
    };
    if size > limit {
        return DiskBlobRead::Fallback("blob_oversize");
    }
    let mut bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0));
    if file.take(limit.saturating_add(1)).read_to_end(&mut bytes).is_err() {
        return DiskBlobRead::Fallback("blob_read_failed");
    }
    if (bytes.len() as u64) > limit {
        return DiskBlobRead::Fallback("blob_oversize");
    }
    DiskBlobRead::Bytes(bytes)
}

fn select_v2_hashes(
    conn: &Connection,
    hashes: &[String],
    cancelled: &dyn Fn() -> bool,
) -> Result<HashSet<String>, MediaError> {
    let map_sql = |cause: &'static str| if cancelled() { MediaError::Cancelled } else { MediaError::Fallback(cause) };
    let mut named = HashSet::new();
    for chunk in hashes.chunks(BATCH) {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT DISTINCT hash FROM blob_v2 WHERE hash IN ({placeholders})");
        let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("blob_v2_prepare"))?;
        let params = rusqlite::params_from_iter(chunk.iter().map(String::as_str));
        let mut rows = stmt.query(params).map_err(|_| map_sql("blob_v2_query"))?;
        while let Some(row) = rows.next().map_err(|_| map_sql("blob_v2_step"))? {
            if let Ok(h) = row.get::<_, String>(0)
                && is_hex64(&h)
            {
                named.insert(h);
            }
        }
    }
    Ok(named)
}

#[derive(Debug)]
pub(super) enum MediaError {
    Cancelled,
    Fallback(&'static str),
}

pub(super) enum OwnedBlobOutcome {
    Found(BlobSource),
    Missing,
    Fallback(&'static str),
    Cancelled,
}

/// Where the blob `ownedMediaBlob` in `media-blob.ts` reads for `user-files.ts` is, and its size.
pub(super) fn owned_media_blob(
    conn: &Connection,
    storage: &BlobStorage,
    session_id: &str,
    message_id: &str,
    hash: &str,
    cancelled: &dyn Fn() -> bool,
) -> OwnedBlobOutcome {
    if cancelled() {
        return OwnedBlobOutcome::Cancelled;
    }
    if !is_hex64(hash) {
        return OwnedBlobOutcome::Missing;
    }
    if storage.v2_unsupported || storage.legacy_unsupported {
        return OwnedBlobOutcome::Missing;
    }
    if storage.v2_blob && storage.blobs_dir.is_none() {
        return OwnedBlobOutcome::Fallback("blobs_dir_unavailable");
    }
    if storage.v2_blob
        && storage.v2_ref
        && let Some(dir) = storage.blobs_dir.as_deref()
    {
        let owned = conn.query_row(
            "SELECT 1 FROM blob_ref_v2 r JOIN blob_v2 b ON b.id=r.blob_id \
             WHERE r.session_id=? AND r.message_id=? AND b.hash=? LIMIT 1",
            rusqlite::params![session_id, message_id, hash],
            |_| Ok(()),
        );
        match owned {
            Ok(()) => match stat_disk_blob(dir, hash) {
                DiskBlobStat::Size(size) => return OwnedBlobOutcome::Found(BlobSource::Disk(size)),
                DiskBlobStat::Missing => {}
                DiskBlobStat::Fallback(cause) => return OwnedBlobOutcome::Fallback(cause),
            },
            Err(rusqlite::Error::QueryReturnedNoRows) => {}
            Err(_) => {
                return if cancelled() {
                    OwnedBlobOutcome::Cancelled
                } else {
                    OwnedBlobOutcome::Fallback("owned_blob_v2_query")
                };
            }
        }
    }
    if !storage.blob || !storage.ref_table {
        return OwnedBlobOutcome::Missing;
    }
    let row = conn.query_row(
        "SELECT length(b.data) AS size \
         FROM blob b JOIN blob_ref r ON r.hash=b.hash \
         WHERE r.session_id=? AND r.message_id=? AND r.hash=? AND typeof(b.data)='blob'",
        rusqlite::params![session_id, message_id, hash],
        |r| r.get::<_, i64>(0),
    );
    match row {
        Ok(size) if size >= 0 => OwnedBlobOutcome::Found(BlobSource::Legacy(size as u64)),
        Ok(_) => OwnedBlobOutcome::Fallback("owned_blob_negative_size"),
        Err(rusqlite::Error::QueryReturnedNoRows) => OwnedBlobOutcome::Missing,
        Err(_) => {
            if cancelled() {
                OwnedBlobOutcome::Cancelled
            } else {
                OwnedBlobOutcome::Fallback("owned_blob_legacy_query")
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum BlobSource {
    Disk(u64),
    Legacy(u64),
}

impl BlobSource {
    pub(super) fn size(self) -> u64 {
        match self {
            Self::Disk(sz) | Self::Legacy(sz) => sz,
        }
    }
}

pub(super) enum MediaPlan {
    Plain { bytes: usize },
    InlineRefs { bytes: usize, files_mode: bool, sources: HashMap<String, BlobSource> },
    Limit,
    Unsupported,
    Cancelled,
    Fallback(&'static str),
}

fn collect_media_hashes(data: &Value) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let Some(obj) = data.as_object() else {
        return out;
    };
    if let Some(files) = obj.get("files").and_then(Value::as_array) {
        for file in files {
            if is_file_ref(file)
                && let Some(h) = ref_hash(file.get("uri"))
                && seen.insert(h.to_owned())
            {
                out.push(h.to_owned());
            }
        }
    }
    if let Some(content) = obj.get("content").and_then(Value::as_array) {
        for part in content {
            if let Some(items) = settled_tool_content(part) {
                for item in items {
                    if is_tool_file_ref(item)
                        && let Some(h) = ref_hash(item.get("uri"))
                        && seen.insert(h.to_owned())
                    {
                        out.push(h.to_owned());
                    }
                }
            }
        }
    }
    out
}

/// Runs Phases 1-2 of `projectStoredMedia`: stats media blobs, computes projected size, and
/// checks `limit` before reading any blob payload bytes.
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_media_projection(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    blob_storage: &mut Option<BlobStorage>,
    data: &Value,
    stored_bytes: usize,
    limit: usize,
    float_count: usize,
    cancelled: &dyn Fn() -> bool,
) -> MediaPlan {
    if cancelled() {
        return MediaPlan::Cancelled;
    }
    if stored_bytes > limit {
        return MediaPlan::Limit;
    }
    let serialized_len = match json_byte_len(data) {
        Ok(n) => n,
        Err(cause) => return MediaPlan::Fallback(cause),
    };
    let bytes = stored_bytes.max(serialized_len);
    let hashes = collect_media_hashes(data);
    if hashes.is_empty() {
        return within_limit(bytes, limit, float_count, MediaPlan::Plain { bytes });
    }

    let found = usable_storage(conn, blobs_dir, blob_storage, cancelled)
        .and_then(|storage| media_sources(conn, storage, &hashes, cancelled));
    let sources = match found {
        Ok(sources) => sources,
        Err(plan) => return plan,
    };
    let files_mode = data
        .as_object()
        .and_then(|o| o.get("files"))
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(is_file_ref));
    let change = match inlined_change(data, files_mode, &sources) {
        Ok(change) => change,
        Err(cause) => return MediaPlan::Fallback(cause),
    };
    let bytes_i128 = bytes as i128 + change;
    if bytes_i128 < 0 {
        return MediaPlan::Fallback("media_bytes_underflow");
    }
    let bytes = usize::try_from(bytes_i128).unwrap_or(usize::MAX);
    within_limit(bytes, limit, float_count, MediaPlan::InlineRefs { bytes, files_mode, sources })
}

/// `plan` when its size is surely within the limit.
fn within_limit(bytes: usize, limit: usize, float_count: usize, plan: MediaPlan) -> MediaPlan {
    match check_limit(bytes, limit, float_count) {
        LimitCheck::Within => plan,
        LimitCheck::Exceeded => MediaPlan::Limit,
        LimitCheck::Ambiguous => MediaPlan::Fallback("media_size_ambiguous"),
    }
}

impl From<MediaError> for MediaPlan {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Cancelled => Self::Cancelled,
            MediaError::Fallback(cause) => Self::Fallback(cause),
        }
    }
}

/// The blob storage, inspected once, when references can be read from it.
pub(super) fn usable_storage<'a>(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    blob_storage: &'a mut Option<BlobStorage>,
    cancelled: &dyn Fn() -> bool,
) -> Result<&'a BlobStorage, MediaPlan> {
    if blob_storage.is_none() {
        *blob_storage = Some(BlobStorage::inspect(conn, blobs_dir, cancelled)?);
    }
    let storage = blob_storage.as_ref().expect("initialized above");
    if storage.v2_unsupported || storage.legacy_unsupported {
        return Err(MediaPlan::Unsupported);
    }
    if storage.v2_blob && storage.blobs_dir.is_none() {
        return Err(MediaPlan::Fallback("blobs_dir_unavailable"));
    }
    if !storage.v2_blob && !storage.blob {
        return Err(MediaPlan::Unsupported);
    }
    Ok(storage)
}

/// Where each referenced blob is and its size: the disk store first, then the legacy table.
pub(super) fn media_sources(
    conn: &Connection,
    storage: &BlobStorage,
    hashes: &[String],
    cancelled: &dyn Fn() -> bool,
) -> Result<HashMap<String, BlobSource>, MediaPlan> {
    let mut sources: HashMap<String, BlobSource> = HashMap::new();
    if storage.v2_blob
        && let Some(dir) = storage.blobs_dir.as_deref()
    {
        for hash in select_v2_hashes(conn, hashes, cancelled)? {
            if cancelled() {
                return Err(MediaPlan::Cancelled);
            }
            match stat_disk_blob(dir, &hash) {
                DiskBlobStat::Size(sz) => {
                    sources.insert(hash, BlobSource::Disk(sz));
                }
                DiskBlobStat::Missing => {}
                DiskBlobStat::Fallback(cause) => return Err(MediaPlan::Fallback(cause)),
            }
        }
    }
    if storage.blob && sources.len() < hashes.len() {
        add_legacy_sources(conn, hashes, &mut sources, cancelled)?;
    }
    Ok(sources)
}

fn add_legacy_sources(
    conn: &Connection,
    hashes: &[String],
    sources: &mut HashMap<String, BlobSource>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaPlan> {
    let failed = |cause: &'static str| if cancelled() { MediaPlan::Cancelled } else { MediaPlan::Fallback(cause) };
    let missing: Vec<&str> = hashes.iter().map(String::as_str).filter(|h| !sources.contains_key(*h)).collect();
    for chunk in missing.chunks(BATCH) {
        if cancelled() {
            return Err(MediaPlan::Cancelled);
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT hash, typeof(data), length(data) FROM blob WHERE hash IN ({placeholders})");
        let mut stmt = conn.prepare(&sql).map_err(|_| failed("blob_legacy_size_prepare"))?;
        let params = rusqlite::params_from_iter(chunk.iter().copied());
        let mut rows = stmt.query(params).map_err(|_| failed("blob_legacy_size_query"))?;
        while let Some(row) = rows.next().map_err(|_| failed("blob_legacy_size_step"))? {
            let (hash, len) = legacy_size(row).map_err(MediaPlan::Fallback)?;
            sources.insert(hash, BlobSource::Legacy(len));
        }
    }
    Ok(())
}

/// The hash and data length of a `blob` row.
fn legacy_size(row: &rusqlite::Row<'_>) -> Result<(String, u64), &'static str> {
    let hash = row.get::<_, String>(0).map_err(|_| "blob_legacy_hash_col")?;
    let kind = row.get::<_, String>(1).map_err(|_| "blob_legacy_type_col")?;
    if kind != "blob" {
        return Err("blob_legacy_non_blob");
    }
    let len = row.get::<_, i64>(2).map_err(|_| "blob_legacy_len_col")?;
    let len = u64::try_from(len).map_err(|_| "blob_legacy_negative_len")?;
    Ok((hash, len))
}

/// Bytes that inlining the references adds: the message's files, else its settled tool content.
fn inlined_change(data: &Value, files_mode: bool, sources: &HashMap<String, BlobSource>) -> Result<i128, &'static str> {
    let mut change = 0i128;
    if files_mode {
        if let Some(files) = data.as_object().and_then(|o| o.get("files")).and_then(Value::as_array) {
            for file in files {
                if !is_file_ref(file) {
                    continue;
                }
                let hash = ref_hash(file.get("uri")).expect("checked by is_file_ref");
                let obj = file.as_object().expect("checked by is_file_ref");
                change += reference_change(file, obj, sources.get(hash).copied(), inline_file_value)?;
            }
        }
    } else if let Some(content) = data.as_object().and_then(|o| o.get("content")).and_then(Value::as_array) {
        for item in content.iter().filter_map(settled_tool_content).flatten() {
            if !is_tool_file_ref(item) {
                continue;
            }
            let hash = ref_hash(item.get("uri")).expect("checked by is_tool_file_ref");
            let obj = item.as_object().expect("checked by is_tool_file_ref");
            change += reference_change(item, obj, sources.get(hash).copied(), inline_tool_item_value)?;
        }
    }
    Ok(change)
}

/// Bytes that replacing one reference adds; a missing blob has no `source`.
fn reference_change(
    reference: &Value,
    object: &Map<String, Value>,
    source: Option<BlobSource>,
    inline: fn(&Map<String, Value>, Option<&str>) -> Value,
) -> Result<i128, &'static str> {
    let original = json_byte_len(reference)? as i128;
    let replacement = match source {
        Some(source) => json_byte_len(&inline(object, Some("")))? as i128 + base64_len(source.size()) as i128,
        None => json_byte_len(&inline(object, None))? as i128,
    };
    Ok(replacement - original)
}

#[cfg(test)]
mod tests {
    use super::json_str_byte_len;

    #[test]
    fn json_str_byte_len_matches_serde_json_to_string() {
        for text in [
            "",
            "msg_abc123",
            "été🦀",
            "\"",
            "\\",
            "\n",
            "\r\t",
            "\u{0000}",
            "\u{001f}",
            "\u{007f}",
            "\u{2028}\u{2029}",
        ] {
            assert_eq!(json_str_byte_len(text).unwrap(), serde_json::to_string(text).unwrap().len(), "{text:?}");
        }
        for byte in 0u8..=0x7f {
            let text = [byte];
            let s = std::str::from_utf8(&text).unwrap();
            assert_eq!(json_str_byte_len(s).unwrap(), serde_json::to_string(s).unwrap().len(), "byte={byte:#04x}");
        }
    }
}
