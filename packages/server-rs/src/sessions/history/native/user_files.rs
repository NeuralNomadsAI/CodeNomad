//! Read-only `reference-v1` user-file projection mirroring
//! `packages/opencode-plugins/src/opencode/session-pruning/user-files.ts` and
//! `user-file-reference.ts`.
use super::{
    media::{
        BlobSource, BlobStorage, DiskBlobRead, MediaError, OwnedBlobOutcome, base64_decoded_len,
        check_and_normalize_json, owned_media_blob, read_disk_blob, ref_hash,
    },
    project::ReadError,
    storage::BEFORE_REVERT,
    window_rows::{BoundedJsonError, parse_bounded_value},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) const USER_FILES_REFERENCE: &str = "reference-v1";
pub(super) const USER_MESSAGE_INPUT: i64 = 44 * 1024 * 1024;
pub(super) const USER_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const USER_FILE_COUNT: i64 = 128;
pub(super) const USER_FILE_BASE64: usize = (USER_FILE_BYTES as usize).div_ceil(3) * 4;

/// One row per entry of the user message's `files`. Fields are read by path: every `f.value`
/// reference would render the whole file, payload included, again.
const USER_FILES_SQL: &str = "SELECT f.type AS kind, substr(json_extract(m.data,f.fullkey||'.name'),1,1024) AS name, \
       substr(json_extract(m.data,f.fullkey||'.mime'),1,256) AS mime, \
       substr(json_extract(m.data,f.fullkey||'.uri'),1,71) AS uri, \
       substr(json_extract(m.data,f.fullkey||'.source.type'),1,16) AS source, \
       CASE WHEN length(json_extract(m.data,f.fullkey||'.data'))>? THEN x'' ELSE json_extract(m.data,f.fullkey||'.data') END \
         AS inline \
     FROM session_message m, json_each(\
       CASE WHEN octet_length(m.data)<=? AND json_type(m.data,'$.files')='array' THEN m.data END,'$.files'\
     ) f WHERE m.session_id=? AND m.id=? AND m.type='user'";

fn sha256_hex_digest(digest: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = digest.as_ref();
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

/// Validates canonical standard base64 (`Buffer.from(v, "base64").toString("base64") === v`)
/// and computes its SHA-256 digest in fixed 64 KiB input chunks with reused buffers so an
/// 8 MiB inline attachment never allocates decoded bytes plus a re-encoded copy (~19 MiB).
pub(super) fn hash_canonical_inline_user_file(
    value: &str,
    decode_buf: &mut Vec<u8>,
    encode_buf: &mut String,
) -> Option<String> {
    if value.len() > USER_FILE_BASE64 || !value.len().is_multiple_of(4) {
        return None;
    }
    const INPUT_CHUNK: usize = 65_536; // Exact multiple of 4 -> decodes to 49,152 raw bytes.
    let raw = value.as_bytes();
    let mut hasher = Sha256::new();
    let mut total_decoded: u64 = 0;
    let total_chunks = raw.len().div_ceil(INPUT_CHUNK);
    for (idx, chunk) in raw.chunks(INPUT_CHUNK).enumerate() {
        if idx + 1 < total_chunks && chunk.contains(&b'=') {
            return None;
        }
        decode_buf.clear();
        STANDARD.decode_vec(chunk, decode_buf).ok()?;
        total_decoded = total_decoded.saturating_add(decode_buf.len() as u64);
        if total_decoded > USER_FILE_BYTES {
            return None;
        }
        encode_buf.clear();
        STANDARD.encode_string(&*decode_buf, encode_buf);
        if encode_buf.as_bytes() != chunk {
            return None;
        }
        hasher.update(&*decode_buf);
    }
    Some(sha256_hex_digest(hasher.finalize()))
}

/// Mirrors `userFileLabel` in `user-file-reference.ts`.
fn user_file_label(raw_name: Option<&str>, raw_mime: Option<&str>, digest: Option<&str>) -> Value {
    let name = raw_name.and_then(|s| s.rsplit(['/', '\\']).next()).filter(|s| !s.is_empty());
    let mime = match raw_mime {
        Some(m) if !m.is_empty() => m.chars().take(256).collect::<String>(),
        _ => "application/octet-stream".to_owned(),
    };
    let source = match digest {
        Some(sha) => json!({ "type": "deferred", "sha256": sha }),
        None => json!({ "type": "unavailable" }),
    };
    let mut map = Map::with_capacity(3);
    if let Some(n) = name {
        map.insert("name".into(), Value::String(n.chars().take(1024).collect()));
    }
    map.insert("mime".into(), Value::String(mime));
    map.insert("source".into(), source);
    Value::Object(map)
}

pub(super) enum UserFilesProjection {
    Ok { data: Map<String, Value>, float_count: usize, dom_used: usize },
    UnsupportedStorage,
    Cancelled,
    Fallback(&'static str),
}

fn opt_text<'a>(val: ValueRef<'a>) -> Result<Option<&'a str>, &'static str> {
    match val {
        ValueRef::Null => Ok(None),
        ValueRef::Text(b) => std::str::from_utf8(b).map(Some).map_err(|_| "user_files_utf8"),
        _ => Ok(None),
    }
}

/// Mirrors `projectStoredUserFiles` in `user-files.ts`.
#[allow(clippy::too_many_arguments)]
pub(super) fn project_stored_user_files(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    blob_storage: &mut Option<BlobStorage>,
    session_id: &str,
    message_id: &str,
    budget: i64,
    dom_budget: usize,
    cancelled: &dyn Fn() -> bool,
) -> UserFilesProjection {
    if cancelled() {
        return UserFilesProjection::Cancelled;
    }
    let header_res = conn.query_row(
        "SELECT content, typeof(content) AS kind, files FROM (\
           SELECT CASE WHEN octet_length(json_remove(data,'$.files'))<=? THEN json_remove(data,'$.files') END AS content, \
             CASE WHEN json_type(data,'$.files') IS NULL THEN 0 \
               WHEN json_type(data,'$.files')='array' THEN json_array_length(data,'$.files') \
               ELSE -1 END AS files \
           FROM session_message WHERE session_id=? AND id=? AND type='user' AND octet_length(data)<=?)",
        rusqlite::params![budget, session_id, message_id, USER_MESSAGE_INPUT],
        |r| {
            let kind = r.get::<_, String>(1)?;
            let file_count = r.get::<_, i64>(2)?;
            if kind != "text" || !(0..=USER_FILE_COUNT).contains(&file_count) {
                return Ok(Err(UserFilesProjection::UnsupportedStorage));
            }
            let ValueRef::Text(b) = r.get_ref(0)? else {
                return Ok(Err(UserFilesProjection::UnsupportedStorage));
            };
            let Ok(content_str) = std::str::from_utf8(b) else {
                return Ok(Err(UserFilesProjection::Fallback("user_files_utf8")));
            };
            let mut rem = dom_budget;
            let data_val = match parse_bounded_value(content_str, &mut rem) {
                Ok(v) => v,
                Err(BoundedJsonError::BudgetExceeded) => {
                    return Ok(Err(UserFilesProjection::Fallback("window_dom_budget_exceeded")));
                }
                Err(BoundedJsonError::Syntax) => {
                    return Ok(Err(UserFilesProjection::Fallback("user_files_json_parse")));
                }
            };
            let dom_used = dom_budget.saturating_sub(rem);
            Ok(Ok((data_val, file_count, dom_used)))
        },
    );
    let (mut data_val, file_count, mut dom_used) = match header_res {
        Ok(Ok(triple)) => triple,
        Ok(Err(early)) => return early,
        Err(rusqlite::Error::QueryReturnedNoRows) => return UserFilesProjection::UnsupportedStorage,
        Err(_) => {
            return if cancelled() {
                UserFilesProjection::Cancelled
            } else {
                UserFilesProjection::Fallback("user_files_header_query")
            };
        }
    };
    let float_count = match check_and_normalize_json(&mut data_val) {
        Ok(n) => n,
        Err(cause) => return UserFilesProjection::Fallback(cause),
    };
    let Value::Object(mut data) = data_val else {
        return UserFilesProjection::Fallback("user_files_non_object");
    };
    if file_count == 0 {
        return UserFilesProjection::Ok { data, float_count, dom_used };
    }

    // Limit: SQLite's json_each materializes m.data (up to USER_MESSAGE_INPUT) inside SQLite's C heap during this scan.
    let mut stmt = match conn.prepare(USER_FILES_SQL) {
        Ok(s) => s,
        Err(_) => {
            return if cancelled() {
                UserFilesProjection::Cancelled
            } else {
                UserFilesProjection::Fallback("user_files_each_prepare")
            };
        }
    };
    let mut rows =
        match stmt.query(rusqlite::params![USER_FILE_BASE64 as i64, USER_MESSAGE_INPUT, session_id, message_id]) {
            Ok(r) => r,
            Err(_) => {
                return if cancelled() {
                    UserFilesProjection::Cancelled
                } else {
                    UserFilesProjection::Fallback("user_files_each_query")
                };
            }
        };

    let mut files = Vec::with_capacity(file_count as usize);
    let mut decode_buf = Vec::new();
    let mut encode_buf = String::new();
    while let Some(row) = match rows.next() {
        Ok(r) => r,
        Err(_) => {
            return if cancelled() {
                UserFilesProjection::Cancelled
            } else {
                UserFilesProjection::Fallback("user_files_each_step")
            };
        }
    } {
        if cancelled() {
            return UserFilesProjection::Cancelled;
        }
        let Ok(f_kind) = row.get::<_, String>(0) else {
            return UserFilesProjection::UnsupportedStorage;
        };
        if f_kind != "object" {
            return UserFilesProjection::UnsupportedStorage;
        }
        let name = match row.get_ref(1).map_err(|_| "user_files_col").and_then(opt_text) {
            Ok(v) => v,
            Err(c) => return UserFilesProjection::Fallback(c),
        };
        let mime = match row.get_ref(2).map_err(|_| "user_files_col").and_then(opt_text) {
            Ok(v) => v,
            Err(c) => return UserFilesProjection::Fallback(c),
        };
        let uri = match row.get_ref(3).map_err(|_| "user_files_col").and_then(opt_text) {
            Ok(v) => v,
            Err(c) => return UserFilesProjection::Fallback(c),
        };
        let source = match row.get_ref(4).map_err(|_| "user_files_col").and_then(opt_text) {
            Ok(v) => v,
            Err(c) => return UserFilesProjection::Fallback(c),
        };
        let inline = match row.get_ref(5).map_err(|_| "user_files_col").and_then(opt_text) {
            Ok(v) => v,
            Err(c) => return UserFilesProjection::Fallback(c),
        };

        let uri_val = uri.map(|u| Value::String(u.to_owned()));
        let hash = ref_hash(uri_val.as_ref());
        let digest = if let Some(h) = hash {
            if blob_storage.is_none() {
                match BlobStorage::inspect(conn, blobs_dir, cancelled) {
                    Ok(s) => *blob_storage = Some(s),
                    Err(MediaError::Cancelled) => return UserFilesProjection::Cancelled,
                    Err(MediaError::Fallback(cause)) => return UserFilesProjection::Fallback(cause),
                }
            }
            let storage = blob_storage.as_ref().expect("initialized above");
            match owned_media_blob(conn, storage, session_id, message_id, h, cancelled) {
                OwnedBlobOutcome::Found(blob) if blob.size() <= USER_FILE_BYTES => Some(h.to_owned()),
                OwnedBlobOutcome::Found(_) | OwnedBlobOutcome::Missing => None,
                OwnedBlobOutcome::Cancelled => return UserFilesProjection::Cancelled,
                OwnedBlobOutcome::Fallback(c) => return UserFilesProjection::Fallback(c),
            }
        } else if source == Some("uri") {
            None
        } else {
            inline.and_then(|v| hash_canonical_inline_user_file(v, &mut decode_buf, &mut encode_buf))
        };

        dom_used = dom_used
            .saturating_add(256)
            .saturating_add(name.map_or(0, str::len))
            .saturating_add(mime.map_or(0, str::len));
        files.push(user_file_label(name, mime, digest.as_deref()));
    }

    if files.len() as i64 != file_count {
        return UserFilesProjection::UnsupportedStorage;
    }
    data.insert("files".into(), Value::Array(files));
    UserFilesProjection::Ok { data, float_count, dom_used }
}

fn column<'r>(row: &'r Row<'_>, at: usize) -> Result<Option<&'r str>, ReadError> {
    row.get_ref(at).map_err(|_| "user_files_col").and_then(opt_text).map_err(ReadError::Fallback)
}

enum LinkedBlob {
    Bytes(Vec<u8>),
    TooLarge,
    Missing,
}

/// The bytes of the blob `message_id` owns under `hash`, from disk or else the legacy table.
fn linked_blob(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    session_id: &str,
    message_id: &str,
    hash: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<LinkedBlob, ReadError> {
    let storage = BlobStorage::inspect(conn, blobs_dir, cancelled).map_err(|error| match error {
        MediaError::Cancelled => ReadError::Cancelled,
        MediaError::Fallback(cause) => ReadError::Fallback(cause),
    })?;
    let blob = match owned_media_blob(conn, &storage, session_id, message_id, hash, cancelled) {
        OwnedBlobOutcome::Found(blob) => blob,
        OwnedBlobOutcome::Missing => return Ok(LinkedBlob::Missing),
        OwnedBlobOutcome::Cancelled => return Err(ReadError::Cancelled),
        OwnedBlobOutcome::Fallback(cause) => return Err(ReadError::Fallback(cause)),
    };
    if blob.size() > USER_FILE_BYTES {
        return Ok(LinkedBlob::TooLarge);
    }
    match (blob, storage.blobs_dir.as_deref()) {
        (BlobSource::Disk(_), Some(dir)) => match read_disk_blob(dir, hash, USER_FILE_BYTES) {
            DiskBlobRead::Bytes(bytes) => Ok(LinkedBlob::Bytes(bytes)),
            DiskBlobRead::Missing => Err(ReadError::Fallback("blob_size_changed")),
            DiskBlobRead::Fallback(cause) => Err(ReadError::Fallback(cause)),
        },
        (BlobSource::Disk(_), None) => Err(ReadError::Fallback("blobs_dir_unavailable")),
        (BlobSource::Legacy(_), _) => conn
            .query_row("SELECT data FROM blob WHERE hash=?", [hash], |row| row.get(0))
            .map(LinkedBlob::Bytes)
            .map_err(|_| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback("blob_legacy_read") }),
    }
}

/// `readStoredUserFile` in `user-files.ts`: the plugin's answer for the file `input` names, among
/// the messages the undo `boundary` leaves.
pub(super) fn read_stored_user_file(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    input: &Value,
    boundary: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, ReadError> {
    let failed = |cause| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let field = |key: &str| input[key].as_str().ok_or(ReadError::Fallback("attachment_input"));
    let (session_id, message_id, sha) = (field("sessionID")?, field("messageID")?, field("sha256")?);
    let index = input["fileIndex"].as_i64().ok_or(ReadError::Fallback("attachment_input"))?;
    let missing = || Ok(json!({ "status": "missing" }));
    let too_large = || Ok(json!({ "status": "too_large" }));

    if let Some(boundary) = boundary {
        let sql = format!("SELECT 1 FROM session_message WHERE session_id=? AND id=?{BEFORE_REVERT}");
        let kept = conn.query_row(&sql, params![session_id, message_id, boundary], |_| Ok(())).optional();
        if kept.map_err(|_| failed("attachment_boundary"))?.is_none() {
            return missing();
        }
    }
    let mut stmt = conn.prepare(&format!("{USER_FILES_SQL} AND f.key=?")).map_err(|_| failed("attachment_prepare"))?;
    let mut rows = stmt
        .query(params![USER_FILE_BASE64 as i64, USER_MESSAGE_INPUT, session_id, message_id, index])
        .map_err(|_| failed("attachment_query"))?;
    let Some(row) = rows.next().map_err(|_| failed("attachment_step"))? else {
        return missing();
    };
    if column(row, 0)? != Some("object") {
        return missing();
    }

    let uri = column(row, 3)?.map(|uri| Value::String(uri.to_owned()));
    // A confirmation only checks the file: it neither encodes nor copies it.
    let confirm = input["confirm"] == true;
    let data = if let Some(hash) = ref_hash(uri.as_ref()) {
        if hash != sha {
            return missing();
        }
        let bytes = match linked_blob(conn, blobs_dir, session_id, message_id, hash, cancelled)? {
            LinkedBlob::Bytes(bytes) => bytes,
            LinkedBlob::TooLarge => return too_large(),
            LinkedBlob::Missing => return missing(),
        };
        if sha256_hex_digest(Sha256::digest(&bytes)) != sha {
            return missing();
        }
        (!confirm).then(|| STANDARD.encode(bytes))
    } else {
        if column(row, 4)? == Some("uri") {
            return missing();
        }
        // In characters, as the plugin counts. SQLite keeps a longer text to itself and gives a
        // blob, which JSON never yields.
        if matches!(row.get_ref(5), Ok(ValueRef::Blob(_))) {
            return too_large();
        }
        let Some(inline) = column(row, 5)? else {
            return missing();
        };
        match hash_canonical_inline_user_file(inline, &mut Vec::new(), &mut String::new()) {
            Some(digest) if digest == sha => (!confirm).then(|| inline.to_owned()),
            Some(_) => return missing(),
            // The plugin decodes leniently before it measures: only it reads other characters.
            None if !inline.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)) => {
                return Err(ReadError::Fallback("attachment_inline_alphabet"));
            }
            None if base64_decoded_len(inline).is_some_and(|size| size as u64 > USER_FILE_BYTES) => {
                return too_large();
            }
            None => return missing(),
        }
    };
    let Some(data) = data else {
        return Ok(json!({ "status": "current" }));
    };
    // Moved in: `json!` would copy the payload.
    let mut answer = json!({ "status": "file" });
    answer["data"] = Value::String(data);
    Ok(answer)
}
