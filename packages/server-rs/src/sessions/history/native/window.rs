//! Native read-only SQLite unfiltered `window` reader mirroring
//! `packages/opencode-plugins/src/opencode/session-pruning/navigation-store.ts` (and its
//! `scan.ts` / `projection.ts` helpers) for both plain `window` and `windowUserFilesV1`.
use super::{
    layout::valid_message_type,
    media::{
        BlobStorage, LimitCheck, MediaError, MediaPlan, check_and_normalize_json, check_limit, json_byte_len,
        prepare_media_projection,
    },
    media_stream::{push_bytes_bounded, reserve_tight, target_capacity, write_json_bounded, write_message_with_media},
    project::ReadError,
    storage::{BEFORE_REVERT, MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    user_files::{USER_FILES_REFERENCE, UserFilesProjection, project_stored_user_files},
    window_rows::{
        MAX_MSG_DOM_BYTES, ReconstructOutcome, ScanStatus, reconstruct_row_json, select_side,
        strip_hidden_assistant_parts_unfiltered, trim_reference_budget,
    },
};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};
use std::path::Path;

pub(super) const PAGE_SIZE: i64 = 200;
pub(super) const WINDOW_BYTES: usize = 24 * 1024 * 1024;
const MESSAGE_BYTES: usize = MESSAGE_LIMIT as usize;
/// Byte length of the plugin RPC envelope wrapper `{"output":` + `}` used by
/// `navigation-store.ts` when checking `WINDOW_BYTES` for `referenceFiles`.
const RPC_OUTPUT_WRAPPER_BYTES: usize = 11;
/// Matches `rpc_limit` in `history/mod.rs` so plain windows never exceed the plugin HTTP ceiling.
const MAX_PLAIN_WIRE_BYTES: usize = 24 * 1024 * 1024 + 64 * 1024;
/// Combined cap on `out.capacity() + row bytes / single-message DOM` matching the
/// 32 MiB + 64 KiB `HistoryWindow` reservation (leaving ~8 MiB for slow streaming responses).
const WINDOW_DOM_PEAK_CAP: usize = 32 * 1024 * 1024 + 64 * 1024;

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
}

#[derive(Debug, Serialize)]
#[serde(tag = "status")]
pub(super) enum WindowPayload {
    #[serde(rename = "blocked")]
    Blocked { reason: &'static str },
}

fn valid_window_message_fields(msg: &Map<String, Value>) -> bool {
    let Some(id) = msg.get("id").and_then(Value::as_str) else { return false };
    let id_utf16 = if id.is_ascii() { id.len() } else { id.encode_utf16().count() };
    if !(1..=256).contains(&id_utf16) {
        return false;
    }
    let Some(kind) = msg.get("type").and_then(Value::as_str) else { return false };
    if !valid_message_type(kind) {
        return false;
    }
    msg.get("time")
        .and_then(Value::as_object)
        .and_then(|t| t.get("created"))
        .and_then(Value::as_f64)
        .is_some_and(f64::is_finite)
}

fn serialize_blocked(reason: &'static str) -> Result<Vec<u8>, ReadError> {
    serde_json::to_vec(&WindowPayload::Blocked { reason }).map_err(|_| ReadError::Fallback("serialize_error"))
}

/// Executes an unfiltered `window` (or `windowUserFilesV1`) read inside an already-open read
/// transaction whose `session_v2` row and revert boundary have already been verified.
/// Returns the serialized JSON bytes directly so callers can validate/splice in place.
pub(super) fn read_window_in_tx(
    conn: &Connection,
    req: &WindowRequest,
    boundary: Option<&str>,
    split: bool,
    blobs_dir: Option<&Path>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<u8>, ReadError> {
    if cancelled() {
        return Err(ReadError::Cancelled);
    }
    let where_clause = if boundary.is_some() { format!("session_id=?{BEFORE_REVERT}") } else { "session_id=?".into() };
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };

    // 1. Anchor lookup when target names a messageID.
    let sequence = if let Some(anchor_id) = req.target.message_id() {
        let sql = format!("SELECT seq FROM session_message WHERE {where_clause} AND id=?");
        let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("window_anchor_prepare"))?;
        let found: Result<i64, _> = if let Some(b) = boundary {
            stmt.query_row(rusqlite::params![&req.session_id, b, anchor_id], |r| r.get(0))
        } else {
            stmt.query_row(rusqlite::params![&req.session_id, anchor_id], |r| r.get(0))
        };
        match found {
            Ok(seq) if (0..=MAX_SAFE_INTEGER).contains(&seq) => Some(seq),
            Ok(_) => return Err(ReadError::Fallback("window_anchor_seq_bounds")),
            Err(rusqlite::Error::QueryReturnedNoRows) => return serialize_blocked("anchor_missing"),
            Err(_) => return Err(map_sql("window_anchor_query")),
        }
    } else {
        None
    };

    // 2. Select candidate rows for the target.
    let single_pass = !req.reference_files;
    let mut scan_bytes: i64 = 0;
    let mut run_side = |clause: &str, seq_arg: Option<i64>, asc: bool, limit: i64| {
        select_side(
            conn,
            &where_clause,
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
        )
    };
    let mut rows = match &req.target {
        NavigationTarget::Around { .. } => {
            let ScanStatus::Ok(mut prev) = run_side("AND seq < ?", sequence, false, 80)? else {
                return serialize_blocked("unsupported_storage");
            };
            prev.reverse();
            let ScanStatus::Ok(next) = run_side("AND seq >= ?", sequence, true, 120)? else {
                return serialize_blocked("unsupported_storage");
            };
            prev.extend(next);
            prev
        }
        NavigationTarget::Latest => {
            let ScanStatus::Ok(mut v) = run_side("", None, false, PAGE_SIZE)? else {
                return serialize_blocked("unsupported_storage");
            };
            v.reverse();
            v
        }
        NavigationTarget::Oldest => {
            let ScanStatus::Ok(v) = run_side("", None, true, PAGE_SIZE)? else {
                return serialize_blocked("unsupported_storage");
            };
            v
        }
        NavigationTarget::Before { .. } => {
            let ScanStatus::Ok(mut prev) = run_side("AND seq < ?", sequence, false, 184)? else {
                return serialize_blocked("unsupported_storage");
            };
            prev.reverse();
            let ScanStatus::Ok(next) = run_side("AND seq >= ?", sequence, true, 16)? else {
                return serialize_blocked("unsupported_storage");
            };
            prev.extend(next);
            prev
        }
        NavigationTarget::After { .. } => {
            let ScanStatus::Ok(mut prev) = run_side("AND seq <= ?", sequence, false, 16)? else {
                return serialize_blocked("unsupported_storage");
            };
            prev.reverse();
            let ScanStatus::Ok(next) = run_side("AND seq > ?", sequence, true, 184)? else {
                return serialize_blocked("unsupported_storage");
            };
            prev.extend(next);
            prev
        }
    };

    if req.reference_files {
        rows = match trim_reference_budget(rows, &req.target, sequence) {
            Ok(kept) => kept,
            Err(reason) => return serialize_blocked(reason),
        };
    }

    // 3. Ordinary stored-size check (excludes user rows when reference_files is enabled).
    let mut ordinary_bytes: i64 = 0;
    for row in &rows {
        if req.reference_files && row.kind == "user" {
            continue;
        }
        if row.bytes > MESSAGE_LIMIT {
            return serialize_blocked("unsupported_storage");
        }
        match ordinary_bytes.checked_add(row.bytes) {
            Some(total) if total <= WINDOW_BYTES as i64 => ordinary_bytes = total,
            _ => return serialize_blocked("unsupported_storage"),
        }
    }

    // 4. Prepare per-row PK body statement (and split parts statement when needed) so at most
    // one message's DOM is live at a time while projecting directly into one bounded output buffer.
    let raw_sql = format!(
        "SELECT CASE WHEN octet_length(data) <= {MESSAGE_LIMIT} THEN data END \
         FROM session_message WHERE +session_id=? AND id=?"
    );
    let mut raw_stmt = conn.prepare(&raw_sql).map_err(|_| map_sql("window_raw_prepare"))?;
    let mut parts_stmt = if split {
        Some(
            conn.prepare(&format!(
                "SELECT session_id, ordinal, type, call_id, data \
                 FROM session_part WHERE message_id=? ORDER BY ordinal LIMIT {}",
                MAX_PARTS + 1
            ))
            .map_err(|_| map_sql("window_parts_prepare"))?,
        )
    } else {
        None
    };

    // 5. Project each row in order directly into the bounded output buffer.
    let mut blob_storage: Option<BlobStorage> = None;
    let mut out = Vec::new();
    out.extend_from_slice(br#"{"status":"window","messages":["#);
    let mut window_bytes: usize = 0;
    let mut window_floats: usize = 0;
    let include_wire_meta = req.reference_files;

    for (idx, row) in rows.iter().enumerate() {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let row_bytes = usize::try_from(row.bytes).unwrap_or(usize::MAX);
        let dom_budget =
            MAX_MSG_DOM_BYTES.min(WINDOW_DOM_PEAK_CAP.saturating_sub(out.capacity()).saturating_sub(row_bytes));
        if dom_budget < 4096 {
            return Err(ReadError::Fallback("window_dom_budget_exceeded"));
        }
        if idx > 0 {
            push_bytes_bounded(&mut out, b",", MAX_PLAIN_WIRE_BYTES).map_err(ReadError::Fallback)?;
        }
        let msg_start = out.len();

        if req.reference_files && row.kind == "user" {
            let (mut data_map, msg_floats, dom_used) = match project_stored_user_files(
                conn,
                blobs_dir,
                &mut blob_storage,
                &req.session_id,
                &row.id,
                MESSAGE_LIMIT,
                dom_budget,
                cancelled,
            ) {
                UserFilesProjection::Ok { data, float_count, dom_used } => (data, float_count, dom_used),
                UserFilesProjection::UnsupportedStorage => return serialize_blocked("unsupported_storage"),
                UserFilesProjection::Cancelled => return Err(ReadError::Cancelled),
                UserFilesProjection::Fallback(c) => return Err(ReadError::Fallback(c)),
            };
            data_map.insert("id".into(), Value::String(row.id.clone()));
            data_map.insert("type".into(), Value::String(row.kind.clone()));
            if !valid_window_message_fields(&data_map) {
                return Err(ReadError::Fallback("window_message_schema"));
            }
            let message = Value::Object(data_map);
            let msg_bytes = json_byte_len(&message).map_err(ReadError::Fallback)?;
            match check_limit(msg_bytes, MESSAGE_BYTES, msg_floats) {
                LimitCheck::Within => {}
                LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
                LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_msg_limit_ambiguous")),
            }
            window_bytes = window_bytes.saturating_add(msg_bytes);
            window_floats = window_floats.saturating_add(msg_floats);
            match check_limit(window_bytes, WINDOW_BYTES, window_floats) {
                LimitCheck::Within => {}
                LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
                LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_limit_ambiguous")),
            }
            let next_cap = target_capacity(out.capacity(), out.len(), msg_bytes, MAX_PLAIN_WIRE_BYTES);
            if next_cap.saturating_add(dom_used) > WINDOW_DOM_PEAK_CAP {
                return Err(ReadError::Fallback("window_memory_budget"));
            }
            reserve_tight(&mut out, msg_bytes, MAX_PLAIN_WIRE_BYTES);
            write_json_bounded(&mut out, &message, MAX_PLAIN_WIRE_BYTES).map_err(ReadError::Fallback)?;
            drop(message);
            continue;
        }

        if row.bytes < 0 || row.bytes > MESSAGE_LIMIT {
            return serialize_blocked("unsupported_storage");
        }
        let stored_bytes = row.bytes as usize;

        let (mut parsed, dom_used) = match reconstruct_row_json(
            conn,
            &req.session_id,
            row,
            split,
            &mut raw_stmt,
            &mut parts_stmt,
            dom_budget,
            cancelled,
        ) {
            ReconstructOutcome::Ok { value, dom_used } => (value, dom_used),
            ReconstructOutcome::Conflict => return serialize_blocked("conflict"),
            ReconstructOutcome::Cancelled => return Err(ReadError::Cancelled),
            ReconstructOutcome::Fallback(c) => return Err(ReadError::Fallback(c)),
        };
        let msg_floats = check_and_normalize_json(&mut parsed).map_err(ReadError::Fallback)?;
        let Some(obj) = parsed.as_object_mut() else {
            return Err(ReadError::Fallback("window_non_object_message"));
        };
        obj.remove("priorGapUsage");
        obj.remove("priorGapAfter");
        let stripped = row.kind == "assistant" && strip_hidden_assistant_parts_unfiltered(obj);
        if include_wire_meta {
            obj.insert("id".into(), Value::String(row.id.clone()));
            obj.insert("type".into(), Value::String(row.kind.clone()));
        }

        let measured_bytes = if stripped { 0 } else { stored_bytes };
        let plan = prepare_media_projection(
            conn,
            blobs_dir,
            &mut blob_storage,
            &parsed,
            measured_bytes,
            MESSAGE_BYTES,
            msg_floats,
            cancelled,
        );
        let (proj_bytes, media_refs) = match plan {
            MediaPlan::Plain { bytes } => (bytes, None),
            MediaPlan::InlineRefs { bytes, files_mode, sources } => (bytes, Some((files_mode, sources))),
            MediaPlan::Limit | MediaPlan::Unsupported => return serialize_blocked("unsupported_storage"),
            MediaPlan::Cancelled => return Err(ReadError::Cancelled),
            MediaPlan::Fallback(c) => return Err(ReadError::Fallback(c)),
        };

        let Some(obj) = parsed.as_object_mut() else {
            return Err(ReadError::Fallback("window_non_object_message"));
        };
        if !include_wire_meta {
            obj.insert("id".into(), Value::String(row.id.clone()));
            obj.insert("type".into(), Value::String(row.kind.clone()));
        }
        if !valid_window_message_fields(obj) {
            return Err(ReadError::Fallback("window_message_schema"));
        }

        // Check projected size limits before allocating/streaming blob bytes into `out`.
        let next_window_floats = window_floats.saturating_add(msg_floats);
        match check_limit(proj_bytes, MESSAGE_BYTES, msg_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
            LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_msg_limit_ambiguous")),
        }
        match check_limit(window_bytes.saturating_add(proj_bytes), WINDOW_BYTES, next_window_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
            LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_limit_ambiguous")),
        }

        let replaced = media_refs.is_some();
        let next_cap = target_capacity(out.capacity(), out.len(), proj_bytes.saturating_add(64), MAX_PLAIN_WIRE_BYTES);
        if next_cap.saturating_add(dom_used) > WINDOW_DOM_PEAK_CAP {
            return Err(ReadError::Fallback("window_memory_budget"));
        }
        reserve_tight(&mut out, proj_bytes.saturating_add(64), MAX_PLAIN_WIRE_BYTES);
        if let Some((files_mode, sources)) = media_refs {
            let storage = blob_storage.as_ref().expect("initialized by prepare_media_projection");
            match write_message_with_media(
                &mut out,
                &parsed,
                conn,
                storage,
                files_mode,
                &sources,
                MAX_PLAIN_WIRE_BYTES,
                cancelled,
            ) {
                Ok(()) => {}
                Err(MediaError::Cancelled) => return Err(ReadError::Cancelled),
                Err(MediaError::Fallback("window_wire_exceeds_limit")) if req.reference_files => {
                    return match check_limit(MAX_PLAIN_WIRE_BYTES, WINDOW_BYTES, next_window_floats) {
                        LimitCheck::Exceeded => serialize_blocked("unsupported_storage"),
                        _ => Err(ReadError::Fallback("window_wire_limit_ambiguous")),
                    };
                }
                Err(MediaError::Fallback(c)) => return Err(ReadError::Fallback(c)),
            }
        } else {
            if let Err(c) = write_json_bounded(&mut out, &parsed, MAX_PLAIN_WIRE_BYTES) {
                if c == "window_wire_exceeds_limit" && req.reference_files {
                    return match check_limit(MAX_PLAIN_WIRE_BYTES, WINDOW_BYTES, next_window_floats) {
                        LimitCheck::Exceeded => serialize_blocked("unsupported_storage"),
                        _ => Err(ReadError::Fallback("window_wire_limit_ambiguous")),
                    };
                }
                return Err(ReadError::Fallback(c));
            }
        }
        drop(parsed);

        let written_len = out.len() - msg_start;
        let msg_bytes = if include_wire_meta && replaced { proj_bytes.max(written_len) } else { proj_bytes };
        match check_limit(msg_bytes, MESSAGE_BYTES, msg_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
            LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_msg_limit_ambiguous")),
        }
        window_bytes = window_bytes.saturating_add(msg_bytes);
        window_floats = next_window_floats;
        match check_limit(window_bytes, WINDOW_BYTES, window_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
            LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_limit_ambiguous")),
        }
    }

    // 6. Check older / newer existence.
    let has_neighbor = |op: &str, seq: i64| -> Result<bool, ReadError> {
        let sql = format!("SELECT 1 FROM session_message WHERE {where_clause} AND seq {op} ? LIMIT 1");
        let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("window_edge_prepare"))?;
        let res: Result<i64, _> = if let Some(b) = boundary {
            stmt.query_row(rusqlite::params![&req.session_id, b, seq], |r| r.get(0))
        } else {
            stmt.query_row(rusqlite::params![&req.session_id, seq], |r| r.get(0))
        };
        match res {
            Ok(_) => Ok(true),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(_) => Err(map_sql("window_edge_query")),
        }
    };
    let older = match rows.first() {
        Some(first) if has_neighbor("<", first.seq)? => Some(NavigationTarget::Before { message_id: first.id.clone() }),
        _ => None,
    };
    let newer = match rows.last() {
        Some(last) if has_neighbor(">", last.seq)? => Some(NavigationTarget::After { message_id: last.id.clone() }),
        _ => None,
    };
    let latest = newer.is_none();

    let mut footer = Vec::with_capacity(256);
    footer.extend_from_slice(br#"],"older":"#);
    serde_json::to_writer(&mut footer, &older).map_err(|_| ReadError::Fallback("serialize_error"))?;
    footer.extend_from_slice(br#","newer":"#);
    serde_json::to_writer(&mut footer, &newer).map_err(|_| ReadError::Fallback("serialize_error"))?;
    footer.extend_from_slice(br#","resume":"#);
    serde_json::to_writer(&mut footer, &req.target).map_err(|_| ReadError::Fallback("serialize_error"))?;
    footer.extend_from_slice(if latest { br#","latest":true"# } else { br#","latest":false"# });
    if req.reference_files {
        footer.extend_from_slice(br#","userFiles":""#);
        footer.extend_from_slice(USER_FILES_REFERENCE.as_bytes());
        footer.push(b'"');
    }
    footer.push(b'}');

    let final_len = out.len().saturating_add(footer.len());
    let wire_len = final_len.saturating_add(RPC_OUTPUT_WRAPPER_BYTES);
    if req.reference_files {
        match check_limit(wire_len, WINDOW_BYTES, window_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
            LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_wire_limit_ambiguous")),
        }
    } else if wire_len > MAX_PLAIN_WIRE_BYTES {
        return Err(ReadError::Fallback("window_wire_exceeds_limit"));
    }

    reserve_tight(&mut out, footer.len(), MAX_PLAIN_WIRE_BYTES);
    out.extend_from_slice(&footer);
    out.shrink_to_fit();
    Ok(out)
}
