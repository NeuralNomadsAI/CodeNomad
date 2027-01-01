//! Native read-only SQLite `outlinePreview` reader.
use super::{
    preview_parse::{
        BoundedPreview, EnvelopePreview, PartCollector, PartPreview, parse_preview_envelope, parse_preview_split_part,
    },
    preview_subagent::{
        parse_message_created, parse_split_subagent_launch, parse_subagent_launches, parse_subagent_report_preview,
        resolve_report,
    },
    project::ReadError,
    storage::{BEFORE_REVERT, MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    window_rows::parts_sql,
};
use rusqlite::{Connection, Row, Statement, types::ValueRef};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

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

/// Collects a message's bounded split parts in stored order while still validating every row.
fn collect_split_parts(
    conn: &Connection,
    parts: &mut Statement<'_>,
    session_id: &str,
    id: &str,
    cancelled: &dyn Fn() -> bool,
) -> Supported<Vec<PartPreview>> {
    let mut rows = parts.query(rusqlite::params![id]).map_err(|_| failed(cancelled, "preview_parts_query"))?;
    let mut count: i64 = 0;
    let mut collector = PartCollector::default();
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
        collector.push(part);
    }
    Ok(Some(collector.parts))
}

fn load_subagent_reports(
    conn: &Connection,
    where_clause: &str,
    session_id: &str,
    boundary: Option<&str>,
    split: bool,
    wanted: &HashSet<String>,
    cancelled: &dyn Fn() -> bool,
) -> Result<HashMap<String, Vec<(u64, String, String)>>, ReadError> {
    let len_expr = if split { "octet_length(data)" } else { "length(CAST(data AS BLOB))" };
    let sql = format!(
        "SELECT id, {len_expr} AS bytes, \
           CASE WHEN {len_expr} <= {MESSAGE_LIMIT} THEN data END AS data \
         FROM session_message WHERE {where_clause} AND type='synthetic' ORDER BY seq ASC"
    );
    let mut stmt = conn.prepare(&sql).map_err(|_| failed(cancelled, "preview_report_prepare"))?;
    let mut rows = if let Some(b) = boundary {
        stmt.query(rusqlite::params![session_id, b])
    } else {
        stmt.query(rusqlite::params![session_id])
    }
    .map_err(|_| failed(cancelled, "preview_report_query"))?;
    let mut by_child: HashMap<String, Vec<(u64, String, String)>> = HashMap::new();
    while let Some(row) = rows.next().map_err(|_| failed(cancelled, "preview_report_step"))? {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let bytes: Option<i64> = row.get(1).map_err(|_| ReadError::Fallback("preview_report_col"))?;
        if bytes.is_some_and(|n| n > MESSAGE_LIMIT) {
            continue;
        }
        let ValueRef::Text(raw_bytes) = row.get_ref(2).map_err(|_| ReadError::Fallback("preview_report_col"))? else {
            continue;
        };
        let Ok(raw_data) = std::str::from_utf8(raw_bytes) else {
            continue;
        };
        let row_id = match row.get_ref(0).map_err(|_| ReadError::Fallback("preview_report_col"))? {
            ValueRef::Text(b) => match std::str::from_utf8(b) {
                Ok(id) => id,
                Err(_) => continue,
            },
            _ => continue,
        };
        let Ok(reports) = parse_subagent_report_preview(raw_data, wanted) else {
            continue;
        };
        for report in reports {
            by_child.entry(report.child).or_default().push((report.created, row_id.to_owned(), report.body));
        }
    }
    Ok(by_child)
}

#[allow(clippy::too_many_arguments)]
fn load_subagent_launches(
    conn: &Connection,
    mut parts: Option<&mut Statement<'_>>,
    where_clause: &str,
    session_id: &str,
    boundary: Option<&str>,
    split: bool,
    reused_children: &HashSet<String>,
    cancelled: &dyn Fn() -> bool,
) -> Result<HashMap<String, Vec<u64>>, ReadError> {
    let sql = if !split {
        format!(
            "SELECT length(CAST(data AS BLOB)) AS bytes, \
               CASE WHEN length(CAST(data AS BLOB)) <= {MESSAGE_LIMIT} THEN data END AS data \
             FROM session_message WHERE {where_clause} AND type='assistant' ORDER BY seq ASC"
        )
    } else {
        format!(
            "SELECT raw.id, \
               CASE WHEN EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=raw.id) \
                 THEN octet_length(raw.data) + (SELECT coalesce(sum(b),0)+count(*) FROM \
                   (SELECT octet_length(data) AS b FROM session_part p WHERE p.message_id=raw.id ORDER BY ordinal LIMIT {})) \
                 ELSE octet_length(raw.data) END AS bytes, \
               EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=raw.id) AS has_parts, \
               CASE WHEN octet_length(raw.data) <= {MESSAGE_LIMIT} THEN raw.data END AS data \
             FROM session_message raw WHERE {where_clause} AND raw.type='assistant' ORDER BY raw.seq ASC",
            MAX_PARTS + 1
        )
    };
    let mut stmt = conn.prepare(&sql).map_err(|_| failed(cancelled, "preview_launch_prepare"))?;
    let mut rows = if let Some(b) = boundary {
        stmt.query(rusqlite::params![session_id, b])
    } else {
        stmt.query(rusqlite::params![session_id])
    }
    .map_err(|_| failed(cancelled, "preview_launch_query"))?;
    let mut by_child: HashMap<String, Vec<u64>> = HashMap::new();
    while let Some(row) = rows.next().map_err(|_| failed(cancelled, "preview_launch_step"))? {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let (bytes_col, has_parts, data_col) = if split {
            let hp: i64 = row.get(2).map_err(|_| ReadError::Fallback("preview_launch_col"))?;
            (1, hp != 0, 3)
        } else {
            (0, false, 1)
        };
        let bytes: Option<i64> = row.get(bytes_col).map_err(|_| ReadError::Fallback("preview_launch_col"))?;
        if bytes.is_some_and(|n| n > MESSAGE_LIMIT) {
            continue;
        }
        let ValueRef::Text(raw_bytes) = row.get_ref(data_col).map_err(|_| ReadError::Fallback("preview_launch_col"))?
        else {
            continue;
        };
        let Ok(raw_data) = std::str::from_utf8(raw_bytes) else {
            continue;
        };
        if has_parts {
            let ValueRef::Text(id_bytes) = row.get_ref(0).map_err(|_| ReadError::Fallback("preview_launch_col"))?
            else {
                continue;
            };
            let Ok(msg_id) = std::str::from_utf8(id_bytes) else {
                continue;
            };
            let msg_created = parse_message_created(raw_data).ok().flatten();
            let Some(parts_stmt) = parts.as_deref_mut() else {
                return Err(ReadError::Fallback("preview_parts_missing"));
            };
            let mut prows =
                parts_stmt.query(rusqlite::params![msg_id]).map_err(|_| failed(cancelled, "preview_parts_query"))?;
            while let Some(prow) = prows.next().map_err(|_| failed(cancelled, "preview_parts_step"))? {
                if cancelled() {
                    return Err(ReadError::Cancelled);
                }
                let Ok(ValueRef::Text(sid_b)) = prow.get_ref(0) else {
                    continue;
                };
                if std::str::from_utf8(sid_b).ok() != Some(session_id) {
                    continue;
                }
                let Ok(ValueRef::Text(type_b)) = prow.get_ref(2) else {
                    continue;
                };
                if std::str::from_utf8(type_b).ok() != Some("tool") {
                    continue;
                }
                let Ok(ValueRef::Text(pdata_b)) = prow.get_ref(4) else {
                    continue;
                };
                let Ok(p_raw) = std::str::from_utf8(pdata_b) else {
                    continue;
                };
                if let Ok(Some((child, at))) = parse_split_subagent_launch(p_raw, msg_created, reused_children) {
                    by_child.entry(child).or_default().push(at);
                }
            }
        } else if let Ok(found) = parse_subagent_launches(raw_data, reused_children) {
            for (child, at) in found {
                by_child.entry(child).or_default().push(at);
            }
        }
    }
    Ok(by_child)
}

enum LoadedMessage {
    Oversized(String),
    Parsed { id: String, env: EnvelopePreview, split_parts: Vec<PartPreview> },
}

fn load_message(
    conn: &Connection,
    row: &Row<'_>,
    parts: Option<&mut Statement<'_>>,
    session_id: &str,
    id: &str,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Supported<LoadedMessage> {
    // Too large to read: nothing to preview, and the other messages keep theirs.
    if row.get::<_, Option<i64>>(1).is_ok_and(|bytes| bytes.is_some_and(|bytes| bytes > MESSAGE_LIMIT)) {
        return Ok(Some(LoadedMessage::Oversized(id.to_owned())));
    }
    let Some((has_parts, raw_data)) = stored_message(row, split)? else {
        return Ok(None);
    };
    let Some(env) = message_envelope(conn, raw_data, has_parts, cancelled)? else {
        return Ok(None);
    };
    let split_parts = if has_parts {
        let parts = parts.ok_or(ReadError::Fallback("preview_parts_missing"))?;
        let Some(collected) = collect_split_parts(conn, parts, session_id, id, cancelled)? else {
            return Ok(None);
        };
        collected
    } else {
        Vec::new()
    };
    Ok(Some(LoadedMessage::Parsed { id: id.to_owned(), env, split_parts }))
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
    let mut loaded = Vec::with_capacity(ids.len());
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
        let Some(message) = load_message(conn, row, parts_stmt.as_mut(), &req.session_id, id, split, cancelled)? else {
            return Ok(OutlinePreviewResult::Blocked { reason: "unsupported_storage" });
        };
        loaded.push(message);
    }

    let mut wanted = HashSet::new();
    let mut launches: HashMap<String, Vec<u64>> = HashMap::new();
    for msg in &loaded {
        let LoadedMessage::Parsed { env, split_parts, .. } = msg else { continue };
        for part in split_parts.iter().chain(&env.parts) {
            if let Some(child) = part.background_child() {
                wanted.insert(child.to_owned());
                if let Some(at) = part.launch_at(env.created) {
                    launches.entry(child.to_owned()).or_default().push(at);
                }
            }
        }
    }
    let reports = if wanted.is_empty() {
        HashMap::new()
    } else {
        load_subagent_reports(conn, &where_clause, &req.session_id, boundary, split, &wanted, cancelled)?
    };
    let mut reused_children = HashSet::new();
    for (child, froms) in &launches {
        let (Some(child_reports), Some(&min_from)) = (reports.get(child), froms.iter().min()) else {
            continue;
        };
        let mut distinct = HashSet::new();
        for (created, _, _) in child_reports {
            if *created >= min_from {
                distinct.insert(*created);
                if distinct.len() >= 2 {
                    reused_children.insert(child.clone());
                    break;
                }
            }
        }
    }
    if !reused_children.is_empty() {
        let all_launches = load_subagent_launches(
            conn,
            parts_stmt.as_mut(),
            &where_clause,
            &req.session_id,
            boundary,
            split,
            &reused_children,
            cancelled,
        )?;
        for child in reused_children {
            if let Some(times) = all_launches.get(&child) {
                launches.insert(child, times.clone());
            }
        }
    }

    let mut entries = Vec::with_capacity(loaded.len());
    for msg in loaded {
        let entry = match msg {
            LoadedMessage::Oversized(id) => PreviewEntry { id, text: String::new(), tools: String::new() },
            LoadedMessage::Parsed { id, env, split_parts } => {
                let mut text = BoundedPreview::default();
                let mut tools = BoundedPreview::default();
                for s in [&env.top_text, &env.top_summary, &env.top_command].into_iter().flatten() {
                    text.append(s);
                }
                for part in split_parts.iter().chain(&env.parts) {
                    let report_body = part.background_child().and_then(|child| {
                        let child_reports = reports.get(child)?;
                        let child_launches = launches.get(child).map_or(&[][..], Vec::as_slice);
                        resolve_report(part.launch_at(env.created), child_launches, child_reports)
                    });
                    part.apply_with_report(&mut text, &mut tools, report_body).map_err(ReadError::Fallback)?;
                }
                PreviewEntry { id, text: text.buf, tools: tools.buf }
            }
        };
        entries.push(entry);
    }

    Ok(OutlinePreviewResult::Previews { entries })
}
