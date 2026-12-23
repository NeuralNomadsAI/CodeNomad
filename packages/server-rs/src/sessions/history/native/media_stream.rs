//! Streaming bounded JSON + base64 media serializer for native `window` reads so each blob is
//! encoded chunk-by-chunk directly into the output buffer without holding full-message base64 copies.
use super::media::{
    BlobSource, BlobStorage, DiskBlobOpen, MediaError, base64_len, inline_file_value, inline_tool_item_value,
    is_file_ref, is_tool_file_ref, open_disk_blob_handle, ref_hash, settled_tool_content,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, types::ValueRef};
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
};

/// 48 KiB raw chunk (exact multiple of 3 bytes) -> 64 KiB base64 chunk with zero mid-stream padding.
const STREAM_RAW_CHUNK: usize = 49_152;
const STREAM_B64_CHUNK: usize = (STREAM_RAW_CHUNK / 3) * 4;

/// Computes the capacity `reserve_tight` would allocate for `len + extra`, capped at `max_len`.
pub(super) fn target_capacity(current_cap: usize, len: usize, extra: usize, max_len: usize) -> usize {
    let target = len.saturating_add(extra).min(max_len);
    if current_cap >= target {
        return current_cap;
    }
    if target > 256 * 1024 {
        target.next_multiple_of(512 * 1024).min(max_len)
    } else {
        target.next_power_of_two().min(max_len)
    }
}

/// Grows `out` in 512 KiB steps above 256 KiB (capped at `max_len`) so incremental writes stay
/// O(N) while a 24 MiB output buffer never doubles to 32 MiB.
pub(super) fn reserve_tight(out: &mut Vec<u8>, extra: usize, max_len: usize) {
    let desired = target_capacity(out.capacity(), out.len(), extra, max_len);
    if out.capacity() < desired {
        out.reserve_exact(desired.saturating_sub(out.len()));
    }
}

pub(super) fn push_bytes_bounded(out: &mut Vec<u8>, bytes: &[u8], max_len: usize) -> Result<(), &'static str> {
    if out.len().saturating_add(bytes.len()) > max_len {
        return Err("window_wire_exceeds_limit");
    }
    reserve_tight(out, bytes.len(), max_len);
    out.extend_from_slice(bytes);
    Ok(())
}

struct BoundedSliceWriter<'a> {
    out: &'a mut Vec<u8>,
    max_len: usize,
}

impl Write for BoundedSliceWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let next = self.out.len().saturating_add(buf.len());
        if next > self.max_len {
            return Err(io::Error::other("window_wire_exceeds_limit"));
        }
        reserve_tight(self.out, buf.len(), self.max_len);
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn write_json_bounded(out: &mut Vec<u8>, value: &Value, max_len: usize) -> Result<(), &'static str> {
    let mut w = BoundedSliceWriter { out, max_len };
    serde_json::to_writer(&mut w, value).map_err(|_| "window_wire_exceeds_limit")
}

fn push_bounded(out: &mut Vec<u8>, bytes: &[u8], max_len: usize) -> Result<(), MediaError> {
    if out.len().saturating_add(bytes.len()) > max_len {
        return Err(MediaError::Fallback("window_wire_exceeds_limit"));
    }
    reserve_tight(out, bytes.len(), max_len);
    out.extend_from_slice(bytes);
    Ok(())
}

fn stream_blob_base64(
    out: &mut Vec<u8>,
    conn: &Connection,
    storage: &BlobStorage,
    hash: &str,
    source: BlobSource,
    max_len: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    let expected = source.size();
    let expected_b64 = usize::try_from(base64_len(expected)).map_err(|_| MediaError::Fallback("blob_oversize"))?;
    if out.len().saturating_add(expected_b64) > max_len {
        return Err(MediaError::Fallback("window_wire_exceeds_limit"));
    }
    reserve_tight(out, expected_b64, max_len);

    let mut b64_buf = vec![0u8; STREAM_B64_CHUNK];
    match source {
        BlobSource::Disk(_) => {
            let dir = storage.blobs_dir.as_deref().ok_or(MediaError::Fallback("blobs_dir_unavailable"))?;
            let (file, size) = match open_disk_blob_handle(dir, hash) {
                DiskBlobOpen::File(f, sz) => (f, sz),
                DiskBlobOpen::Missing => return Err(MediaError::Fallback("blob_disappeared")),
                DiskBlobOpen::Fallback(c) => return Err(MediaError::Fallback(c)),
            };
            if size != expected {
                return Err(MediaError::Fallback("blob_size_changed"));
            }
            let mut limited = file.take(expected.saturating_add(1));
            let mut raw_buf = vec![0u8; STREAM_RAW_CHUNK];
            let mut total: u64 = 0;
            loop {
                if cancelled() {
                    return Err(MediaError::Cancelled);
                }
                let mut filled = 0usize;
                while filled < STREAM_RAW_CHUNK {
                    let n =
                        limited.read(&mut raw_buf[filled..]).map_err(|_| MediaError::Fallback("blob_read_failed"))?;
                    if n == 0 {
                        break;
                    }
                    filled += n;
                    total = total.saturating_add(n as u64);
                    if total > expected {
                        return Err(MediaError::Fallback("blob_oversize"));
                    }
                }
                if filled == 0 {
                    break;
                }
                let written = STANDARD
                    .encode_slice(&raw_buf[..filled], &mut b64_buf)
                    .map_err(|_| MediaError::Fallback("blob_b64_encode"))?;
                push_bounded(out, &b64_buf[..written], max_len)?;
                if filled < STREAM_RAW_CHUNK {
                    break;
                }
            }
            if total != expected {
                return Err(MediaError::Fallback("blob_size_changed"));
            }
            Ok(())
        }
        BlobSource::Legacy(_) => {
            // Limit: legacy SQLite blob rows are read whole into SQLite's buffer (up to MESSAGE_BYTES) before chunked base64 encoding.
            let map_sql =
                |cause: &'static str| if cancelled() { MediaError::Cancelled } else { MediaError::Fallback(cause) };
            let mut stmt =
                conn.prepare("SELECT data FROM blob WHERE hash=?").map_err(|_| map_sql("blob_legacy_read_prepare"))?;
            let res: Result<Result<(), MediaError>, rusqlite::Error> = stmt.query_row(rusqlite::params![hash], |row| {
                let ValueRef::Blob(raw) = row.get_ref(0)? else {
                    return Ok(Err(MediaError::Fallback("blob_legacy_non_blob")));
                };
                if (raw.len() as u64) != expected {
                    return Ok(Err(MediaError::Fallback("blob_size_changed")));
                }
                for chunk in raw.chunks(STREAM_RAW_CHUNK) {
                    if cancelled() {
                        return Ok(Err(MediaError::Cancelled));
                    }
                    let Ok(written) = STANDARD.encode_slice(chunk, &mut b64_buf) else {
                        return Ok(Err(MediaError::Fallback("blob_b64_encode")));
                    };
                    if let Err(e) = push_bounded(out, &b64_buf[..written], max_len) {
                        return Ok(Err(e));
                    }
                }
                Ok(Ok(()))
            });
            match res {
                Ok(inner) => inner,
                Err(rusqlite::Error::QueryReturnedNoRows) => Err(MediaError::Fallback("blob_disappeared")),
                Err(_) => Err(map_sql("blob_legacy_read_query")),
            }
        }
    }
}

fn write_streamed_file_ref(
    out: &mut Vec<u8>,
    file: &Map<String, Value>,
    conn: &Connection,
    storage: &BlobStorage,
    sources: &HashMap<String, BlobSource>,
    max_len: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    let hash = ref_hash(file.get("uri")).expect("checked by is_file_ref");
    let Some(&source) = sources.get(hash) else {
        let placeholder = inline_file_value(file, None);
        return write_json_bounded(out, &placeholder, max_len).map_err(MediaError::Fallback);
    };
    push_bounded(out, b"{", max_len)?;
    let mut first = true;
    for (k, v) in file {
        if k == "uri" || k == "data" {
            continue;
        }
        if !first {
            push_bounded(out, b",", max_len)?;
        }
        first = false;
        write_json_bounded(out, &Value::String(k.clone()), max_len).map_err(MediaError::Fallback)?;
        push_bounded(out, b":", max_len)?;
        write_json_bounded(out, v, max_len).map_err(MediaError::Fallback)?;
    }
    if !first {
        push_bounded(out, b",", max_len)?;
    }
    push_bounded(out, br#""data":""#, max_len)?;
    stream_blob_base64(out, conn, storage, hash, source, max_len, cancelled)?;
    push_bounded(out, br#""}"#, max_len)
}

fn write_streamed_tool_item_ref(
    out: &mut Vec<u8>,
    item: &Map<String, Value>,
    conn: &Connection,
    storage: &BlobStorage,
    sources: &HashMap<String, BlobSource>,
    max_len: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    let hash = ref_hash(item.get("uri")).expect("checked by is_tool_file_ref");
    let Some(&source) = sources.get(hash) else {
        let placeholder = inline_tool_item_value(item, None);
        return write_json_bounded(out, &placeholder, max_len).map_err(MediaError::Fallback);
    };
    let mime = item.get("mime").and_then(Value::as_str).unwrap_or("");
    let mime_escaped = serde_json::to_string(mime).map_err(|_| MediaError::Fallback("serialize_error"))?;
    let mime_inner = &mime_escaped[1..mime_escaped.len() - 1];
    push_bounded(out, b"{", max_len)?;
    let mut first = true;
    for (k, v) in item {
        if k == "uri" {
            continue;
        }
        if !first {
            push_bounded(out, b",", max_len)?;
        }
        first = false;
        write_json_bounded(out, &Value::String(k.clone()), max_len).map_err(MediaError::Fallback)?;
        push_bounded(out, b":", max_len)?;
        write_json_bounded(out, v, max_len).map_err(MediaError::Fallback)?;
    }
    if !first {
        push_bounded(out, b",", max_len)?;
    }
    push_bounded(out, br#""uri":"data:"#, max_len)?;
    push_bounded(out, mime_inner.as_bytes(), max_len)?;
    push_bounded(out, b";base64,", max_len)?;
    stream_blob_base64(out, conn, storage, hash, source, max_len, cancelled)?;
    push_bounded(out, br#""}"#, max_len)
}

/// Streams a single projected message directly into `out`, encoding every `media:<hash>` ref
/// chunk-by-chunk so no full-message base64 map or duplicate blob strings ever coexist in RAM.
#[allow(clippy::too_many_arguments)]
pub(super) fn write_message_with_media(
    out: &mut Vec<u8>,
    data: &Value,
    conn: &Connection,
    storage: &BlobStorage,
    files_mode: bool,
    sources: &HashMap<String, BlobSource>,
    max_len: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    let Some(obj) = data.as_object() else {
        return Err(MediaError::Fallback("window_non_object_message"));
    };
    push_bounded(out, b"{", max_len)?;
    let mut first = true;
    for (k, v) in obj {
        if !first {
            push_bounded(out, b",", max_len)?;
        }
        first = false;
        write_json_bounded(out, &Value::String(k.clone()), max_len).map_err(MediaError::Fallback)?;
        push_bounded(out, b":", max_len)?;
        if files_mode
            && k == "files"
            && let Some(files) = v.as_array()
        {
            push_bounded(out, b"[", max_len)?;
            for (i, file) in files.iter().enumerate() {
                if i > 0 {
                    push_bounded(out, b",", max_len)?;
                }
                if is_file_ref(file) {
                    write_streamed_file_ref(
                        out,
                        file.as_object().expect("checked by is_file_ref"),
                        conn,
                        storage,
                        sources,
                        max_len,
                        cancelled,
                    )?;
                } else {
                    write_json_bounded(out, file, max_len).map_err(MediaError::Fallback)?;
                }
            }
            push_bounded(out, b"]", max_len)?;
        } else if !files_mode
            && k == "content"
            && let Some(parts) = v.as_array()
        {
            push_bounded(out, b"[", max_len)?;
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    push_bounded(out, b",", max_len)?;
                }
                if settled_tool_content(part).is_some_and(|items| items.iter().any(is_tool_file_ref)) {
                    write_streamed_tool_part(
                        out,
                        part.as_object().expect("checked"),
                        conn,
                        storage,
                        sources,
                        max_len,
                        cancelled,
                    )?;
                } else {
                    write_json_bounded(out, part, max_len).map_err(MediaError::Fallback)?;
                }
            }
            push_bounded(out, b"]", max_len)?;
        } else {
            write_json_bounded(out, v, max_len).map_err(MediaError::Fallback)?;
        }
    }
    push_bounded(out, b"}", max_len)
}

fn write_streamed_tool_part(
    out: &mut Vec<u8>,
    part: &Map<String, Value>,
    conn: &Connection,
    storage: &BlobStorage,
    sources: &HashMap<String, BlobSource>,
    max_len: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    push_bounded(out, b"{", max_len)?;
    let mut first = true;
    for (k, v) in part {
        if !first {
            push_bounded(out, b",", max_len)?;
        }
        first = false;
        write_json_bounded(out, &Value::String(k.clone()), max_len).map_err(MediaError::Fallback)?;
        push_bounded(out, b":", max_len)?;
        if k == "state"
            && let Some(state) = v.as_object()
        {
            push_bounded(out, b"{", max_len)?;
            let mut s_first = true;
            for (sk, sv) in state {
                if !s_first {
                    push_bounded(out, b",", max_len)?;
                }
                s_first = false;
                write_json_bounded(out, &Value::String(sk.clone()), max_len).map_err(MediaError::Fallback)?;
                push_bounded(out, b":", max_len)?;
                if sk == "content"
                    && let Some(items) = sv.as_array()
                {
                    push_bounded(out, b"[", max_len)?;
                    for (j, item) in items.iter().enumerate() {
                        if j > 0 {
                            push_bounded(out, b",", max_len)?;
                        }
                        if is_tool_file_ref(item) {
                            write_streamed_tool_item_ref(
                                out,
                                item.as_object().expect("checked by is_tool_file_ref"),
                                conn,
                                storage,
                                sources,
                                max_len,
                                cancelled,
                            )?;
                        } else {
                            write_json_bounded(out, item, max_len).map_err(MediaError::Fallback)?;
                        }
                    }
                    push_bounded(out, b"]", max_len)?;
                } else {
                    write_json_bounded(out, sv, max_len).map_err(MediaError::Fallback)?;
                }
            }
            push_bounded(out, b"}", max_len)?;
        } else {
            write_json_bounded(out, v, max_len).map_err(MediaError::Fallback)?;
        }
    }
    push_bounded(out, b"}", max_len)
}
