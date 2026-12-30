//! Row selection of a filtered window, mirroring the filtered half of `navigation-store/scan.ts`:
//! each direction walks at most `FILTER_MAX_SCAN` rows and holds only the rows it keeps.
use super::{
    project::ReadError,
    storage::{MAX_SAFE_INTEGER, MESSAGE_LIMIT},
    window::{NavigationTarget, PAGE_SIZE},
    window_filter::WindowFilter,
    window_rows::{ScanStatus, SelectedRow, bytes_expr, select_side},
};
use rusqlite::{Connection, types::ValueRef};
use std::collections::HashSet;

pub(super) const FILTER_MAX_SCAN: usize = 16_384;

pub(super) struct FilteredSelection {
    pub(super) rows: Vec<SelectedRow>,
    /// Hidden rows returned only as empty shells that hold a cursor.
    pub(super) boundary: HashSet<i64>,
    pub(super) older: bool,
    pub(super) newer: bool,
}

struct Side {
    /// Kept rows in scan order, with whether the filter shows them.
    rows: Vec<(SelectedRow, bool)>,
    has_more: bool,
    last: Option<SelectedRow>,
}

pub(super) struct FilterScan<'a> {
    pub(super) conn: &'a Connection,
    pub(super) where_clause: &'a str,
    pub(super) session_id: &'a str,
    pub(super) boundary: Option<&'a str>,
    pub(super) split: bool,
    pub(super) filter: WindowFilter,
    pub(super) cancelled: &'a dyn Fn() -> bool,
}

impl FilterScan<'_> {
    fn error(&self, cause: &'static str) -> ReadError {
        if (self.cancelled)() { ReadError::Cancelled } else { ReadError::Fallback(cause) }
    }

    /// The keep expression. A row too large to evaluate within the reader's memory bound is shown.
    fn keep_sql(&self) -> String {
        let mut oversized = format!("type IN ('assistant','idle') AND octet_length(data)>{MESSAGE_LIMIT}");
        if self.split {
            oversized.push_str(&format!(
                " OR type='assistant' AND EXISTS (SELECT 1 FROM session_part p WHERE p.message_id=session_message.id \
                 AND p.session_id=session_message.session_id AND octet_length(p.data)>{MESSAGE_LIMIT})"
            ));
        }
        format!("CASE WHEN {oversized} THEN 1 ELSE {} END", self.filter.keep_sql(self.split))
    }

    fn side(
        &self,
        seq: Option<i64>,
        inclusive: bool,
        ascending: bool,
        limit: usize,
        must: Option<i64>,
    ) -> Result<Side, ReadError> {
        let op = match (ascending, inclusive) {
            (true, true) => ">=",
            (true, false) => ">",
            (false, true) => "<=",
            (false, false) => "<",
        };
        let clause = if seq.is_some() { format!("AND seq {op} ?") } else { String::new() };
        let dir = if ascending { "ASC" } else { "DESC" };
        let sql = format!(
            "SELECT id,type,seq,octet_length(data) AS bytes,{} AS keep FROM session_message \
             WHERE {} {clause} ORDER BY seq {dir} LIMIT ?",
            self.keep_sql(),
            self.where_clause
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|_| self.error("window_filter_prepare"))?;
        let mut params: Vec<rusqlite::types::Value> = vec![self.session_id.to_owned().into()];
        params.extend(self.boundary.map(|b| b.to_owned().into()));
        params.extend(seq.map(Into::into));
        // One row past the cap tells whether the walk stopped short.
        params.push((FILTER_MAX_SCAN as i64 + 1).into());
        let mut rows = stmt.query(rusqlite::params_from_iter(params)).map_err(|_| self.error("window_filter_query"))?;
        let mut side = Side { rows: Vec::new(), has_more: false, last: None };
        let mut scanned = 0;
        while let Some(row) = rows.next().map_err(|_| self.error("window_filter_step"))? {
            if (self.cancelled)() {
                return Err(ReadError::Cancelled);
            }
            if scanned == FILTER_MAX_SCAN {
                side.has_more = true;
                break;
            }
            scanned += 1;
            let col = |_: rusqlite::Error| ReadError::Fallback("window_filter_col");
            let seq: i64 = row.get(2).map_err(col)?;
            if !(0..=MAX_SAFE_INTEGER).contains(&seq) {
                return Err(ReadError::Fallback("window_seq_bounds"));
            }
            let bytes = match row.get_ref(3).map_err(col)? {
                ValueRef::Integer(b) if b >= 0 => b,
                ValueRef::Null => 0,
                _ => return Err(ReadError::Fallback("window_bytes_col")),
            };
            let keep: i64 = row.get(4).map_err(col)?;
            let text_col = |idx: usize| match row.get_ref(idx).map_err(col)? {
                ValueRef::Text(bytes) => {
                    std::str::from_utf8(bytes).map_err(|_| ReadError::Fallback("window_filter_col"))
                }
                _ => Err(ReadError::Fallback("window_filter_col")),
            };
            let id = text_col(0)?;
            let kind = text_col(1)?;
            if keep == 1 || must == Some(seq) {
                if side.rows.len() >= limit {
                    side.has_more = true;
                    if side.rows.is_empty() {
                        side.last = Some(SelectedRow { id: id.to_owned(), kind: kind.to_owned(), seq, bytes });
                    }
                    break;
                }
                side.rows.push((SelectedRow { id: id.to_owned(), kind: kind.to_owned(), seq, bytes }, keep == 1));
                side.last = None;
            } else if side.rows.is_empty() {
                if let Some(last) = &mut side.last {
                    last.id.clear();
                    last.id.push_str(id);
                    last.kind.clear();
                    last.kind.push_str(kind);
                    last.seq = seq;
                    last.bytes = bytes;
                } else {
                    side.last = Some(SelectedRow { id: id.to_owned(), kind: kind.to_owned(), seq, bytes });
                }
            }
        }
        Ok(side)
    }

    /// The session's first or last row, used when the filter shows nothing.
    fn end_row(&self, ascending: bool) -> Result<Option<SelectedRow>, ReadError> {
        let found = select_side(
            self.conn,
            self.where_clause,
            self.session_id,
            self.boundary,
            "",
            None,
            ascending,
            1,
            self.split,
            false,
            &mut 0,
            self.cancelled,
        )?;
        Ok(match found {
            ScanStatus::Ok(rows) => rows.into_iter().next(),
            ScanStatus::BlockedUnsupported => None,
        })
    }

    pub(super) fn select(
        &self,
        target: &NavigationTarget,
        sequence: Option<i64>,
    ) -> Result<FilteredSelection, ReadError> {
        let mut boundary = HashSet::new();
        let shown = |side: Vec<(SelectedRow, bool)>| side.into_iter().map(|(row, _)| row).collect::<Vec<_>>();
        let (mut rows, older, newer) = match target {
            NavigationTarget::Latest | NavigationTarget::Oldest => {
                let ascending = matches!(target, NavigationTarget::Oldest);
                let side = self.side(None, false, ascending, PAGE_SIZE as usize, None)?;
                let more = side.has_more;
                let mut rows = shown(side.rows);
                if !ascending {
                    rows.reverse();
                }
                if rows.is_empty() {
                    // One non-painted shell keeps a fully hidden session from looking empty.
                    let anchor = match side.last {
                        Some(last) if more => Some(last),
                        _ => self.end_row(ascending)?,
                    };
                    boundary.extend(anchor.as_ref().map(|row| row.seq));
                    rows.extend(anchor);
                }
                (rows, !ascending && more, ascending && more)
            }
            NavigationTarget::Around { .. } => {
                let prev = self.side(sequence, false, false, 80, None)?;
                let next = self.side(sequence, true, true, 120, sequence)?;
                let mut rows = shown(prev.rows);
                rows.reverse();
                rows.extend(shown(next.rows));
                (rows, prev.has_more, next.has_more)
            }
            NavigationTarget::Before { .. } => {
                let prev = self.side(sequence, false, false, 184, None)?;
                let next = self.side(sequence, true, true, 16, sequence)?;
                let mut rows = shown(prev.rows);
                if rows.is_empty()
                    && prev.has_more
                    && let Some(last) = prev.last
                {
                    boundary.insert(last.seq);
                    rows.push(last);
                }
                rows.reverse();
                boundary
                    .extend(next.rows.iter().find(|(r, keep)| Some(r.seq) == sequence && !keep).map(|(r, _)| r.seq));
                rows.extend(shown(next.rows));
                (rows, prev.has_more, next.has_more)
            }
            NavigationTarget::After { .. } => {
                let prev = self.side(sequence, true, false, 16, sequence)?;
                let next = self.side(sequence, false, true, 184, None)?;
                boundary
                    .extend(prev.rows.iter().find(|(r, keep)| Some(r.seq) == sequence && !keep).map(|(r, _)| r.seq));
                let mut rows = shown(prev.rows);
                rows.reverse();
                let mut later = shown(next.rows);
                if later.is_empty()
                    && next.has_more
                    && let Some(last) = next.last
                {
                    boundary.insert(last.seq);
                    later.push(last);
                }
                rows.extend(later);
                (rows, prev.has_more, next.has_more)
            }
        };
        if self.split {
            self.merged_bytes(&mut rows)?;
        }
        Ok(FilteredSelection { rows, boundary, older, newer })
    }

    /// Replaces the inline size of each selected row with its size including `session_part`.
    fn merged_bytes(&self, rows: &mut [SelectedRow]) -> Result<(), ReadError> {
        let sql = format!("SELECT {} FROM session_message raw WHERE +raw.session_id=? AND raw.id=?", bytes_expr(true));
        let mut stmt = self.conn.prepare(&sql).map_err(|_| self.error("window_filter_bytes_prepare"))?;
        for row in rows {
            if (self.cancelled)() {
                return Err(ReadError::Cancelled);
            }
            row.bytes = stmt
                .query_row(rusqlite::params![self.session_id, row.id], |r| r.get::<_, i64>(0))
                .map_err(|_| self.error("window_filter_bytes"))?;
        }
        Ok(())
    }
}
