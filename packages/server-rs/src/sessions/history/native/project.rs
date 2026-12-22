//! Variant B native outline projector: reads bounded 512-row checkpoint ranges from SQLite,
//! parses message envelopes and split parts in Rust without allocating large tool outputs, and
//! produces byte-identical `outline`, `outlineLayout` and `outlineLayoutToolsV1` pages.
use super::{
    layout::{
        Cursor, KnownCheckpoint, OutlineCheckpointOut, OutlineEntry, OutlineRequest, OutlineResult,
        build_assistant_entry, non_assistant_entry, valid_message_type,
    },
    parse::{RawPart, SplitPartOutcome, parse_message_envelope, parse_split_part},
    storage::{
        BEFORE_REVERT, HeaderRead, HeaderRow, MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT, checkpoint_digest,
        headers_sql, read_headers_chunk,
    },
};
use rusqlite::{Connection, types::ValueRef};

const LAYOUT_PAGE_CHARACTERS: usize = 16_384 * 64;
const ENTRY_BYTES: usize = 24 * 1024 * 1024 - 128 * 1024;
const ENTRY_NODES: usize = 400_000 - 4096;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReadError {
    Cancelled,
    Fallback(&'static str),
}

fn check_known_conflict(known: &[KnownCheckpoint]) -> bool {
    for (i, item) in known.iter().enumerate() {
        if item.through <= item.after || (i > 0 && item.after != known[i - 1].through) {
            return true;
        }
    }
    false
}

/// Executes the Variant B outline projection inside an already-open read transaction whose
/// `session_v2` row and revert boundary have already been verified.
pub(super) fn read_outline_in_tx(
    conn: &Connection,
    req: &OutlineRequest,
    boundary: Option<&str>,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<OutlineResult, ReadError> {
    if cancelled() {
        return Err(ReadError::Cancelled);
    }
    if check_known_conflict(&req.known) {
        return Ok(OutlineResult::Blocked { reason: "conflict" });
    }

    let where_clause = if boundary.is_some() { format!("session_id=?{BEFORE_REVERT}") } else { "session_id=?".into() };
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };

    let maximum: i64 = {
        let sql = format!("SELECT coalesce(max(seq),0) AS value FROM session_message WHERE {where_clause}");
        let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("max_seq_prepare"))?;
        if let Some(b) = boundary {
            stmt.query_row(rusqlite::params![&req.session_id, b], |r| r.get(0))
        } else {
            stmt.query_row(rusqlite::params![&req.session_id], |r| r.get(0))
        }
        .map_err(|_| map_sql("max_seq_query"))?
    };

    let through = req
        .cursor
        .as_ref()
        .map(|c| c.through)
        .unwrap_or_else(|| maximum.max(req.known.last().map_or(0, |k| k.through)));
    if !(0..=MAX_SAFE_INTEGER).contains(&maximum) || !(0..=MAX_SAFE_INTEGER).contains(&through) {
        return Err(ReadError::Fallback("seq_bounds"));
    }

    let total: i64 = {
        let sql = format!("SELECT count(*) AS value FROM session_message WHERE {where_clause} AND seq<=?");
        let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("total_prepare"))?;
        if let Some(b) = boundary {
            stmt.query_row(rusqlite::params![&req.session_id, b, through], |r| r.get(0))
        } else {
            stmt.query_row(rusqlite::params![&req.session_id, through], |r| r.get(0))
        }
        .map_err(|_| map_sql("total_query"))?
    };
    if !(0..=MAX_SAFE_INTEGER).contains(&total) {
        return Err(ReadError::Fallback("total_bounds"));
    }

    let mut after = req.cursor.as_ref().map_or(req.start_after, |c| c.after);
    if after >= through {
        return Ok(OutlineResult::Outline { entries: Vec::new(), checkpoints: Vec::new(), total, cursor: None });
    }

    let mut headers_stmt = conn.prepare(&headers_sql(split, &where_clause)).map_err(|_| map_sql("headers_prepare"))?;
    let msg_sql = if !split {
        format!(
            "SELECT id,type,seq,CASE WHEN type='assistant' THEN data END AS data \
             FROM session_message WHERE {where_clause} AND seq>? AND seq<=? ORDER BY seq LIMIT 512"
        )
    } else {
        format!(
            "SELECT id,session_id,type,seq,\
               CASE WHEN type='assistant' THEN data END AS data,\
               octet_length(data) AS data_bytes,\
               CASE WHEN type<>'assistant' THEN EXISTS(SELECT 1 FROM session_part WHERE message_id=session_message.id) ELSE 0 END AS bad_non_asst \
             FROM session_message WHERE {where_clause} AND seq>? AND seq<=? ORDER BY seq LIMIT 512"
        )
    };
    let mut msg_stmt = conn.prepare(&msg_sql).map_err(|_| map_sql("msg_prepare"))?;
    let mut parts_stmt = if split {
        Some(
            conn.prepare(&format!(
                "SELECT session_id,ordinal,type,call_id,data FROM session_part WHERE message_id=? ORDER BY ordinal LIMIT {}",
                MAX_PARTS + 1
            ))
            .map_err(|_| map_sql("parts_prepare"))?,
        )
    } else {
        None
    };

    let digest_tag = req.mode.digest_tag();
    let mut entries: Vec<OutlineEntry> = Vec::new();
    let mut checkpoints: Vec<OutlineCheckpointOut> = Vec::new();
    let mut examined: usize = 0;
    let mut layout_characters: usize = 0;
    let mut bytes: usize = 0;
    let mut nodes: usize = 0;

    let mut header_rows: Vec<HeaderRow> = Vec::with_capacity(512);
    let mut scratch: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut entry_buf: Vec<u8> = Vec::with_capacity(4096);
    let mut combined_parts: Vec<RawPart> = Vec::with_capacity(32);
    let mut inline_parts: Vec<RawPart> = Vec::with_capacity(32);
    let mut kinds_buf = String::with_capacity(64);
    let mut tool_names_by_idx: Vec<(usize, Option<String>)> = Vec::with_capacity(16);

    'page: loop {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let previous = req.known.iter().find(|k| k.after == after);
        let is_last_known =
            previous.is_some() && req.known.last().is_some_and(|last| std::ptr::eq(previous.unwrap(), last));
        let end = match previous {
            Some(p) if !is_last_known => p.through.min(through),
            _ => through,
        };

        match read_headers_chunk(
            &mut headers_stmt,
            &req.session_id,
            boundary,
            after,
            end,
            split,
            &mut header_rows,
            cancelled,
        ) {
            HeaderRead::Ok => {}
            HeaderRead::BlockedUnsupported => return Ok(OutlineResult::Blocked { reason: "unsupported_storage" }),
            HeaderRead::Cancelled => return Err(ReadError::Cancelled),
            HeaderRead::Error(cause) => return Err(ReadError::Fallback(cause)),
        }

        let chunk_end = if header_rows.len() == 512 { header_rows.last().unwrap().seq } else { end };
        let digest = checkpoint_digest(&header_rows, digest_tag, &mut scratch).map_err(ReadError::Fallback)?;
        let changed = previous.is_none_or(|p| p.through != chunk_end || p.digest != digest) || chunk_end >= maximum;

        if changed {
            let start = entries.len();
            let mut mrows = if let Some(b) = boundary {
                msg_stmt.query(rusqlite::params![&req.session_id, b, after, chunk_end])
            } else {
                msg_stmt.query(rusqlite::params![&req.session_id, after, chunk_end])
            }
            .map_err(|_| map_sql("msg_query"))?;

            while let Some(row) = mrows.next().map_err(|_| map_sql("msg_step"))? {
                if cancelled() {
                    return Err(ReadError::Cancelled);
                }
                let entry = match project_row(
                    conn,
                    row,
                    split,
                    req.mode,
                    parts_stmt.as_mut(),
                    &mut combined_parts,
                    &mut inline_parts,
                    &mut kinds_buf,
                    &mut tool_names_by_idx,
                    cancelled,
                )? {
                    RowProjection::Entry(e) => e,
                    RowProjection::BlockedUnsupported => {
                        return Ok(OutlineResult::Blocked { reason: "unsupported_storage" });
                    }
                };
                layout_characters += entry.layout.as_ref().map_or(0, String::len);

                entry_buf.clear();
                serde_json::to_writer(&mut entry_buf, &entry).map_err(|_| ReadError::Fallback("entry_serialize"))?;
                bytes += entry_buf.len() + 1;
                nodes += 15 + entry.tool_names.as_ref().map_or(0, Vec::len);
                if bytes > ENTRY_BYTES || nodes > ENTRY_NODES {
                    if entries.len() > start {
                        let last_seq = entries.last().unwrap().seq;
                        let prefix_len = entries.len() - start;
                        let prefix_digest = checkpoint_digest(&header_rows[..prefix_len], digest_tag, &mut scratch)
                            .map_err(ReadError::Fallback)?;
                        checkpoints.push(OutlineCheckpointOut {
                            after,
                            through: last_seq,
                            digest: prefix_digest,
                            changed,
                        });
                        after = last_seq;
                    }
                    if checkpoints.is_empty() {
                        return Ok(OutlineResult::Blocked { reason: "unsupported_storage" });
                    }
                    break 'page;
                }
                entries.push(entry);
            }
        }

        checkpoints.push(OutlineCheckpointOut { after, through: chunk_end, digest, changed });
        after = chunk_end;
        examined += header_rows.len();

        if !(after < through
            && examined <= 16_384 - 512
            && checkpoints.len() < 512
            && layout_characters < LAYOUT_PAGE_CHARACTERS)
        {
            break;
        }
    }

    Ok(OutlineResult::Outline {
        entries,
        checkpoints,
        total,
        cursor: (after < through).then_some(Cursor { after, through }),
    })
}

enum RowProjection {
    Entry(OutlineEntry),
    BlockedUnsupported,
}

/// Returns `true` only when SQLite's own `json_valid(?)` rejects `raw` (so the plugin returns
/// `blocked: unsupported_storage`). If SQLite accepts `raw` despite a `serde_json` failure (e.g.
/// deep nesting or exotic numbers), returns `false` so the native reader falls back to the plugin.
fn sqlite_json_invalid(conn: &Connection, raw: &str, cancelled: &dyn Fn() -> bool) -> Result<bool, ReadError> {
    match conn.query_row("SELECT json_valid(?)", [raw], |r| r.get::<_, i64>(0)) {
        Ok(0) => Ok(true),
        Ok(_) => Ok(false),
        Err(_) => Err(if cancelled() { ReadError::Cancelled } else { ReadError::Fallback("json_valid_check") }),
    }
}

fn check_row_bounds(id: &str, seq: i64) -> Result<(), ReadError> {
    if !(1..=256).contains(&id.encode_utf16().count()) {
        return Err(ReadError::Fallback("id_bounds"));
    }
    if !(0..=MAX_SAFE_INTEGER).contains(&seq) {
        return Err(ReadError::Fallback("seq_bounds"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn project_row(
    conn: &Connection,
    row: &rusqlite::Row<'_>,
    split: bool,
    mode: super::layout::LayoutMode,
    parts_stmt: Option<&mut rusqlite::Statement<'_>>,
    combined_parts: &mut Vec<RawPart>,
    inline_parts: &mut Vec<RawPart>,
    kinds_buf: &mut String,
    tool_names_by_idx: &mut Vec<(usize, Option<String>)>,
    cancelled: &dyn Fn() -> bool,
) -> Result<RowProjection, ReadError> {
    if !split {
        let id: String = row.get(0).map_err(|_| ReadError::Fallback("msg_col"))?;
        let kind: String = row.get(1).map_err(|_| ReadError::Fallback("msg_col"))?;
        let seq: i64 = row.get(2).map_err(|_| ReadError::Fallback("msg_col"))?;
        check_row_bounds(&id, seq)?;
        if !valid_message_type(&kind) {
            return Err(ReadError::Fallback("unknown_message_type"));
        }
        if kind != "assistant" {
            return Ok(RowProjection::Entry(non_assistant_entry(id, seq, kind)));
        }
        let ValueRef::Text(raw_bytes) = row.get_ref(3).map_err(|_| ReadError::Fallback("msg_col"))? else {
            return Err(ReadError::Fallback("inline_data_not_text"));
        };
        let Ok(raw_str) = std::str::from_utf8(raw_bytes) else {
            return Err(ReadError::Fallback("invalid_utf8"));
        };
        let Ok(parsed) = parse_message_envelope(raw_str, inline_parts) else {
            return Err(ReadError::Fallback("inline_envelope_json"));
        };
        if parsed.content_is_object {
            return Err(ReadError::Fallback("object_content"));
        }
        return Ok(RowProjection::Entry(build_assistant_entry(
            id,
            seq,
            kind,
            parsed.active,
            mode,
            inline_parts,
            kinds_buf,
            tool_names_by_idx,
        )));
    }

    let id: String = row.get(0).map_err(|_| ReadError::Fallback("msg_col"))?;
    let ValueRef::Text(msg_sid_ref) = row.get_ref(1).map_err(|_| ReadError::Fallback("msg_col"))? else {
        return Ok(RowProjection::BlockedUnsupported);
    };
    let msg_sid = msg_sid_ref.to_vec();
    let kind: String = row.get(2).map_err(|_| ReadError::Fallback("msg_col"))?;
    let seq: i64 = row.get(3).map_err(|_| ReadError::Fallback("msg_col"))?;
    check_row_bounds(&id, seq)?;
    if !valid_message_type(&kind) {
        return Err(ReadError::Fallback("unknown_message_type"));
    }
    if kind != "assistant" {
        let bad_non_asst: i64 = row.get(6).map_err(|_| ReadError::Fallback("msg_col"))?;
        return Ok(if bad_non_asst != 0 {
            RowProjection::BlockedUnsupported
        } else {
            RowProjection::Entry(non_assistant_entry(id, seq, kind))
        });
    }

    let Some(data_bytes) = row.get::<_, Option<i64>>(5).map_err(|_| ReadError::Fallback("msg_col"))? else {
        return Ok(RowProjection::BlockedUnsupported);
    };
    if data_bytes > MESSAGE_LIMIT {
        return Ok(RowProjection::BlockedUnsupported);
    }
    let ValueRef::Text(raw_bytes) = row.get_ref(4).map_err(|_| ReadError::Fallback("msg_col"))? else {
        return Ok(RowProjection::BlockedUnsupported);
    };
    let Ok(raw_str) = std::str::from_utf8(raw_bytes) else {
        return Err(ReadError::Fallback("invalid_utf8"));
    };
    let parsed = match parse_message_envelope(raw_str, inline_parts) {
        Ok(p) => p,
        Err(()) => {
            if sqlite_json_invalid(conn, raw_str, cancelled)? {
                return Ok(RowProjection::BlockedUnsupported);
            }
            return Err(ReadError::Fallback("serde_json_mismatch"));
        }
    };

    combined_parts.clear();
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let mut prows = parts_stmt.unwrap().query(rusqlite::params![&id]).map_err(|_| map_sql("parts_query"))?;
    let mut part_count: i64 = 0;
    let mut part_bytes_sum: i64 = 0;

    while let Some(prow) = prows.next().map_err(|_| map_sql("parts_step"))? {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        part_count += 1;
        if part_count > MAX_PARTS {
            return Ok(RowProjection::BlockedUnsupported);
        }
        let ValueRef::Text(p_sid) = prow.get_ref(0).map_err(|_| ReadError::Fallback("parts_col"))? else {
            return Ok(RowProjection::BlockedUnsupported);
        };
        if p_sid != msg_sid.as_slice() {
            return Ok(RowProjection::BlockedUnsupported);
        }
        match prow.get_ref(1).map_err(|_| ReadError::Fallback("parts_col"))? {
            ValueRef::Integer(ord) if (0..=MAX_SAFE_INTEGER).contains(&ord) => {}
            _ => return Ok(RowProjection::BlockedUnsupported),
        }
        let ValueRef::Text(p_type_b) = prow.get_ref(2).map_err(|_| ReadError::Fallback("parts_col"))? else {
            return Ok(RowProjection::BlockedUnsupported);
        };
        let Ok(p_type) = std::str::from_utf8(p_type_b) else {
            return Ok(RowProjection::BlockedUnsupported);
        };
        let p_call_id = match prow.get_ref(3).map_err(|_| ReadError::Fallback("parts_col"))? {
            ValueRef::Null => None,
            ValueRef::Text(b) => match std::str::from_utf8(b) {
                Ok(s) => Some(s),
                Err(_) => return Ok(RowProjection::BlockedUnsupported),
            },
            _ => return Ok(RowProjection::BlockedUnsupported),
        };
        let ValueRef::Text(p_data_b) = prow.get_ref(4).map_err(|_| ReadError::Fallback("parts_col"))? else {
            return Ok(RowProjection::BlockedUnsupported);
        };
        let pb_len = p_data_b.len() as i64;
        if pb_len > MESSAGE_LIMIT {
            return Ok(RowProjection::BlockedUnsupported);
        }
        let Some(next_sum) = part_bytes_sum.checked_add(pb_len) else {
            return Ok(RowProjection::BlockedUnsupported);
        };
        part_bytes_sum = next_sum;
        let Ok(p_data_str) = std::str::from_utf8(p_data_b) else {
            return Ok(RowProjection::BlockedUnsupported);
        };
        match parse_split_part(p_data_str, p_type, p_call_id) {
            Ok(SplitPartOutcome::Valid(Some(raw_p))) => combined_parts.push(raw_p),
            Ok(SplitPartOutcome::Valid(None)) => {}
            Ok(SplitPartOutcome::Invalid) => return Ok(RowProjection::BlockedUnsupported),
            Err(()) => {
                if sqlite_json_invalid(conn, p_data_str, cancelled)? {
                    return Ok(RowProjection::BlockedUnsupported);
                }
                return Err(ReadError::Fallback("serde_json_mismatch"));
            }
        }
    }

    if part_count > 0
        && (data_bytes.saturating_add(part_bytes_sum).saturating_add(part_count) > MESSAGE_LIMIT
            || !parsed.content_is_array
            || !parsed.all_tail_objects)
    {
        return Ok(RowProjection::BlockedUnsupported);
    }
    if part_count == 0 && parsed.content_is_object {
        return Err(ReadError::Fallback("object_content"));
    }
    combined_parts.append(inline_parts);
    Ok(RowProjection::Entry(build_assistant_entry(
        id,
        seq,
        kind,
        parsed.active,
        mode,
        combined_parts,
        kinds_buf,
        tool_names_by_idx,
    )))
}
