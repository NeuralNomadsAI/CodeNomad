//! Variant B native outline projector: serves bounded 512-row checkpoint ranges from the held
//! conversation or SQLite, parses message envelopes and split parts in Rust without allocating
//! large tool outputs, and produces byte-identical `outline`, `outlineLayout` and
//! `outlineLayoutToolsV1` pages.
use super::{
    layout::{
        Cursor, KnownCheckpoint, OutlineCheckpointOut, OutlineEntry, OutlineRequest, OutlineResult,
        build_assistant_entry, non_assistant_entry, valid_message_type,
    },
    outline_cache::Held,
    parse::{RawPart, SplitPartOutcome, parse_message_envelope, parse_split_part},
    storage::{MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT, checkpoint_digest, headers_sql},
};
use rusqlite::{Connection, types::ValueRef};

const LAYOUT_PAGE_CHARACTERS: usize = 16_384 * 64;
/// Rows one page examines at most.
const PAGE_ROWS: usize = 16_384;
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

/// The outline of a conversation nothing is held for.
#[cfg(test)]
pub(super) fn read_outline_in_tx(
    conn: &Connection,
    req: &OutlineRequest,
    boundary: Option<&str>,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<OutlineResult, ReadError> {
    read_outline_held(conn, req, boundary, split, &mut Held::default(), cancelled)
}

/// Executes the Variant B outline projection inside an already-open read transaction whose
/// `session_v2` row and revert boundary have already been verified, reading only what `held`
/// does not already prove.
pub(super) fn read_outline_held(
    conn: &Connection,
    req: &OutlineRequest,
    boundary: Option<&str>,
    split: bool,
    held: &mut Held,
    cancelled: &dyn Fn() -> bool,
) -> Result<OutlineResult, ReadError> {
    if cancelled() {
        return Err(ReadError::Cancelled);
    }
    if check_known_conflict(&req.known) {
        return Ok(OutlineResult::Blocked { reason: "conflict" });
    }
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };

    // The last `seq` a staged revert leaves visible.
    let visible: i64 = match boundary {
        Some(id) => conn
            .query_row(
                "SELECT coalesce((SELECT seq - 1 FROM session_message WHERE id=?), 9223372036854775807)",
                [id],
                |r| r.get(0),
            )
            .map_err(|_| map_sql("revert_boundary"))?,
        None => i64::MAX,
    };
    let maximum: i64 = conn
        .query_row(
            "SELECT coalesce(max(seq),0) FROM session_message WHERE session_id=? AND seq<=?",
            rusqlite::params![&req.session_id, visible],
            |r| r.get(0),
        )
        .map_err(|_| map_sql("max_seq_query"))?;

    let through = req
        .cursor
        .as_ref()
        .map(|c| c.through)
        .unwrap_or_else(|| maximum.max(req.known.last().map_or(0, |k| k.through)));
    if !(0..=MAX_SAFE_INTEGER).contains(&maximum) || !(0..=MAX_SAFE_INTEGER).contains(&through) {
        return Err(ReadError::Fallback("seq_bounds"));
    }

    let interrupted = |e| if cancelled() { ReadError::Cancelled } else { e };
    held.verify(conn, &req.session_id, split, cancelled).map_err(interrupted)?;
    let total = held.total(conn, &req.session_id, through.min(visible)).map_err(interrupted)?;
    if !(0..=MAX_SAFE_INTEGER).contains(&total) {
        return Err(ReadError::Fallback("total_bounds"));
    }

    let mut after = req.cursor.as_ref().map_or(req.start_after, |c| c.after);
    if after >= through {
        return Ok(OutlineResult::Outline { entries: Vec::new(), checkpoints: Vec::new(), total, cursor: None });
    }
    let mut skipped;
    // A walk's next page reads forward from what is held, across at most one page of `seq`. With
    // nothing held or further ahead, a request reads only what it asks for.
    let near = |covered: i64| covered >= 0 && after - covered <= PAGE_ROWS as i64;
    let held = if after <= held.covered() || (req.cursor.is_some() && near(held.covered())) {
        held
    } else {
        skipped = Held::start_at(after);
        &mut skipped
    };

    let mut headers_stmt = conn.prepare(&headers_sql(split, "session_id=?")).map_err(|_| map_sql("headers_prepare"))?;
    let inline_sql = format!(
        "SELECT id,type,seq,CASE WHEN type='assistant' AND octet_length(data)<={MESSAGE_LIMIT} THEN data END AS data \
         FROM session_message WHERE session_id=? AND seq>? AND seq<=? ORDER BY seq"
    );
    let msg_sql = if !split {
        inline_sql.as_str()
    } else {
        "SELECT id,session_id,type,seq,\
           CASE WHEN type='assistant' THEN data END AS data,\
           octet_length(data) AS data_bytes,\
           CASE WHEN type<>'assistant' THEN EXISTS(SELECT 1 FROM session_part WHERE message_id=session_message.id) ELSE 0 END AS bad_non_asst \
         FROM session_message WHERE session_id=? AND seq>? AND seq<=? ORDER BY seq"
    };
    let mut msg_stmt = conn.prepare(msg_sql).map_err(|_| map_sql("msg_prepare"))?;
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

        let range = match held.range(&mut headers_stmt, &req.session_id, split, after, end.min(visible), cancelled)? {
            Ok(range) => range,
            Err(_) => return Ok(OutlineResult::Blocked { reason: "unsupported_storage" }),
        };
        let header_rows = &held.rows()[range.clone()];
        let count = header_rows.len();
        let chunk_end = if count == 512 { header_rows[511].seq } else { end };
        let digest = checkpoint_digest(header_rows, digest_tag, &mut scratch).map_err(ReadError::Fallback)?;
        let changed = previous.is_none_or(|p| p.through != chunk_end || p.digest != digest) || chunk_end >= maximum;

        if changed {
            let start = entries.len();
            if let Some(first) = range.clone().find(|&at| !held.projected(at)) {
                let (above, last) = (held.rows()[first].seq - 1, held.rows()[range.end - 1].seq);
                let mut mrows = msg_stmt
                    .query(rusqlite::params![&req.session_id, above, last])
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
                    held.keep(&entry)?;
                }
            }
            for at in range.clone() {
                let entry = held.entry(at)?;
                layout_characters += entry.layout.as_ref().map_or(0, String::len);

                entry_buf.clear();
                serde_json::to_writer(&mut entry_buf, &entry).map_err(|_| ReadError::Fallback("entry_serialize"))?;
                bytes += entry_buf.len() + 1;
                nodes += 15 + entry.tool_names.as_ref().map_or(0, Vec::len);
                if bytes > ENTRY_BYTES || nodes > ENTRY_NODES {
                    if entries.len() > start {
                        let last_seq = entries.last().unwrap().seq;
                        let prefix_len = entries.len() - start;
                        let prefix = &held.rows()[range.start..range.start + prefix_len];
                        let prefix_digest =
                            checkpoint_digest(prefix, digest_tag, &mut scratch).map_err(ReadError::Fallback)?;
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
        examined += count;

        if !(after < through
            && examined <= PAGE_ROWS - 512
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

/// The entry of a reply too large to read: one text block holds its place.
fn oversized_entry(
    id: String,
    seq: i64,
    kind: String,
    mode: super::layout::LayoutMode,
    kinds_buf: &mut String,
    tool_names_by_idx: &mut Vec<(usize, Option<String>)>,
) -> RowProjection {
    let notice = [RawPart::Text { non_blank: true, ordinary: true }];
    RowProjection::Entry(build_assistant_entry(id, seq, kind, false, mode, &notice, kinds_buf, tool_names_by_idx))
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
        let raw_bytes = match row.get_ref(3).map_err(|_| ReadError::Fallback("msg_col"))? {
            ValueRef::Text(bytes) => bytes,
            ValueRef::Null => return Ok(oversized_entry(id, seq, kind, mode, kinds_buf, tool_names_by_idx)),
            _ => return Err(ReadError::Fallback("inline_data_not_text")),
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
        return Ok(oversized_entry(id, seq, kind, mode, kinds_buf, tool_names_by_idx));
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
            return Ok(oversized_entry(id, seq, kind, mode, kinds_buf, tool_names_by_idx));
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

    if part_count > 0 && (!parsed.content_is_array || !parsed.all_tail_objects) {
        return Ok(RowProjection::BlockedUnsupported);
    }
    if part_count > 0 && data_bytes.saturating_add(part_bytes_sum).saturating_add(part_count) > MESSAGE_LIMIT {
        return Ok(oversized_entry(id, seq, kind, mode, kinds_buf, tool_names_by_idx));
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
