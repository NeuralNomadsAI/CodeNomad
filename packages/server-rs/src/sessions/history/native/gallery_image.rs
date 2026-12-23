//! Read-only `readGalleryImage` of `assets-gallery.ts`: one image a `read` tool returned, named by
//! message, part, content index and URI digest.
use super::{
    media::{
        BlobStorage, DiskBlobRead, DiskBlobStat, MediaError, base64_decoded_len, is_hex64, is_tool_file_ref,
        read_disk_blob, ref_hash, settled_tool_content, stat_disk_blob,
    },
    project::ReadError,
    storage::{BEFORE_REVERT, MESSAGE_LIMIT},
    window_rows::{MAX_MSG_DOM_BYTES, ReconstructOutcome, SelectedRow, bytes_expr, parts_sql, reconstruct_row_json},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter, types::ValueRef};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;

const ASSET_URI_LIMIT: usize = 8 * 1024 * 1024;

pub(super) struct Target<'a> {
    pub(super) message: &'a str,
    pub(super) part: usize,
    pub(super) index: usize,
    pub(super) digest: &'a str,
}

pub(super) fn position(target: &Map<String, Value>, key: &str) -> Option<usize> {
    target.get(key)?.as_u64().filter(|&at| at <= 100_000).and_then(|at| usize::try_from(at).ok())
}

/// The message, part and digest every gallery target names.
pub(super) fn pinned(target: &Map<String, Value>) -> Option<(&str, usize, &str)> {
    Some((
        target.get("messageID")?.as_str().filter(|id| (1..=256).contains(&id.encode_utf16().count()))?,
        position(target, "part")?,
        target.get("digest")?.as_str().filter(|digest| is_hex64(digest))?,
    ))
}

/// `None` for what the plugin's input schema refuses.
pub(super) fn read_target(input: &Value) -> Option<Target<'_>> {
    let target = input["target"].as_object().filter(|target| target.len() == 4)?;
    let (message, part, digest) = pinned(target)?;
    Some(Target { message, part, index: position(target, "index")?, digest })
}

pub(super) fn is_mime(mime: &str) -> bool {
    let token =
        |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b));
    mime.len() <= 128 && mime.split_once('/').is_some_and(|(kind, sub)| token(kind) && token(sub))
}

/// The images `isGalleryFile` admits from a `read` part.
pub(super) fn is_gallery_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif")
}

/// `isEmbeddedAsset`: a non-empty canonical base64 data URI of `mime`, within the limit.
fn is_embedded(mime: &str, uri: &str) -> bool {
    uri.len() <= ASSET_URI_LIMIT
        && uri
            .strip_prefix("data:")
            .and_then(|rest| rest.strip_prefix(mime))
            .and_then(|rest| rest.strip_prefix(";base64,"))
            .is_some_and(|body| !body.is_empty() && base64_decoded_len(body).is_some())
}

/// `mediaBlobBase64` in `media-blob.ts`: the blob under `hash`, whoever owns it, of at most `limit`
/// bytes.
fn blob_by_hash(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    hash: &str,
    limit: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Vec<u8>>, ReadError> {
    let failed = |cause| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let storage = BlobStorage::inspect(conn, blobs_dir, cancelled).map_err(|error| match error {
        MediaError::Cancelled => ReadError::Cancelled,
        MediaError::Fallback(cause) => ReadError::Fallback(cause),
    })?;
    if storage.v2_unsupported || storage.legacy_unsupported {
        return Ok(None);
    }
    if storage.v2_blob {
        let Some(dir) = storage.blobs_dir.as_deref() else {
            return Err(ReadError::Fallback("blobs_dir_unavailable"));
        };
        let listed = conn
            .query_row("SELECT 1 FROM blob_v2 WHERE hash=? LIMIT 1", [hash], |_| Ok(()))
            .optional()
            .map_err(|_| failed("image_blob_query"))?;
        if listed.is_some() {
            match stat_disk_blob(dir, hash) {
                DiskBlobStat::Size(size) if size > limit => return Ok(None),
                DiskBlobStat::Size(_) => {
                    return match read_disk_blob(dir, hash, limit) {
                        DiskBlobRead::Bytes(bytes) => Ok(Some(bytes)),
                        DiskBlobRead::Missing => Err(ReadError::Fallback("blob_size_changed")),
                        DiskBlobRead::Fallback(cause) => Err(ReadError::Fallback(cause)),
                    };
                }
                DiskBlobStat::Missing => {}
                DiskBlobStat::Fallback(cause) => return Err(ReadError::Fallback(cause)),
            }
        }
    }
    if !storage.blob {
        return Ok(None);
    }
    let size = i64::try_from(limit).map_err(|_| ReadError::Fallback("image_limit"))?;
    conn.query_row(
        "SELECT CASE WHEN length(data)<=? THEN data END FROM blob WHERE hash=?",
        params![size, hash],
        |row| {
            Ok(match row.get_ref(0)? {
                ValueRef::Blob(bytes) => Some(bytes.to_vec()),
                _ => None,
            })
        },
    )
    .optional()
    .map(Option::flatten)
    .map_err(|_| failed("blob_legacy_read"))
}

/// The stored assistant message holding the target, split parts included; `Err` is the answer to
/// give without it.
fn stored_message(
    conn: &Connection,
    split: bool,
    session_id: &str,
    id: &str,
    boundary: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Result<Value, &'static str>, ReadError> {
    let failed = |cause| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let before = if boundary.is_some() { BEFORE_REVERT } else { "" };
    let sql = format!(
        "SELECT seq, {} AS bytes FROM session_message raw WHERE session_id=? AND type='assistant' AND id=?{before}",
        bytes_expr(split)
    );
    let found = conn
        .query_row(&sql, params_from_iter([session_id, id].into_iter().chain(boundary)), |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })
        .optional()
        .map_err(|_| failed("image_row"))?;
    let Some((seq, bytes)) = found else { return Ok(Err("missing")) };
    if bytes > MESSAGE_LIMIT {
        return Ok(Err("limit"));
    }
    let row = SelectedRow { id: id.to_owned(), kind: "assistant".into(), seq, bytes };
    let mut raw = conn
        .prepare(&format!(
            "SELECT CASE WHEN octet_length(data) <= {MESSAGE_LIMIT} THEN data END \
             FROM session_message WHERE +session_id=? AND id=?"
        ))
        .map_err(|_| failed("image_prepare"))?;
    let mut parts = split.then(|| conn.prepare(&parts_sql())).transpose().map_err(|_| failed("image_parts_prepare"))?;
    match reconstruct_row_json(conn, session_id, &row, split, &mut raw, &mut parts, MAX_MSG_DOM_BYTES, cancelled) {
        ReconstructOutcome::Ok { value, .. } => Ok(Ok(value)),
        ReconstructOutcome::Conflict => Err(ReadError::Fallback("image_conflict")),
        ReconstructOutcome::Cancelled => Err(ReadError::Cancelled),
        ReconstructOutcome::Fallback(cause) => Err(ReadError::Fallback(cause)),
    }
}

/// The plugin's `imageRead` answer for `input`, among the messages the undo `boundary` leaves.
pub(super) fn read_gallery_image(
    conn: &Connection,
    blobs_dir: Option<&Path>,
    split: bool,
    input: &Value,
    boundary: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, ReadError> {
    let session_id = input["sessionID"].as_str().ok_or(ReadError::Fallback("image_input"))?;
    let target = read_target(input).ok_or(ReadError::Fallback("image_input"))?;
    let blocked = |reason: &str| Ok(json!({ "status": "blocked", "reason": reason }));
    let mut message = match stored_message(conn, split, session_id, target.message, boundary, cancelled)? {
        Ok(message) => message,
        Err(reason) => return blocked(reason),
    };
    let tool = &message["content"][target.part];
    let file = &tool["state"]["content"][target.index];
    let (Some(uri), Some(mime)) = (file["uri"].as_str(), file["mime"].as_str()) else {
        return blocked("unavailable");
    };
    if tool["type"] != "tool"
        || file["type"] != "file"
        || !is_mime(mime)
        || format!("{:x}", Sha256::digest(uri.as_bytes())) != target.digest
    {
        return blocked("unavailable");
    }
    if tool["name"] != "read" || !is_gallery_mime(mime) {
        return blocked("not-gallery");
    }
    let linked = settled_tool_content(tool).is_some() && is_tool_file_ref(file);
    let hash = ref_hash(file.get("uri")).filter(|_| linked).map(str::to_owned);
    let embedded = hash.is_none() && is_embedded(mime, uri);
    let mime = mime.to_owned();
    let uri = match hash {
        // Encoded here from the blob: canonical and within the limit, unless it is empty.
        Some(hash) => {
            let mut uri = format!("data:{mime};base64,");
            let room = (ASSET_URI_LIMIT - uri.len()) / 4 * 3;
            blob_by_hash(conn, blobs_dir, &hash, room as u64, cancelled)?.filter(|bytes| !bytes.is_empty()).map(
                |bytes| {
                    STANDARD.encode_string(bytes, &mut uri);
                    Value::String(uri)
                },
            )
        }
        // Moved out of the message: the image is not copied.
        None => embedded.then(|| message["content"][target.part]["state"]["content"][target.index]["uri"].take()),
    };
    let Some(uri) = uri else {
        return blocked("unavailable");
    };
    // Moved in: `json!` would copy the image.
    let mut answer = json!({ "status": "asset", "mime": mime });
    answer["uri"] = uri;
    Ok(answer)
}
