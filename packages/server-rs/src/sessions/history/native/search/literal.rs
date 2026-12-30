//! Literal search: one page of `queryHistoryPage` (`history-store.ts`), with the plugin's cursor,
//! so either side can continue the other's page.
use super::{
    super::{project::ReadError, storage::MESSAGE_LIMIT},
    Scope,
    content::{Item, Stored, items, texts},
    parts_statement,
    ranking::{literal_excerpt, literal_query},
    row_bytes, without_lone_surrogates,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, Statement, params_from_iter, types::ValueRef};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

const ROWS: usize = 1024;
const OWNERS: usize = 32;
const HITS: usize = 32;
const SLICE: Duration = Duration::from_millis(40);

#[derive(Serialize, Deserialize)]
struct Cursor {
    after: Option<i64>,
    through: i64,
    binding: String,
}

#[derive(Default)]
struct Owner {
    session: String,
    directory: String,
    scanned: u64,
    tools: u64,
    reasoning: u64,
    skipped: u64,
}

struct Read {
    tools: u64,
    reasoning: u64,
    hit: Option<(usize, &'static str, String)>,
}

/// The hash the plugin binds its cursor to: `JSON.stringify` of its scope and query.
fn binding(scope: &Scope, query: &str, technical: bool) -> String {
    let text = |value: &str| Value::from(value).to_string();
    let session = scope.session.as_deref().map(|session| format!(",\"sessionID\":{}", text(session)));
    let newest = if scope.session.is_some() { ",\"newest-first\"" } else { "" };
    let bound = format!(
        "[{{\"directory\":{},\"projectID\":{}{}}},{},{technical},\"search\"{newest}]",
        text(&scope.directory),
        text(&scope.project),
        session.unwrap_or_default(),
        text(query),
    );
    format!("{:x}", Sha256::digest(bound.as_bytes()))
}

#[allow(clippy::too_many_arguments)]
fn read_message(
    conn: &Connection,
    parts: Option<&mut Statement<'_>>,
    session: &str,
    kind: &str,
    id: &str,
    data: &str,
    query: &str,
    technical: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<Read>, ReadError> {
    let Some(stored) = Stored::read(parts, session, kind, id, data, without_lone_surrogates, cancelled)? else {
        return Ok(None);
    };
    let Some(value) = stored.value(conn)? else { return Ok(None) };
    let Some(items) = items(&value, kind, !technical) else { return Ok(None) };
    let count = |wanted: &str| {
        items.iter().filter(|item| technical && matches!(item, Item::Part(_)) && item.kind() == Some(wanted)).count()
            as u64
    };
    let mut hit = None;
    if !query.is_empty() {
        texts(&stored, &items, technical, &mut |source| match literal_excerpt(source.text, query) {
            Some(excerpt) => {
                hit = Some((source.index, source.kind, excerpt));
                false
            }
            None => true,
        })?;
    }
    // A replaced surrogate cannot be written back, or searched for, as the plugin does.
    if stored.altered(query) || hit.as_ref().is_some_and(|(_, _, excerpt)| stored.altered(excerpt)) {
        return Err(ReadError::Fallback("search_surrogate"));
    }
    Ok(Some(Read { tools: count("tool"), reasoning: count("reasoning"), hit }))
}

pub(super) fn read(
    conn: &Connection,
    split: bool,
    scope: &Scope,
    query: &str,
    technical: bool,
    token: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, ReadError> {
    let fail = |cause| if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) };
    let newest = scope.session.is_some();
    let binding = binding(scope, query, technical);
    let (filter, params) = scope.filter();
    let tables = "session_message raw JOIN session_v2 s ON s.id=raw.session_id";
    let cursor = match token {
        Some(token) => {
            // The plugin answers a cursor it would refuse.
            URL_SAFE_NO_PAD
                .decode(token)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .filter(|cursor: &Cursor| {
                    cursor.binding == binding
                        && cursor.through >= 0
                        && cursor.after.is_some_and(|after| after >= 0 && (newest || after <= cursor.through))
                })
                .ok_or(ReadError::Fallback("search_cursor"))?
        }
        None => {
            let sql = format!("SELECT coalesce(max(raw.rowid),0) FROM {tables} WHERE {filter}");
            let through = conn
                .query_row(&sql, params_from_iter(&params), |row| row.get(0))
                .map_err(|_| fail("search_horizon"))?;
            Cursor { after: (!newest).then_some(0), through, binding }
        }
    };
    let position = if newest { "raw.seq" } else { "raw.rowid" };
    let (order, past) = if newest { ("DESC", "<") } else { ("ASC", ">") };
    let seek = cursor.after.map(|_| format!(" AND {position} {past} ?")).unwrap_or_default();
    let bytes = row_bytes(split);
    let sql = format!(
        "SELECT {position}, raw.id, raw.session_id, raw.type, s.directory, \
         CASE WHEN {bytes} <= {MESSAGE_LIMIT} THEN raw.data END FROM {tables} \
         WHERE {filter} AND raw.rowid <= ?{seek} ORDER BY {position} {order} LIMIT {ROWS}"
    );
    let mut statement = conn.prepare(&sql).map_err(|_| fail("search_prepare"))?;
    let mut parts = parts_statement(conn, split)?;
    let mut bound = params.clone();
    bound.push(cursor.through.into());
    bound.extend(cursor.after.map(rusqlite::types::Value::from));
    let mut rows = statement.query(params_from_iter(&bound)).map_err(|_| fail("search_query"))?;

    let words = literal_query(query);
    let started = Instant::now();
    let mut owners: Vec<Owner> = Vec::new();
    let mut hits = Vec::new();
    let mut after = cursor.after;
    let mut scanned = 0u64;
    while let Some(row) = rows.next().map_err(|_| fail("search_step"))? {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        let col_str = |at: usize| match row.get_ref(at).map_err(|_| ReadError::Fallback("search_column"))? {
            ValueRef::Text(bytes) => std::str::from_utf8(bytes).map_err(|_| ReadError::Fallback("search_column")),
            _ => Err(ReadError::Fallback("search_column")),
        };
        let session = col_str(2)?;
        let at = match owners.iter().position(|owner| owner.session == session) {
            Some(at) => at,
            None if owners.len() == OWNERS => break,
            None => {
                owners.push(Owner {
                    session: session.to_owned(),
                    directory: col_str(4)?.to_owned(),
                    ..Owner::default()
                });
                owners.len() - 1
            }
        };
        after = Some(row.get(0).map_err(|_| ReadError::Fallback("search_column"))?);
        scanned += 1;
        let owner = &mut owners[at];
        owner.scanned += 1;
        let (id, kind) = (col_str(1)?, col_str(3)?);
        let message = match row.get_ref(5).map_err(|_| ReadError::Fallback("search_column"))? {
            ValueRef::Null => None,
            ValueRef::Text(data) => {
                let data = std::str::from_utf8(data).map_err(|_| ReadError::Fallback("search_utf8"))?;
                read_message(conn, parts.as_mut(), session, kind, id, data, &words, technical, cancelled)?
            }
            _ => return Err(ReadError::Fallback("search_column")),
        };
        match message {
            Some(message) => {
                owner.tools += message.tools;
                owner.reasoning += message.reasoning;
                if let Some((part, part_kind, excerpt)) = message.hit {
                    hits.push(json!({"sessionID": session, "messageID": id, "role": kind,
                        "partIndex": part, "kind": part_kind, "excerpt": excerpt}));
                }
            }
            None => owner.skipped += 1,
        }
        if hits.len() == HITS || started.elapsed() >= SLICE {
            break;
        }
    }
    drop(rows);

    let more = scanned > 0
        && match after {
            Some(after) if newest => {
                let sql = format!("SELECT 1 FROM {tables} WHERE {filter} AND raw.rowid <= ? AND raw.seq < ? LIMIT 1");
                let mut bound = params;
                bound.extend([cursor.through, after].map(rusqlite::types::Value::from));
                conn.query_row(&sql, params_from_iter(&bound), |_| Ok(()))
                    .optional()
                    .map_err(|_| fail("search_older"))?
                    .is_some()
            }
            Some(after) => after < cursor.through,
            None => false,
        };
    let next = if more {
        let next = Cursor { after, ..cursor };
        Some(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&next).map_err(|_| ReadError::Fallback("search_cursor"))?))
    } else {
        None
    };
    let total = |count: fn(&Owner) -> u64| owners.iter().map(count).sum::<u64>();
    let sessions: Vec<Value> = owners
        .iter()
        .map(|owner| {
            json!({"sessionID": owner.session, "directory": owner.directory, "scanned": owner.scanned,
                "tools": owner.tools, "reasoning": owner.reasoning, "skipped": owner.skipped})
        })
        .collect();
    Ok(json!({"status": "page", "scanned": scanned, "tools": total(|owner| owner.tools),
        "reasoning": total(|owner| owner.reasoning), "skipped": total(|owner| owner.skipped),
        "hits": hits, "candidates": [], "cursor": next, "sessions": sessions}))
}
