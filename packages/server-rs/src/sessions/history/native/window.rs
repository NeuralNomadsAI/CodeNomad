//! Native read-only SQLite unfiltered `window` reader mirroring
//! `packages/opencode-plugins/src/opencode/session-pruning/navigation-store.ts` (and its
//! `scan.ts` / `projection.ts` helpers) for both plain `window` and `windowUserFilesV1`.
use super::{
    layout::valid_message_type,
    media::{
        BlobStorage, LimitCheck, MediaProjection, check_and_normalize_json, check_limit, json_byte_len,
        project_stored_media,
    },
    project::ReadError,
    storage::{BEFORE_REVERT, MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    user_files::{USER_FILES_REFERENCE, UserFilesProjection, project_stored_user_files},
    window_rows::{
        ReconstructOutcome, ScanStatus, batch_fetch_raw_data, reconstruct_row_json, select_side,
        strip_hidden_assistant_parts_unfiltered, trim_reference_budget,
    },
};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};
use std::{collections::HashMap, path::Path};

pub(super) const PAGE_SIZE: i64 = 200;
pub(super) const WINDOW_BYTES: usize = 24 * 1024 * 1024;
const MESSAGE_BYTES: usize = MESSAGE_LIMIT as usize;
/// Byte length of the plugin RPC envelope wrapper `{"output":` + `}` used by
/// `navigation-store.ts` when checking `WINDOW_BYTES` for `referenceFiles`.
const RPC_OUTPUT_WRAPPER_BYTES: usize = 11;
/// Matches `rpc_limit` in `history/mod.rs` so plain windows never exceed the plugin HTTP ceiling.
const MAX_PLAIN_WIRE_BYTES: usize = 24 * 1024 * 1024 + 64 * 1024;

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
    #[serde(rename = "window")]
    Window {
        messages: Vec<Value>,
        older: Option<NavigationTarget>,
        newer: Option<NavigationTarget>,
        resume: NavigationTarget,
        latest: bool,
        #[serde(rename = "userFiles", skip_serializing_if = "Option::is_none")]
        user_files: Option<&'static str>,
    },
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

    // 4. Prefetch raw `data` in one primary-key batch when not already loaded in single_pass.
    let mut prefetched = if !rows.is_empty() && (!single_pass || split) {
        let ids: Vec<&str> =
            rows.iter().filter(|r| !(req.reference_files && r.kind == "user")).map(|r| r.id.as_str()).collect();
        batch_fetch_raw_data(conn, &req.session_id, &ids, cancelled)?
    } else {
        HashMap::new()
    };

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

    // 5. Project each row in order.
    let mut blob_storage: Option<BlobStorage> = None;
    let mut messages = Vec::with_capacity(rows.len());
    let mut window_bytes: usize = 0;
    let mut window_floats: usize = 0;
    let include_wire_meta = req.reference_files;

    for row in &rows {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        if req.reference_files && row.kind == "user" {
            let (mut data_map, msg_floats) = match project_stored_user_files(
                conn,
                blobs_dir,
                &mut blob_storage,
                &req.session_id,
                &row.id,
                MESSAGE_LIMIT,
                cancelled,
            ) {
                UserFilesProjection::Ok { data, float_count } => (data, float_count),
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
            messages.push(message);
            continue;
        }

        if row.bytes < 0 || row.bytes > MESSAGE_LIMIT {
            return serialize_blocked("unsupported_storage");
        }
        let stored_bytes = row.bytes as usize;
        let raw_opt: Option<String> =
            if single_pass && !split { row.raw_data.clone() } else { prefetched.remove(&row.id).flatten() };

        let mut parsed = match reconstruct_row_json(
            conn,
            &req.session_id,
            row,
            split,
            raw_opt.as_deref(),
            &mut parts_stmt,
            cancelled,
        ) {
            ReconstructOutcome::Ok(v) => v,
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
        let (proj_bytes, replaced) = match project_stored_media(
            conn,
            blobs_dir,
            &mut blob_storage,
            &mut parsed,
            measured_bytes,
            MESSAGE_BYTES,
            msg_floats,
            cancelled,
        ) {
            MediaProjection::Ok { bytes, replaced } => (bytes, replaced),
            MediaProjection::Limit | MediaProjection::Unsupported => return serialize_blocked("unsupported_storage"),
            MediaProjection::Cancelled => return Err(ReadError::Cancelled),
            MediaProjection::Fallback(c) => return Err(ReadError::Fallback(c)),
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

        let msg_bytes = if include_wire_meta && replaced {
            proj_bytes.max(json_byte_len(&parsed).map_err(ReadError::Fallback)?)
        } else {
            proj_bytes
        };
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
        messages.push(parsed);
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

    let payload = WindowPayload::Window {
        messages,
        older,
        newer,
        resume: req.target.clone(),
        latest,
        user_files: req.reference_files.then_some(USER_FILES_REFERENCE),
    };
    let bytes = serde_json::to_vec(&payload).map_err(|_| ReadError::Fallback("serialize_error"))?;

    if req.reference_files {
        let wire_len = bytes.len().saturating_add(RPC_OUTPUT_WRAPPER_BYTES);
        match check_limit(wire_len, WINDOW_BYTES, window_floats) {
            LimitCheck::Within => {}
            LimitCheck::Exceeded => return serialize_blocked("unsupported_storage"),
            LimitCheck::Ambiguous => return Err(ReadError::Fallback("window_wire_limit_ambiguous")),
        }
    } else if bytes.len().saturating_add(RPC_OUTPUT_WRAPPER_BYTES) > MAX_PLAIN_WIRE_BYTES {
        return Err(ReadError::Fallback("window_wire_exceeds_limit"));
    }

    Ok(bytes)
}
