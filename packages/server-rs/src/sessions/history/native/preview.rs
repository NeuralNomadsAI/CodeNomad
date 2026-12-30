//! Native read-only SQLite `outlinePreview` reader.
use super::{
    preview_parse::{BoundedPreview, EnvelopePreview, PartPreview, parse_preview_envelope, parse_preview_split_part},
    project::ReadError,
    storage::{BEFORE_REVERT, MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    window_rows::parts_sql,
};
use rusqlite::{Connection, Row, Statement, types::ValueRef};
use serde::Serialize;

const MAX_PREVIEW_IDS: usize = 12;

#[derive(Debug, Clone)]
pub(super) struct OutlinePreviewRequest {
    pub(super) session_id: String,
    pub(super) message_ids: Vec<String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub(super) struct PreviewEntry {
    pub(super) id: String,
    pub(super) text: String,
    pub(super) tools: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "status")]
pub(super) enum OutlinePreviewResult {
    #[serde(rename = "previews")]
    Previews { entries: Vec<PreviewEntry> },
    #[serde(rename = "blocked")]
    Blocked { reason: &'static str },
}

fn sqlite_json_valid(conn: &Connection, raw: &str) -> Result<bool, rusqlite::Error> {
    let valid: i64 = conn.query_row("SELECT json_valid(?)", rusqlite::params![raw], |r| r.get(0))?;
    Ok(valid != 0)
}

/// `Ok(None)`: stored rows the plugin answers `unsupported_storage` for.
type Supported<T> = Result<Option<T>, ReadError>;

fn failed(cancelled: &dyn Fn() -> bool, cause: &'static str) -> ReadError {
    if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) }
}

/// JSON `serde_json` refuses: unsupported storage when SQLite refuses it too, else a fallback.
fn unreadable<T>(conn: &Connection, raw: &str, cause: &'static str, cancelled: &dyn Fn() -> bool) -> Supported<T> {
    match sqlite_json_valid(conn, raw) {
        Ok(false) => Ok(None),
        Ok(true) => Err(ReadError::Fallback(cause)),
        Err(_) => Err(failed(cancelled, cause)),
    }
}

fn message_sql(where_clause: &str, split: bool) -> String {
    if !split {
        format!(
            "SELECT type, length(CAST(data AS BLOB)) AS bytes, \
               CASE WHEN length(CAST(data AS BLOB)) <= {MESSAGE_LIMIT} THEN data END AS data \
             FROM session_message WHERE {where_clause} AND id=?"
        )
    } else {
        format!(
            "SELECT raw.type, \
               CASE WHEN EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=raw.id) \
                 THEN octet_length(raw.data) + (SELECT coalesce(sum(b),0)+count(*) FROM \
                   (SELECT octet_length(data) AS b FROM session_part p WHERE p.message_id=raw.id ORDER BY ordinal LIMIT {})) \
                 ELSE octet_length(raw.data) END AS bytes, \
               EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=raw.id) AS has_parts, \
               CASE WHEN octet_length(raw.data) <= {MESSAGE_LIMIT} THEN raw.data END AS data \
             FROM session_message raw WHERE {where_clause} AND raw.id=?",
            MAX_PARTS + 1
        )
    }
}

/// The requested IDs without repeats, at most `MAX_PREVIEW_IDS`.
fn unique_ids(ids: &[String]) -> Vec<&str> {
    let mut unique = Vec::with_capacity(MAX_PREVIEW_IDS);
    for id in ids {
        if !unique.contains(&id.as_str()) {
            unique.push(id.as_str());
            if unique.len() >= MAX_PREVIEW_IDS {
                break;
            }
        }
    }
    unique
}

/// Whether a message row has split parts, and its stored data.
fn stored_message<'r>(row: &'r Row<'_>, split: bool) -> Supported<(bool, &'r str)> {
    let kind = match row.get_ref(0).map_err(|_| ReadError::Fallback("preview_msg_col"))? {
        ValueRef::Text(b) => std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_msg_col"))?,
        _ => return Err(ReadError::Fallback("preview_msg_col")),
    };
    let bytes: Option<i64> = row.get(1).map_err(|_| ReadError::Fallback("preview_msg_col"))?;
    if bytes.is_none() {
        return Ok(None);
    }
    let (has_parts, data_col) = if split {
        let hp: i64 = row.get(2).map_err(|_| ReadError::Fallback("preview_msg_col"))?;
        (hp != 0, 3)
    } else {
        (false, 2)
    };
    let raw_data = match row.get_ref(data_col).map_err(|_| ReadError::Fallback("preview_msg_col"))? {
        ValueRef::Null => return Ok(None),
        ValueRef::Text(b) => std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_utf8"))?,
        _ => return Err(ReadError::Fallback("preview_non_text_data")),
    };
    if has_parts && kind != "assistant" {
        return Ok(None);
    }
    Ok(Some((has_parts, raw_data)))
}

/// The message row's envelope, its content shaped as the plugin accepts it.
fn message_envelope(
    conn: &Connection,
    raw_data: &str,
    has_parts: bool,
    cancelled: &dyn Fn() -> bool,
) -> Supported<EnvelopePreview> {
    let env = match parse_preview_envelope(raw_data) {
        Ok(env) => env,
        Err(()) => {
            // The plugin evaluates `json_valid(raw.data)` only when the message has split parts;
            // without parts `JSON.parse` throws, so fall back rather than answering unsupported_storage.
            if !has_parts {
                return Err(ReadError::Fallback("preview_json_parse"));
            }
            return unreadable(conn, raw_data, "preview_json_parse", cancelled);
        }
    };
    if !env.is_object {
        return Err(ReadError::Fallback("preview_non_object_envelope"));
    }
    if has_parts && (!env.content_is_array || !env.all_content_objects) {
        return Ok(None);
    }
    if !has_parts && env.content_is_array && !env.all_content_objects {
        return Err(ReadError::Fallback("preview_non_object_part"));
    }
    Ok(Some(env))
}

/// One `session_part` row of the requested session, consistent with its JSON.
fn split_part(
    conn: &Connection,
    row: &Row<'_>,
    session_id: &str,
    cancelled: &dyn Fn() -> bool,
) -> Supported<PartPreview> {
    let p_sid = match row.get_ref(0) {
        Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        },
        _ => return Ok(None),
    };
    if p_sid != session_id {
        return Ok(None);
    }
    match row.get_ref(1) {
        Ok(ValueRef::Integer(o)) if (0..=MAX_SAFE_INTEGER).contains(&o) => {}
        _ => return Ok(None),
    }
    let p_type = match row.get_ref(2) {
        Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
            Ok(s) => s,
            Err(_) => return Ok(None),
        },
        _ => return Ok(None),
    };
    let p_call_id: Option<&str> = match row.get_ref(3) {
        Ok(ValueRef::Null) => None,
        Ok(ValueRef::Text(b)) => Some(std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_utf8"))?),
        _ => return Ok(None),
    };
    let p_raw = match row.get_ref(4) {
        Ok(ValueRef::Text(b)) => std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_utf8"))?,
        _ => return Ok(None),
    };
    let part = match parse_preview_split_part(p_raw) {
        Ok(Some(p)) => p,
        Ok(None) => return Ok(None),
        Err(()) => return unreadable(conn, p_raw, "preview_part_json_parse", cancelled),
    };
    if part.part_type.as_deref() != Some(p_type) {
        return Ok(None);
    }
    if p_type == "tool" {
        if part.part_id.as_deref().is_none() || p_call_id != part.part_id.as_deref() {
            return Ok(None);
        }
    } else if p_call_id.is_some() {
        return Ok(None);
    }
    Ok(Some(part))
}

/// Adds a message's split parts to its previews, in stored order.
fn add_split_parts(
    conn: &Connection,
    parts: &mut Statement<'_>,
    session_id: &str,
    id: &str,
    text: &mut BoundedPreview,
    tools: &mut BoundedPreview,
    cancelled: &dyn Fn() -> bool,
) -> Supported<()> {
    let mut rows = parts.query(rusqlite::params![id]).map_err(|_| failed(cancelled, "preview_parts_query"))?;
    let mut count: i64 = 0;
    while let Some(row) = rows.next().map_err(|_| failed(cancelled, "preview_parts_step"))? {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        count += 1;
        if count > MAX_PARTS {
            return Ok(None);
        }
        let Some(part) = split_part(conn, row, session_id, cancelled)? else {
            return Ok(None);
        };
        part.apply(text, tools).map_err(ReadError::Fallback)?;
    }
    Ok(Some(()))
}

/// The preview of one message row; `parts` is prepared for split storage.
fn message_preview(
    conn: &Connection,
    row: &Row<'_>,
    parts: Option<&mut Statement<'_>>,
    session_id: &str,
    id: &str,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Supported<PreviewEntry> {
    // Too large to read: nothing to preview, and the other messages keep theirs.
    if row.get::<_, Option<i64>>(1).is_ok_and(|bytes| bytes.is_some_and(|bytes| bytes > MESSAGE_LIMIT)) {
        return Ok(Some(PreviewEntry { id: id.to_owned(), text: String::new(), tools: String::new() }));
    }
    let Some((has_parts, raw_data)) = stored_message(row, split)? else {
        return Ok(None);
    };
    let Some(env) = message_envelope(conn, raw_data, has_parts, cancelled)? else {
        return Ok(None);
    };

    let mut text = BoundedPreview::default();
    let mut tools = BoundedPreview::default();
    for s in [&env.top_text, &env.top_summary, &env.top_command].into_iter().flatten() {
        text.append(s);
    }
    if has_parts {
        let parts = parts.ok_or(ReadError::Fallback("preview_parts_missing"))?;
        if add_split_parts(conn, parts, session_id, id, &mut text, &mut tools, cancelled)?.is_none() {
            return Ok(None);
        }
    }
    for part in &env.parts {
        part.apply(&mut text, &mut tools).map_err(ReadError::Fallback)?;
    }

    Ok(Some(PreviewEntry { id: id.to_owned(), text: text.buf, tools: tools.buf }))
}

/// Executes `outlinePreview` inside an already-open read transaction whose `session_v2` row and
/// revert boundary have already been verified.
pub(super) fn read_outline_previews_in_tx(
    conn: &Connection,
    req: &OutlinePreviewRequest,
    boundary: Option<&str>,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<OutlinePreviewResult, ReadError> {
    if cancelled() {
        return Err(ReadError::Cancelled);
    }
    let where_clause = if boundary.is_some() { format!("session_id=?{BEFORE_REVERT}") } else { "session_id=?".into() };

    let mut msg_stmt =
        conn.prepare(&message_sql(&where_clause, split)).map_err(|_| failed(cancelled, "preview_msg_prepare"))?;
    let mut parts_stmt = if split {
        Some(conn.prepare(&parts_sql()).map_err(|_| failed(cancelled, "preview_parts_prepare"))?)
    } else {
        None
    };

    let ids = unique_ids(&req.message_ids);
    let mut entries = Vec::with_capacity(ids.len());
    for id in ids {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let mut rows = if let Some(b) = boundary {
            msg_stmt.query(rusqlite::params![&req.session_id, b, id])
        } else {
            msg_stmt.query(rusqlite::params![&req.session_id, id])
        }
        .map_err(|_| failed(cancelled, "preview_msg_query"))?;
        let Some(row) = rows.next().map_err(|_| failed(cancelled, "preview_msg_step"))? else {
            continue;
        };
        let preview = message_preview(conn, row, parts_stmt.as_mut(), &req.session_id, id, split, cancelled)?;
        let Some(entry) = preview else {
            return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
        };
        entries.push(entry);
    }

    Ok(OutlinePreviewResult::Previews { entries })
}
