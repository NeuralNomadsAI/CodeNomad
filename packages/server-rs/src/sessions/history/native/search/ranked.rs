//! Ranked search, mirroring `history-ranked-store.ts`: a bounded newest-first scan picks
//! candidates, the best of them are read again and judged.
use super::{
    super::{project::ReadError, storage::MESSAGE_LIMIT},
    Scope,
    content::{Stored, items, texts},
    ownership::{Ownership, Verdict},
    parts_statement,
    ranking::{PREFILTER_BYTES, Terms, ranked_excerpt, score, slice_utf16, weights},
    row_bytes, without_lone_surrogates,
};
use crate::sessions::history_search::cursor;
use icu_collator::{Collator, CollatorBorrowed};
use rusqlite::{
    Connection, OptionalExtension, ParamsFromIter, Row, Statement, params_from_iter, types::Value as Sql,
    types::ValueRef,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::LazyLock,
    time::{Duration, Instant},
};

const CHUNK: i64 = 128;
const MESSAGES: u64 = 16_384;
const CANDIDATES: usize = 30_000;
const SESSIONS: usize = 600;
const JUDGED: usize = 600;
const SCAN_TIME: Duration = Duration::from_millis(1500);
const TOTAL_TIME: Duration = Duration::from_millis(2000);

pub(super) struct Request {
    pub(super) query: String,
    pub(super) technical: bool,
    pub(super) since: Option<String>,
    pub(super) until: Option<String>,
    pub(super) limit: usize,
    pub(super) token: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Continuation {
    through: i64,
    before: i64,
    examined: u64,
    sentinel: String,
}

#[derive(Default)]
struct Session {
    id: String,
    directory: String,
    title: String,
    owned: bool,
    scanned: u64,
    skipped: u64,
    candidates: u64,
    judged: u64,
    matched: u64,
    bypassed: u64,
}

struct Candidate {
    position: i64,
    message: String,
    session: usize,
    created: i64,
    /// Terms seen in the text; unknown when the text is too large to scan.
    mask: Option<u32>,
    score: f64,
}

struct Best {
    prose: bool,
    rarity: f64,
    score: f64,
    part: usize,
    kind: &'static str,
    excerpt: String,
}

struct Judged {
    session: usize,
    message: String,
    created: i64,
    unknown: bool,
    role: String,
    best: Best,
}

enum Mask {
    Unsupported,
    Unknown,
    Present(u32),
}

#[derive(Default)]
struct Reasons(Vec<&'static str>);

impl Reasons {
    fn add(&mut self, reason: &'static str) {
        if !self.0.contains(&reason) {
            self.0.push(reason);
        }
    }

    fn exclude(&mut self, verdict: Verdict) {
        self.add(if verdict == Verdict::Foreign { "foreign_directory" } else { "unknown_directory" });
    }
}

struct Reader<'a> {
    conn: &'a Connection,
    parts: Option<Statement<'a>>,
    terms: &'a Terms,
    technical: bool,
    cancelled: &'a dyn Fn() -> bool,
}

impl Reader<'_> {
    /// The terms a message's readable text holds, without judging word boundaries.
    fn mask(&mut self, session: &str, kind: &str, id: &str, data: &str, bytes: i64) -> Result<Mask, ReadError> {
        // A large message is read as the SQL text projection, which drops more.
        let projected = !self.technical && bytes > PREFILTER_BYTES as i64;
        let Some(stored) =
            Stored::read(self.parts.as_mut(), session, kind, id, data, without_lone_surrogates, self.cancelled)?
        else {
            return Ok(Mask::Unsupported);
        };
        if !projected && !stored.split() {
            let raw = stored.envelope();
            let trimmed = raw.trim_matches(['\t', '\n', '\r', ' ']);
            if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
                return Ok(Mask::Unsupported);
            }
            if !self.terms.possible(raw.as_bytes()) {
                let unsupported = kind == "assistant" && !raw.contains("\"content\"");
                return Ok(if unsupported { Mask::Unsupported } else { Mask::Present(0) });
            }
        }
        let Some(value) = stored.value(self.conn)? else { return Ok(Mask::Unsupported) };
        let Some(items) = items(&value, kind, projected) else { return Ok(Mask::Unsupported) };
        let (mut total, mut present, mut swelled) = (0, 0, 0);
        texts(&stored, &items, self.technical, &mut |source| {
            total += source.text.len();
            // The SQL projection reads a lone surrogate as three replacement characters.
            if projected && stored.altered(source.text) {
                swelled += 6 * source.text.matches('\u{fffd}').count();
            }
            if total <= PREFILTER_BYTES {
                present |= self.terms.mask(source.text);
            }
            total <= PREFILTER_BYTES
        })?;
        if total <= PREFILTER_BYTES && total + swelled > PREFILTER_BYTES {
            return Err(ReadError::Fallback("search_surrogate"));
        }
        Ok(if total > PREFILTER_BYTES { Mask::Unknown } else { Mask::Present(present) })
    }

    /// The best readable text of a candidate; `Err` in the inner result is a row to skip.
    fn judge(
        &mut self,
        session: &str,
        kind: &str,
        id: &str,
        data: &str,
        weights: &[f64],
    ) -> Result<Result<Option<Best>, ()>, ReadError> {
        let Some(stored) =
            Stored::read(self.parts.as_mut(), session, kind, id, data, without_lone_surrogates, self.cancelled)?
        else {
            return Ok(Err(()));
        };
        let Some(value) = stored.value(self.conn)? else { return Ok(Err(())) };
        let Some(items) = items(&value, kind, !self.technical) else { return Ok(Err(())) };
        let mut best: Option<Best> = None;
        let (mut matched, mut phrase) = (0, false);
        texts(&stored, &items, self.technical, &mut |source| {
            let Some(found) = self.terms.judge(source.text, weights) else { return true };
            let prose = source.kind == "text";
            let prose_held = best.as_ref().is_some_and(|best| best.prose);
            if prose_held && !prose {
                return true;
            }
            if prose && !prose_held {
                (best, matched, phrase) = (None, 0, false);
            }
            matched |= found.matched;
            phrase |= found.phrase;
            let own = score(found.matched, weights) + if found.phrase { weights.iter().sum::<f64>() } else { 0.0 };
            if best
                .as_ref()
                .is_none_or(|held| found.rarity > held.rarity || (found.rarity == held.rarity && own > held.score))
            {
                let excerpt = ranked_excerpt(source.text, found.at);
                best = Some(Best {
                    prose,
                    rarity: found.rarity,
                    score: own,
                    part: source.index,
                    kind: source.kind,
                    excerpt,
                });
            }
            true
        })?;
        if best.as_ref().is_some_and(|best| stored.altered(&best.excerpt)) {
            return Err(ReadError::Fallback("search_surrogate"));
        }
        if let Some(best) = &mut best {
            best.score = score(matched, weights) + if phrase { weights.iter().sum::<f64>() } else { 0.0 };
        }
        Ok(Ok(best))
    }
}

fn hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn day(date: &str) -> Result<i64, ReadError> {
    jiff::civil::Date::strptime("%Y-%m-%d", date)
        .ok()
        .and_then(|date| jiff::tz::Offset::UTC.to_timestamp(date.at(0, 0, 0, 0)).ok())
        .map(|at| at.as_millisecond())
        .ok_or(ReadError::Fallback("search_date"))
}

fn text<'r>(row: &'r Row<'_>, at: usize) -> Result<&'r str, ReadError> {
    match row.get_ref(at).map_err(|_| ReadError::Fallback("search_column"))? {
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).map_err(|_| ReadError::Fallback("search_column")),
        _ => Err(ReadError::Fallback("search_column")),
    }
}

fn collator() -> Result<&'static CollatorBorrowed<'static>, ReadError> {
    static COLLATOR: LazyLock<Option<CollatorBorrowed<'static>>> =
        LazyLock::new(|| Collator::try_new(Default::default(), Default::default()).ok());
    COLLATOR.as_ref().ok_or(ReadError::Fallback("search_collator"))
}

fn integer(row: &Row<'_>, at: usize) -> Result<i64, ReadError> {
    row.get(at).map_err(|_| ReadError::Fallback("search_column"))
}

/// The row's data, `None` above the message limit.
fn data<'r>(row: &'r Row<'_>, at: usize) -> Result<Option<&'r str>, ReadError> {
    match row.get_ref(at).map_err(|_| ReadError::Fallback("search_column"))? {
        ValueRef::Null => Ok(None),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).map(Some).map_err(|_| ReadError::Fallback("search_utf8")),
        _ => Err(ReadError::Fallback("search_column")),
    }
}

/// Keeps the sessions whose directory is still owned.
fn validate(
    sessions: &mut [Session],
    ownership: &mut Ownership,
    excluded: &mut Reasons,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ReadError> {
    let mut verdicts = HashMap::new();
    for session in sessions.iter_mut().filter(|session| session.owned) {
        let owned = match verdicts.get(&session.directory) {
            Some(owned) => *owned,
            None => {
                if cancelled() {
                    return Err(ReadError::Cancelled);
                }
                let verdict = ownership.of(&session.directory, true)?;
                if verdict != Verdict::Owned {
                    excluded.exclude(verdict);
                }
                verdicts.insert(session.directory.clone(), verdict == Verdict::Owned);
                verdict == Verdict::Owned
            }
        };
        session.owned = owned;
    }
    Ok(())
}

fn compare(collator: &CollatorBorrowed<'_>, a: &Judged, b: &Judged) -> Ordering {
    a.unknown
        .cmp(&b.unknown)
        .then_with(|| b.best.prose.cmp(&a.best.prose))
        .then_with(|| b.best.score.total_cmp(&a.best.score))
        .then_with(|| b.created.cmp(&a.created))
        .then_with(|| collator.compare(&a.message, &b.message))
}

fn failed(cancelled: &dyn Fn() -> bool, cause: &'static str) -> ReadError {
    if cancelled() { ReadError::Cancelled } else { ReadError::Fallback(cause) }
}

/// The messages of the scope and dates, and how their rows are selected.
struct Range {
    filter: String,
    params: Vec<Sql>,
    /// `raw.data`, `NULL` above the message limit.
    data: String,
    bytes: String,
}

impl Range {
    fn new(scope: &Scope, request: &Request, split: bool) -> Result<Self, ReadError> {
        let (mut filter, mut params) = scope.filter();
        if let Some(since) = &request.since {
            filter.push_str(" AND raw.time_created >= ?");
            params.push(day(since)?.into());
        }
        if let Some(until) = &request.until {
            filter.push_str(" AND raw.time_created < ?");
            params.push((day(until)? + 86_400_000).into());
        }
        let bytes = row_bytes(split);
        let data = format!("CASE WHEN {bytes} <= {MESSAGE_LIMIT} THEN raw.data END");
        Ok(Self { filter, params, data, bytes })
    }

    /// The newest first `CHUNK` of its rows between two row IDs.
    fn chunk(&self, columns: &str) -> String {
        format!(
            "SELECT {columns} FROM session_message raw CROSS JOIN session_v2 s ON s.id=raw.session_id \
             WHERE {} AND raw.rowid > ? AND raw.rowid <= ? ORDER BY raw.rowid DESC LIMIT {CHUNK}",
            self.filter
        )
    }

    fn bound(&self, more: impl IntoIterator<Item = Sql>) -> ParamsFromIter<Vec<Sql>> {
        let mut bound = self.params.clone();
        bound.extend(more);
        params_from_iter(bound)
    }

    fn below_stmt<'c>(conn: &'c Connection, cancelled: &dyn Fn() -> bool) -> Result<Statement<'c>, ReadError> {
        conn.prepare("SELECT coalesce(max(rowid),0) FROM session_message WHERE rowid <= ?")
            .map_err(|_| failed(cancelled, "search_previous"))
    }

    /// The row ID bounds of the chunk at or below `before`; `None` when no row is left. Seeking
    /// the predecessor skips deletion holes.
    fn below(
        stmt: &mut Statement<'_>,
        before: i64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<(i64, i64)>, ReadError> {
        let top: i64 = stmt.query_row([before], |row| row.get(0)).map_err(|_| failed(cancelled, "search_previous"))?;
        Ok((top != 0).then(|| ((top - CHUNK).max(0), top)))
    }
}

/// The newest row's position and identity, which a continuation must still find: deletion can let
/// SQLite reuse row IDs. `None` when they changed.
fn horizon(
    conn: &Connection,
    continued: Option<&Continuation>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<(i64, String)>, ReadError> {
    let identity = |sql: &str, position: Option<i64>| {
        conn.query_row(sql, params_from_iter(position), |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
            .optional()
            .map_err(|_| failed(cancelled, "search_horizon"))
    };
    let Some(held) = continued else {
        let newest = identity("SELECT rowid,id FROM session_message ORDER BY rowid DESC LIMIT 1", None)?;
        return Ok(Some(newest.map_or_else(|| (0, hex("undefined")), |(position, id)| (position, hex(&id)))));
    };
    let found = identity("SELECT rowid,id FROM session_message WHERE rowid=?", Some(held.through))?;
    let id = found.map_or_else(|| "undefined".to_owned(), |(_, id)| id);
    Ok((held.through == 0 || hex(&id) == held.sentinel).then(|| (held.through, held.sentinel.clone())))
}

/// What the scan collects from owned rows.
#[derive(Default)]
struct Gathered {
    sessions: Vec<Session>,
    by_id: HashMap<String, usize>,
    candidates: Vec<Candidate>,
    scanned: u64,
    excluded: Reasons,
    caps: Reasons,
}

impl Gathered {
    /// The session of a chunk row, `None` past the session limit.
    fn session(&mut self, row: &Row<'_>, id: &str, directory: &str) -> Result<Option<usize>, ReadError> {
        if let Some(at) = self.by_id.get(id) {
            return Ok(Some(*at));
        }
        if self.by_id.len() == SESSIONS {
            return Ok(None);
        }
        let title = match row.get_ref(5).map_err(|_| ReadError::Fallback("search_column"))? {
            ValueRef::Null => String::new(),
            ValueRef::Text(bytes) => {
                slice_utf16(std::str::from_utf8(bytes).map_err(|_| ReadError::Fallback("search_column"))?, 0, 4096)
            }
            _ => return Err(ReadError::Fallback("search_column")),
        };
        let at = self.sessions.len();
        self.by_id.insert(id.to_owned(), at);
        self.sessions.push(Session {
            id: id.to_owned(),
            directory: directory.to_owned(),
            title,
            owned: true,
            ..Session::default()
        });
        Ok(Some(at))
    }

    /// Counts one chunk row; false when the session or directory limit refuses it.
    fn add(&mut self, row: &Row<'_>, reader: &mut Reader<'_>, ownership: &mut Ownership) -> Result<bool, ReadError> {
        let directory = text(row, 4)?;
        let verdict = ownership.of(directory, false)?;
        if verdict == Verdict::Limit {
            self.caps.add("session_limit");
            return Ok(false);
        }
        if verdict != Verdict::Owned {
            self.excluded.exclude(verdict);
            return Ok(true);
        }
        let (position, id, session) = (integer(row, 0)?, text(row, 1)?, text(row, 2)?);
        let Some(at) = self.session(row, session, directory)? else {
            self.caps.add("session_limit");
            return Ok(false);
        };
        self.scanned += 1;
        self.sessions[at].scanned += 1;
        let mask = match data(row, 8)? {
            Some(data) => reader.mask(session, text(row, 6)?, id, data, integer(row, 7)?)?,
            None => Mask::Unsupported,
        };
        // The outer `None`: not a candidate; the inner one: unknown text.
        let found = match mask {
            Mask::Unsupported => {
                self.sessions[at].skipped += 1;
                None
            }
            Mask::Unknown => {
                self.sessions[at].bypassed += 1;
                Some(None)
            }
            Mask::Present(mask) => (mask != 0).then_some(Some(mask)),
        };
        if let Some(mask) = found {
            self.sessions[at].candidates += 1;
            let created = integer(row, 3)?;
            self.candidates.push(Candidate {
                position,
                message: id.to_owned(),
                session: at,
                created,
                mask,
                score: 0.0,
            });
        }
        Ok(true)
    }

    /// The limit reached after a row, in the plugin's order.
    fn full(&self, started: Instant) -> Option<&'static str> {
        if self.candidates.len() == CANDIDATES {
            Some("candidate_limit")
        } else if self.scanned == MESSAGES {
            Some("message_limit")
        } else {
            (started.elapsed() >= SCAN_TIME).then_some("scan_time")
        }
    }

    /// Reads rows newest first from `before`; returns where the next page starts.
    fn scan(
        &mut self,
        range: &Range,
        reader: &mut Reader<'_>,
        ownership: &mut Ownership,
        mut before: i64,
        started: Instant,
    ) -> Result<i64, ReadError> {
        let (conn, cancelled) = (reader.conn, reader.cancelled);
        let columns = format!(
            "raw.rowid, raw.id, raw.session_id, raw.time_created, s.directory, s.title, raw.type, {}, {}",
            range.bytes, range.data
        );
        let mut chunk = conn.prepare(&range.chunk(&columns)).map_err(|_| failed(cancelled, "search_prepare"))?;
        let mut below = Range::below_stmt(conn, cancelled)?;
        while before > 0 {
            if cancelled() {
                return Err(ReadError::Cancelled);
            }
            if started.elapsed() >= SCAN_TIME {
                self.caps.add("scan_time");
                break;
            }
            let Some((low, top)) = Range::below(&mut below, before, cancelled)? else { break };
            let mut rows = chunk
                .query(range.bound([Sql::from(low), Sql::from(top)]))
                .map_err(|_| failed(cancelled, "search_query"))?;
            while let Some(row) = rows.next().map_err(|_| failed(cancelled, "search_step"))? {
                if cancelled() {
                    return Err(ReadError::Cancelled);
                }
                let position = integer(row, 0)?;
                if !self.add(row, reader, ownership)? {
                    return Ok(position);
                }
                before = position - 1;
                if before > 0
                    && let Some(cap) = self.full(started)
                {
                    self.caps.add(cap);
                    return Ok(before);
                }
            }
            before = low;
        }
        Ok(before)
    }

    fn validate(&mut self, ownership: &mut Ownership, cancelled: &dyn Fn() -> bool) -> Result<(), ReadError> {
        validate(&mut self.sessions, ownership, &mut self.excluded, cancelled)
    }

    /// Orders the candidates of owned sessions and returns the term weights.
    fn rank(&mut self, terms: usize) -> Vec<f64> {
        let sessions = &self.sessions;
        self.candidates.retain(|candidate| sessions[candidate.session].owned);
        let known: Vec<u32> = self.candidates.iter().filter_map(|candidate| candidate.mask).collect();
        let weights = weights(&known, terms);
        for candidate in &mut self.candidates {
            candidate.score = candidate.mask.map_or(0.0, |mask| score(mask, &weights));
        }
        self.candidates.sort_by(|a, b| {
            a.mask
                .is_none()
                .cmp(&b.mask.is_none())
                .then_with(|| b.score.total_cmp(&a.score))
                .then_with(|| b.created.cmp(&a.created))
                .then_with(|| b.position.cmp(&a.position))
        });
        weights
    }

    /// Reads the best candidates again and judges their words, until `deadline`.
    fn judge(
        &mut self,
        range: &Range,
        reader: &mut Reader<'_>,
        weights: &[f64],
        deadline: &dyn Fn() -> bool,
    ) -> Result<Vec<Judged>, ReadError> {
        let cancelled = reader.cancelled;
        if self.candidates.len() > JUDGED {
            self.caps.add("judge_limit");
        }
        let mut body = reader
            .conn
            .prepare(&format!(
                "SELECT raw.type, raw.time_created, s.directory, {} \
                 FROM session_message raw JOIN session_v2 s ON s.id=raw.session_id \
                 WHERE {} AND raw.rowid=? AND raw.id=? AND raw.session_id=?",
                range.data, range.filter
            ))
            .map_err(|_| failed(cancelled, "search_prepare"))?;
        let mut judged = Vec::new();
        for candidate in std::mem::take(&mut self.candidates).into_iter().take(JUDGED) {
            if cancelled() {
                return Err(ReadError::Cancelled);
            }
            if deadline() {
                self.caps.add("total_time");
                break;
            }
            let session = &mut self.sessions[candidate.session];
            session.judged += 1;
            let key =
                [Sql::from(candidate.position), Sql::from(candidate.message.clone()), Sql::from(session.id.clone())];
            let mut rows = body.query(range.bound(key)).map_err(|_| failed(cancelled, "search_query"))?;
            let Some(row) = rows.next().map_err(|_| failed(cancelled, "search_step"))? else { continue };
            if text(row, 2)? != session.directory {
                continue;
            }
            let role = text(row, 0)?;
            let best = match data(row, 3)? {
                Some(data) => reader.judge(&session.id, role, &candidate.message, data, weights)?,
                None => Err(()),
            };
            match best {
                Ok(Some(best)) => {
                    session.matched += 1;
                    judged.push(Judged {
                        session: candidate.session,
                        created: integer(row, 1)?,
                        unknown: candidate.mask.is_none(),
                        message: candidate.message,
                        role: role.to_owned(),
                        best,
                    });
                }
                Ok(None) => {}
                Err(()) => session.skipped += 1,
            }
        }
        Ok(judged)
    }

    /// The best hit of each owned session comes before any session's second one.
    fn hits(&self, mut judged: Vec<Judged>, limit: usize) -> Result<Vec<Value>, ReadError> {
        let collator = collator()?;
        judged.retain(|entry| self.sessions[entry.session].owned);
        judged.sort_by(|a, b| compare(collator, a, b));
        let mut seen = HashSet::new();
        let (first, rest): (Vec<_>, Vec<_>) = judged.into_iter().partition(|entry| seen.insert(entry.session));
        Ok(first
            .into_iter()
            .chain(rest)
            .take(limit)
            .map(|entry| {
                json!({"sessionID": self.sessions[entry.session].id, "messageID": entry.message, "role": entry.role,
                    "createdAt": entry.created, "partIndex": entry.best.part, "kind": entry.best.kind,
                    "excerpt": entry.best.excerpt})
            })
            .collect())
    }
}

/// Whether an owned row older than `peek` remains for a continuation.
fn older_remains(
    range: &Range,
    reader: &Reader<'_>,
    ownership: &mut Ownership,
    mut peek: i64,
    started: Instant,
) -> Result<bool, ReadError> {
    let (conn, cancelled) = (reader.conn, reader.cancelled);
    let mut older = conn.prepare(&range.chunk("s.directory")).map_err(|_| failed(cancelled, "search_prepare"))?;
    let mut below = Range::below_stmt(conn, cancelled)?;
    while peek > 0 {
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        // Past the scan time, the next request settles a sparse foreign tail.
        if started.elapsed() >= SCAN_TIME {
            return Ok(true);
        }
        let Some((low, top)) = Range::below(&mut below, peek, cancelled)? else { break };
        let mut rows = older
            .query(range.bound([Sql::from(low), Sql::from(top)]))
            .map_err(|_| failed(cancelled, "search_query"))?;
        while let Some(row) = rows.next().map_err(|_| failed(cancelled, "search_step"))? {
            if cancelled() {
                return Err(ReadError::Cancelled);
            }
            if matches!(ownership.of(text(row, 0)?, false)?, Verdict::Owned | Verdict::Limit) {
                return Ok(true);
            }
        }
        peek = low;
    }
    Ok(false)
}

/// The continuation this server sealed for the same request; a cursor it did not issue belongs to
/// the plugin.
fn continuation(binding: &str, token: Option<&str>) -> Result<Option<Continuation>, ReadError> {
    token
        .map(|token| {
            cursor::open::<Continuation>(binding, token)
                .filter(|held| held.before <= held.through)
                .ok_or(ReadError::Fallback("search_foreign_cursor"))
        })
        .transpose()
}

pub(super) fn read(
    conn: &Connection,
    split: bool,
    scope: &Scope,
    request: &Request,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, ReadError> {
    let built = Terms::new(&request.query, request.technical);
    read_with_terms(conn, split, scope, request, &built, cancelled)
}

pub(super) fn read_with_terms(
    conn: &Connection,
    split: bool,
    scope: &Scope,
    request: &Request,
    built_terms: &Option<Option<Terms>>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Value, ReadError> {
    let started = Instant::now();
    let binding = cursor::digest(&json!([
        scope.directory,
        scope.project,
        request.query,
        request.technical,
        request.since,
        request.until,
        request.limit
    ]));
    let continued = continuation(&binding, request.token.as_deref())?;
    let examined = continued.as_ref().map_or(0, |held| held.examined);
    let Some(terms) = built_terms.as_ref().ok_or(ReadError::Fallback("search_terms"))?.as_ref() else {
        return Ok(page(&[], &[], &[], Vec::new(), examined, None));
    };
    let mut ownership = Ownership::new(&scope.directory)?;
    let range = Range::new(scope, request, split)?;
    let Some((through, sentinel)) = horizon(conn, continued.as_ref(), cancelled)? else {
        return Ok(json!({"status": "restart_required"}));
    };
    let mut reader =
        Reader { conn, parts: parts_statement(conn, split)?, terms: &terms, technical: request.technical, cancelled };

    let mut gathered = Gathered::default();
    let from = continued.as_ref().map_or(through, |held| held.before);
    let (before, has_older) = if scope.has_messages(conn, cancelled)? {
        let before = gathered.scan(&range, &mut reader, &mut ownership, from, started)?;
        let has_older = older_remains(&range, &reader, &mut ownership, before, started)?;
        (before, has_older)
    } else {
        (0, false)
    };

    // Ownership reads are not counted against the judge's time.
    let validating = Instant::now();
    gathered.validate(&mut ownership, cancelled)?;
    let validation = validating.elapsed();
    let weights = gathered.rank(terms.len());
    let late = || started.elapsed().saturating_sub(validation) >= TOTAL_TIME;
    let judged = gathered.judge(&range, &mut reader, &weights, &late)?;

    gathered.validate(&mut ownership, cancelled)?;
    let root_owned = ownership.root_current()?;
    if !root_owned {
        gathered.excluded.add("unknown_directory");
        gathered.sessions.iter_mut().for_each(|session| session.owned = false);
    }
    let hits = gathered.hits(judged, request.limit)?;

    let next = if has_older && root_owned {
        if continued.as_ref().is_some_and(|held| held.before == before) {
            return Ok(json!({"status": "restart_required"}));
        }
        let shown: u64 = gathered.sessions.iter().filter(|session| session.owned).map(|session| session.scanned).sum();
        let held = Continuation { through, before, sentinel, examined: examined + shown };
        Some(cursor::seal(&binding, &held).ok_or(ReadError::Fallback("search_cursor"))?)
    } else {
        None
    };
    Ok(page(&gathered.sessions, &gathered.caps.0, &gathered.excluded.0, hits, examined, next))
}

/// The counts cover the sessions still owned.
fn page(
    sessions: &[Session],
    caps: &[&str],
    excluded: &[&str],
    hits: Vec<Value>,
    examined: u64,
    cursor: Option<String>,
) -> Value {
    let owned = || sessions.iter().filter(|session| session.owned);
    let total = |count: fn(&Session) -> u64| owned().map(count).sum::<u64>();
    let listed: Vec<Value> = owned()
        .map(|session| {
            json!({"sessionID": session.id, "directory": session.directory, "title": session.title,
                "scanned": session.scanned, "tools": 0, "reasoning": 0, "skipped": session.skipped,
                "candidates": session.candidates, "judged": session.judged, "matchedMessages": session.matched,
                "prefilterBypassed": session.bypassed})
        })
        .collect();
    json!({"version": 1, "status": "ranked", "scanned": total(|session| session.scanned),
        "candidates": total(|session| session.candidates), "judged": total(|session| session.judged),
        "skipped": total(|session| session.skipped), "prefilterBypassed": total(|session| session.bypassed),
        "matchedSessions": owned().filter(|session| session.matched > 0).count(), "capped": !caps.is_empty(),
        "caps": caps, "exclusions": excluded, "hits": hits, "sessions": listed,
        "examinedBefore": examined, "cursor": cursor})
}

#[cfg(test)]
mod tests;
