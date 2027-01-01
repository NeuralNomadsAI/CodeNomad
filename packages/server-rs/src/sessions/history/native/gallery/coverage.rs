//! The messages a proof covers and the generation notices around them (`coverage` in
//! `assets-gallery-proof.ts`).
use super::super::{
    project::ReadError,
    storage::{MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    window_rows::bytes_expr,
};
use super::{
    NOTICE_ROW_LIMIT, Reader,
    paths::Paths,
    summary::{Call, Message, is_image_tool},
};
use rusqlite::{Row as SqlRow, params_from_iter, types::Value as Sql, types::ValueRef};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub(super) const LOOKBACK_MESSAGES: usize = 32;
pub(super) const LOOKBACK_BYTES: i64 = 32 * 1024 * 1024;
const NOTICE_CAP: usize = 4096;

fn is_line_sep(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn match_saved(body: &str) -> Option<(&str, &str)> {
    const PREFIX: &str = "Saved image: ";
    let mut from = 0;
    while let Some(rel) = body[from..].find(PREFIX) {
        let start = from + rel + PREFIX.len();
        let rest = &body[start..];
        let line_len = rest.find(is_line_sep).unwrap_or(rest.len());
        let line = &rest[..line_len];
        for (pos, _) in line.rmatch_indices(" (") {
            if pos == 0 {
                continue;
            }
            let tail = &body[start + pos + 2..];
            if let Some(close) = tail.find(['(', ')'])
                && close > 0
                && tail.as_bytes()[close] == b')'
            {
                return Some((&line[..pos], &tail[..close]));
            }
        }
        from = start;
    }
    None
}

fn match_named(body: &str) -> Option<&str> {
    const PREFIX: &str = "Saved image: ";
    let mut from = 0;
    while let Some(rel) = body[from..].find(PREFIX) {
        let start = from + rel + PREFIX.len();
        let rest = &body[start..];
        let line_len = rest.find(is_line_sep).unwrap_or(rest.len());
        let line = &rest[..line_len];
        if let Some((pos, _)) = line.rmatch_indices(" (").next()
            && pos > 0
        {
            return Some(&line[..pos]);
        }
        from = start;
    }
    None
}

/// The messages already summarized, by ID.
pub(super) type Preloaded = HashMap<String, Rc<Message>>;

#[derive(Clone, Copy)]
pub(super) struct Row {
    pub(super) seq: i64,
    pub(super) bytes: i64,
    pub(super) projectable: bool,
}

/// A synthetic message telling how an image job ended.
pub(super) struct Notice {
    pub(super) seq: i64,
    pub(super) time: f64,
    pub(super) job: String,
    pub(super) state: Option<String>,
    pub(super) stem: Option<String>,
    /// The file a completed notice names, normalized.
    pub(super) file: Option<String>,
    pub(super) model: Option<String>,
}

impl Notice {
    /// `sameFile` of the file the notice names and `file`, both normalized.
    pub(super) fn names(&self, paths: &Paths, file: &str) -> bool {
        self.file.as_deref().is_some_and(|named| paths.same(named, file))
    }
}

pub(super) struct Coverage {
    /// The lowest `seq` covered, `i64::MAX` when nothing is.
    pub(super) floor: i64,
    /// The first newer message left unchecked, `i64::MAX` when there is none.
    pub(super) first_unseen: i64,
    reached_start: bool,
    /// The rows at and below the top, newest first.
    scanned: Vec<Row>,
    /// Those and the newer ones checked, newest first.
    pub(super) rows: Vec<Row>,
    pub(super) calls: Vec<Rc<Call>>,
    pub(super) notices: Vec<Notice>,
    /// The `seq` and time of the synthetic rows too large or invalid to decode.
    pub(super) undecoded: Vec<(i64, f64)>,
    pub(super) capped: bool,
}

impl Coverage {
    /// The lowest `seq` of an item's range: its own message and the 31 assistant ones before it,
    /// within 32 MiB.
    pub(super) fn floor_for(&self, seq: i64) -> i64 {
        let Some(start) = self.scanned.iter().position(|row| row.seq == seq) else { return i64::MAX };
        let (mut bytes, mut last) = (0, seq);
        for index in start..start + LOOKBACK_MESSAGES {
            let Some(row) = self.scanned.get(index) else {
                return if self.reached_start { 0 } else { i64::MAX };
            };
            if bytes + row.bytes > LOOKBACK_BYTES {
                return last;
            }
            bytes += row.bytes;
            last = row.seq;
        }
        last
    }

    /// The last notice past `top` naming a file that a Code Mode call here writes.
    fn reach(&self, top: i64) -> i64 {
        let code_calls = self.calls.iter().filter(|call| call.index.is_some());
        let stems: HashSet<&str> = code_calls.filter_map(|call| call.stem.as_deref()).collect();
        let named = |notice: &&Notice| notice.stem.as_deref().is_some_and(|stem| stems.contains(stem));
        self.notices.iter().filter(named).map(|notice| notice.seq).fold(top, i64::max)
    }
}

fn text<'r>(row: &'r SqlRow<'_>, at: usize) -> Result<Option<&'r str>, ReadError> {
    match row.get_ref(at) {
        Ok(ValueRef::Text(bytes)) => {
            std::str::from_utf8(bytes).map(Some).map_err(|_| ReadError::Fallback("gallery_utf8"))
        }
        Ok(_) => Ok(None),
        Err(_) => Err(ReadError::Fallback("gallery_notice_column")),
    }
}

impl Reader<'_> {
    /// The preloaded messages and up to 32 older assistant ones within 32 MiB, with the notices from
    /// the lowest of them to `through`. `recent`, the coverage at `through`, already holds the newer
    /// messages.
    pub(super) fn coverage(
        &mut self,
        top: i64,
        through: i64,
        preloaded: &Preloaded,
        recent: Option<&Coverage>,
    ) -> Result<Coverage, ReadError> {
        let limit = preloaded.len() + LOOKBACK_MESSAGES;
        let size = bytes_expr(self.gallery.split);
        let rows = self.assistants(&size, "AND seq<=? ORDER BY seq DESC LIMIT ?", &[top, limit as i64])?;
        let (mut scanned, mut calls) = (Vec::new(), Vec::new());
        let (mut budget, mut stopped) = (0, false);
        for stored in &rows {
            self.gallery.check()?;
            let message = match preloaded.get(&stored.id) {
                Some(message) => message.clone(),
                None => {
                    if stored.bytes > MESSAGE_LIMIT || budget + stored.bytes > LOOKBACK_BYTES {
                        stopped = true;
                        break;
                    }
                    budget += stored.bytes;
                    Rc::new(self.load(stored)?)
                }
            };
            scanned.push(Row { seq: stored.seq, bytes: stored.bytes, projectable: message.projectable });
            calls.extend(message.calls.iter().cloned());
        }
        let reached_start = !stopped
            && match rows.last() {
                Some(last) if rows.len() >= limit => self.assistants("0", "AND seq<? LIMIT 1", &[last.seq])?.is_empty(),
                _ => true,
            };
        let floor = if reached_start { 0 } else { scanned.last().map_or(i64::MAX, |row: &Row| row.seq) };
        let mut coverage = Coverage {
            floor,
            first_unseen: i64::MAX,
            reached_start,
            rows: scanned.clone(),
            scanned,
            calls,
            notices: Vec::new(),
            undecoded: Vec::new(),
            capped: false,
        };
        self.read_notices(&mut coverage, through)?;
        // A newer page may hold a retry whose notice shows here: check as far as the last one.
        if !coverage.capped && top < through {
            let until = coverage.reach(top);
            if until > top {
                match recent {
                    None => coverage.first_unseen = self.intervening(top, until, &mut coverage)?,
                    Some(recent) if recent.floor > top => coverage.first_unseen = top + 1,
                    Some(recent) => {
                        let between = |seq: i64| seq > top && seq <= until;
                        coverage.rows.extend(recent.rows.iter().filter(|row| between(row.seq)).copied());
                        coverage.calls.extend(recent.calls.iter().filter(|call| between(call.seq)).cloned());
                    }
                }
            }
        }
        coverage.rows.sort_by_key(|row| Reverse(row.seq));
        Ok(coverage)
    }

    /// The image notices from the coverage's floor to `through`. SQLite decodes the rows of at most
    /// 64 KiB, as the plugin's query does.
    fn read_notices(&self, coverage: &mut Coverage, through: i64) -> Result<(), ReadError> {
        let decoded = |field: &str| format!("CASE WHEN ok THEN json_extract(data,'{field}') END");
        let sql = format!(
            "SELECT seq,time_created,ok,{},{},{},{},CASE WHEN ok THEN substr(json_extract(data,'$.text'),1,4096) END \
             FROM (SELECT seq,time_created,data,CASE WHEN length(CAST(data AS BLOB))<={NOTICE_ROW_LIMIT} \
             THEN json_valid(data) ELSE 0 END AS ok FROM session_message \
             WHERE session_id=? AND type='synthetic' AND seq>=? AND seq<=?{} ORDER BY seq ASC LIMIT {})",
            decoded("$.metadata.source"),
            decoded("$.metadata.jobID"),
            decoded("$.metadata.state"),
            decoded("$.metadata.path"),
            self.gallery.before(),
            NOTICE_CAP + 1
        );
        let mut params = vec![
            Sql::from(self.gallery.session_id.to_owned()),
            Sql::from(coverage.floor.min(MAX_SAFE_INTEGER)),
            Sql::from(through),
        ];
        params.extend(self.gallery.boundary.map(|id| Sql::from(id.to_owned())));
        let failed = |_| self.gallery.failed("gallery_notices");
        let mut statement = self.gallery.conn.prepare(&sql).map_err(failed)?;
        let mut rows = statement.query(params_from_iter(params)).map_err(failed)?;
        let mut count = 0;
        while let Some(row) = rows.next().map_err(failed)? {
            self.gallery.check()?;
            if count == NOTICE_CAP {
                coverage.capped = true;
                break;
            }
            count += 1;
            let seq: i64 = row.get(0).map_err(failed)?;
            let time: f64 = row.get(1).map_err(failed)?;
            if row.get::<_, Option<i64>>(2).map_err(failed)? != Some(1) {
                coverage.undecoded.push((seq, time));
                continue;
            }
            let source = text(row, 3)?;
            let Some(job) = text(row, 4)?.filter(|_| is_image_tool(source)) else {
                continue;
            };
            let state = text(row, 5)?;
            let stem = text(row, 6)?.and_then(|stem| self.paths.norm(stem).ok());
            let body = text(row, 7)?.unwrap_or("");
            let saved = match_saved(body);
            let named = saved.map(|(path, _)| path).or_else(|| match_named(body));
            let mut file = None;
            if state == Some("completed")
                && let Some(named) = named
                && let Some(stem) = &stem
                && self.paths.is_absolute(named)
                && self.paths.stem_of(named).ok().as_ref() == Some(stem)
            {
                file = self.paths.normalize(named).ok();
            }
            coverage.notices.push(Notice {
                seq,
                time,
                job: job.to_owned(),
                state: state.map(str::to_owned),
                stem,
                file,
                model: saved.map(|(_, model)| model.to_owned()),
            });
        }
        Ok(())
    }

    /// On a continuation, up to 32 newer assistant messages that pair the notices after `top`.
    /// Returns the first one left unchecked, `i64::MAX` when there is none.
    fn intervening(&mut self, top: i64, until: i64, coverage: &mut Coverage) -> Result<i64, ReadError> {
        let size = if self.gallery.split { bytes_expr(true) } else { "octet_length(data)".to_owned() };
        let tail = "AND seq>? AND seq<=? ORDER BY seq LIMIT ?";
        let rows = self.assistants(&size, tail, &[top, until, LOOKBACK_MESSAGES as i64 + 1])?;
        let mut total = 0;
        for (at, stored) in rows.iter().enumerate() {
            self.gallery.check()?;
            if at == LOOKBACK_MESSAGES || stored.bytes > MESSAGE_LIMIT || total + stored.bytes > LOOKBACK_BYTES {
                return Ok(stored.seq);
            }
            total += stored.bytes;
            let message = self.load(stored)?;
            if !message.projectable {
                return Ok(stored.seq);
            }
            coverage.calls.extend(message.calls);
            coverage.rows.push(Row { seq: stored.seq, bytes: stored.bytes, projectable: true });
        }
        Ok(i64::MAX)
    }
}

#[cfg(test)]
mod tests {
    use super::{match_named, match_saved};

    #[test]
    fn saved_image_matchers_preserve_greedy_line_and_paren_semantics() {
        assert_eq!(match_saved("Saved image: /a/foo (bar) (model-1)"), Some(("/a/foo (bar)", "model-1")));
        assert_eq!(match_saved("Saved image: /a/foo (bar) (unclosed"), Some(("/a/foo", "bar")));
        assert_eq!(match_named("Saved image: /a/foo (bar) (unclosed"), Some("/a/foo (bar)"));
        assert_eq!(match_saved("Saved image: /a/foo (a(b))"), None);
        assert_eq!(match_named("Saved image: /a/foo (a(b))"), Some("/a/foo"));
        assert_eq!(match_saved("Saved image: /a/foo ()"), None);
        assert_eq!(match_named("Saved image: /a/foo ()"), Some("/a/foo"));
        assert_eq!(match_saved("Saved image: (m)"), None);
        assert_eq!(match_named("Saved image: (m)"), None);
        assert_eq!(match_saved("Saved image:  (m)"), None);
        assert_eq!(match_named("Saved image:  (m)"), None);
        assert_eq!(match_saved("Saved image: /a (m1\nm2)"), Some(("/a", "m1\nm2")));
        assert_eq!(match_saved("Saved image: bad\u{2028}Saved image: /b (m)"), Some(("/b", "m")));
        assert_eq!(match_saved("Saved image: bad\u{2029}Saved image: /c (m2)"), Some(("/c", "m2")));
        assert_eq!(match_saved("Saved image: /a (unclosed\nSaved image: /b (m)"), Some(("/b", "m")));
    }
}
