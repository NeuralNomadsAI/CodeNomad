//! Usage of the hidden steps between two shown messages of a filtered window, mirroring
//! `navigation-store/usage.ts`. The SQL is the plugin's, so both read the same numbers.
use super::{
    media::check_and_normalize_json,
    project::ReadError,
    storage::{MAX_PARTS, MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    window_filter::{non_blank_text_sql, ordinary_text_sql},
    window_scan::FILTER_MAX_SCAN,
};
use rusqlite::{Connection, Statement, types::ValueRef};
use serde_json::{Map, Value, json};
use std::cell::RefCell;

/// The `codenomad_envelope` column of `message-storage.ts`: the inline message of a split row,
/// `NULL` unless both stores are consistent and within the message limit.
fn envelope_sql() -> String {
    let parts = |fields: &str| {
        format!(
            "(SELECT {fields} FROM session_part p WHERE p.message_id=raw.id ORDER BY ordinal LIMIT {})",
            MAX_PARTS + 1
        )
    };
    let count = format!("(SELECT count(*) FROM {})", parts("1"));
    let bytes = format!(
        "(octet_length(raw.data) + (SELECT coalesce(sum(bytes),0)+count(*) FROM {}))",
        parts("octet_length(data) AS bytes")
    );
    let invalid = format!(
        "EXISTS(SELECT 1 FROM {} WHERE session_id IS NOT raw.session_id \
         OR typeof(ordinal)<>'integer' OR ordinal<0 OR ordinal>{MAX_SAFE_INTEGER} OR typeof(data)<>'text' \
         OR CASE WHEN json_valid(data) THEN json_type(data,'$.type') IS NOT 'text' OR json_extract(data,'$.type') IS NOT type \
           OR CASE WHEN type='tool' THEN json_type(data,'$.id') IS NOT 'text' OR call_id IS NOT json_extract(data,'$.id') \
             ELSE call_id IS NOT NULL END ELSE 1 END)",
        parts("session_id,ordinal,type,call_id,data")
    );
    format!(
        "CASE WHEN EXISTS(SELECT 1 FROM session_part p WHERE p.message_id=raw.id) \
         THEN CASE WHEN raw.type='assistant' AND {count}<={MAX_PARTS} AND {bytes}<={MESSAGE_LIMIT} \
           THEN CASE WHEN json_valid(raw.data) THEN CASE \
             WHEN json_type(raw.data,'$.content')='array' AND NOT {invalid} \
               AND NOT EXISTS(SELECT 1 FROM json_each(raw.data,'$.content') tail WHERE tail.type<>'object') \
             THEN raw.data END END END \
         ELSE CASE WHEN octet_length(raw.data)<={MESSAGE_LIMIT} THEN raw.data END END"
    )
}

/// One row per scanned message: its type, and for an assistant step its usage as JSON text,
/// `NULL` for a step too large to read within the memory bound.
fn skipped_sql(split: bool, where_clause: &str, gap: &str) -> String {
    let split_parts = if split {
        " UNION ALL SELECT p.ordinal-9007199254740992,p.type,CASE WHEN p.type IN ('text','file','reasoning') THEN p.data END \
         FROM session_part p WHERE p.message_id=candidate.id"
    } else {
        ""
    };
    let parts = format!(
        "SELECT key AS pos, CASE WHEN type='object' THEN CASE WHEN json_type(value,'$.type')='text' \
         THEN json_extract(value,'$.type') END END AS part_type, value FROM json_each(data,'$.content'){split_parts}"
    );
    let kind = format!(
        "WITH kinds AS MATERIALIZED (SELECT pos, CASE \
           WHEN part_type IS NULL OR part_type='' THEN 'invalid' \
           WHEN part_type='tool' THEN 'work' \
           WHEN part_type='reasoning' THEN CASE WHEN {reasoning} THEN 'work' ELSE 'emptyReasoning' END \
           WHEN part_type='text' AND {ordinary} AND {answer} THEN 'answer' \
           WHEN part_type='file' AND json_type(value,'$.name')='text' AND length(json_extract(value,'$.name'))>0 THEN 'answer' \
           ELSE 'other' END AS kind FROM ({parts})) \
         SELECT CASE \
           WHEN max(kind='invalid') THEN 'invalid' \
           WHEN max(kind='answer') THEN CASE WHEN max(pos) FILTER (WHERE kind='work') > max(pos) FILTER (WHERE kind='answer') \
             THEN 'suffix' ELSE 'answer' END \
           WHEN max(kind IN ('work','emptyReasoning')) THEN 'work' \
           WHEN count(*)>0 THEN 'other' END FROM kinds",
        reasoning = non_blank_text_sql("value", false),
        ordinary = ordinary_text_sql("value"),
        answer = non_blank_text_sql("value", true),
    );
    let column = if split { "codenomad_envelope" } else { "data" };
    let read = format!(
        "(WITH message(data) AS MATERIALIZED (SELECT candidate.{column}) \
          SELECT CASE WHEN NOT json_valid(data) THEN NULL WHEN json_type(data,'$.content')='array' THEN json_object( \
            'invalid',json_type(data,'$.tokens')<>'object' OR json_type(data,'$.cost') NOT IN ('integer','real'), \
            'tokens',json_extract(data,'$.tokens'), 'cost',json_extract(data,'$.cost'), \
            'text',{text}, \
            'kind',({kind}) \
          ) END FROM message)",
        text = non_blank_text_sql("data", true),
    );
    // A split envelope is already `NULL` above the limit.
    let usage =
        if split { read } else { format!("CASE WHEN octet_length(candidate.data)<={MESSAGE_LIMIT} THEN {read} END") };
    let table = if split {
        format!(
            "(SELECT raw.id AS id,raw.session_id AS session_id,raw.type AS type,raw.seq AS seq,{} AS codenomad_envelope \
             FROM session_message raw)",
            envelope_sql()
        )
    } else {
        "session_message".into()
    };
    format!(
        "SELECT seq,type,CASE WHEN type='assistant' THEN {usage} END AS usage FROM {table} candidate \
         WHERE {where_clause} {gap} ORDER BY seq DESC LIMIT {FILTER_MAX_SCAN}"
    )
}

#[derive(Default)]
struct Totals {
    input: i64,
    output: i64,
    reasoning: i64,
    cache_read: i64,
    cache_write: i64,
    cost: f64,
    any: bool,
}

/// `Number.isSafeInteger` and non-negative.
fn count(value: &Value) -> Option<i64> {
    let number = value.as_f64().filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n <= MAX_SAFE_INTEGER as f64)?;
    Some(number as i64)
}

impl Totals {
    /// Mirrors `addUsageFromRow`; `false` ends the sum without it.
    fn add(&mut self, data: &Map<String, Value>) -> bool {
        if data.get("invalid").is_some_and(|v| v.as_i64().is_some_and(|i| i != 0)) {
            return false;
        }
        let cost = data.get("cost").filter(|v| !v.is_null());
        let cost = match cost {
            None => 0.0,
            Some(value) => match value.as_f64() {
                Some(cost) if cost >= 0.0 && (self.cost + cost).is_finite() => cost,
                _ => return false,
            },
        };
        self.cost += cost;
        let tokens = data.get("tokens").filter(|v| !v.is_null());
        self.any |= tokens.is_some() || data.get("cost").is_some_and(|v| !v.is_null());
        let Some(tokens) = tokens else { return true };
        let cache = match tokens.get("cache") {
            None => None,
            Some(Value::Object(cache)) => Some(cache),
            Some(_) => return false,
        };
        let counts = [
            (tokens.get("input"), &mut self.input),
            (tokens.get("output"), &mut self.output),
            (tokens.get("reasoning"), &mut self.reasoning),
            (cache.and_then(|c| c.get("read")), &mut self.cache_read),
            (cache.and_then(|c| c.get("write")), &mut self.cache_write),
        ];
        let mut present = false;
        for (value, total) in counts {
            let Some(value) = value else { continue };
            let Some(sum) = count(value).map(|n| *total + n).filter(|sum| *sum <= MAX_SAFE_INTEGER) else {
                return false;
            };
            *total = sum;
            present = true;
        }
        present
    }

    fn json(&self) -> Value {
        json!({
            "tokens": {
                "input": self.input,
                "output": self.output,
                "reasoning": self.reasoning,
                "cache": { "read": self.cache_read, "write": self.cache_write },
            },
            "cost": self.cost,
        })
    }
}

fn starts_turn(kind: &str) -> bool {
    matches!(kind, "user" | "shell")
}

pub(super) struct PriorUsage<'a> {
    pub(super) conn: &'a Connection,
    pub(super) where_clause: &'a str,
    pub(super) session_id: &'a str,
    pub(super) boundary: Option<&'a str>,
    pub(super) split: bool,
    pub(super) cancelled: &'a dyn Fn() -> bool,
    /// Prepared once for the window: preparing it costs far more than one read.
    pub(super) skipped: RefCell<Option<Statement<'a>>>,
}

/// Rows between two sequences, the first one open when nothing precedes.
const GAP: &str = "AND seq > ? AND seq < ?";

/// The fields added to a message, and how many non-integer numbers they hold.
pub(super) type Summary = (Map<String, Value>, usize);

impl PriorUsage<'_> {
    fn error(&self, cause: &'static str) -> ReadError {
        if (self.cancelled)() { ReadError::Cancelled } else { ReadError::Fallback(cause) }
    }

    fn params(&self, after: Option<i64>, before: i64) -> Vec<rusqlite::types::Value> {
        let mut params: Vec<rusqlite::types::Value> = vec![self.session_id.to_owned().into()];
        params.extend(self.boundary.map(|b| b.to_owned().into()));
        params.push(after.unwrap_or(i64::MIN).into());
        params.push(before.into());
        params
    }

    /// Sums the steps after `after` and before `before`. `join` is the row where the next page
    /// takes over, giving the part of the sum this page already covers.
    pub(super) fn read(
        &self,
        after: Option<i64>,
        before: i64,
        join: Option<(&str, i64)>,
    ) -> Result<Option<Summary>, ReadError> {
        let mut skipped = self.skipped.borrow_mut();
        let stmt = match &mut *skipped {
            Some(stmt) => stmt,
            none => {
                let sql = skipped_sql(self.split, self.where_clause, GAP);
                none.insert(self.conn.prepare(&sql).map_err(|_| self.error("window_usage_prepare"))?)
            }
        };
        let mut rows = stmt
            .query(rusqlite::params_from_iter(self.params(after, before)))
            .map_err(|_| self.error("window_usage_query"))?;
        let mut totals = Totals::default();
        let mut gap: Option<Map<String, Value>> = None;
        let covered = |id: &str, totals: &Totals| {
            Map::from_iter([("priorGapAfter".to_owned(), id.into()), ("priorGapUsage".to_owned(), totals.json())])
        };
        let mut scanned = 0;
        while let Some(row) = rows.next().map_err(|_| self.error("window_usage_step"))? {
            if (self.cancelled)() {
                return Err(ReadError::Cancelled);
            }
            scanned += 1;
            let seq: i64 = row.get(0).map_err(|_| ReadError::Fallback("window_usage_col"))?;
            let kind = match row.get_ref(1).map_err(|_| ReadError::Fallback("window_usage_col"))? {
                ValueRef::Text(b) => std::str::from_utf8(b).map_err(|_| ReadError::Fallback("window_usage_col"))?,
                _ => return Err(ReadError::Fallback("window_usage_col")),
            };
            if let Some((id, at)) = join
                && seq == at
            {
                gap = Some(covered(id, &totals));
            }
            if starts_turn(kind) {
                break;
            }
            if kind == "assistant" {
                let text = match row.get_ref(2).map_err(|_| ReadError::Fallback("window_usage_col"))? {
                    ValueRef::Text(text) => text,
                    ValueRef::Null => return summary(gap),
                    _ => return Err(ReadError::Fallback("window_usage_col")),
                };
                let usage: Map<String, Value> =
                    serde_json::from_slice(text).map_err(|_| ReadError::Fallback("window_usage_json"))?;
                let kind = usage.get("kind").and_then(Value::as_str);
                let has_text = usage.get("text").and_then(Value::as_i64).is_some_and(|i| i != 0);
                if kind == Some("invalid") {
                    return summary(gap);
                }
                if kind == Some("answer") || (kind.is_none() && has_text) {
                    break;
                }
                if matches!(kind, Some("work" | "suffix")) && !totals.add(&usage) {
                    return summary(gap);
                }
                if kind == Some("suffix") {
                    break;
                }
            }
            if scanned == FILTER_MAX_SCAN && self.turn_continues(after, seq)? {
                return summary(gap);
            }
        }
        if let Some((id, at)) = join
            && Some(at) == after
        {
            return summary(Some(covered(id, &totals)));
        }
        if !totals.any {
            return summary(gap);
        }
        let mut out = Map::from_iter([("priorTurnUsage".to_owned(), totals.json())]);
        if after.is_none() {
            out.insert("priorTurnComplete".into(), Value::Bool(true));
            out.extend(gap.into_iter().flatten());
        }
        summary(Some(out))
    }

    /// Whether the walk stopped at its cap inside the turn.
    fn turn_continues(&self, after: Option<i64>, seq: i64) -> Result<bool, ReadError> {
        let sql =
            format!("SELECT type FROM session_message WHERE {} {GAP} ORDER BY seq DESC LIMIT 1", self.where_clause);
        match self.conn.query_row(&sql, rusqlite::params_from_iter(self.params(after, seq)), |r| {
            match r.get_ref(0)? {
                ValueRef::Text(b) => std::str::from_utf8(b).map(|kind| !starts_turn(kind)).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
                }),
                other => Err(rusqlite::Error::InvalidColumnType(0, "type".into(), other.data_type())),
            }
        }) {
            Ok(continues) => Ok(continues),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
            Err(_) => Err(self.error("window_usage_older")),
        }
    }
}

/// Writes integral costs as JavaScript does and counts the remaining floats.
fn summary(fields: Option<Map<String, Value>>) -> Result<Option<Summary>, ReadError> {
    let Some(fields) = fields else { return Ok(None) };
    let mut value = Value::Object(fields);
    let floats = check_and_normalize_json(&mut value).map_err(ReadError::Fallback)?;
    let Value::Object(fields) = value else { return Ok(None) };
    Ok(Some((fields, floats)))
}
