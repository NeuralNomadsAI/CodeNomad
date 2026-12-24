//! One window row as the plugin returns it (`navigation-store/projection.ts`). It is measured
//! before it is written, so a filtered window can choose its rows without holding them.
use super::{
    layout::valid_message_type,
    media::{
        BlobSource, BlobStorage, LimitCheck, MediaError, MediaPlan, check_and_normalize_json, check_limit,
        json_byte_len, prepare_media_projection,
    },
    media_stream::{reserve_tight, target_capacity, write_json_bounded, write_message_with_media},
    project::ReadError,
    storage::MESSAGE_LIMIT,
    user_files::{USER_MESSAGE_INPUT, UserFilesProjection, project_stored_user_files},
    window::{MAX_PLAIN_WIRE_BYTES, WINDOW_BYTES, WINDOW_DOM_PEAK_CAP},
    window_filter::{WindowFilter, strip_hidden_assistant_parts},
    window_rows::{MAX_MSG_DOM_BYTES, ReconstructOutcome, SelectedRow, parts_sql, reconstruct_row_json},
};
use rusqlite::{Connection, Statement, types::ValueRef};
use serde_json::{Map, Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const MESSAGE_BYTES: usize = MESSAGE_LIMIT as usize;

/// Stored size above which a row is returned as a stand-in instead of read.
pub(super) fn stored_limit(kind: &str, reference_files: bool) -> i64 {
    // A user row read by reference leaves its files in place.
    if reference_files && kind == "user" { USER_MESSAGE_INPUT } else { MESSAGE_LIMIT }
}

/// Why a window stops before it is complete.
pub(super) enum Stop {
    /// A `blocked` reply the plugin would also give.
    Blocked(&'static str),
    Read(ReadError),
}

impl From<ReadError> for Stop {
    fn from(error: ReadError) -> Self {
        Self::Read(error)
    }
}

pub(super) fn fallback(cause: &'static str) -> Stop {
    Stop::Read(ReadError::Fallback(cause))
}

/// Whether `measured` fits `limit`; falls back when float formatting leaves it undecided.
pub(super) fn fits(measured: usize, limit: usize, floats: usize, cause: &'static str) -> Result<bool, Stop> {
    match check_limit(measured, limit, floats) {
        LimitCheck::Within => Ok(true),
        LimitCheck::Exceeded => Ok(false),
        LimitCheck::Ambiguous => Err(fallback(cause)),
    }
}

pub(super) fn within(measured: usize, limit: usize, floats: usize, cause: &'static str) -> Result<(), Stop> {
    if fits(measured, limit, floats, cause)? { Ok(()) } else { Err(Stop::Blocked("unsupported_storage")) }
}

pub(super) struct Projected {
    /// The message, its media refs not yet inlined.
    pub(super) message: Value,
    media: Option<(bool, HashMap<String, BlobSource>)>,
    /// Its size as the plugin counts it.
    pub(super) bytes: usize,
    /// Its size as JSON text; only measured for a filtered window.
    pub(super) text_bytes: usize,
    pub(super) floats: usize,
    /// Whether the stored message already names a field that usage adds.
    pub(super) usage_keys: bool,
    dom_used: usize,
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

pub(super) struct Projector<'a> {
    conn: &'a Connection,
    session_id: &'a str,
    blobs_dir: Option<&'a Path>,
    split: bool,
    reference_files: bool,
    filter: Option<WindowFilter>,
    /// Rows returned only as empty shells.
    boundary: &'a HashSet<i64>,
    raw_stmt: Statement<'a>,
    parts_stmt: Option<Statement<'a>>,
    blob_storage: Option<BlobStorage>,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Projector<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        conn: &'a Connection,
        session_id: &'a str,
        blobs_dir: Option<&'a Path>,
        split: bool,
        reference_files: bool,
        filter: Option<WindowFilter>,
        boundary: &'a HashSet<i64>,
        cancelled: &'a dyn Fn() -> bool,
    ) -> Result<Self, ReadError> {
        let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
        let raw_stmt = conn
            .prepare(&format!(
                "SELECT CASE WHEN octet_length(data) <= {MESSAGE_LIMIT} THEN data END \
                 FROM session_message WHERE +session_id=? AND id=?"
            ))
            .map_err(|_| map_sql("window_raw_prepare"))?;
        let parts_stmt =
            if split { Some(conn.prepare(&parts_sql()).map_err(|_| map_sql("window_parts_prepare"))?) } else { None };
        Ok(Self {
            conn,
            session_id,
            blobs_dir,
            split,
            reference_files,
            filter,
            boundary,
            raw_stmt,
            parts_stmt,
            blob_storage: None,
            cancelled,
        })
    }

    /// `id` and `type` are part of the measured message.
    fn wire_meta(&self) -> bool {
        self.reference_files || self.filter.is_some()
    }

    /// `held` is what the window already holds, which bounds this message's DOM.
    pub(super) fn project(&mut self, row: &SelectedRow, held: usize) -> Result<Projected, Stop> {
        let cancelled = self.cancelled;
        if cancelled() {
            return Err(ReadError::Cancelled.into());
        }
        if self.boundary.contains(&row.seq) {
            return self.stand_in(row, false);
        }
        if row.bytes > stored_limit(&row.kind, self.reference_files) {
            return self.stand_in(row, true);
        }
        let row_bytes = usize::try_from(row.bytes).unwrap_or(usize::MAX);
        let dom_budget = MAX_MSG_DOM_BYTES.min(WINDOW_DOM_PEAK_CAP.saturating_sub(held).saturating_sub(row_bytes));
        if dom_budget < 4096 {
            return Err(fallback("window_dom_budget_exceeded"));
        }
        if self.reference_files && row.kind == "user" {
            return self.user_files(row, dom_budget);
        }
        if row.bytes < 0 {
            return Err(Stop::Blocked("unsupported_storage"));
        }
        let (mut parsed, dom_used) = match reconstruct_row_json(
            self.conn,
            self.session_id,
            row,
            self.split,
            &mut self.raw_stmt,
            &mut self.parts_stmt,
            dom_budget,
            cancelled,
        ) {
            ReconstructOutcome::Ok { value, dom_used } => (value, dom_used),
            ReconstructOutcome::Conflict => return Err(Stop::Blocked("conflict")),
            ReconstructOutcome::Cancelled => return Err(ReadError::Cancelled.into()),
            ReconstructOutcome::Fallback(c) => return Err(fallback(c)),
        };
        let floats = check_and_normalize_json(&mut parsed).map_err(fallback)?;
        let Some(obj) = parsed.as_object_mut() else {
            return Err(fallback("window_non_object_message"));
        };
        obj.remove("priorGapUsage");
        obj.remove("priorGapAfter");
        let stripped = row.kind == "assistant" && strip_hidden_assistant_parts(obj, self.filter).map_err(fallback)?;
        let usage_keys = obj.contains_key("priorTurnUsage") || obj.contains_key("priorTurnComplete");
        let wire_meta = self.wire_meta();
        if wire_meta {
            obj.insert("id".into(), Value::String(row.id.clone()));
            obj.insert("type".into(), Value::String(row.kind.clone()));
        }

        let measured = if stripped { 0 } else { row.bytes as usize };
        let plan = prepare_media_projection(
            self.conn,
            self.blobs_dir,
            &mut self.blob_storage,
            &parsed,
            measured,
            MESSAGE_BYTES,
            floats,
            cancelled,
        );
        let (bytes, media) = match plan {
            MediaPlan::Plain { bytes } => (bytes, None),
            MediaPlan::InlineRefs { bytes, files_mode, sources } => (bytes, Some((files_mode, sources))),
            MediaPlan::Limit | MediaPlan::Unsupported => return Err(Stop::Blocked("unsupported_storage")),
            MediaPlan::Cancelled => return Err(ReadError::Cancelled.into()),
            MediaPlan::Fallback(c) => return Err(fallback(c)),
        };
        let text_bytes = if self.filter.is_some() {
            let serialized = json_byte_len(&parsed).map_err(fallback)?;
            // `bytes` counts inlined media on top of the larger size; a missing file shortens it.
            bytes.saturating_add(serialized).saturating_sub(measured.max(serialized))
        } else {
            0
        };

        let Some(obj) = parsed.as_object_mut() else {
            return Err(fallback("window_non_object_message"));
        };
        if !wire_meta {
            obj.insert("id".into(), Value::String(row.id.clone()));
            obj.insert("type".into(), Value::String(row.kind.clone()));
        }
        if !valid_window_message_fields(obj) {
            return Err(fallback("window_message_schema"));
        }
        within(bytes, MESSAGE_BYTES, floats, "window_msg_limit_ambiguous")?;
        Ok(Projected { message: parsed, media, bytes, text_bytes, floats, usage_keys, dom_used })
    }

    fn user_files(&mut self, row: &SelectedRow, dom_budget: usize) -> Result<Projected, Stop> {
        let (mut data, floats, dom_used) = match project_stored_user_files(
            self.conn,
            self.blobs_dir,
            &mut self.blob_storage,
            self.session_id,
            &row.id,
            MESSAGE_LIMIT,
            dom_budget,
            self.cancelled,
        ) {
            UserFilesProjection::Ok { data, float_count, dom_used } => (data, float_count, dom_used),
            // Its text alone is over the limit.
            UserFilesProjection::UnsupportedStorage if row.bytes > MESSAGE_LIMIT => return self.stand_in(row, true),
            UserFilesProjection::UnsupportedStorage => return Err(Stop::Blocked("unsupported_storage")),
            UserFilesProjection::Cancelled => return Err(ReadError::Cancelled.into()),
            UserFilesProjection::Fallback(c) => return Err(fallback(c)),
        };
        data.insert("id".into(), Value::String(row.id.clone()));
        data.insert("type".into(), Value::String(row.kind.clone()));
        if !valid_window_message_fields(&data) {
            return Err(fallback("window_message_schema"));
        }
        let message = Value::Object(data);
        let bytes = json_byte_len(&message).map_err(fallback)?;
        within(bytes, MESSAGE_BYTES, floats, "window_msg_limit_ambiguous")?;
        Ok(Projected { message, media: None, bytes, text_bytes: bytes, floats, usage_keys: false, dom_used })
    }

    /// A message with its place and times only, read without its content: the empty shell of a
    /// hidden row, or with `too_large` the notice shown for an oversized one.
    fn stand_in(&self, row: &SelectedRow, too_large: bool) -> Result<Projected, Stop> {
        let times = self.conn.query_row(
            "SELECT json_extract(data,'$.time.created'), json_extract(data,'$.time.completed') \
             FROM session_message WHERE session_id=? AND id=?",
            rusqlite::params![self.session_id, row.id],
            |r| {
                let number = |column| {
                    Ok::<_, rusqlite::Error>(match r.get_ref(column)? {
                        ValueRef::Integer(i) => Some(json!(i)),
                        ValueRef::Real(f) => Some(json!(f)),
                        _ => None,
                    })
                };
                Ok((number(0)?, number(1)?))
            },
        );
        let (created, completed) = match times {
            Ok(times) => times,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Err(Stop::Blocked("conflict")),
            Err(_) if (self.cancelled)() => return Err(ReadError::Cancelled.into()),
            Err(_) => return Err(fallback("window_shell_query")),
        };
        let mut message = json!({ "id": row.id, "type": "idle", "time": { "created": created.unwrap_or(json!(0)) } });
        if too_large {
            message["type"] = row.kind.clone().into();
            message["tooLarge"] = true.into();
            // The reader requires a user message's text.
            message["text"] = "".into();
            if let Some(completed) = completed {
                message["time"]["completed"] = completed;
            }
        }
        let floats = check_and_normalize_json(&mut message).map_err(fallback)?;
        if !message.as_object().is_some_and(valid_window_message_fields) {
            return Err(fallback("window_message_schema"));
        }
        let bytes = json_byte_len(&message).map_err(fallback)?;
        Ok(Projected { message, media: None, bytes, text_bytes: bytes, floats, usage_keys: false, dom_used: 0 })
    }

    /// Appends the message, inlining its media, and returns its size as the plugin counts it.
    pub(super) fn write(
        &mut self,
        out: &mut Vec<u8>,
        projected: Projected,
        window_floats: usize,
    ) -> Result<usize, Stop> {
        let Projected { message, media, bytes, floats, dom_used, .. } = projected;
        let room = bytes.saturating_add(64);
        let next_cap = target_capacity(out.capacity(), out.len(), room, MAX_PLAIN_WIRE_BYTES);
        if next_cap.saturating_add(dom_used) > WINDOW_DOM_PEAK_CAP {
            return Err(fallback("window_memory_budget"));
        }
        reserve_tight(out, room, MAX_PLAIN_WIRE_BYTES);
        let start = out.len();
        let replaced = media.is_some();
        let written = match media {
            Some((files_mode, sources)) => {
                let storage = self.blob_storage.as_ref().expect("initialized by prepare_media_projection");
                write_message_with_media(
                    out,
                    &message,
                    self.conn,
                    storage,
                    files_mode,
                    &sources,
                    MAX_PLAIN_WIRE_BYTES,
                    self.cancelled,
                )
            }
            None => write_json_bounded(out, &message, MAX_PLAIN_WIRE_BYTES).map_err(MediaError::Fallback),
        };
        match written {
            Ok(()) => {}
            Err(MediaError::Cancelled) => return Err(ReadError::Cancelled.into()),
            Err(MediaError::Fallback("window_wire_exceeds_limit")) if self.wire_meta() => {
                return Err(match check_limit(MAX_PLAIN_WIRE_BYTES, WINDOW_BYTES, window_floats) {
                    LimitCheck::Exceeded => Stop::Blocked("unsupported_storage"),
                    _ => fallback("window_wire_limit_ambiguous"),
                });
            }
            Err(MediaError::Fallback(c)) => return Err(fallback(c)),
        }
        let bytes = if self.wire_meta() && replaced { bytes.max(out.len() - start) } else { bytes };
        within(bytes, MESSAGE_BYTES, floats, "window_msg_limit_ambiguous")?;
        Ok(bytes)
    }
}
