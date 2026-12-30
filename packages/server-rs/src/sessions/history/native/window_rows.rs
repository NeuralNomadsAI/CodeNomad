//! Window row selection by position, `reference-v1` raw-budget trimming, bounded single-message
//! JSON deserialization, and split-storage reconstruction mirroring `navigation-store/scan.ts`
//! and `message-storage.ts`.
use super::{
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
    // `JSON.parse`, which wrote these rows, accepts unpaired surrogates.
    let cleaned = super::js::without_lone_surrogates(raw);
    let raw = cleaned.as_deref().unwrap_or(raw);
    let mut de = serde_json::Deserializer::from_str(raw);
    match (BoundedValueSeed { remaining: remaining_budget }).deserialize(&mut de) {
        Ok(v) => de.end().map(|()| v).map_err(|_| BoundedJsonError::Syntax),
        Err(e) if e.to_string().contains(DOM_BUDGET_ERR) => Err(BoundedJsonError::BudgetExceeded),
        Err(_) => Err(BoundedJsonError::Syntax),
    }
}

const MESSAGE_BYTES: usize = MESSAGE_LIMIT as usize;

#[derive(Clone)]
pub(super) struct SelectedRow {
    pub(super) id: String,
    pub(super) kind: String,
    pub(super) seq: i64,
    pub(super) bytes: i64,
}

pub(super) fn bytes_expr(split: bool) -> String {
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
        // An oversized row is returned as a stand-in, so it takes nothing from the window.
        if single_pass && row_bytes <= MESSAGE_LIMIT {
            match scan_bytes.checked_add(row_bytes) {
                Some(total) if total <= WINDOW_BYTES as i64 => *scan_bytes = total,
                _ => return Ok(ScanStatus::BlockedUnsupported),
            }
        }
        out.push(SelectedRow { id, kind, seq, bytes: row_bytes });
    }
    Ok(ScanStatus::Ok(out))
}

/// `cost` is what a row takes from `USER_WINDOW_INPUT`.
pub(super) fn trim_reference_budget(
    mut rows: Vec<SelectedRow>,
    target: &NavigationTarget,
    sequence: Option<i64>,
    cost: &dyn Fn(&SelectedRow) -> i64,
) -> Result<Vec<SelectedRow>, &'static str> {
    let mut budget = USER_WINDOW_INPUT;
    let mut take = |iter: &mut dyn Iterator<Item = &SelectedRow>| -> usize {
        let mut count = 0;
        for row in iter {
            let bytes = cost(row);
            if bytes > budget {
                break;
            }
            budget -= bytes;
            count += 1;
        }
        count
    };
    let cut = sequence.and_then(|seq| rows.iter().position(|r| r.seq == seq));
    let (lo, hi) = match target {
        NavigationTarget::Latest => (rows.len() - take(&mut rows.iter().rev()), rows.len()),
        NavigationTarget::Oldest => (0, take(&mut rows.iter())),
        NavigationTarget::Before { .. } => {
            let Some(cut) = cut else { return Err("conflict") };
            let anchor = take(&mut std::iter::once(&rows[cut]));
            if anchor == 0 {
                return Err("unsupported_storage");
            }
            let earlier = take(&mut rows[..cut].iter().rev());
            if cut > 0 && earlier == 0 {
                return Err("unsupported_storage");
            }
            let later = take(&mut rows[cut + 1..].iter());
            (cut - earlier, cut + 1 + later)
        }
        NavigationTarget::After { .. } => {
            let Some(cut) = cut else { return Err("conflict") };
            let anchor = take(&mut std::iter::once(&rows[cut]));
            if anchor == 0 {
                return Err("unsupported_storage");
            }
            let later = take(&mut rows[cut + 1..].iter());
            if cut + 1 < rows.len() && later == 0 {
                return Err("unsupported_storage");
            }
            let earlier = take(&mut rows[..cut].iter().rev());
            (cut - earlier, cut + 1 + later)
        }
        NavigationTarget::Around { .. } => {
            let Some(cut) = cut else { return Err("conflict") };
            let later = take(&mut rows[cut..].iter());
            if later == 0 {
                return Err("unsupported_storage");
            }
            let earlier = take(&mut rows[..cut].iter().rev());
            (cut - earlier, cut + later)
        }
    };
    if lo == hi && !rows.is_empty() {
        return Err("unsupported_storage");
    }
    rows.truncate(hi);
    if lo > 0 {
        rows.drain(..lo);
    }
    Ok(rows)
}

pub(super) fn sqlite_json_valid(conn: &Connection, raw: &str) -> Result<bool, rusqlite::Error> {
    let valid: i64 = conn.query_row("SELECT json_valid(?)", rusqlite::params![raw], |r| r.get(0))?;
    Ok(valid != 0)
}

pub(super) enum ReconstructOutcome {
    Ok { value: Value, dom_used: usize },
    Conflict,
    Cancelled,
    Fallback(&'static str),
}

/// The statement [`each_part`] walks.
pub(super) fn parts_sql() -> String {
    format!(
        "SELECT session_id, ordinal, type, call_id, data FROM session_part WHERE message_id=? ORDER BY ordinal LIMIT {}",
        MAX_PARTS + 1
    )
}

/// Gives `visit` the type, call ID and JSON text of the message's `session_part` rows in ordinal
/// order, stopping with `Conflict` wherever `message-storage.ts` rejects the rows themselves.
pub(super) fn each_part(
    stmt: &mut rusqlite::Statement<'_>,
    session_id: &str,
    message_kind: &str,
    message_id: &str,
    cancelled: &dyn Fn() -> bool,
    visit: &mut dyn FnMut(&str, Option<&str>, &str) -> Result<(), ReconstructOutcome>,
) -> Result<(), ReconstructOutcome> {
    let failed = |cause: &'static str| {
        if cancelled() { ReconstructOutcome::Cancelled } else { ReconstructOutcome::Fallback(cause) }
    };
    let mut rows = stmt.query(rusqlite::params![message_id]).map_err(|_| failed("window_parts_query"))?;
    let mut count: i64 = 0;
    while let Some(pr) = rows.next().map_err(|_| failed("window_parts_step"))? {
        if cancelled() {
            return Err(ReconstructOutcome::Cancelled);
        }
        count += 1;
        if count > MAX_PARTS || message_kind != "assistant" {
            return Err(ReconstructOutcome::Conflict);
        }
        let p_sid = match pr.get_ref(0) {
            Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
                Ok(s) => s,
                Err(_) => return Err(ReconstructOutcome::Conflict),
            },
            _ => return Err(ReconstructOutcome::Conflict),
        };
        if p_sid != session_id {
            return Err(ReconstructOutcome::Conflict);
        }
        match pr.get_ref(1) {
            Ok(ValueRef::Integer(ord)) if (0..=MAX_SAFE_INTEGER).contains(&ord) => {}
            _ => return Err(ReconstructOutcome::Conflict),
        }
        let p_type = match pr.get_ref(2) {
            Ok(ValueRef::Text(b)) => match std::str::from_utf8(b) {
                Ok(s) => s,
                Err(_) => return Err(ReconstructOutcome::Conflict),
            },
            _ => return Err(ReconstructOutcome::Conflict),
        };
        let p_call_id: Option<&str> = match pr.get_ref(3) {
            Ok(ValueRef::Null) => None,
            Ok(ValueRef::Text(b)) => {
                Some(std::str::from_utf8(b).map_err(|_| ReconstructOutcome::Fallback("window_part_utf8"))?)
            }
            _ => return Err(ReconstructOutcome::Conflict),
        };
        let p_raw = match pr.get_ref(4) {
            Ok(ValueRef::Text(b)) => {
                std::str::from_utf8(b).map_err(|_| ReconstructOutcome::Fallback("window_part_utf8"))?
            }
            _ => return Err(ReconstructOutcome::Conflict),
        };
        visit(p_type, p_call_id, p_raw)?;
    }
    Ok(())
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
    let mut split_parts: Vec<Value> = Vec::new();
    let walked = each_part(p_stmt, session_id, &row.kind, &row.id, cancelled, &mut |p_type, p_call_id, p_raw| {
        let part = parse_with_sqlite_check(p_raw, &mut remaining, true, "window_part_json_parse")?;
        let Some(p_obj) = part.as_object() else {
            return Err(ReconstructOutcome::Conflict);
        };
        if p_obj.get("type").and_then(Value::as_str) != Some(p_type) {
            return Err(ReconstructOutcome::Conflict);
        }
        if p_type == "tool" {
            let Some(id_str) = p_obj.get("id").and_then(Value::as_str) else {
                return Err(ReconstructOutcome::Conflict);
            };
            if p_call_id != Some(id_str) {
                return Err(ReconstructOutcome::Conflict);
            }
        } else if p_call_id.is_some() {
            return Err(ReconstructOutcome::Conflict);
        }
        split_parts.push(part);
        Ok(())
    });
    if let Err(stopped) = walked {
        return stopped;
    }

    if split_parts.is_empty() {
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

#[cfg(test)]
mod tests {
    use super::{NavigationTarget, SelectedRow, USER_WINDOW_INPUT, trim_reference_budget};

    fn row(seq: i64, bytes: i64) -> SelectedRow {
        SelectedRow { id: format!("m{seq}"), kind: "user".into(), seq, bytes }
    }

    fn seqs(rows: Result<Vec<SelectedRow>, &'static str>) -> Result<Vec<i64>, &'static str> {
        rows.map(|items| items.into_iter().map(|r| r.seq).collect())
    }

    #[test]
    fn trim_reference_budget_keeps_priority_order_and_errors_in_place() {
        let half = 30 * 1024 * 1024;
        let cost = |r: &SelectedRow| r.bytes;
        let trio = || vec![row(1, half), row(2, half), row(3, half)];
        let msg = || String::from("m2");

        assert_eq!(seqs(trim_reference_budget(vec![], &NavigationTarget::Latest, None, &cost)), Ok(vec![]));
        assert_eq!(seqs(trim_reference_budget(vec![], &NavigationTarget::Oldest, None, &cost)), Ok(vec![]));
        assert_eq!(seqs(trim_reference_budget(trio(), &NavigationTarget::Latest, None, &cost)), Ok(vec![2, 3]));
        assert_eq!(seqs(trim_reference_budget(trio(), &NavigationTarget::Oldest, None, &cost)), Ok(vec![1, 2]));
        assert_eq!(
            seqs(trim_reference_budget(trio(), &NavigationTarget::Before { message_id: msg() }, Some(2), &cost)),
            Ok(vec![1, 2])
        );
        assert_eq!(
            seqs(trim_reference_budget(trio(), &NavigationTarget::After { message_id: msg() }, Some(2), &cost)),
            Ok(vec![2, 3])
        );
        assert_eq!(
            seqs(trim_reference_budget(trio(), &NavigationTarget::Around { message_id: msg() }, Some(2), &cost)),
            Ok(vec![2, 3])
        );
        assert_eq!(
            seqs(trim_reference_budget(trio(), &NavigationTarget::Before { message_id: msg() }, Some(99), &cost)),
            Err("conflict")
        );
        assert_eq!(
            seqs(trim_reference_budget(trio(), &NavigationTarget::After { message_id: msg() }, Some(99), &cost)),
            Err("conflict")
        );
        assert_eq!(
            seqs(trim_reference_budget(trio(), &NavigationTarget::Around { message_id: msg() }, Some(99), &cost)),
            Err("conflict")
        );
        let too_big = USER_WINDOW_INPUT + 1;
        assert_eq!(
            seqs(trim_reference_budget(vec![row(1, too_big)], &NavigationTarget::Latest, None, &cost)),
            Err("unsupported_storage")
        );
        assert_eq!(
            seqs(trim_reference_budget(vec![row(1, too_big)], &NavigationTarget::Oldest, None, &cost)),
            Err("unsupported_storage")
        );
        assert_eq!(
            seqs(trim_reference_budget(
                vec![row(1, USER_WINDOW_INPUT), row(2, 1)],
                &NavigationTarget::Before { message_id: msg() },
                Some(2),
                &cost
            )),
            Err("unsupported_storage")
        );
        assert_eq!(
            seqs(trim_reference_budget(
                vec![row(2, 1), row(3, USER_WINDOW_INPUT)],
                &NavigationTarget::After { message_id: msg() },
                Some(2),
                &cost
            )),
            Err("unsupported_storage")
        );
        assert_eq!(
            seqs(trim_reference_budget(
                vec![row(2, too_big)],
                &NavigationTarget::Around { message_id: msg() },
                Some(2),
                &cost
            )),
            Err("unsupported_storage")
        );
    }
}
