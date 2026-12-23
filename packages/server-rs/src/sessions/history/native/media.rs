//! Read-only media blob projection and JSON serialization-fidelity helpers mirroring
//! `packages/opencode-plugins/src/opencode/session-pruning/media-blob.ts` (read side only).
use super::storage::MAX_SAFE_INTEGER;
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Map, Number, Value};
use std::{
    collections::{HashMap, HashSet},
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
/// non-integer floats so borderline size decisions fall back to the plugin rather than diverge.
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

pub(super) fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn ref_hash(uri: Option<&Value>) -> Option<&str> {
    let rest = uri?.as_str()?.strip_prefix("media:")?;
    is_hex64(rest).then_some(rest)
}

fn is_file_ref(file: &Value) -> bool {
    file.as_object().is_some_and(|o| o.get("mime").is_some_and(Value::is_string) && ref_hash(o.get("uri")).is_some())
}

fn is_tool_file_ref(item: &Value) -> bool {
    item.as_object().is_some_and(|o| {
        o.get("type").and_then(Value::as_str) == Some("file")
            && o.get("mime").is_some_and(Value::is_string)
            && o.get("name").is_none_or(Value::is_string)
            && ref_hash(o.get("uri")).is_some()
    })
}

fn settled_tool_content(part: &Value) -> Option<&Vec<Value>> {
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

fn settled_tool_content_mut(part: &mut Value) -> Option<&mut Vec<Value>> {
    let obj = part.as_object_mut()?;
    if obj.get("type").and_then(Value::as_str) != Some("tool") {
        return None;
    }
    let state = obj.get_mut("state")?.as_object_mut()?;
    if !matches!(state.get("status").and_then(Value::as_str), Some("completed" | "error")) {
        return None;
    }
    state.get_mut("content")?.as_array_mut()
}

fn base64_len(bytes: u64) -> u64 {
    bytes.div_ceil(3).saturating_mul(4)
}

fn unavailable_text(mime: &str, name: Option<&Value>) -> String {
    match name.and_then(Value::as_str) {
        Some(n) => format!("[media unavailable: {n} ({mime})]"),
        None => format!("[media unavailable: {mime}]"),
    }
}

fn inline_file_value(file: &Map<String, Value>, base64: Option<&str>) -> Value {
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

fn inline_tool_item_value(item: &Map<String, Value>, base64: Option<&str>) -> Value {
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
    pub(super) fn inspect(conn: &Connection, blobs_dir: Option<&Path>) -> Result<Self, &'static str> {
        let columns = |table: &str| -> Result<HashSet<String>, &'static str> {
            let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?)").map_err(|_| "blob_schema_prepare")?;
            let rows =
                stmt.query_map(rusqlite::params![table], |r| r.get::<_, String>(0)).map_err(|_| "blob_schema_query")?;
            rows.collect::<Result<HashSet<_>, _>>().map_err(|_| "blob_schema_step")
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
            blobs_dir: blobs_dir.map(Path::to_path_buf),
        })
    }
}

fn stat_disk_blob(blobs_dir: &Path, hash: &str) -> Option<u64> {
    if !is_hex64(hash) {
        return None;
    }
    let meta = std::fs::metadata(blobs_dir.join(hash)).ok()?;
    meta.is_file().then_some(meta.len())
}

fn read_disk_blob(blobs_dir: &Path, hash: &str, limit: u64) -> Option<Vec<u8>> {
    if !is_hex64(hash) {
        return None;
    }
    let path = blobs_dir.join(hash);
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    ((bytes.len() as u64) <= limit).then_some(bytes)
}

fn select_v2_hashes(
    conn: &Connection,
    hashes: &[String],
    cancelled: &dyn Fn() -> bool,
) -> Result<HashSet<String>, MediaError> {
    let mut named = HashSet::new();
    for chunk in hashes.chunks(BATCH) {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT DISTINCT hash FROM blob_v2 WHERE hash IN ({placeholders})");
        let mut stmt = conn.prepare(&sql).map_err(|_| MediaError::Fallback("blob_v2_prepare"))?;
        let params = rusqlite::params_from_iter(chunk.iter().map(String::as_str));
        let mut rows = stmt.query(params).map_err(|_| MediaError::Fallback("blob_v2_query"))?;
        while let Some(row) = rows
            .next()
            .map_err(|_| if cancelled() { MediaError::Cancelled } else { MediaError::Fallback("blob_v2_step") })?
        {
            if let Ok(h) = row.get::<_, String>(0)
                && is_hex64(&h)
            {
                named.insert(h);
            }
        }
    }
    Ok(named)
}

pub(super) enum MediaError {
    Cancelled,
    Fallback(&'static str),
}

pub(super) enum OwnedBlobOutcome {
    Found(u64),
    Missing,
    Fallback(&'static str),
    Cancelled,
}

/// Mirrors `ownedMediaBlob(..., load = false, ...)` in `media-blob.ts` for `user-files.ts`.
pub(super) fn owned_media_blob_size(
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
            Ok(()) => {
                if let Some(size) = stat_disk_blob(dir, hash) {
                    return OwnedBlobOutcome::Found(size);
                }
            }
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
        Ok(size) if size >= 0 => OwnedBlobOutcome::Found(size as u64),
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

pub(super) enum MediaProjection {
    Ok { bytes: usize, replaced: bool },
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

/// Mirrors `projectStoredMedia` in `media-blob.ts`, mutating `data` in place when refs expand.
pub(super) fn project_stored_media(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    blob_storage: &mut Option<BlobStorage>,
    data: &mut Value,
    stored_bytes: usize,
    limit: usize,
    float_count: usize,
    cancelled: &dyn Fn() -> bool,
) -> MediaProjection {
    if cancelled() {
        return MediaProjection::Cancelled;
    }
    if stored_bytes > limit {
        return MediaProjection::Limit;
    }
    let serialized_len = match json_byte_len(data) {
        Ok(n) => n,
        Err(cause) => return MediaProjection::Fallback(cause),
    };
    let mut bytes = stored_bytes.max(serialized_len);
    let hashes = collect_media_hashes(data);
    if hashes.is_empty() {
        return match check_limit(bytes, limit, float_count) {
            LimitCheck::Within => MediaProjection::Ok { bytes, replaced: false },
            LimitCheck::Exceeded => MediaProjection::Limit,
            LimitCheck::Ambiguous => MediaProjection::Fallback("media_size_ambiguous"),
        };
    }

    if blob_storage.is_none() {
        match BlobStorage::inspect(conn, blobs_dir) {
            Ok(s) => *blob_storage = Some(s),
            Err(cause) => return MediaProjection::Fallback(cause),
        }
    }
    let storage = blob_storage.as_ref().expect("initialized above");
    if storage.v2_unsupported || storage.legacy_unsupported {
        return MediaProjection::Unsupported;
    }
    if storage.v2_blob && storage.blobs_dir.is_none() {
        return MediaProjection::Fallback("blobs_dir_unavailable");
    }
    if !storage.v2_blob && !storage.blob {
        return MediaProjection::Unsupported;
    }

    // 1. Collect sizes before reading any blob bytes.
    let mut sizes: HashMap<String, u64> = HashMap::new();
    if storage.v2_blob
        && let Some(dir) = storage.blobs_dir.as_deref()
    {
        let named = match select_v2_hashes(conn, &hashes, cancelled) {
            Ok(n) => n,
            Err(MediaError::Cancelled) => return MediaProjection::Cancelled,
            Err(MediaError::Fallback(c)) => return MediaProjection::Fallback(c),
        };
        for hash in named {
            if cancelled() {
                return MediaProjection::Cancelled;
            }
            if let Some(sz) = stat_disk_blob(dir, &hash) {
                sizes.insert(hash, sz);
            }
        }
    }
    if storage.blob && sizes.len() < hashes.len() {
        let missing: Vec<&str> = hashes.iter().map(String::as_str).filter(|h| !sizes.contains_key(*h)).collect();
        for chunk in missing.chunks(BATCH) {
            if cancelled() {
                return MediaProjection::Cancelled;
            }
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("SELECT hash, typeof(data), length(data) FROM blob WHERE hash IN ({placeholders})");
            let mut stmt = match conn.prepare(&sql) {
                Ok(s) => s,
                Err(_) => return MediaProjection::Fallback("blob_legacy_size_prepare"),
            };
            let params = rusqlite::params_from_iter(chunk.iter().copied());
            let mut rows = match stmt.query(params) {
                Ok(r) => r,
                Err(_) => {
                    return if cancelled() {
                        MediaProjection::Cancelled
                    } else {
                        MediaProjection::Fallback("blob_legacy_size_query")
                    };
                }
            };
            while let Some(row) = match rows.next() {
                Ok(r) => r,
                Err(_) => {
                    return if cancelled() {
                        MediaProjection::Cancelled
                    } else {
                        MediaProjection::Fallback("blob_legacy_size_step")
                    };
                }
            } {
                let Ok(h) = row.get::<_, String>(0) else {
                    return MediaProjection::Fallback("blob_legacy_hash_col");
                };
                let Ok(kind) = row.get::<_, String>(1) else {
                    return MediaProjection::Fallback("blob_legacy_type_col");
                };
                if kind != "blob" {
                    return MediaProjection::Fallback("blob_legacy_non_blob");
                }
                let Ok(len) = row.get::<_, i64>(2) else {
                    return MediaProjection::Fallback("blob_legacy_len_col");
                };
                if len < 0 {
                    return MediaProjection::Fallback("blob_legacy_negative_len");
                }
                sizes.insert(h, len as u64);
            }
        }
    }

    // 2. Measure projected size delta before loading blob payloads.
    let files_mode = data
        .as_object()
        .and_then(|o| o.get("files"))
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(is_file_ref));
    let mut bytes_i128 = bytes as i128;
    if files_mode {
        if let Some(files) = data.as_object().and_then(|o| o.get("files")).and_then(Value::as_array) {
            for file in files {
                if !is_file_ref(file) {
                    continue;
                }
                let hash = ref_hash(file.get("uri")).expect("checked by is_file_ref");
                let orig = match json_byte_len(file) {
                    Ok(n) => n as i128,
                    Err(c) => return MediaProjection::Fallback(c),
                };
                let obj = file.as_object().expect("checked by is_file_ref");
                let rep = match sizes.get(hash) {
                    Some(&sz) => match json_byte_len(&inline_file_value(obj, Some(""))) {
                        Ok(n) => (n as i128) + (base64_len(sz) as i128),
                        Err(c) => return MediaProjection::Fallback(c),
                    },
                    None => match json_byte_len(&inline_file_value(obj, None)) {
                        Ok(n) => n as i128,
                        Err(c) => return MediaProjection::Fallback(c),
                    },
                };
                bytes_i128 += rep - orig;
            }
        }
    } else if let Some(content) = data.as_object().and_then(|o| o.get("content")).and_then(Value::as_array) {
        for part in content {
            if let Some(items) = settled_tool_content(part) {
                for item in items {
                    if !is_tool_file_ref(item) {
                        continue;
                    }
                    let hash = ref_hash(item.get("uri")).expect("checked by is_tool_file_ref");
                    let orig = match json_byte_len(item) {
                        Ok(n) => n as i128,
                        Err(c) => return MediaProjection::Fallback(c),
                    };
                    let obj = item.as_object().expect("checked by is_tool_file_ref");
                    let rep = match sizes.get(hash) {
                        Some(&sz) => match json_byte_len(&inline_tool_item_value(obj, Some(""))) {
                            Ok(n) => (n as i128) + (base64_len(sz) as i128),
                            Err(c) => return MediaProjection::Fallback(c),
                        },
                        None => match json_byte_len(&inline_tool_item_value(obj, None)) {
                            Ok(n) => n as i128,
                            Err(c) => return MediaProjection::Fallback(c),
                        },
                    };
                    bytes_i128 += rep - orig;
                }
            }
        }
    }
    if bytes_i128 < 0 {
        return MediaProjection::Fallback("media_bytes_underflow");
    }
    bytes = usize::try_from(bytes_i128).unwrap_or(usize::MAX);
    match check_limit(bytes, limit, float_count) {
        LimitCheck::Within => {}
        LimitCheck::Exceeded => return MediaProjection::Limit,
        LimitCheck::Ambiguous => return MediaProjection::Fallback("media_size_ambiguous"),
    }

    // 3. Load blob bytes and base64-encode.
    let to_load: Vec<String> = hashes.into_iter().filter(|h| sizes.contains_key(h)).collect();
    let mut blobs: HashMap<String, String> = HashMap::new();
    if storage.v2_blob
        && let Some(dir) = storage.blobs_dir.as_deref()
        && !to_load.is_empty()
    {
        let named = match select_v2_hashes(conn, &to_load, cancelled) {
            Ok(n) => n,
            Err(MediaError::Cancelled) => return MediaProjection::Cancelled,
            Err(MediaError::Fallback(c)) => return MediaProjection::Fallback(c),
        };
        for hash in named {
            if cancelled() {
                return MediaProjection::Cancelled;
            }
            if let Some(&sz) = sizes.get(&hash)
                && let Some(raw) = read_disk_blob(dir, &hash, sz)
            {
                blobs.insert(hash, STANDARD.encode(&raw));
            }
        }
    }
    if storage.blob && blobs.len() < to_load.len() {
        let missing: Vec<&str> = to_load.iter().map(String::as_str).filter(|h| !blobs.contains_key(*h)).collect();
        for chunk in missing.chunks(BATCH) {
            if cancelled() {
                return MediaProjection::Cancelled;
            }
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("SELECT hash, data FROM blob WHERE hash IN ({placeholders})");
            let mut stmt = match conn.prepare(&sql) {
                Ok(s) => s,
                Err(_) => return MediaProjection::Fallback("blob_legacy_read_prepare"),
            };
            let params = rusqlite::params_from_iter(chunk.iter().copied());
            let mut rows = match stmt.query(params) {
                Ok(r) => r,
                Err(_) => {
                    return if cancelled() {
                        MediaProjection::Cancelled
                    } else {
                        MediaProjection::Fallback("blob_legacy_read_query")
                    };
                }
            };
            while let Some(row) = match rows.next() {
                Ok(r) => r,
                Err(_) => {
                    return if cancelled() {
                        MediaProjection::Cancelled
                    } else {
                        MediaProjection::Fallback("blob_legacy_read_step")
                    };
                }
            } {
                let Ok(h) = row.get::<_, String>(0) else {
                    return MediaProjection::Fallback("blob_legacy_hash_col");
                };
                if let Ok(ValueRef::Blob(raw)) = row.get_ref(1) {
                    blobs.insert(h, STANDARD.encode(raw));
                }
            }
        }
    }

    // 4. Rewrite refs in place.
    if files_mode {
        if let Some(files) = data.as_object_mut().and_then(|o| o.get_mut("files")).and_then(Value::as_array_mut) {
            for file in files {
                if !is_file_ref(file) {
                    continue;
                }
                let hash = ref_hash(file.get("uri")).expect("checked by is_file_ref").to_owned();
                let obj = file.as_object().expect("checked by is_file_ref");
                *file = inline_file_value(obj, blobs.get(&hash).map(String::as_str));
            }
        }
    } else if let Some(content) = data.as_object_mut().and_then(|o| o.get_mut("content")).and_then(Value::as_array_mut)
    {
        for part in content {
            if let Some(items) = settled_tool_content_mut(part) {
                for item in items {
                    if !is_tool_file_ref(item) {
                        continue;
                    }
                    let hash = ref_hash(item.get("uri")).expect("checked by is_tool_file_ref").to_owned();
                    let obj = item.as_object().expect("checked by is_tool_file_ref");
                    *item = inline_tool_item_value(obj, blobs.get(&hash).map(String::as_str));
                }
            }
        }
    }

    MediaProjection::Ok { bytes, replaced: true }
}
