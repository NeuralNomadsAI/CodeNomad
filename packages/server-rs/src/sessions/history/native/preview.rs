//! Native read-only SQLite `outlinePreview` reader mirroring
//! `packages/opencode-plugins/src/opencode/session-pruning/outline-preview.ts`.
use super::{
    preview_parse::{BoundedPreview, parse_preview_envelope, parse_preview_split_part},
    project::ReadError,
    storage::{BEFORE_REVERT, MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
};
use rusqlite::{Connection, types::ValueRef};
use serde::Serialize;
use std::collections::HashSet;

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
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };

    let msg_sql = if !split {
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
    };
    let mut msg_stmt = conn.prepare(&msg_sql).map_err(|_| map_sql("preview_msg_prepare"))?;
    let mut parts_stmt = if split {
        Some(
            conn.prepare(&format!(
                "SELECT session_id, ordinal, type, call_id, data \
                 FROM session_part WHERE message_id=? ORDER BY ordinal LIMIT {}",
                MAX_PARTS + 1
            ))
            .map_err(|_| map_sql("preview_parts_prepare"))?,
        )
    } else {
        None
    };

    let mut seen = HashSet::with_capacity(MAX_PREVIEW_IDS);
    let mut unique_ids = Vec::with_capacity(MAX_PREVIEW_IDS);
    for id in &req.message_ids {
        if seen.insert(id.as_str()) {
            unique_ids.push(id.as_str());
            if unique_ids.len() >= MAX_PREVIEW_IDS {
                break;
            }
        }
    }

    let mut entries = Vec::with_capacity(unique_ids.len());
    for id in unique_ids {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let mut rows = if let Some(b) = boundary {
            msg_stmt.query(rusqlite::params![&req.session_id, b, id])
        } else {
            msg_stmt.query(rusqlite::params![&req.session_id, id])
        }
        .map_err(|_| map_sql("preview_msg_query"))?;
        let Some(row) = rows.next().map_err(|_| map_sql("preview_msg_step"))? else {
            continue;
        };

        let kind: String = row.get(0).map_err(|_| ReadError::Fallback("preview_msg_col"))?;
        let bytes: Option<i64> = row.get(1).map_err(|_| ReadError::Fallback("preview_msg_col"))?;
        let Some(bytes) = bytes else {
            return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
        };
        if bytes > MESSAGE_LIMIT {
            return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
        }
        let (has_parts, data_col) = if split {
            let hp: i64 = row.get(2).map_err(|_| ReadError::Fallback("preview_msg_col"))?;
            (hp != 0, 3)
        } else {
            (false, 2)
        };
        let raw_data = match row.get_ref(data_col).map_err(|_| ReadError::Fallback("preview_msg_col"))? {
            ValueRef::Null => return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
            ValueRef::Text(b) => std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_utf8"))?,
            _ => return Err(ReadError::Fallback("preview_non_text_data")),
        };

        if has_parts && kind != "assistant" {
            return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
        }

        let env = match parse_preview_envelope(raw_data) {
            Ok(env) => env,
            Err(()) => {
                // The plugin evaluates `json_valid(raw.data)` only when the message has split parts;
                // without parts `JSON.parse` throws, so fall back rather than answering unsupported_storage.
                if !has_parts {
                    return Err(ReadError::Fallback("preview_json_parse"));
                }
                return match sqlite_json_valid(conn, raw_data) {
                    Ok(false) => Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
                    Ok(true) => Err(ReadError::Fallback("preview_json_parse")),
                    Err(_) => Err(map_sql("preview_json_parse")),
                };
            }
        };
        if !env.is_object {
            return Err(ReadError::Fallback("preview_non_object_envelope"));
        }
        if has_parts && (!env.content_is_array || !env.all_content_objects) {
            return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
        }
        if !has_parts && env.content_is_array && !env.all_content_objects {
            return Err(ReadError::Fallback("preview_non_object_part"));
        }

        let mut text = BoundedPreview::default();
        let mut tools = BoundedPreview::default();
        if let Some(s) = env.top_text.as_deref() {
            text.append(s);
        }
        if let Some(s) = env.top_summary.as_deref() {
            text.append(s);
        }
        if let Some(s) = env.top_command.as_deref() {
            text.append(s);
        }

        if has_parts {
            let p_stmt = parts_stmt.as_mut().ok_or(ReadError::Fallback("preview_parts_missing"))?;
            let mut p_rows = p_stmt.query(rusqlite::params![id]).map_err(|_| map_sql("preview_parts_query"))?;
            let mut count: i64 = 0;
            while let Some(pr) = p_rows.next().map_err(|_| map_sql("preview_parts_step"))? {
                if cancelled() {
                    return Err(ReadError::Cancelled);
                }
                count += 1;
                if count > MAX_PARTS {
                    return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                }
                let Ok(p_sid) = pr.get::<_, String>(0) else {
                    return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                };
                if p_sid != req.session_id {
                    return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                }
                match pr.get_ref(1) {
                    Ok(ValueRef::Integer(o)) if (0..=MAX_SAFE_INTEGER).contains(&o) => {}
                    _ => return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
                }
                let Ok(p_type) = pr.get::<_, String>(2) else {
                    return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                };
                let p_call_id: Option<String> = match pr.get_ref(3) {
                    Ok(ValueRef::Null) => None,
                    Ok(ValueRef::Text(b)) => {
                        Some(std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_utf8"))?.to_owned())
                    }
                    _ => return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
                };
                let p_raw = match pr.get_ref(4) {
                    Ok(ValueRef::Text(b)) => std::str::from_utf8(b).map_err(|_| ReadError::Fallback("preview_utf8"))?,
                    _ => return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
                };
                let part = match parse_preview_split_part(p_raw) {
                    Ok(Some(p)) => p,
                    Ok(None) => return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
                    Err(()) => {
                        return match sqlite_json_valid(conn, p_raw) {
                            Ok(false) => Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" }),
                            Ok(true) => Err(ReadError::Fallback("preview_part_json_parse")),
                            Err(_) => Err(map_sql("preview_part_json_parse")),
                        };
                    }
                };
                if part.part_type.as_deref() != Some(p_type.as_str()) {
                    return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                }
                if p_type == "tool" {
                    if part.part_id.as_deref().is_none() || p_call_id.as_deref() != part.part_id.as_deref() {
                        return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                    }
                } else if p_call_id.is_some() {
                    return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
                }
                part.apply(&mut text, &mut tools).map_err(ReadError::Fallback)?;
            }
        }

        for part in &env.parts {
            part.apply(&mut text, &mut tools).map_err(ReadError::Fallback)?;
        }

        entries.push(PreviewEntry { id: id.to_owned(), text: text.buf, tools: tools.buf });
    }

    Ok(OutlinePreviewResult::Previews { entries })
}
