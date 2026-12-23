//! Unfiltered window row selection, `reference-v1` raw-budget trimming, bounded single-message
//! JSON deserialization, and split-storage reconstruction mirroring `navigation-store/scan.ts`
//! and `message-storage.ts`.
use super::{
    parse_fields::is_outline_space,
    project::ReadError,
    storage::{MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT, USER_WINDOW_INPUT},
    window::{NavigationTarget, WINDOW_BYTES},
};
use rusqlite::{Connection, types::ValueRef};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use std::fmt;

/// Upper bound on estimated `serde_json::Value` heap footprint for a single message so
/// number-heavy JSON (which expands ~15-20x into `Value` nodes) falls back instead of spiking RAM.
pub(super) const MAX_MSG_DOM_BYTES: usize = 18 * 1024 * 1024;
const VALUE_NODE_BYTES: usize = 40;
const MAP_ENTRY_OVERHEAD: usize = 64;
const DOM_BUDGET_ERR: &str = "__dom_budget_exceeded__";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BoundedJsonError {
    BudgetExceeded,
    Syntax,
}

struct BoundedValueSeed<'a> {
    remaining: &'a mut usize,
}

impl BoundedValueSeed<'_> {
    fn charge<E: de::Error>(&mut self, bytes: usize) -> Result<(), E> {
        if *self.remaining < bytes {
            return Err(E::custom(DOM_BUDGET_ERR));
        }
        *self.remaining -= bytes;
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for BoundedValueSeed<'_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for BoundedValueSeed<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("any valid JSON value")
    }
    fn visit_bool<E: de::Error>(mut self, v: bool) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES)?;
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(mut self, v: i64) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES)?;
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E: de::Error>(mut self, v: u64) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES)?;
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E: de::Error>(mut self, v: f64) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES)?;
        Number::from_f64(v).map(Value::Number).ok_or_else(|| E::custom("non_finite_float"))
    }
    fn visit_str<E: de::Error>(mut self, v: &str) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES.saturating_add(v.len()))?;
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E: de::Error>(mut self, v: String) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES.saturating_add(v.len()))?;
        Ok(Value::String(v))
    }
    fn visit_none<E: de::Error>(mut self) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES)?;
        Ok(Value::Null)
    }
    fn visit_unit<E: de::Error>(mut self) -> Result<Self::Value, E> {
        self.charge(VALUE_NODE_BYTES)?;
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Self::Value, A::Error> {
        self.charge(VALUE_NODE_BYTES)?;
        let mut items = Vec::new();
        while let Some(el) = seq.next_element_seed(BoundedValueSeed { remaining: self.remaining })? {
            items.push(el);
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Self::Value, A::Error> {
        self.charge(VALUE_NODE_BYTES)?;
        let mut out = Map::new();
        while let Some(k) = map.next_key::<String>()? {
            self.charge(MAP_ENTRY_OVERHEAD.saturating_add(k.len()))?;
            let v = map.next_value_seed(BoundedValueSeed { remaining: self.remaining })?;
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

pub(super) fn parse_bounded_value(raw: &str, remaining_budget: &mut usize) -> Result<Value, BoundedJsonError> {
    let mut de = serde_json::Deserializer::from_str(raw);
    match (BoundedValueSeed { remaining: remaining_budget }).deserialize(&mut de) {
        Ok(v) => de.end().map(|()| v).map_err(|_| BoundedJsonError::Syntax),
        Err(e) if e.to_string().contains(DOM_BUDGET_ERR) => Err(BoundedJsonError::BudgetExceeded),
        Err(_) => Err(BoundedJsonError::Syntax),
    }
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

#[derive(Default)]
struct MarkerRuns {
    t: usize,
    r: usize,
    x: usize,
    previous: u8,
}

impl MarkerRuns {
    fn advance(&mut self, kind: u8) -> usize {
        let starts = kind == b'X' || kind != self.previous;
        self.previous = kind;
        let count = match kind {
            b'T' => {
                if starts {
                    self.t += 1;
                }
                self.t
            }
            b'R' => {
                if starts {
                    self.r += 1;
                }
                self.r
            }
            _ => {
                if starts {
                    self.x += 1;
                }
                self.x
            }
        };
        count - 1
    }
}

/// Mirrors `stripHiddenAssistantParts(data, undefined)` in `navigation-store/filter.ts`:
/// strips server-owned projection keys on every assistant message, and on completed assistant
/// messages strips `synthetic`/`ignored` text parts while annotating kept parts after the first
/// omission with `partIndex` and run/tool ordinals. Returns `true` when `content` was rewritten.
pub(super) fn strip_hidden_assistant_parts_unfiltered(obj: &mut Map<String, Value>) -> bool {
    obj.remove("hiddenTechnicalAfter");
    obj.remove("separatedAnswer");
    obj.remove("priorTurnComplete");
    obj.remove("continuationPartIndex");

    let completed =
        obj.get("time").and_then(Value::as_object).and_then(|t| t.get("completed")).is_some_and(|v| !v.is_null());
    if !completed {
        return false;
    }
    let has_hidden = obj.get("content").and_then(Value::as_array).is_some_and(|parts| {
        parts.iter().any(|item| {
            item.as_object().is_some_and(|p| {
                p.get("type").and_then(Value::as_str) == Some("text")
                    && (js_truthy(p.get("synthetic")) || js_truthy(p.get("ignored")))
            })
        })
    });
    if !has_hidden {
        return false;
    }
    let Some(Value::Array(parts)) = obj.remove("content") else {
        return false;
    };
    let mut runs = MarkerRuns::default();
    let mut stripped = false;
    let mut kept = Vec::with_capacity(parts.len());
    for (i, item) in parts.into_iter().enumerate() {
        let Value::Object(mut part) = item else {
            kept.push(item);
            continue;
        };
        match part.get("type").and_then(Value::as_str) {
            Some("text") => {
                if js_truthy(part.get("synthetic")) || js_truthy(part.get("ignored")) {
                    stripped = true;
                    continue;
                }
                let visible =
                    part.get("text").and_then(Value::as_str).is_some_and(|s| s.chars().any(|c| !is_outline_space(c)));
                let ord = visible.then(|| runs.advance(b'T'));
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                    if let Some(o) = ord {
                        part.insert("textRunOrdinal".into(), Value::from(o));
                    }
                }
                kept.push(Value::Object(part));
            }
            Some("reasoning") => {
                let visible =
                    part.get("text").and_then(Value::as_str).is_some_and(|s| s.chars().any(|c| !is_outline_space(c)));
                let ord = visible.then(|| runs.advance(b'R'));
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                    if let Some(o) = ord {
                        part.insert("reasoningRunOrdinal".into(), Value::from(o));
                    }
                }
                kept.push(Value::Object(part));
            }
            Some("tool") => {
                let ord = runs.advance(b'X');
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                    part.insert("toolOrdinal".into(), Value::from(ord));
                }
                kept.push(Value::Object(part));
            }
            _ => {
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                }
                kept.push(Value::Object(part));
            }
        }
    }
    obj.insert("content".into(), Value::Array(kept));
    stripped
}

const MESSAGE_BYTES: usize = MESSAGE_LIMIT as usize;

#[derive(Clone)]
pub(super) struct SelectedRow {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) seq: i64,
    pub(super) bytes: i64,
}

fn bytes_expr(split: bool) -> String {
    if !split {
        "length(CAST(data AS BLOB))".into()
    } else {
        format!(
            "CASE WHEN EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=raw.id) \
               THEN octet_length(raw.data) + (SELECT coalesce(sum(b),0)+count(*) FROM \
                 (SELECT octet_length(data) AS b FROM session_part p WHERE p.message_id=raw.id ORDER BY ordinal LIMIT {})) \
               ELSE octet_length(raw.data) END",
            MAX_PARTS + 1
        )
    }
}

pub(super) enum ScanStatus {
    Ok(Vec<SelectedRow>),
    BlockedUnsupported,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn select_side(
    conn: &Connection,
    where_clause: &str,
    session_id: &str,
    boundary: Option<&str>,
    clause: &str,
    seq_arg: Option<i64>,
    ascending: bool,
    limit: i64,
    split: bool,
    single_pass: bool,
    scan_bytes: &mut i64,
    cancelled: &dyn Fn() -> bool,
) -> Result<ScanStatus, ReadError> {
    if cancelled() {
        return Err(ReadError::Cancelled);
    }
    let dir = if ascending { "ASC" } else { "DESC" };
    let bytes_sql = bytes_expr(split);
    let table_alias = if split { "session_message raw" } else { "session_message" };
    let prefix = if split { "raw." } else { "" };
    let select_cols = format!("{prefix}id, {prefix}type, {prefix}seq, {bytes_sql} AS bytes");
    let sql =
        format!("SELECT {select_cols} FROM {table_alias} WHERE {where_clause} {clause} ORDER BY seq {dir} LIMIT ?");
    let map_sql = |cause: &'static str| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let mut stmt = conn.prepare(&sql).map_err(|_| map_sql("window_select_prepare"))?;

    let mut params: Vec<rusqlite::types::Value> = Vec::with_capacity(4);
    params.push(session_id.to_owned().into());
    if let Some(b) = boundary {
        params.push(b.to_owned().into());
    }
    if let Some(s) = seq_arg {
        params.push(s.into());
    }
    params.push(limit.into());

    let mut rows = stmt.query(rusqlite::params_from_iter(params)).map_err(|_| map_sql("window_select_query"))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|_| map_sql("window_select_step"))? {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let id: String = row.get(0).map_err(|_| ReadError::Fallback("window_select_col"))?;
        let kind: String = row.get(1).map_err(|_| ReadError::Fallback("window_select_col"))?;
        let seq: i64 = row.get(2).map_err(|_| ReadError::Fallback("window_select_col"))?;
        if !(0..=MAX_SAFE_INTEGER).contains(&seq) {
            return Err(ReadError::Fallback("window_seq_bounds"));
        }
        let row_bytes = match row.get_ref(3).map_err(|_| ReadError::Fallback("window_select_col"))? {
            ValueRef::Integer(b) if b >= 0 => b,
            ValueRef::Null => 0,
            _ => return Err(ReadError::Fallback("window_bytes_col")),
        };
        if single_pass {
            if row_bytes > MESSAGE_LIMIT {
                return Ok(ScanStatus::BlockedUnsupported);
            }
            match scan_bytes.checked_add(row_bytes) {
                Some(total) if total <= WINDOW_BYTES as i64 => *scan_bytes = total,
                _ => return Ok(ScanStatus::BlockedUnsupported),
            }
        }
        out.push(SelectedRow { id, kind, seq, bytes: row_bytes });
    }
    Ok(ScanStatus::Ok(out))
}

pub(super) fn trim_reference_budget(
    rows: Vec<SelectedRow>,
    target: &NavigationTarget,
    sequence: Option<i64>,
) -> Result<Vec<SelectedRow>, &'static str> {
    let mut budget = USER_WINDOW_INPUT;
    let mut take = |iter: &mut dyn Iterator<Item = &SelectedRow>| -> Vec<SelectedRow> {
        let mut kept = Vec::new();
        for row in iter {
            if row.bytes > budget {
                break;
            }
            budget -= row.bytes;
            kept.push(row.clone());
        }
        kept
    };
    let cut = sequence.and_then(|seq| rows.iter().position(|r| r.seq == seq));
    let kept = match target {
        NavigationTarget::Latest => {
            let mut v = take(&mut rows.iter().rev());
            v.reverse();
            v
        }
        NavigationTarget::Oldest => take(&mut rows.iter()),
        NavigationTarget::Before { .. } => {
            let Some(cut) = cut else { return Err("conflict") };
            let anchor = take(&mut std::iter::once(&rows[cut]));
            if anchor.is_empty() {
                return Err("unsupported_storage");
            }
            let mut earlier = take(&mut rows[..cut].iter().rev());
            if cut > 0 && earlier.is_empty() {
                return Err("unsupported_storage");
            }
            earlier.reverse();
            let later = take(&mut rows[cut + 1..].iter());
            [earlier, anchor, later].concat()
        }
        NavigationTarget::After { .. } => {
            let Some(cut) = cut else { return Err("conflict") };
            let anchor = take(&mut std::iter::once(&rows[cut]));
            if anchor.is_empty() {
                return Err("unsupported_storage");
            }
            let later = take(&mut rows[cut + 1..].iter());
            if cut + 1 < rows.len() && later.is_empty() {
                return Err("unsupported_storage");
            }
            let mut earlier = take(&mut rows[..cut].iter().rev());
            earlier.reverse();
            [earlier, anchor, later].concat()
        }
        NavigationTarget::Around { .. } => {
            let Some(cut) = cut else { return Err("conflict") };
            let later = take(&mut rows[cut..].iter());
            if later.is_empty() {
                return Err("unsupported_storage");
            }
            let mut earlier = take(&mut rows[..cut].iter().rev());
            earlier.reverse();
            [earlier, later].concat()
        }
    };
    if kept.is_empty() && !rows.is_empty() {
        return Err("unsupported_storage");
    }
    Ok(kept)
}

fn sqlite_json_valid(conn: &Connection, raw: &str) -> Result<bool, rusqlite::Error> {
    let valid: i64 = conn.query_row("SELECT json_valid(?)", rusqlite::params![raw], |r| r.get(0))?;
    Ok(valid != 0)
}

pub(super) enum ReconstructOutcome {
    Ok { value: Value, dom_used: usize },
    Conflict,
    Cancelled,
    Fallback(&'static str),
}

/// Reconstructs one row's stored JSON object (borrowing SQLite's text buffer directly without an
/// extra raw `String` copy, and merging `session_part` rows in ordinal order before the inline
/// tail when split storage is active) within `dom_budget`, returning `Conflict` whenever
/// `message-storage.ts` yields `data = NULL`.
#[allow(clippy::too_many_arguments)]
pub(super) fn reconstruct_row_json(
    conn: &Connection,
    session_id: &str,
    row: &SelectedRow,
    split: bool,
    raw_stmt: &mut rusqlite::Statement<'_>,
    parts_stmt: &mut Option<rusqlite::Statement<'_>>,
    dom_budget: usize,
    cancelled: &dyn Fn() -> bool,
) -> ReconstructOutcome {
    if cancelled() {
        return ReconstructOutcome::Cancelled;
    }
    let mut remaining = dom_budget;
    let parse_with_sqlite_check =
        |raw: &str, rem: &mut usize, check_valid: bool, cause: &'static str| -> Result<Value, ReconstructOutcome> {
            match parse_bounded_value(raw, rem) {
                Ok(v) => Ok(v),
                Err(BoundedJsonError::BudgetExceeded) => {
                    Err(ReconstructOutcome::Fallback("window_dom_budget_exceeded"))
                }
                Err(BoundedJsonError::Syntax) => {
                    if !check_valid {
                        return Err(ReconstructOutcome::Fallback(cause));
                    }
                    Err(match sqlite_json_valid(conn, raw) {
                        Ok(false) => ReconstructOutcome::Conflict,
                        Ok(true) => ReconstructOutcome::Fallback(cause),
                        Err(_) => {
                            if cancelled() {
                                ReconstructOutcome::Cancelled
                            } else {
                                ReconstructOutcome::Fallback(cause)
                            }
                        }
                    })
                }
            }
        };

    let fetch_and_parse_raw = |raw_stmt: &mut rusqlite::Statement<'_>,
                               rem: &mut usize,
                               check_len_conflict: bool,
                               check_valid: bool|
     -> ReconstructOutcome {
        match raw_stmt.query_row(rusqlite::params![session_id, &row.id], |r| {
            let val_ref = r.get_ref(0)?;
            match val_ref {
                ValueRef::Null => Ok(ReconstructOutcome::Conflict),
                ValueRef::Text(b) => {
                    let Ok(raw) = std::str::from_utf8(b) else {
                        return Ok(ReconstructOutcome::Fallback("window_utf8"));
                    };
                    if check_len_conflict && raw.len() > MESSAGE_BYTES {
                        return Ok(ReconstructOutcome::Conflict);
                    }
                    Ok(match parse_with_sqlite_check(raw, rem, check_valid, "window_json_parse") {
                        Ok(v) => ReconstructOutcome::Ok { value: v, dom_used: dom_budget.saturating_sub(*rem) },
                        Err(out) => out,
                    })
                }
                _ => Ok(ReconstructOutcome::Fallback("window_non_text_data")),
            }
        }) {
            Ok(outcome) => outcome,
            Err(rusqlite::Error::QueryReturnedNoRows) => ReconstructOutcome::Conflict,
            Err(_) => {
                if cancelled() {
                    ReconstructOutcome::Cancelled
                } else {
                    ReconstructOutcome::Fallback("window_row_query")
                }
            }
        }
    };

    if !split {
        return fetch_and_parse_raw(raw_stmt, &mut remaining, false, false);
    }

    let Some(p_stmt) = parts_stmt.as_mut() else {
        return ReconstructOutcome::Fallback("window_parts_stmt_missing");
    };
    let mut p_rows = match p_stmt.query(rusqlite::params![&row.id]) {
        Ok(r) => r,
        Err(_) => {
            return if cancelled() {
                ReconstructOutcome::Cancelled
            } else {
                ReconstructOutcome::Fallback("window_parts_query")
            };
        }
    };

    let mut split_parts: Vec<Value> = Vec::new();
    let mut count: i64 = 0;
    while let Some(pr) = match p_rows.next() {
        Ok(r) => r,
        Err(_) => {
            return if cancelled() {
                ReconstructOutcome::Cancelled
            } else {
                ReconstructOutcome::Fallback("window_parts_step")
            };
        }
    } {
        if cancelled() {
            return ReconstructOutcome::Cancelled;
        }
        count += 1;
        if count > MAX_PARTS || row.kind != "assistant" {
            return ReconstructOutcome::Conflict;
        }
        let Ok(p_sid) = pr.get::<_, String>(0) else {
            return ReconstructOutcome::Conflict;
        };
        if p_sid != session_id {
            return ReconstructOutcome::Conflict;
        }
        match pr.get_ref(1) {
            Ok(ValueRef::Integer(ord)) if (0..=MAX_SAFE_INTEGER).contains(&ord) => {}
            _ => return ReconstructOutcome::Conflict,
        }
        let Ok(p_type) = pr.get::<_, String>(2) else {
            return ReconstructOutcome::Conflict;
        };
        let p_call_id = match pr.get_ref(3) {
            Ok(ValueRef::Null) => None,
            Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
                Ok(s) => Some(s.to_owned()),
                Err(_) => return ReconstructOutcome::Fallback("window_part_utf8"),
            },
            _ => return ReconstructOutcome::Conflict,
        };
        let p_raw = match pr.get_ref(4) {
            Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
                Ok(s) => s,
                Err(_) => return ReconstructOutcome::Fallback("window_part_utf8"),
            },
            _ => return ReconstructOutcome::Conflict,
        };
        let part_val = match parse_with_sqlite_check(p_raw, &mut remaining, true, "window_part_json_parse") {
            Ok(v) => v,
            Err(out) => return out,
        };
        let Some(p_obj) = part_val.as_object() else {
            return ReconstructOutcome::Conflict;
        };
        if p_obj.get("type").and_then(Value::as_str) != Some(p_type.as_str()) {
            return ReconstructOutcome::Conflict;
        }
        if p_type == "tool" {
            let Some(id_str) = p_obj.get("id").and_then(Value::as_str) else {
                return ReconstructOutcome::Conflict;
            };
            if p_call_id.as_deref() != Some(id_str) {
                return ReconstructOutcome::Conflict;
            }
        } else if p_call_id.is_some() {
            return ReconstructOutcome::Conflict;
        }
        split_parts.push(part_val);
    }
    drop(p_rows);

    if count == 0 {
        return fetch_and_parse_raw(raw_stmt, &mut remaining, true, false);
    }

    if row.bytes > MESSAGE_LIMIT {
        return ReconstructOutcome::Conflict;
    }
    let mut env_val = match fetch_and_parse_raw(raw_stmt, &mut remaining, false, true) {
        ReconstructOutcome::Ok { value, .. } => value,
        other => return other,
    };
    let Some(env_obj) = env_val.as_object_mut() else {
        return ReconstructOutcome::Conflict;
    };
    let Some(tail) = env_obj.get_mut("content").and_then(Value::as_array_mut) else {
        return ReconstructOutcome::Conflict;
    };
    if tail.iter().any(|item| !item.is_object()) {
        return ReconstructOutcome::Conflict;
    }
    split_parts.append(tail);
    *tail = split_parts;
    ReconstructOutcome::Ok { value: env_val, dom_used: dom_budget.saturating_sub(remaining) }
}
