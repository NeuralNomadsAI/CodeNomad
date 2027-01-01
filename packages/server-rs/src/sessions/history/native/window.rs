//! Native read-only SQLite `window` reader for plain `window`, `windowUserFilesV1` and `windowFilteredV1`.
use super::{
    media::{LimitCheck, check_limit},
    media_stream::{push_bytes_bounded, reserve_tight},
    project::ReadError,
    storage::{BEFORE_REVERT, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    user_files::USER_FILES_REFERENCE,
    window_assemble::Assembler,
    window_filter::WindowFilter,
    window_project::{Projector, Stop, fallback, stored_limit, within},
    window_rows::{ScanStatus, SelectedRow, select_side, trim_reference_budget},
    window_scan::{FilterScan, FilteredSelection},
    window_usage::PriorUsage,
};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::Value;
use std::{collections::HashSet, path::Path};

pub(super) const PAGE_SIZE: i64 = 200;
pub(super) const WINDOW_BYTES: usize = 24 * 1024 * 1024;
/// Byte length of the plugin RPC envelope wrapper `{"output":` + `}` used by
/// `navigation-store.ts` when checking `WINDOW_BYTES` for reference and filtered windows.
const RPC_OUTPUT_WRAPPER_BYTES: usize = 11;
/// Matches `WINDOW_LIMIT` in `history/navigation.rs`, the memory reserved for a window.
pub(super) const MAX_PLAIN_WIRE_BYTES: usize = 24 * 1024 * 1024 + 64 * 1024;
/// Combined cap on `out.capacity() + row bytes / single-message DOM` matching the
/// 32 MiB + 64 KiB `HistoryWindow` reservation (leaving ~8 MiB for slow streaming responses).
pub(super) const WINDOW_DOM_PEAK_CAP: usize = 32 * 1024 * 1024 + 64 * 1024;
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "kind")]
pub(super) enum NavigationTarget {
    #[serde(rename = "latest")]
    Latest,
    #[serde(rename = "oldest")]
    Oldest,
    #[serde(rename = "around")]
    Around {
        #[serde(rename = "messageID")]
        message_id: String,
    },
    #[serde(rename = "before")]
    Before {
        #[serde(rename = "messageID")]
        message_id: String,
    },
    #[serde(rename = "after")]
    After {
        #[serde(rename = "messageID")]
        message_id: String,
    },
}

impl NavigationTarget {
    pub(super) fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let kind = obj.get("kind")?.as_str()?;
        let id = || obj.get("messageID").and_then(Value::as_str).map(str::to_owned);
        match kind {
            "latest" => Some(Self::Latest),
            "oldest" => Some(Self::Oldest),
            "around" => Some(Self::Around { message_id: id()? }),
            "before" => Some(Self::Before { message_id: id()? }),
            "after" => Some(Self::After { message_id: id()? }),
            _ => None,
        }
    }

    fn message_id(&self) -> Option<&str> {
        match self {
            Self::Latest | Self::Oldest => None,
            Self::Around { message_id } | Self::Before { message_id } | Self::After { message_id } => Some(message_id),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct WindowRequest {
    pub(super) session_id: String,
    pub(super) target: NavigationTarget,
    pub(super) reference_files: bool,
    pub(super) filter: Option<WindowFilter>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status")]
pub(super) enum WindowPayload {
    #[serde(rename = "blocked")]
    Blocked { reason: &'static str },
}

fn serialize_blocked(reason: &'static str) -> Result<Vec<u8>, ReadError> {
    serde_json::to_vec(&WindowPayload::Blocked { reason }).map_err(|_| ReadError::Fallback("serialize_error"))
}

/// Executes a window read inside an already-open read transaction whose `session_v2` row and
/// revert boundary have already been verified. Returns the serialized JSON bytes directly so
/// callers can validate/splice in place.
pub(super) fn read_window_in_tx(
    conn: &Connection,
    req: &WindowRequest,
    boundary: Option<&str>,
    split: bool,
    blobs_dir: Option<&Path>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ReadError> {
    match build_window(conn, req, boundary, split, blobs_dir, cancelled) {
        Ok(bytes) => Ok(bytes),
        Err(Stop::Blocked(reason)) => serialize_blocked(reason),
        Err(Stop::Read(error)) => Err(error),
    }
}

/// The rows a target names by position alone.
fn select_by_position(
    conn: &Connection,
    req: &WindowRequest,
    where_clause: &str,
    boundary: Option<&str>,
    sequence: Option<i64>,
    split: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<SelectedRow>, Stop> {
    let single_pass = !req.reference_files;
    let mut scan_bytes: i64 = 0;
    let mut side = |clause: &str, seq_arg: Option<i64>, asc: bool, limit: i64| -> Result<Vec<SelectedRow>, Stop> {
        let status = select_side(
            conn,
            where_clause,
            &req.session_id,
            boundary,
            clause,
            seq_arg,
            asc,
            limit,
            split,
            single_pass,
            &mut scan_bytes,
            cancelled,
        )?;
        match status {
            ScanStatus::Ok(rows) => Ok(rows),
            ScanStatus::BlockedUnsupported => Err(Stop::Blocked("unsupported_storage")),
        }
    };
    let (mut rows, later) = match &req.target {
        NavigationTarget::Latest => (side("", None, false, PAGE_SIZE)?, Vec::new()),
        NavigationTarget::Oldest => (Vec::new(), side("", None, true, PAGE_SIZE)?),
        NavigationTarget::Around { .. } => {
            let mut later = side("AND seq >= ?", sequence, true, 120)?;
            let prev_limit = PAGE_SIZE - later.len() as i64;
            let prev = side("AND seq < ?", sequence, false, prev_limit)?;
            if later.len() == 120 && prev.len() < prev_limit as usize {
                let extra = PAGE_SIZE - prev.len() as i64 - later.len() as i64;
                if extra > 0 {
                    later.extend(side("AND seq > ?", later.last().map(|r| r.seq), true, extra)?);
                }
            }
            (prev, later)
        }
        NavigationTarget::Before { .. } => {
            let mut prev = side("AND seq < ?", sequence, false, 184)?;
            let next_limit = PAGE_SIZE - prev.len() as i64;
            let later = side("AND seq >= ?", sequence, true, next_limit)?;
            if prev.len() == 184 && later.len() < next_limit as usize {
                let extra = PAGE_SIZE - prev.len() as i64 - later.len() as i64;
                if extra > 0 {
                    prev.extend(side("AND seq < ?", prev.last().map(|r| r.seq), false, extra)?);
                }
            }
            (prev, later)
        }
        NavigationTarget::After { .. } => {
            let mut later = side("AND seq > ?", sequence, true, 184)?;
            let prev_limit = PAGE_SIZE - later.len() as i64;
            let prev = side("AND seq <= ?", sequence, false, prev_limit)?;
            if later.len() == 184 && prev.len() < prev_limit as usize {
                let extra = PAGE_SIZE - prev.len() as i64 - later.len() as i64;
                if extra > 0 {
                    later.extend(side("AND seq > ?", later.last().map(|r| r.seq), true, extra)?);
                }
            }
            (prev, later)
        }
    };
    rows.reverse();
    rows.extend(later);
    Ok(rows)
}

/// The sequence of the message a target names.
fn anchor_sequence(
    conn: &Connection,
    req: &WindowRequest,
    where_clause: &str,
    boundary: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<i64>, Stop> {
    let Some(anchor_id) = req.target.message_id() else {
        return Ok(None);
    };
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let sql = format!("SELECT seq FROM session_message WHERE {where_clause} AND id=?");
    let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("window_anchor_prepare"))?;
    let found: Result<i64, _> = if let Some(b) = boundary {
        stmt.query_row(rusqlite::params![&req.session_id, b, anchor_id], |r| r.get(0))
    } else {
        stmt.query_row(rusqlite::params![&req.session_id, anchor_id], |r| r.get(0))
    };
    match found {
        Ok(seq) if (0..=MAX_SAFE_INTEGER).contains(&seq) => Ok(Some(seq)),
        Ok(_) => Err(fallback("window_anchor_seq_bounds")),
        Err(rusqlite::Error::QueryReturnedNoRows) => Err(Stop::Blocked("anchor_missing")),
        Err(_) => Err(map_sql("window_anchor_query").into()),
    }
}

/// Refuses a window whose stored rows are together too large to serve; a filtered window measures
/// its total after projection.
fn check_stored_size(rows: &[SelectedRow], req: &WindowRequest, shells: &HashSet<i64>) -> Result<(), Stop> {
    let mut ordinary_bytes: i64 = 0;
    for row in rows {
        if (req.reference_files && row.kind == "user") || shells.contains(&row.seq) || row.bytes > MESSAGE_LIMIT {
            continue;
        }
        if req.filter.is_none() {
            match ordinary_bytes.checked_add(row.bytes) {
                Some(total) if total <= WINDOW_BYTES as i64 => ordinary_bytes = total,
                _ => return Err(Stop::Blocked("unsupported_storage")),
            }
        }
    }
    Ok(())
}

/// Whether rows remain before and after an unfiltered window.
fn neighbors(
    conn: &Connection,
    session_id: &str,
    where_clause: &str,
    boundary: Option<&str>,
    rows: &[SelectedRow],
    cancelled: &dyn Fn() -> bool,
) -> Result<(bool, bool), ReadError> {
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let has_neighbor = |op: &str, seq: i64| -> Result<bool, ReadError> {
        let sql = format!("SELECT 1 FROM session_message WHERE {where_clause} AND seq {op} ? LIMIT 1");
        let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("window_edge_prepare"))?;
        let res: Result<i64, _> = if let Some(b) = boundary {
            stmt.query_row(rusqlite::params![session_id, b, seq], |r| r.get(0))
        } else {
            stmt.query_row(rusqlite::params![session_id, seq], |r| r.get(0))
        };
        match res {
            Ok(_) => Ok(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(_) => Err(map_sql("window_edge_query")),
        }
    };
    let older = match rows.first() {
        Some(first) => has_neighbor("<", first.seq)?,
        None => false,
    };
    let newer = match rows.last() {
        Some(last) => has_neighbor(">", last.seq)?,
        None => false,
    };
    Ok((older, newer))
}

/// The closing fields: the page's edges, the target to resume and the file reference marker.
fn window_footer(req: &WindowRequest, rows: &[SelectedRow], older: bool, newer: bool) -> Result<Vec<u8>, Stop> {
    let older = rows.first().filter(|_| older).map(|r| NavigationTarget::Before { message_id: r.id.clone() });
    let newer = rows.last().filter(|_| newer).map(|r| NavigationTarget::After { message_id: r.id.clone() });
    let latest = newer.is_none();

    let mut footer = Vec::with_capacity(256);
    footer.extend_from_slice(br#"],"older":"#);
    serde_json::to_writer(&mut footer, &older).map_err(|_| fallback("serialize_error"))?;
    footer.extend_from_slice(br#","newer":"#);
    serde_json::to_writer(&mut footer, &newer).map_err(|_| fallback("serialize_error"))?;
    footer.extend_from_slice(br#","resume":"#);
    serde_json::to_writer(&mut footer, &req.target).map_err(|_| fallback("serialize_error"))?;
    footer.extend_from_slice(if latest { br#","latest":true"# } else { br#","latest":false"# });
    if req.reference_files {
        footer.extend_from_slice(br#","userFiles":""#);
        footer.extend_from_slice(USER_FILES_REFERENCE.as_bytes());
        footer.push(b'"');
    }
    footer.push(b'}');
    Ok(footer)
}
fn build_window(
    conn: &Connection,
    req: &WindowRequest,
    boundary: Option<&str>,
    split: bool,
    blobs_dir: Option<&Path>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, Stop> {
    if cancelled() {
        return Err(ReadError::Cancelled.into());
    }
    let where_clause = if boundary.is_some() { format!("session_id=?{BEFORE_REVERT}") } else { "session_id=?".into() };
    // 1. Anchor lookup when target names a messageID.
    let sequence = anchor_sequence(conn, req, &where_clause, boundary, cancelled)?;
    // 2. Select candidate rows for the target.
    let selection = match req.filter {
        Some(filter) => FilterScan {
            conn,
            where_clause: &where_clause,
            session_id: &req.session_id,
            boundary,
            split,
            filter,
            cancelled,
        }
        .select(&req.target, sequence)?,
        None => FilteredSelection {
            rows: select_by_position(conn, req, &where_clause, boundary, sequence, split, cancelled)?,
            boundary: HashSet::new(),
            older: false,
            newer: false,
        },
    };
    let FilteredSelection { mut rows, boundary: shells, mut older, mut newer } = selection;

    if req.reference_files {
        let (count, first, last) = (rows.len(), rows.first().map(|r| r.seq), rows.last().map(|r| r.seq));
        // A filtered window strips assistant rows before measuring them.
        let cost = |row: &SelectedRow| {
            let free = (req.filter.is_some() && row.kind == "assistant")
                || shells.contains(&row.seq)
                || row.bytes > stored_limit(&row.kind, req.reference_files);
            if free { 0 } else { row.bytes }
        };
        rows = trim_reference_budget(rows, &req.target, sequence, &cost).map_err(Stop::Blocked)?;
        if rows.len() < count {
            older |= rows.first().map(|r| r.seq) != first;
            newer |= rows.last().map(|r| r.seq) != last;
        }
    }

    // 3. Ordinary stored-size check (excludes user rows when reference_files is enabled).
    check_stored_size(&rows, req, &shells)?;
    // 4. Project rows one at a time into one bounded output buffer, so at most one message's DOM
    // is live at a time.
    let mut projector =
        Projector::new(conn, &req.session_id, blobs_dir, split, req.reference_files, req.filter, &shells, cancelled)?;
    let mut out = Vec::new();
    out.extend_from_slice(br#"{"status":"window","messages":["#);
    let mut window_floats: usize = 0;

    if req.filter.is_some() && !rows.is_empty() {
        // Choose the rows within the budget first, then write them in order.
        let mut assembly = Assembler {
            rows: &rows,
            boundary: &shells,
            target: &req.target,
            sequence,
            projector: &mut projector,
            usage: PriorUsage {
                conn,
                where_clause: &where_clause,
                session_id: &req.session_id,
                boundary,
                split,
                cancelled,
                skipped: Default::default(),
            },
            reference_files: req.reference_files,
            older,
            newer,
        }
        .assemble()?;
        (older, newer, window_floats) = (assembly.older, assembly.newer, assembly.floats);
        for idx in assembly.range.clone() {
            if idx > assembly.range.start {
                push_bytes_bounded(&mut out, b",", MAX_PLAIN_WIRE_BYTES).map_err(fallback)?;
            }
            let mut projected = projector.project(&rows[idx], out.capacity())?;
            // Counted before writing, so the output reservation covers it.
            if let Some(added) = assembly.usage.remove(&idx)
                && let Some(message) = projected.message.as_object_mut()
            {
                message.extend(added.fields);
                projected.bytes = added.bytes;
                projected.floats += added.floats;
            }
            projector.write(&mut out, projected, window_floats)?;
        }
        rows = rows.drain(assembly.range).collect();
    } else {
        let mut window_bytes: usize = 0;
        for (idx, row) in rows.iter().enumerate() {
            let projected = projector.project(row, out.capacity())?;
            if idx > 0 {
                push_bytes_bounded(&mut out, b",", MAX_PLAIN_WIRE_BYTES).map_err(fallback)?;
            }
            window_floats = window_floats.saturating_add(projected.floats);
            // Checked before any blob byte is read, and again on the written size.
            let measured = window_bytes.saturating_add(projected.bytes);
            within(measured, WINDOW_BYTES, window_floats, "window_limit_ambiguous")?;
            window_bytes = window_bytes.saturating_add(projector.write(&mut out, projected, window_floats)?);
            within(window_bytes, WINDOW_BYTES, window_floats, "window_limit_ambiguous")?;
        }
    }

    // 5. A filtered window knows its edges from the scan; otherwise check for neighbours.
    if req.filter.is_none() {
        (older, newer) = neighbors(conn, &req.session_id, &where_clause, boundary, &rows, cancelled)?;
    }
    let footer = window_footer(req, &rows, older, newer)?;
    let final_len = out.len().saturating_add(footer.len());
    let wire_len = final_len.saturating_add(RPC_OUTPUT_WRAPPER_BYTES);
    if req.reference_files || req.filter.is_some() {
        match check_limit(wire_len, WINDOW_BYTES, window_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return Err(Stop::Blocked("unsupported_storage")),
            LimitCheck::Ambiguous => return Err(fallback("window_wire_limit_ambiguous")),
        }
    } else if wire_len > MAX_PLAIN_WIRE_BYTES {
        return Err(fallback("window_wire_exceeds_limit"));
    }

    reserve_tight(&mut out, footer.len(), MAX_PLAIN_WIRE_BYTES);
    out.extend_from_slice(&footer);
    out.shrink_to_fit();
    Ok(out)
}
