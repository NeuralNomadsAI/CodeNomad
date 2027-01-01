//! Outline rows kept in memory per conversation, so a later read costs only what is new.
//! Held rows are served only after the database proves them, inside the read transaction.
use super::{
    binding::{EndpointKey, FileIdentity},
    layout::{LayoutMode, Omitted, OutlineEntry},
    project::ReadError,
    storage::{HeaderRead, HeaderRow, SqlScalar, read_headers_chunk},
};
use rusqlite::{Connection, params};
use std::{
    collections::{HashSet, VecDeque},
    mem::size_of,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};

/// Rows at the end that are read again after any write, on top of the newest assistant step.
const TAIL: usize = 64;
/// Held conversations may use this part of the machine's physical memory.
const MEMORY_SHARE: u64 = 128;

/// Changes with every write that can touch a conversation: OpenCode advances the session's
/// event sequence in the same transaction as its rows, and CodeNomad's prune and trim commit a
/// receipt with theirs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    events: i64,
    newest: i64,
    receipts: i64,
}

// `storageKey("pruning/receipt/")` of the bundled `codenomad` plugin. The rest of a key is
// a hash, so a prune of any conversation counts here.
pub(super) const PRUNING_RECEIPT_START: &str = "plugin:0063006f00640065006e006f006d00610064:pruning/receipt/";
pub(super) const PRUNING_RECEIPT_END: &str = "plugin:0063006f00640065006e006f006d00610064:pruning/receipt0";

impl Stamp {
    /// `None` when this database cannot prove anything, so nothing may be kept.
    fn read(conn: &Connection, session: &str) -> Option<Self> {
        let number = |sql: &str, args: &[&str]| {
            conn.prepare(sql).ok()?.query_row(rusqlite::params_from_iter(args), |r| r.get::<_, i64>(0)).ok()
        };
        Some(Self {
            events: number("SELECT seq FROM event_sequence WHERE aggregate_id=?", &[session])?,
            newest: number("SELECT coalesce(max(seq),-1) FROM session_message WHERE session_id=?", &[session])?,
            receipts: number(
                "SELECT count(*) FROM kv WHERE key>=? AND key<?",
                &[PRUNING_RECEIPT_START, PRUNING_RECEIPT_END],
            )?,
        })
    }
}

/// An [`OutlineEntry`] without what its header row already says.
#[derive(Debug)]
struct Body {
    tools: u32,
    reasoning: u32,
    text: u32,
    tool_name: Option<Arc<str>>,
    layout: Option<Arc<str>>,
    omitted: Option<Box<Omitted>>,
    tool_names: Option<Box<[Arc<str>]>>,
}

/// One conversation's rows, complete and in `seq` order up to `covered`.
#[derive(Debug)]
pub(super) struct Held {
    stamp: Option<Stamp>,
    split: bool,
    rows: Vec<HeaderRow>,
    bodies: Vec<Option<Body>>,
    covered: i64,
    /// `(limit, rows with seq <= limit)` counted under `stamp`, for the pages of one walk.
    counted: Option<(i64, i64)>,
    /// Tool names and layouts repeat; each is stored once.
    strings: HashSet<Arc<str>>,
}

impl Default for Held {
    fn default() -> Self {
        Self {
            stamp: None,
            split: false,
            rows: Vec::new(),
            bodies: Vec::new(),
            covered: -1,
            counted: None,
            strings: HashSet::new(),
        }
    }
}

fn count(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<i64, ReadError> {
    conn.prepare(sql).and_then(|mut s| s.query_row(args, |r| r.get(0))).map_err(|_| ReadError::Fallback("total_query"))
}

impl Held {
    /// Drops whatever the current database no longer proves. Call first in every read.
    pub(super) fn verify(
        &mut self,
        conn: &Connection,
        session: &str,
        split: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ReadError> {
        let stamp = Stamp::read(conn, session);
        // An interrupted query proves nothing either way.
        if cancelled() {
            return Err(ReadError::Cancelled);
        }
        if stamp.is_some() && stamp == self.stamp && split == self.split {
            return Ok(());
        }
        let proven = split == self.split
            && stamp.zip(self.stamp).is_some_and(|(now, then)| now.receipts == then.receipts)
            && self.keep_settled(conn, session)?;
        if !proven {
            *self = Self::default();
        }
        self.stamp = stamp;
        self.split = split;
        self.counted = None;
        Ok(())
    }

    /// Keeps the rows OpenCode can no longer rewrite: those before the newest assistant step.
    /// The count over the `seq` index proves none of them was deleted or added, and a committed
    /// revert, which deletes a suffix, keeps the rows before its boundary.
    fn keep_settled(&mut self, conn: &Connection, session: &str) -> Result<bool, ReadError> {
        let tail = self.rows.len().saturating_sub(TAIL);
        let cut = self.rows.iter().rposition(|r| r.kind == "assistant").map_or(tail, |step| step.min(tail));
        let Some(first_live) = self.rows.get(cut).map(|r| r.seq) else { return Ok(false) };
        let below = count(
            conn,
            "SELECT count(*) FROM session_message WHERE session_id=? AND seq<?",
            params![session, first_live],
        )?;
        let Ok(mut keep) = usize::try_from(below) else { return Ok(false) };
        if keep == 0 || keep > cut {
            return Ok(false);
        }
        let last = &self.rows[keep - 1];
        let same = count(
            conn,
            "SELECT count(*) FROM session_message WHERE id=? AND session_id=? AND seq=?",
            params![&*last.id, session, last.seq],
        )? == 1;
        let complete = keep == cut
            || count(
                conn,
                "SELECT count(*) FROM session_message WHERE session_id=? AND seq<=?",
                params![session, last.seq],
            )? == below;
        if !same || !complete {
            return Ok(false);
        }
        // After a suffix was deleted, the newest step left can be rewritten again.
        if keep < cut {
            keep = self.rows[..keep].iter().rposition(|r| r.kind == "assistant").unwrap_or(keep);
        }
        let Some(last) = keep.checked_sub(1).map(|at| &self.rows[at]) else { return Ok(false) };
        self.covered = last.seq;
        self.rows.truncate(keep);
        self.bodies.truncate(keep);
        // A streaming step leaves a new layout at every read.
        self.strings.retain(|s| Arc::strong_count(s) > 1);
        Ok(true)
    }

    /// Rows with `seq <= limit`, reading only the index past what is held.
    pub(super) fn total(&mut self, conn: &Connection, session: &str, limit: i64) -> Result<i64, ReadError> {
        let held = self.rows.partition_point(|r| r.seq <= limit) as i64;
        if limit <= self.covered {
            return Ok(held);
        }
        if let Some((at, total)) = self.counted
            && at == limit
        {
            return Ok(total);
        }
        let total = held
            + count(
                conn,
                "SELECT count(*) FROM session_message WHERE session_id=? AND seq>? AND seq<=?",
                params![session, self.covered, limit],
            )?;
        self.counted = Some((limit, total));
        Ok(total)
    }

    /// The last `seq` up to which the held rows are complete.
    pub(super) fn covered(&self) -> i64 {
        self.covered
    }

    /// Nothing held up to `after`, for a request that starts there.
    pub(super) fn start_at(after: i64) -> Self {
        Self { covered: after, ..Self::default() }
    }

    /// The held range of at most 512 rows in `(after, end]`, reading headers not yet held and
    /// none past `end`: a row beyond it cannot block or fail this read.
    pub(super) fn range(
        &mut self,
        stmt: &mut rusqlite::Statement<'_>,
        session: &str,
        split: bool,
        after: i64,
        end: i64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Result<std::ops::Range<usize>, HeaderRead>, ReadError> {
        let mut batch = Vec::new();
        while self.covered < end && self.rows.len() - self.rows.partition_point(|r| r.seq <= after) < 512 {
            match read_headers_chunk(stmt, session, self.covered, end, split, &mut batch, cancelled) {
                HeaderRead::Ok => {}
                HeaderRead::BlockedUnsupported => return Ok(Err(HeaderRead::BlockedUnsupported)),
                HeaderRead::Cancelled => return Err(ReadError::Cancelled),
                HeaderRead::Error(cause) => return Err(ReadError::Fallback(cause)),
            }
            self.covered = if batch.len() == 512 { batch[511].seq } else { end };
            self.bodies.extend(batch.iter().map(|_| None));
            self.rows.append(&mut batch);
        }
        let from = self.rows.partition_point(|r| r.seq <= after);
        let to = self.rows.partition_point(|r| r.seq <= end).min(from + 512);
        Ok(Ok(from..to.max(from)))
    }

    pub(super) fn rows(&self) -> &[HeaderRow] {
        &self.rows
    }

    pub(super) fn projected(&self, at: usize) -> bool {
        self.bodies[at].is_some()
    }

    fn intern(&mut self, value: &str) -> Arc<str> {
        if let Some(found) = self.strings.get(value) {
            return found.clone();
        }
        let value: Arc<str> = value.into();
        self.strings.insert(value.clone());
        value
    }

    /// Stores the projection of the row it belongs to.
    pub(super) fn keep(&mut self, entry: &OutlineEntry) -> Result<(), ReadError> {
        let at = self.rows.binary_search_by_key(&entry.seq, |r| r.seq).map_err(|_| ReadError::Fallback("row_order"))?;
        if *self.rows[at].id != *entry.id {
            return Err(ReadError::Fallback("row_order"));
        }
        let small = |n: usize| u32::try_from(n).map_err(|_| ReadError::Fallback("part_count"));
        let body = Body {
            tools: small(entry.tools)?,
            reasoning: small(entry.reasoning)?,
            text: small(entry.text)?,
            tool_name: entry.tool_name.as_deref().map(|s| self.intern(s)),
            layout: entry.layout.as_deref().map(|s| self.intern(s)),
            omitted: entry.omitted.clone().map(Box::new),
            tool_names: entry.tool_names.as_ref().map(|names| names.iter().map(|s| self.intern(s)).collect()),
        };
        self.bodies[at] = Some(body);
        Ok(())
    }

    pub(super) fn entry(&self, at: usize) -> Result<OutlineEntry, ReadError> {
        let (row, Some(body)) = (&self.rows[at], &self.bodies[at]) else {
            return Err(ReadError::Fallback("row_missing"));
        };
        let owned = |s: &Arc<str>| s.to_string();
        Ok(OutlineEntry {
            id: row.id.to_string(),
            seq: row.seq,
            kind: row.kind.to_owned(),
            tools: body.tools as usize,
            reasoning: body.reasoning as usize,
            text: body.text as usize,
            tool_name: body.tool_name.as_ref().map(owned),
            layout: body.layout.as_ref().map(owned),
            omitted: body.omitted.as_deref().cloned(),
            tool_names: body.tool_names.as_ref().map(|names| names.iter().map(owned).collect()),
        })
    }

    /// Heap bytes this conversation keeps.
    pub(super) fn weight(&self) -> usize {
        self.rows.capacity() * size_of::<HeaderRow>()
            + self.bodies.capacity() * size_of::<Option<Body>>()
            + self
                .rows
                .iter()
                .map(|r| match &r.time_updated {
                    SqlScalar::Text(text) => r.id.len() + text.len(),
                    _ => r.id.len(),
                })
                .sum::<usize>()
            + self
                .bodies
                .iter()
                .flatten()
                .map(|b| b.omitted.as_deref().map_or(0, size_of_val) + b.tool_names.as_deref().map_or(0, size_of_val))
                .sum::<usize>()
            + self.strings.capacity() * size_of::<Arc<str>>()
            // Each shared string carries its two reference counts.
            + self.strings.iter().map(|s| s.len() + 2 * size_of::<usize>()).sum::<usize>()
    }
}

/// A daemon generation and database file: another of either never sees these rows.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Source {
    pub(super) endpoint: EndpointKey,
    pub(super) path: PathBuf,
    pub(super) file_id: FileIdentity,
}

struct Slot {
    source: Source,
    session: String,
    mode: LayoutMode,
    held: Arc<Mutex<Held>>,
    weight: usize,
}

/// Least recently read first.
fn slots() -> &'static Mutex<VecDeque<Slot>> {
    static SLOTS: OnceLock<Mutex<VecDeque<Slot>>> = OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

/// Runs a read over the conversation's held rows, then trims the cache to its memory share.
/// A conversation being read by another request is read without them.
pub(super) fn with_held<T>(source: Source, session: &str, mode: LayoutMode, read: impl FnOnce(&mut Held) -> T) -> T {
    let held = {
        let mut slots = slots().lock().unwrap_or_else(|e| e.into_inner());
        // Rows of a replaced database would keep the old file open.
        slots.retain(|s| s.source.path != source.path || s.source.file_id == source.file_id);
        let found = slots.iter().position(|s| s.session == session && s.mode == mode && s.source == source);
        let slot = found.and_then(|at| slots.remove(at)).unwrap_or_else(|| Slot {
            source,
            session: session.to_owned(),
            mode,
            held: Default::default(),
            weight: 0,
        });
        let held = slot.held.clone();
        slots.push_back(slot);
        held
    };
    let (result, weight) = match held.try_lock() {
        Ok(mut rows) => {
            let result = read(&mut rows);
            if rows.stamp.is_none() {
                *rows = Held::default();
            }
            (result, rows.weight())
        }
        Err(_) => return read(&mut Held::default()),
    };
    let mut slots = slots().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = slots.iter_mut().find(|s| Arc::ptr_eq(&s.held, &held)) {
        slot.weight = weight + size_of::<Slot>();
    }
    trim(&mut slots, memory_budget());
    result
}

fn trim(slots: &mut VecDeque<Slot>, budget: usize) {
    // A conversation that outgrew the whole budget is dropped at the end of that page, without
    // evicting the others; the rest of its walk finds nothing held and keeps nothing. Its peak is
    // the budget plus the rows of one request: two pages at most.
    slots.retain(|s| s.weight <= budget);
    let mut total: usize = slots.iter().map(|s| s.weight).sum();
    while total > budget
        && let Some(oldest) = slots.pop_front()
    {
        total -= oldest.weight;
    }
}

/// Forgets every conversation read from a database whose binding is no longer trusted.
pub(super) fn forget(endpoint: &EndpointKey, path: &Path) {
    slots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|s| !(&s.source.endpoint == endpoint && s.source.path == path));
}

fn memory_budget() -> usize {
    static BUDGET: OnceLock<usize> = OnceLock::new();
    // Unknown memory counts as 4 GiB.
    *BUDGET.get_or_init(|| usize::try_from(physical_memory().unwrap_or(4 << 30) / MEMORY_SHARE).unwrap_or(usize::MAX))
}

#[cfg(windows)]
fn physical_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: an all-zero `MEMORYSTATUSEX` is valid; it then carries its own size.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is writable.
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.ullTotalPhys)
}

#[cfg(unix)]
fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` only reads a system constant.
    let (pages, size) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
    u64::try_from(pages).ok()?.checked_mul(u64::try_from(size).ok()?)
}
