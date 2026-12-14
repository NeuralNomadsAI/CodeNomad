//! Demand generations, suspended reading, pagination and authoritative snapshots.
use super::{Input, authentication::expire_reading, demand};
use crate::{
    Receiver, Sender, Wake,
    backend::{Backend, ColdPlacementChanged, HistoryFence, PrefetchedWindowOutcome, WindowFence},
    content::{self, Part, TextProvenance},
    history,
    runtime::Instant,
    stream,
    transport::{Event, HistoryEdge, publish},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque, hash_map::DefaultHasher},
    hash::Hasher,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
    time::Duration,
};

pub(super) const SETTLEMENT_BACKOFF_MS: [u64; 6] = [100, 200, 400, 800, 1600, 2500];
pub(super) const EXECUTION_SETTLEMENT_ATTEMPTS: u8 = SETTLEMENT_BACKOFF_MS.len() as u8 + 1;
const READ_RETRY_BACKOFF_MS: [u64; 4] = [150, 300, 600, 1200];
pub(super) const REPAIR_COOLDOWN: Duration = Duration::from_millis(750);

pub(super) fn settlement_delay(attempt: u8) -> Option<Duration> {
    attempt
        .checked_sub(1)
        .and_then(|idx| SETTLEMENT_BACKOFF_MS.get(usize::from(idx)))
        .map(|&ms| Duration::from_millis(ms))
}

pub(super) enum Turn {
    Process,
    Next,
    Stop,
    AuthenticationExpired,
}

pub(super) struct Reader {
    pub(super) active_reader: bool,
    anchored: Option<demand::Target>,
    pub(super) historical: bool,
    pub(super) resident: Vec<history::Row>,
    pub(super) totals: history::RowTotals,
    pub(super) known: HashSet<String>,
    pub(super) owed: HashSet<(String, usize)>,
    pub(super) owed_tools: HashMap<(String, String), u8>,
    pub(super) owed_synthetics: HashMap<String, (u8, usize)>,
    pub(super) frozen_tools: HashMap<(String, String), u64>,
    pub(super) execution_settlement: u8,
    pub(super) execution_ended_at: Option<u64>,
    pub(super) seen: Seen,
    first: Option<String>,
    older: Option<Value>,
    newer: Option<Value>,
    pub(super) last_repair_at: Option<Instant>,
    pub(super) read_retries: u8,
    pub(super) settlement_reads: u8,
    pub(super) dirty: bool,
    pub(super) parked: bool,
    pub(super) quiet: Instant,
    pub(super) generation: u64,
    pub(super) initial: bool,
    pub(super) initial_window: Option<InitialWindow>,
    pub(super) cold_start: bool,
    cold_preview_sent: bool,
    pub(super) busy: bool,
    pub(super) terminal: bool,
    pub(super) fence: u64,
    pub(super) overlap_fence: Option<u64>,
    pub(super) overlap_snapshot_ids: HashSet<String>,
    pub(super) streaming_reconcile: bool,
    pub(super) inbox: Vec<crate::inbox::QueuedPrompt>,
    pub(super) inbox_dirty: bool,
    pub(super) inbox_supported: bool,
    pub(super) inbox_published: bool,
    pub(super) inbox_retries: u8,
    pub(super) inbox_overlap_repairs: u8,
    pub(super) inbox_version: u64,
    pub(super) inbox_sync_epoch: u64,
    pub(super) inbox_quiet: Instant,
    inbox_flight: Option<(u64, u64, u64, Sender<()>)>,
}

impl Reader {
    pub(super) fn latest_snapshot_pending(&self) -> bool {
        self.anchored == Some(demand::Target::JumpLatest)
    }

    pub(super) fn schedule_repair(&mut self) -> bool {
        self.schedule_repair_at(Instant::now(), false)
    }

    pub(super) fn schedule_repair_at(&mut self, now: Instant, override_reconcile: bool) -> bool {
        let was_reconcile = override_reconcile && std::mem::take(&mut self.streaming_reconcile);
        if self.dirty && !was_reconcile {
            return false;
        }
        let soon = now + Duration::from_millis(100);
        let target = match self.last_repair_at {
            Some(last) => (last + REPAIR_COOLDOWN).max(soon),
            None => soon,
        };
        self.last_repair_at = Some(target);
        if !self.dirty || self.quiet > target {
            self.quiet = target;
        }
        self.dirty = true;
        true
    }

    pub(super) fn request_latest_resync(&mut self) {
        if self.resident.len() > 1 {
            self.first = None;
        }
        self.schedule_repair_at(Instant::now(), true);
    }

    pub(super) fn replace_resident(&mut self, rows: Vec<history::Row>) {
        self.totals = history::RowTotals::of_rows(&rows);
        self.resident = rows;
    }

    pub(super) fn clear_resident(&mut self) {
        self.resident.clear();
        self.totals = history::RowTotals::default();
    }

    pub(super) fn push_resident_checked(&mut self, row: history::Row) -> bool {
        if self.resident.len() >= history::MAX_ROWS {
            return false;
        }
        let next = self.totals.add(history::RowTotals::of_row(&row));
        if next.within_limits().is_err() {
            return false;
        }
        self.totals = next;
        self.resident.push(row);
        true
    }

    pub(super) fn new() -> Self {
        Self {
            active_reader: true,
            anchored: None,
            historical: false,
            resident: Vec::new(),
            totals: history::RowTotals::default(),
            known: HashSet::new(),
            owed: HashSet::new(),
            owed_tools: HashMap::new(),
            owed_synthetics: HashMap::new(),
            frozen_tools: HashMap::new(),
            execution_settlement: 0,
            execution_ended_at: None,
            seen: Seen::new(),
            first: None,
            older: None,
            newer: None,
            last_repair_at: None,
            read_retries: 0,
            settlement_reads: 0,
            dirty: true,
            parked: false,
            quiet: Instant::now(),
            generation: 0,
            initial: true,
            initial_window: None,
            cold_start: false,
            cold_preview_sent: false,
            busy: false,
            terminal: false,
            fence: 0,
            overlap_fence: None,
            overlap_snapshot_ids: HashSet::new(),
            streaming_reconcile: false,
            inbox: Vec::new(),
            inbox_dirty: true,
            inbox_supported: true,
            inbox_published: false,
            inbox_retries: 0,
            inbox_overlap_repairs: 0,
            inbox_version: 0,
            inbox_sync_epoch: 0,
            inbox_quiet: Instant::now(),
            inbox_flight: None,
        }
    }

    pub(super) fn has_inbox_flight(&self) -> bool {
        self.inbox_flight.is_some()
    }

    pub(super) fn stream_opened(&mut self, immediate: bool) {
        self.dirty = true;
        self.unpark();
        self.last_repair_at = None;
        self.quiet = Instant::now()
            + if immediate {
                Duration::ZERO
            } else {
                Duration::from_millis(100)
            };
        self.schedule_inbox_sync(Duration::from_millis(100));
    }

    pub(super) fn invalidate_inbox_flight(&mut self) {
        self.inbox_version = self.inbox_version.wrapping_add(1);
        if let Some((_, _, _, cancel)) = self.inbox_flight.take() {
            cancel.close();
        }
    }

    pub(super) fn schedule_inbox_sync(&mut self, delay: Duration) {
        self.invalidate_inbox_flight();
        self.inbox_published = false;
        self.inbox_dirty = self.active_reader;
        self.inbox_supported = true;
        self.inbox_retries = 0;
        self.inbox_quiet = Instant::now() + delay;
    }

    pub(super) fn inbox_deadline(
        &self,
        opened: bool,
        wire: &stream::State,
        reading: Option<&ReadingLane>,
    ) -> Option<Instant> {
        (self.active_reader
            && reading.is_none_or(|reading| !reading.demand.is_closed())
            && self.inbox_dirty
            && self.inbox_supported
            && opened
            && wire.upstream.load(SeqCst)
            && !wire.is_stream_closed()
            && !wire.is_placement_changed()
            && wire.inbox.applied_caught_up()
            && self.inbox_flight.is_none())
        .then_some(self.inbox_quiet)
    }

    pub(super) fn demand(&mut self, reading: Option<&ReadingLane>) {
        if let Some(reading) = reading {
            let want = reading.demand.current();
            let closed = reading.demand.is_closed();
            if want.generation != self.generation || (closed && self.active_reader) {
                self.initial_window = None;
                self.generation = want.generation;
                self.active_reader = !closed && want.target.is_some();
                self.anchored = if closed { None } else { want.target };
                self.historical = false;
                self.clear_resident();
                self.known = HashSet::new();
                self.owed = HashSet::new();
                self.owed_tools = HashMap::new();
                self.owed_synthetics = HashMap::new();
                self.frozen_tools = HashMap::new();
                if !self.active_reader {
                    self.execution_settlement = 0;
                    self.execution_ended_at = None;
                }
                self.seen.clear();
                self.first = None;
                self.older = None;
                self.newer = None;
                self.last_repair_at = None;
                self.read_retries = 0;
                self.settlement_reads = 0;
                self.dirty = self.active_reader;
                self.parked = false;
                self.quiet = Instant::now();
                self.overlap_fence = None;
                self.overlap_snapshot_ids.clear();
                self.streaming_reconcile = false;
                self.inbox.clear();
                self.invalidate_inbox_flight();
                self.inbox_published = false;
                self.inbox_supported = true;
                self.inbox_dirty = self.active_reader;
                self.inbox_retries = 0;
                self.inbox_overlap_repairs = 0;
                self.inbox_quiet = Instant::now();
            }
        }
    }

    pub(super) fn unpark(&mut self) {
        self.parked = false;
        self.read_retries = 0;
    }

    pub(super) fn clear_window(&mut self) {
        self.historical = false;
        self.anchored = None;
        self.first = None;
        self.older = None;
        self.newer = None;
        self.clear_resident();
        self.known.clear();
        self.owed.clear();
        self.owed_tools.clear();
        self.frozen_tools.clear();
        self.execution_settlement = 0;
        self.execution_ended_at = None;
        self.overlap_fence = None;
        self.overlap_snapshot_ids.clear();
        self.streaming_reconcile = false;
    }

    pub(super) fn clear_window_on_revert(&mut self) {
        self.historical = false;
        if self.anchored != Some(demand::Target::Oldest) {
            self.anchored = None;
        }
        self.clear_resident();
        self.first = None;
        self.older = None;
        self.newer = None;
        self.known.clear();
        self.owed.clear();
        self.owed_tools.clear();
        self.frozen_tools.clear();
        self.execution_settlement = 0;
        self.execution_ended_at = None;
        self.overlap_fence = None;
        self.overlap_snapshot_ids.clear();
        self.streaming_reconcile = false;
        self.schedule_inbox_sync(Duration::ZERO);
    }

    pub(super) fn next_sync_at(
        &self,
        opened: bool,
        wire: &stream::State,
        reading: Option<&ReadingLane>,
    ) -> Option<Instant> {
        (self.active_reader
            && reading.is_none_or(|reading| !reading.demand.is_closed())
            && self.dirty
            && !self.parked
            && self.anchored != Some(demand::Target::AwaitAnchor)
            && opened
            && wire.upstream.load(SeqCst)
            && !wire.is_stream_closed()
            && !wire.is_placement_changed()
            && !self.historical)
            .then_some(self.quiet)
    }

    pub(super) async fn sync(
        &mut self,
        lane: &Lane<'_>,
        opened: bool,
        connection_lost: &mut bool,
    ) -> history::Result<Turn> {
        let Lane {
            backend,
            reading,
            rx,
            wire,
            out,
            wake,
        } = *lane;
        if self
            .next_sync_at(opened, wire, reading)
            .is_some_and(|quiet| Instant::now() >= quiet)
            && (rx.is_empty() || reading.is_some() && self.latest_snapshot_pending())
        {
            let stamp = wire.version.load(SeqCst);
            let revision = wire.history_revision.load(SeqCst);
            let execution_revision = wire.execution_revision.load(SeqCst);
            let oldest = self.anchored == Some(demand::Target::Oldest);
            let explicit_endpoint = oldest || self.latest_snapshot_pending();
            let preview_tail = reading.is_some() && self.latest_snapshot_pending();
            let navigation_fence = (oldest || preview_tail).then(|| backend.history_fence());
            let interruption = wire.interruption_revision.load(SeqCst);
            let mut shown_tail = false;
            let mut auth_expired = false;
            let mut status_cancelled = false;
            let historical_target = matches!(
                self.anchored,
                Some(demand::Target::Around(_) | demand::Target::Oldest)
            );
            let cold = !historical_target && !preview_tail;
            let cold_boundary =
                (self.initial && self.cold_start && cold).then(|| backend.history_fence());
            let initial_window = self.initial_window.take().filter(|_| cold);
            let mut reused = false;
            let mut cold_fence = None;
            let snapshot = async {
                if let Some(window) = &initial_window
                    && let Some(page) = window.read(backend, wake).await?
                {
                    reused = true;
                    return Ok((page, Default::default()));
                }
                if cold_boundary.is_some() {
                    cold_fence = backend.history_fence().watch_window();
                    backend
                        .cold_latest()
                        .await
                        .map(|page| (page, Default::default()))
                } else if preview_tail {
                    let (mut page, errors) = backend
                        .read_window(serde_json::json!({"kind":"latest"}))
                        .await?;
                    if let Some(fence) = navigation_fence.as_ref()
                        && !page.rows.is_empty()
                        && wire.history_current(revision)
                    {
                        shown_tail = reader_event(
                            reading,
                            self.generation,
                            out,
                            wake,
                            Event::ReaderNavigation {
                                page: page.clone(),
                                version: stamp,
                                fence: fence.clone(),
                                preview: true,
                            },
                        )
                        .await;
                    }
                    // The display can survive live deltas; the status read must yield to the
                    // reducer so permission and execution events are not held behind it.
                    let Some(status) = read_fenced(
                        backend,
                        reading,
                        self.generation,
                        wire,
                        Fence::Live(stamp),
                        backend.read_running(&mut page),
                    )
                    .await
                    else {
                        status_cancelled = true;
                        return Ok((page, errors));
                    };
                    match status {
                        Ok(()) => {}
                        Err(PageFailure::Read(error)) => return Err(error),
                        Err(PageFailure::AuthenticationExpired) => {
                            auth_expired = true;
                            return Ok((page, errors));
                        }
                        Err(PageFailure::StreamClosed) => {
                            status_cancelled = true;
                            return Ok((page, errors));
                        }
                    }
                    Ok((page, errors))
                } else if let Some(target) = &self.anchored {
                    backend.reading_window(target).await
                } else if self.initial && backend.fresh_mode {
                    backend.empty().await.map(|page| (page, Default::default()))
                } else {
                    backend
                        .restore(self.first.as_deref())
                        .await
                        .map(|page| (page, Default::default()))
                }
            };
            let Some(snapshot) = read_fenced(
                backend,
                reading,
                self.generation,
                wire,
                if preview_tail {
                    Fence::Navigation(revision, interruption)
                } else if let Some(boundary) = &cold_boundary {
                    Fence::Cold { revision, boundary }
                } else {
                    Fence::History(revision)
                },
                snapshot,
            )
            .await
            else {
                return Ok(Turn::Next);
            };
            if auth_expired {
                expire_reading(reading, wire, out).await;
                return Ok(Turn::AuthenticationExpired);
            }
            let quiescent = |page: &history::Page| {
                if reused || cold_fence.is_some() {
                    let fence = if reused {
                        initial_window.as_ref().map(|window| &window.fence)
                    } else {
                        cold_fence.as_ref()
                    };
                    wire.history_current(revision)
                        && wire.execution_revision.load(SeqCst) == execution_revision
                        && fence.is_some_and(WindowFence::is_current)
                } else if historical_target && page.newer.is_some() {
                    wire.history_current(revision)
                } else {
                    !status_cancelled
                        && wire.valid(stamp)
                        && rx.is_empty()
                        && cold_fence.as_ref().is_none_or(|fence| fence.is_current())
                }
            };
            let streaming_admitted = |page: &history::Page| {
                !historical_target
                    && !preview_tail
                    && !status_cancelled
                    && wire.history_current(revision)
                    && cold_boundary.as_ref().is_none_or(HistoryFence::is_current)
                    && page.newer.is_none()
            };
            match snapshot {
                Ok((mut page, errors)) if quiescent(&page) || streaming_admitted(&page) => {
                    let is_quiescent = quiescent(&page);
                    // Check server HTTP settlement on raw rows before merging SSE terminal state.
                    self.owed_tools
                        .retain(|(id, call), _| !tool_settled(&page.rows, id, call));
                    let raw_known: HashSet<&str> =
                        page.rows.iter().map(|r| r.id.as_str()).collect();
                    // Only the prefix before a shared live-window boundary was evicted.
                    // Missing rows after it may still be waiting for persistence.
                    if !self.owed.is_empty()
                        && page.newer.is_none()
                        && let Some(older) = &page.older
                        && let Some(first) = page.rows.first()
                        && older["messageID"] == first.id
                        && let Some(start) = self.resident.iter().position(|r| r.id == first.id)
                        && start > 0
                        && history::order_consistent(&self.resident, &page.rows)
                    {
                        let evicted: HashSet<&str> = self.resident[..start]
                            .iter()
                            .map(|r| r.id.as_str())
                            .collect();
                        self.owed.retain(|(id, _)| !evicted.contains(id.as_str()));
                    }
                    self.frozen_tools.retain(|(id, call), _| {
                        raw_known.contains(id.as_str()) && !tool_settled(&page.rows, id, call)
                    });
                    if self.execution_settlement > 0
                        && !page.running
                        && !(self.anchored.is_some() && page.newer.is_some())
                    {
                        self.execution_settlement = 0;
                        let ended_at = self.execution_ended_at.take();
                        let turn_start = page
                            .rows
                            .iter()
                            .rposition(|r| r.role == "user")
                            .map_or(0, |idx| idx + 1);
                        for row in &page.rows[turn_start..] {
                            for part in &row.parts {
                                if let Part::Tool(tool) = part
                                    && matches!(
                                        tool.status.as_str(),
                                        "pending" | "streaming" | "running"
                                    )
                                {
                                    let key = (row.id.clone(), tool.id.clone());
                                    if self.owed_tools.len() < 64 {
                                        self.owed_tools.entry(key.clone()).or_insert(0);
                                    }
                                    if let Some(ts) = ended_at
                                        .filter(|&ts| tool.started.is_none_or(|start| start <= ts))
                                        .or_else(|| tool.started)
                                        && (self.frozen_tools.contains_key(&key)
                                            || self.frozen_tools.len() < 64)
                                    {
                                        self.frozen_tools.entry(key).or_insert(ts);
                                    }
                                }
                            }
                        }
                    }
                    let mut merged = page.rows.clone();
                    if content::merge_page(&self.resident, &mut merged).is_ok() {
                        page.rows = merged;
                    }
                    if !self.owed_synthetics.is_empty() && page.newer.is_none() {
                        self.owed_synthetics.retain(|id, (_, prior_matches)| {
                            if page.rows.iter().any(|r| &r.id == id) {
                                return false;
                            }
                            if id.starts_with("msg_") {
                                return true;
                            }
                            let Some(resident_row) = self
                                .resident
                                .iter()
                                .find(|r| &r.id == id && r.role == "synthetic")
                            else {
                                return true;
                            };
                            let page_matches = page
                                .rows
                                .iter()
                                .filter(|p| same_synthetic_report(p, resident_row))
                                .count();
                            page_matches <= *prior_matches
                        });
                        let pending_rows: Vec<_> = self
                            .resident
                            .iter()
                            .filter(|r| {
                                r.role == "synthetic"
                                    && self.owed_synthetics.contains_key(&r.id)
                                    && !page.rows.iter().any(|p| p.id == r.id)
                            })
                            .cloned()
                            .collect();
                        for row in pending_rows {
                            if page.rows.len() < history::MAX_ROWS {
                                page.rows.push(row);
                                if history::check(&page.rows).is_err() {
                                    page.rows.pop();
                                    break;
                                }
                            }
                        }
                    }
                    if !self.frozen_tools.is_empty() {
                        for row in &mut page.rows {
                            if !row.parts.iter().any(|p| {
                                matches!(p, Part::Tool(t)
                                    if matches!(t.status.as_str(), "streaming" | "running")
                                        && t.ended.is_none()
                                        && self.frozen_tools.contains_key(&(row.id.clone(), t.id.clone())))
                            }) {
                                continue;
                            }
                            let row = Arc::make_mut(row);
                            for part in &mut row.parts {
                                if let Part::Tool(tool) = part
                                    && matches!(tool.status.as_str(), "streaming" | "running")
                                    && tool.ended.is_none()
                                    && let Some(&ts) =
                                        self.frozen_tools.get(&(row.id.clone(), tool.id.clone()))
                                    && tool.started.is_none_or(|start| start <= ts)
                                {
                                    Arc::make_mut(tool).ended = Some(ts);
                                }
                            }
                        }
                    }
                    self.owed.retain(|(id, ordinal)| {
                        !page
                            .rows
                            .iter()
                            .find(|r| &r.id == id)
                            .and_then(|r| {
                                r.parts
                                    .iter()
                                    .filter_map(|p| match p {
                                        Part::Text(t) => Some(t),
                                        _ => None,
                                    })
                                    .nth(*ordinal)
                            })
                            .is_some_and(|t| t.provenance == TextProvenance::Closed)
                    });
                    self.fence = stamp;
                    *connection_lost = false;
                    self.read_retries = 0;
                    self.initial = false;
                    self.cold_start = false;
                    self.historical = self.anchored.is_some() && page.newer.is_some();
                    self.anchored = None;
                    self.first = page.rows.first().map(|r| r.id.clone());
                    self.older = page.older.clone();
                    self.newer = page.newer.clone();
                    self.known = page.rows.iter().map(|r| r.id.clone()).collect();
                    self.replace_resident(page.rows.clone());
                    if is_quiescent {
                        self.dirty = false;
                        self.overlap_fence = None;
                        self.overlap_snapshot_ids.clear();
                        self.streaming_reconcile = false;
                    } else {
                        let live_version = wire.version.load(SeqCst);
                        self.overlap_fence = (live_version > stamp).then_some(live_version);
                        self.overlap_snapshot_ids = page
                            .rows
                            .iter()
                            .filter(|row| row.role == "assistant" && !row.completed)
                            .map(|row| row.id.clone())
                            .collect();
                        self.streaming_reconcile = true;
                        self.dirty = true;
                        self.quiet = Instant::now() + Duration::from_millis(1500);
                    }
                    if self.historical {
                        self.owed_tools.retain(|(id, _), _| self.known.contains(id));
                        self.owed_synthetics.clear();
                    } else {
                        let mut retry_delay: Option<Duration> = None;
                        let mut schedule = |delay: Duration| {
                            retry_delay = Some(retry_delay.map_or(delay, |best| best.min(delay)));
                        };
                        if self.execution_settlement > 0 && page.running {
                            self.execution_settlement -= 1;
                            if self.execution_settlement > 0 {
                                let attempt = EXECUTION_SETTLEMENT_ATTEMPTS
                                    .saturating_sub(self.execution_settlement);
                                if let Some(delay) = settlement_delay(attempt) {
                                    schedule(delay);
                                }
                            }
                        }
                        if !self.owed_tools.is_empty() {
                            let mut max_attempt = 0u8;
                            self.owed_tools.retain(|_, attempts| {
                                *attempts = attempts.saturating_add(1);
                                if settlement_delay(*attempts).is_some() {
                                    max_attempt = max_attempt.max(*attempts);
                                    true
                                } else {
                                    false
                                }
                            });
                            if !self.owed_tools.is_empty()
                                && let Some(delay) = settlement_delay(max_attempt)
                            {
                                schedule(delay);
                            }
                        }
                        if !self.owed_synthetics.is_empty() {
                            let mut max_attempt = 0u8;
                            self.owed_synthetics.retain(|_, (attempts, _)| {
                                *attempts = attempts.saturating_add(1);
                                if settlement_delay(*attempts).is_some() {
                                    max_attempt = max_attempt.max(*attempts);
                                    true
                                } else {
                                    false
                                }
                            });
                            if !self.owed_synthetics.is_empty()
                                && let Some(delay) = settlement_delay(max_attempt)
                            {
                                schedule(delay);
                            }
                        }
                        if let Some(delay) = retry_delay {
                            let target = Instant::now() + delay;
                            if !self.dirty || target < self.quiet {
                                self.quiet = target;
                            }
                            self.dirty = true;
                        }
                    }
                    let done = is_quiescent && (self.terminal || self.busy) && !page.running;
                    if done && !self.historical && !self.owed.is_empty() {
                        self.settlement_reads += 1;
                        if self.settlement_reads > 3 {
                            return Err("text settlement remains unconfirmed".into());
                        }
                        self.dirty = true;
                        self.quiet = Instant::now() + Duration::from_millis(100);
                        return Ok(Turn::Next);
                    }
                    errors.publish(backend);
                    if is_quiescent && self.busy && !page.running {
                        self.last_repair_at = None;
                    }
                    self.busy = page.running;
                    if is_quiescent {
                        self.terminal = false;
                    }
                    let event = if reading.is_some() {
                        // Only a prefetched initial_window (which started before the live SSE
                        // subscription attached) requires a GuardedReaderSync window-watch check
                        // on UI admission. A cold_latest() snapshot ran after the live stream
                        // opened, so any subsequent streaming deltas are already ordered behind
                        // this ReaderSync in the session lane.
                        let guard = (is_quiescent && reused)
                            .then(|| initial_window.as_ref().map(|window| window.fence.clone()))
                            .flatten();
                        if guard.is_none()
                            && !publish(
                                out,
                                wake,
                                Event::ObservedRunning {
                                    running: self.busy,
                                    version: stamp,
                                },
                            )
                            .await
                        {
                            return Ok(Turn::Stop);
                        }
                        if let Some(fence) = navigation_fence.filter(|_| explicit_endpoint) {
                            Event::ReaderNavigation {
                                page,
                                version: stamp,
                                fence,
                                preview: false,
                            }
                        } else if let Some(fence) = guard {
                            Event::GuardedReaderSync {
                                page,
                                version: stamp,
                                fence,
                            }
                        } else {
                            Event::ReaderSync {
                                page,
                                version: stamp,
                            }
                        }
                    } else {
                        Event::Sync(page)
                    };
                    if !reader_event(reading, self.generation, out, wake, event).await {
                        return Ok(Turn::Stop);
                    }
                    let mut removed = Vec::new();
                    self.inbox.retain(|item| {
                        if self.known.contains(&item.id) {
                            removed.push(item.id.clone());
                            false
                        } else {
                            true
                        }
                    });
                    if !removed.is_empty() {
                        self.schedule_inbox_sync(Duration::from_millis(100));
                        for id in removed {
                            if !reader_event(
                                reading,
                                self.generation,
                                out,
                                wake,
                                Event::InboxDelta(crate::inbox::InboxDelta::Removed(id)),
                            )
                            .await
                            {
                                return Ok(Turn::Stop);
                            }
                        }
                    }
                    if done && reading.is_none() {
                        reader_event(reading, self.generation, out, wake, Event::Done).await;
                    }
                }
                Ok((page, _)) => {
                    // Streaming can keep the live reconciliation busy. Let a checked prefix
                    // paint once while waiting for an authoritative, quiescent window.
                    if let Some(boundary) = cold_boundary
                        && !self.cold_preview_sent
                        && boundary.is_current()
                        && !page.rows.is_empty()
                    {
                        self.cold_preview_sent = true;
                        if !reader_event(
                            reading,
                            self.generation,
                            out,
                            wake,
                            Event::InitialWindowPreview {
                                can_older: page.older.is_some(),
                                rows: page.rows,
                                boundary,
                            },
                        )
                        .await
                        {
                            return Ok(Turn::Stop);
                        }
                    }
                    self.quiet =
                        Instant::now() + Duration::from_millis(if shown_tail { 500 } else { 200 });
                }
                Err(PageFailure::StreamClosed) => {
                    return Ok(Turn::Next);
                }
                Err(PageFailure::AuthenticationExpired) => {
                    expire_reading(reading, wire, out).await;
                    return Ok(Turn::AuthenticationExpired);
                }
                Err(PageFailure::Read(error)) => {
                    if error.is::<ColdPlacementChanged>() {
                        return Err(error);
                    }
                    if cfg!(target_arch = "wasm32")
                        && *connection_lost
                        && matches!(
                            backend.workspace_missing(&backend.workspace).await,
                            Ok(true)
                        )
                    {
                        wire.cancel();
                        publish(out, wake, Event::WorkspaceMissing).await;
                        return Ok(Turn::Stop);
                    }
                    let diagnostic = read_diagnostic(&error);
                    if matches!(self.anchored, Some(demand::Target::Around(_)))
                        && (error.is::<history::AnchorMissing>()
                            || diagnostic == "resident anchor missing")
                    {
                        self.anchored = Some(demand::Target::Latest);
                        self.quiet = Instant::now();
                        return Ok(Turn::Process);
                    }
                    let transient = diagnostic == "window unavailable or anchor changed"
                        || error.downcast_ref::<reqwest::Error>().is_some();
                    if transient
                        && let Some(&delay_ms) =
                            READ_RETRY_BACKOFF_MS.get(usize::from(self.read_retries))
                    {
                        self.read_retries = self.read_retries.saturating_add(1);
                        self.quiet = Instant::now() + Duration::from_millis(delay_ms);
                        return Ok(Turn::Process);
                    }
                    eprintln!("Rune history refresh failed: {diagnostic}");
                    self.dirty = false;
                    self.parked = true;
                    reader_event(reading, self.generation, out, wake, Event::Failed).await;
                }
            }
        }
        Ok(Turn::Process)
    }

    pub(super) fn maybe_start_inbox(
        &mut self,
        epoch: u64,
        backend: &Backend,
        reading: Option<&ReadingLane>,
        wire: &Arc<stream::State>,
        opened: bool,
        inbox_tx: &Sender<InboxReply>,
    ) {
        let Some(deadline) = self.inbox_deadline(opened, wire, reading) else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        let generation = self.generation;
        let seq = self.inbox_version;
        let sync_epoch = self.inbox_sync_epoch;
        let wire_inbox = wire.inbox.capture();
        let (cancel, cancelled) = crate::bounded(1);
        self.inbox_flight = Some((epoch, generation, seq, cancel));
        let backend = backend.clone();
        let wire = wire.clone();
        let inbox_tx = inbox_tx.clone();
        crate::runtime::spawn(async move {
            if wire.is_placement_changed() || cancelled.is_closed() {
                return;
            }
            let outcome = if wire.is_stream_closed() {
                Some(Err(InboxReadError::StreamClosed))
            } else {
                let read = async {
                    match backend.session_inbox().await {
                        Err(error)
                            if crate::http::authentication_expired(&error)
                                && matches!(backend.authentication_status().await, Ok(false)) =>
                        {
                            Err(InboxReadError::AuthenticationExpired)
                        }
                        Ok(items) => Ok(items),
                        Err(_) => Err(InboxReadError::Failed),
                    }
                };
                futures_lite::future::race(
                    async {
                        let _ = cancelled.recv().await;
                        None
                    },
                    futures_lite::future::race(
                        async {
                            wire.placement_changed().await;
                            None
                        },
                        futures_lite::future::race(
                            async {
                                wire.stream_closed().await;
                                Some(Err(InboxReadError::StreamClosed))
                            },
                            async { Some(read.await) },
                        ),
                    ),
                )
                .await
            };
            if let Some(result) = outcome {
                let _ = inbox_tx
                    .send(InboxReply {
                        epoch,
                        generation,
                        seq,
                        sync_epoch,
                        wire_inbox,
                        result,
                    })
                    .await;
            }
        });
    }

    pub(super) async fn finish_inbox_read(
        &mut self,
        lane: &Lane<'_>,
        epoch: u64,
        reply: InboxReply,
    ) -> history::Result<Turn> {
        let InboxReply {
            epoch: read_epoch,
            generation,
            seq,
            sync_epoch,
            wire_inbox,
            result,
        } = reply;
        if read_epoch != epoch || generation != self.generation || seq != self.inbox_version {
            return Ok(Turn::Process);
        }
        self.inbox_flight = None;
        let Lane {
            backend,
            reading,
            wire,
            out,
            wake,
            ..
        } = *lane;
        if !matches!(
            result,
            Err(InboxReadError::AuthenticationExpired | InboxReadError::StreamClosed)
        ) && !wire.inbox.is_admissible(wire_inbox)
        {
            self.inbox_dirty = self.active_reader;
            self.inbox_quiet = Instant::now() + Duration::from_millis(100);
            return Ok(Turn::Process);
        }
        match result {
            Ok(Some(mut items)) => {
                for item in &items {
                    if let Some(created) = item.created.filter(|ms| *ms > 0) {
                        backend.record_message_created_if_absent(&item.id, created);
                    }
                }
                let disappeared = self
                    .inbox
                    .iter()
                    .any(|old| !items.iter().any(|next| next.id == old.id));
                let overlaps_resident = items.iter().any(|item| self.known.contains(&item.id));
                items.retain(|item| !self.known.contains(&item.id));
                self.inbox_dirty = false;
                self.inbox_retries = 0;
                let mut need_history = disappeared;
                if overlaps_resident {
                    if self.inbox_overlap_repairs < 2 {
                        self.inbox_overlap_repairs += 1;
                        need_history = true;
                    }
                } else {
                    self.inbox_overlap_repairs = 0;
                }
                if need_history && !self.historical && !self.parked {
                    self.dirty = true;
                    self.quiet = Instant::now();
                }
                if !self.inbox_published || self.inbox != items {
                    let previous = std::mem::replace(&mut self.inbox, items);
                    self.inbox_published = true;
                    let fence = wire.inbox.fence(wire_inbox, sync_epoch);
                    if !reader_event(
                        reading,
                        self.generation,
                        out,
                        wake,
                        Event::Inbox {
                            items: self.inbox.clone(),
                            authoritative: true,
                            fence: Some(fence),
                        },
                    )
                    .await
                    {
                        return Ok(Turn::Stop);
                    }
                    if !wire.inbox.is_admissible(wire_inbox) {
                        self.inbox = previous;
                        self.inbox_published = false;
                        self.inbox_dirty = self.active_reader;
                        self.inbox_quiet = Instant::now() + Duration::from_millis(100);
                    }
                }
            }
            Ok(None) => {
                self.inbox_dirty = false;
                self.inbox_supported = false;
                self.inbox_retries = 0;
                self.inbox_overlap_repairs = 0;
                if !self.inbox_published || !self.inbox.is_empty() {
                    let previous = std::mem::take(&mut self.inbox);
                    self.inbox_published = true;
                    let fence = wire.inbox.fence(wire_inbox, sync_epoch);
                    if !reader_event(
                        reading,
                        self.generation,
                        out,
                        wake,
                        Event::Inbox {
                            items: Vec::new(),
                            authoritative: true,
                            fence: Some(fence),
                        },
                    )
                    .await
                    {
                        return Ok(Turn::Stop);
                    }
                    if !wire.inbox.is_admissible(wire_inbox) {
                        self.inbox = previous;
                        self.inbox_supported = true;
                        self.inbox_published = false;
                        self.inbox_dirty = self.active_reader;
                        self.inbox_quiet = Instant::now() + Duration::from_millis(100);
                    }
                }
            }
            Err(InboxReadError::StreamClosed) => {
                return Ok(Turn::Next);
            }
            Err(InboxReadError::AuthenticationExpired) => {
                expire_reading(reading, wire, out).await;
                return Ok(Turn::AuthenticationExpired);
            }
            Err(InboxReadError::Failed) => {
                self.inbox_retries = self.inbox_retries.saturating_add(1);
                if self.inbox_retries <= 3 {
                    self.inbox_quiet =
                        Instant::now() + Duration::from_millis(200 * u64::from(self.inbox_retries));
                } else {
                    self.inbox_dirty = false;
                    self.inbox_published = false;
                    if !reader_event(reading, self.generation, out, wake, Event::InboxFailed).await
                    {
                        return Ok(Turn::Stop);
                    }
                }
            }
        }
        Ok(Turn::Process)
    }
}

pub(super) fn tool_settled(rows: &[history::Row], id: &str, call: &str) -> bool {
    rows.iter()
        .find(|r| r.id == id)
        .and_then(|r| {
            r.parts.iter().find_map(|p| match p {
                Part::Tool(t) if t.id == call => Some(t),
                _ => None,
            })
        })
        .is_some_and(|t| !matches!(t.status.as_str(), "pending" | "streaming" | "running"))
}

pub(super) struct Lane<'a> {
    pub(super) backend: &'a Backend,
    pub(super) reading: Option<&'a ReadingLane>,
    pub(super) rx: &'a Receiver<Input>,
    pub(super) wire: &'a Arc<stream::State>,
    pub(super) out: &'a Sender<Event>,
    pub(super) wake: &'a Wake,
}

const SEEN_LIMIT: usize = 256;

pub(crate) struct Seen {
    order: VecDeque<(u64, u64)>,
    index: HashSet<(u64, u64)>,
}
impl Seen {
    pub(crate) fn new() -> Self {
        Self {
            order: VecDeque::with_capacity(SEEN_LIMIT),
            index: HashSet::with_capacity(SEEN_LIMIT),
        }
    }

    pub(super) fn clear(&mut self) {
        self.order.clear();
        self.index.clear();
    }

    pub(crate) fn insert(&mut self, event: &Value) -> bool {
        let key = event_digest(event);
        if self.index.contains(&key) {
            return false;
        }
        if self.order.len() == SEEN_LIMIT
            && let Some(oldest) = self.order.pop_front()
        {
            self.index.remove(&oldest);
        }
        self.index.insert(key);
        self.order.push_back(key);
        true
    }
}

struct DualHasher {
    lo: DefaultHasher,
    hi: DefaultHasher,
}

impl DualHasher {
    fn new() -> Self {
        let mut lo = DefaultHasher::new();
        let mut hi = DefaultHasher::new();
        lo.write_u64(0x9e37_79b9_7f4a_7c15);
        hi.write_u64(0xbf58_476d_1ce4_e5b9);
        Self { lo, hi }
    }

    fn write_u8(&mut self, v: u8) {
        self.lo.write_u8(v);
        self.hi.write_u8(v ^ 0xa5);
    }

    fn write_u64(&mut self, v: u64) {
        self.lo.write_u64(v);
        self.hi.write_u64(v.rotate_left(17));
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.lo.write(bytes);
        self.hi.write(bytes);
    }

    fn finish(self) -> (u64, u64) {
        (self.lo.finish(), self.hi.finish())
    }
}

fn event_digest(event: &Value) -> (u64, u64) {
    let mut hasher = DualHasher::new();
    hash_json_value(event, &mut hasher);
    hasher.finish()
}

fn hash_json_value(value: &Value, hasher: &mut DualHasher) {
    match value {
        Value::Null => hasher.write_u8(0),
        Value::Bool(b) => {
            hasher.write_u8(1);
            hasher.write_u8(u8::from(*b));
        }
        Value::Number(n) => {
            hasher.write_u8(2);
            if let Some(u) = n.as_u64() {
                hasher.write_u8(0);
                hasher.write_u64(u);
            } else if let Some(i) = n.as_i64() {
                hasher.write_u8(1);
                hasher.write_u64(i as u64);
            } else if let Some(f) = n.as_f64() {
                hasher.write_u8(2);
                hasher.write_u64(f.to_bits());
            } else {
                hasher.write_u8(3);
            }
        }
        Value::String(s) => {
            hasher.write_u8(3);
            hasher.write_u64(s.len() as u64);
            hasher.write_bytes(s.as_bytes());
        }
        Value::Array(items) => {
            hasher.write_u8(4);
            hasher.write_u64(items.len() as u64);
            for item in items {
                hash_json_value(item, hasher);
            }
        }
        Value::Object(map) => {
            hasher.write_u8(5);
            hasher.write_u64(map.len() as u64);
            for (k, v) in map {
                hasher.write_u64(k.len() as u64);
                hasher.write_bytes(k.as_bytes());
                hash_json_value(v, hasher);
            }
        }
    }
}
pub struct InitialWindow {
    pub stamp: String,
    pub response: Receiver<PrefetchedWindowOutcome>,
    pub fence: WindowFence,
}

impl InitialWindow {
    async fn read(&self, backend: &Backend, wake: &Wake) -> history::Result<Option<history::Page>> {
        if !self.fence.was_observed() {
            // The UI can paint the placement-checked result before SSE opens. Once live
            // recovery starts, it has no reason to wait on that unobserved request.
            self.response.close();
            return Ok(None);
        }
        if !self.fence.matches(backend) {
            self.fence.invalidate();
        }
        if !self.fence.boundary().is_current()
            || self.fence.was_observed() && !self.fence.is_current()
        {
            wake();
            return Ok(None);
        }
        let read = async {
            let outcome = match self.response.recv().await {
                Ok(outcome) => outcome,
                Err(_) => return Ok(None),
            };
            match outcome {
                PrefetchedWindowOutcome::Page(page) => {
                    if page.stamp != self.stamp {
                        self.fence.invalidate();
                    }
                    if !self.fence.is_current() {
                        return Ok(None);
                    }
                    backend.confirm_prefetched_window(page, &self.fence).await
                }
                PrefetchedWindowOutcome::Unavailable => {
                    if !self.fence.is_current() {
                        return Ok(None);
                    }
                    Err(history::HistoryUnavailable.into())
                }
            }
        };
        let result = futures_lite::future::race(
            async {
                self.fence.changed().await;
                Ok(None)
            },
            read,
        )
        .await;
        if !self.fence.is_current() {
            wake();
        }
        result
    }
}

pub struct ReadingLane {
    pub demand: demand::Observer,
    pub events: Sender<(u64, u64, Event)>,
    pub connection: Arc<AtomicU64>,
    pub on_session_deleted: Option<Arc<dyn Fn() + Send + Sync>>,
    pub revoked: Arc<AtomicBool>,
}

impl ReadingLane {
    pub(super) fn invalidate_connection(reading: Option<&Self>) {
        if let Some(reading) = reading {
            reading.connection.fetch_add(1, SeqCst);
        }
    }
}

pub(super) struct InboxReply {
    pub(super) epoch: u64,
    pub(super) generation: u64,
    pub(super) seq: u64,
    pub(super) sync_epoch: u64,
    pub(super) wire_inbox: crate::inbox::InboxStamp,
    pub(super) result: Result<Option<Vec<crate::inbox::QueuedPrompt>>, InboxReadError>,
}

pub(super) enum InboxReadError {
    AuthenticationExpired,
    StreamClosed,
    Failed,
}

enum PageFailure {
    AuthenticationExpired,
    StreamClosed,
    Read(history::Error),
}

#[derive(Clone, Copy)]
enum Fence<'a> {
    #[cfg_attr(not(test), allow(dead_code))]
    Live(u64),
    History(u64),
    Navigation(u64, u64),
    Cold {
        revision: u64,
        boundary: &'a HistoryFence,
    },
}

impl Fence<'_> {
    fn valid(self, wire: &stream::State) -> bool {
        match self {
            Self::Live(stamp) => wire.valid(stamp),
            Self::History(revision) => wire.history_current(revision),
            Self::Navigation(revision, interruption) => {
                wire.history_current(revision)
                    && wire.interruption_revision.load(SeqCst) == interruption
            }
            Self::Cold { revision, boundary } => {
                wire.history_current(revision) && boundary.is_current()
            }
        }
    }

    async fn invalidated(self, wire: &stream::State) {
        loop {
            let wire_watch = wire.subscribe_fence();
            let boundary_watch = match self {
                Self::Cold { boundary, .. } => Some(boundary.subscribe()),
                _ => None,
            };
            if !self.valid(wire) {
                return;
            }
            match boundary_watch {
                Some(boundary_watch) => {
                    futures_lite::future::race(
                        async {
                            let _ = wire_watch.recv().await;
                        },
                        async {
                            let _ = boundary_watch.recv().await;
                        },
                    )
                    .await;
                }
                None => {
                    let _ = wire_watch.recv().await;
                }
            }
        }
    }
}

#[cfg(test)]
async fn read_page(
    backend: &Backend,
    reading: Option<&ReadingLane>,
    generation: u64,
    wire: &stream::State,
    fence: Fence<'_>,
    page: impl std::future::Future<Output = history::Result<history::Page>>,
) -> Option<Result<history::Page, PageFailure>> {
    read_fenced(backend, reading, generation, wire, fence, page).await
}

async fn read_fenced<T>(
    backend: &Backend,
    reading: Option<&ReadingLane>,
    generation: u64,
    wire: &stream::State,
    fence: Fence<'_>,
    read: impl std::future::Future<Output = history::Result<T>>,
) -> Option<Result<T, PageFailure>> {
    if wire.is_placement_changed()
        || reading.is_some_and(|reading| reading.demand.current().generation != generation)
    {
        return None;
    }
    if wire.is_stream_closed() {
        return Some(Err(PageFailure::StreamClosed));
    }
    if !fence.valid(wire) {
        return None;
    }
    let page = async {
        match read.await {
            Err(error)
                if crate::http::authentication_expired(&error)
                    && matches!(backend.authentication_status().await, Ok(false)) =>
            {
                Err(PageFailure::AuthenticationExpired)
            }
            result => result.map_err(PageFailure::Read),
        }
    };
    let content = async {
        match reading {
            Some(reading) => {
                futures_lite::future::race(
                    async {
                        reading.demand.changed_after(generation).await;
                        None
                    },
                    async { Some(page.await) },
                )
                .await
            }
            None => Some(page.await),
        }
    };
    let result = futures_lite::future::race(
        content,
        futures_lite::future::race(
            async {
                wire.stream_closed().await;
                Some(Err(PageFailure::StreamClosed))
            },
            async {
                futures_lite::future::race(wire.placement_changed(), fence.invalidated(wire)).await;
                if wire.is_placement_changed() || wire.placement_closed() {
                    None
                } else if !wire.alive.load(SeqCst) {
                    Some(Err(PageFailure::StreamClosed))
                } else {
                    None
                }
            },
        ),
    )
    .await;
    if wire.is_placement_changed()
        || reading.is_some_and(|reading| reading.demand.current().generation != generation)
    {
        return None;
    }
    if wire.is_stream_closed() {
        return Some(Err(PageFailure::StreamClosed));
    }
    match result {
        Some(Err(PageFailure::Read(_))) if !wire.alive.load(SeqCst) => {
            Some(Err(PageFailure::StreamClosed))
        }
        Some(Err(PageFailure::Read(_))) if !fence.valid(wire) => None,
        other => other,
    }
}

pub(super) async fn reader_inbox_delta(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    delta: crate::inbox::InboxDelta,
) -> bool {
    let Some(reading) = reading else {
        return publish(out, wake, Event::InboxDelta(delta)).await;
    };
    let connection = reading.connection.load(SeqCst);
    let delivered = futures_lite::future::race(
        async {
            reading.demand.changed_after(generation).await;
            None
        },
        async {
            Some(
                reading
                    .events
                    .send((generation, connection, Event::InboxDelta(delta.clone())))
                    .await
                    .is_ok(),
            )
        },
    )
    .await;
    match delivered {
        Some(true) => {
            wake();
            true
        }
        Some(false) => false,
        None => publish(out, wake, Event::InboxDelta(delta)).await,
    }
}

pub(super) async fn reader_event(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    event: Event,
) -> bool {
    let Some(reading) = reading else {
        return publish(out, wake, event).await;
    };
    let connection = reading.connection.load(SeqCst);
    futures_lite::future::race(
        async {
            reading.demand.changed_after(generation).await;
            true
        },
        async {
            if reading
                .events
                .send((generation, connection, event))
                .await
                .is_err()
            {
                return false;
            }
            wake();
            true
        },
    )
    .await
}

/// Enqueues a streaming delta without immediately calling `wake()` when channel capacity allows.
/// Returns `(ok, woke_now)`; if the bounded channel is full, wakes immediately to prevent backpressure stalls.
pub(super) async fn reader_event_deferred(
    reading: Option<&ReadingLane>,
    generation: u64,
    out: &Sender<Event>,
    wake: &crate::Wake,
    event: Event,
) -> (bool, bool) {
    let Some(reading) = reading else {
        return match out.try_send(event) {
            Ok(()) => (true, false),
            Err(async_channel::TrySendError::Full(event)) => {
                wake();
                (publish(out, wake, event).await, true)
            }
            Err(async_channel::TrySendError::Closed(_)) => (false, false),
        };
    };
    let connection = reading.connection.load(SeqCst);
    match reading.events.try_send((generation, connection, event)) {
        Ok(()) => (true, false),
        Err(async_channel::TrySendError::Full((generation, connection, event))) => {
            wake();
            let ok = futures_lite::future::race(
                async {
                    reading.demand.changed_after(generation).await;
                    true
                },
                async {
                    if reading
                        .events
                        .send((generation, connection, event))
                        .await
                        .is_err()
                    {
                        return false;
                    }
                    wake();
                    true
                },
            )
            .await;
            (ok, true)
        }
        Err(async_channel::TrySendError::Closed(_)) => (false, false),
    }
}

pub(super) fn can_restart(row: &crate::Message) -> bool {
    !row.completed && row.body.is_empty() && row.parts.iter().all(|part|
        matches!(part,Part::Text(text) if text.text.is_empty() && text.provenance==TextProvenance::Live))
}

pub(super) fn same_synthetic_report(a: &crate::Message, b: &crate::Message) -> bool {
    if a.role != "synthetic" || b.role != "synthetic" {
        return false;
    }
    fn report(row: &crate::Message) -> Option<&crate::content::SubagentReport> {
        row.parts.iter().find_map(|part| match part {
            Part::SubagentReport(r) => Some(r),
            _ => None,
        })
    }
    match (report(a), report(b)) {
        (Some(ra), Some(rb)) => ra.child == rb.child && ra.state == rb.state && ra.body == rb.body,
        _ => false,
    }
}
fn read_diagnostic(error: &history::Error) -> String {
    if let Some(http) = error.downcast_ref::<reqwest::Error>() {
        return format!(
            "http status={:?} timeout={} decode={}",
            http.status().map(|s| s.as_u16()),
            http.is_timeout(),
            http.is_decode()
        );
    }
    if let Some(json) = error.downcast_ref::<serde_json::Error>() {
        return format!(
            "json {:?} at {}:{}",
            json.classify(),
            json.line(),
            json.column()
        );
    }
    match error.to_string().as_str() {
        "history unavailable or anchor changed" => "window unavailable or anchor changed",
        "resident anchor missing" => "resident anchor missing",
        "invalid history cursor" => "invalid history cursor",
        "history cursor did not advance" => "history cursor did not advance",
        "history page did not advance" => "history page did not advance",
        "history windows lost their overlap" => "history windows lost their overlap",
        "recovery page budget reached" => "recovery page budget reached",
        "invalid history window" => "invalid history window",
        "inconsistent latest marker" => "inconsistent latest marker",
        "resident history limit reached" => "resident history limit reached",
        "oversized response" => "oversized response",
        _ => "contract validation",
    }
    .into()
}
#[cfg(test)]
mod diagnostic_tests {
    #[test]
    fn a_replayed_start_cannot_restart_a_row_that_already_produced_output() {
        use crate::{
            content::{Part, Text, TextProvenance},
            history,
        };
        use serde_json::json;
        let mut row =
            history::decode_message(&json!({"id":"assistant","type":"assistant","content":[]}))
                .unwrap();
        assert!(super::can_restart(&row));
        row.parts.push(Part::Text(Text::new(
            None,
            String::new(),
            TextProvenance::Live,
        )));
        assert!(super::can_restart(&row));
        row.completed = true;
        assert!(!super::can_restart(&row));
        row.completed = false;
        row.parts[0] = Part::Text(Text::new(
            None,
            "already painted".into(),
            TextProvenance::Live,
        ));
        assert!(!super::can_restart(&row));
        let tool = history::decode_message(&json!({"id":"assistant","type":"assistant","content":[
            {"type":"tool","id":"read","name":"read","state":{"status":"running"}}
        ]}))
        .unwrap();
        assert!(!super::can_restart(&tool));
    }
    #[test]
    fn unknown_error_details_are_private_and_known_anchor_failures_are_distinct() {
        let unknown: crate::history::Error = "credential text that must stay private".into();
        assert_eq!(super::read_diagnostic(&unknown), "contract validation");
        let anchor: crate::history::Error = "resident anchor missing".into();
        assert_eq!(super::read_diagnostic(&anchor), "resident anchor missing");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn stream_close_aborts_in_flight_page_with_stream_closed_failure() {
        use super::{PageFailure, read_page};
        use crate::{backend::Backend, stream};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            let wire = stream::State::default();
            wire.alive.store(true, std::sync::atomic::Ordering::SeqCst);
            wire.upstream
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let mut fut = std::pin::pin!(read_page(
                &backend,
                None,
                0,
                &wire,
                super::Fence::Live(0),
                std::future::pending(),
            ));
            assert!(futures_lite::future::poll_once(&mut fut).await.is_none());
            wire.close_stream();
            assert!(matches!(
                futures_lite::future::poll_once(&mut fut).await,
                Some(Some(Err(PageFailure::StreamClosed)))
            ));

            // Exercise the HTTP-error branch directly: wire is still open when polling starts,
            // closes during the HTTP poll, and the HTTP future returns Err(...) so read_page
            // must reclassify the read error as StreamClosed rather than Read.
            let closing_wire = std::sync::Arc::new(stream::State::default());
            closing_wire
                .alive
                .store(true, std::sync::atomic::Ordering::SeqCst);
            closing_wire
                .upstream
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let close_on_poll = std::sync::Arc::clone(&closing_wire);
            let outcome = read_page(
                &backend,
                None,
                0,
                &closing_wire,
                super::Fence::Live(0),
                std::future::poll_fn(move |_| {
                    close_on_poll.close_stream();
                    std::task::Poll::Ready(Err("transient read failure".into()))
                }),
            )
            .await;
            assert!(matches!(outcome, Some(Err(PageFailure::StreamClosed))));
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn read_fenced_reacts_immediately_to_fence_invalidations_without_polling() {
        use super::{Fence, read_page};
        use crate::{backend::Backend, stream};
        use std::sync::atomic::Ordering::SeqCst;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "ws-reactive".into();
            backend.session = "ses-reactive".into();

            let active_wire = || {
                let wire = stream::State::default();
                wire.alive.store(true, SeqCst);
                wire.upstream.store(true, SeqCst);
                wire
            };

            // 1. Fence::Live cancels immediately when wire.bump_version() fires.
            let wire = active_wire();
            let mut live_fut = std::pin::pin!(read_page(
                &backend,
                None,
                0,
                &wire,
                Fence::Live(0),
                std::future::pending(),
            ));
            assert!(
                futures_lite::future::poll_once(&mut live_fut)
                    .await
                    .is_none()
            );
            wire.bump_version();
            assert!(matches!(
                futures_lite::future::poll_once(&mut live_fut).await,
                Some(None)
            ));

            // 2. Fence::History ignores version bumps and cancels immediately on history revision.
            let wire = active_wire();
            let mut hist_fut = std::pin::pin!(read_page(
                &backend,
                None,
                0,
                &wire,
                Fence::History(0),
                std::future::pending(),
            ));
            assert!(
                futures_lite::future::poll_once(&mut hist_fut)
                    .await
                    .is_none()
            );
            wire.bump_version();
            assert!(
                futures_lite::future::poll_once(&mut hist_fut)
                    .await
                    .is_none()
            );
            wire.bump_history_revision();
            assert!(matches!(
                futures_lite::future::poll_once(&mut hist_fut).await,
                Some(None)
            ));

            // 3. Fence::Navigation cancels immediately on interruption revision bump.
            let wire = active_wire();
            let mut nav_fut = std::pin::pin!(read_page(
                &backend,
                None,
                0,
                &wire,
                Fence::Navigation(0, 0),
                std::future::pending(),
            ));
            assert!(
                futures_lite::future::poll_once(&mut nav_fut)
                    .await
                    .is_none()
            );
            wire.bump_interruption_revision();
            assert!(matches!(
                futures_lite::future::poll_once(&mut nav_fut).await,
                Some(None)
            ));

            // 4. Fence::Cold cancels immediately when HistoryFence's hub location changes.
            let wire = active_wire();
            let boundary = backend.history_fence();
            let mut cold_fut = std::pin::pin!(read_page(
                &backend,
                None,
                0,
                &wire,
                Fence::Cold {
                    revision: 0,
                    boundary: &boundary,
                },
                std::future::pending(),
            ));
            assert!(
                futures_lite::future::poll_once(&mut cold_fut)
                    .await
                    .is_none()
            );
            backend
                .client
                .sse_hub()
                .note_session_location_change(&backend.workspace, &backend.session);
            assert!(matches!(
                futures_lite::future::poll_once(&mut cold_fut).await,
                Some(None)
            ));

            // 5. Fence::Cold cancels immediately when WindowFence::invalidate() revokes boundary.
            let wire = active_wire();
            let boundary = backend.history_fence();
            let window_fence = boundary.prefetched_window_fence();
            let mut revoked_fut = std::pin::pin!(read_page(
                &backend,
                None,
                0,
                &wire,
                Fence::Cold {
                    revision: 0,
                    boundary: &boundary,
                },
                std::future::pending(),
            ));
            assert!(
                futures_lite::future::poll_once(&mut revoked_fut)
                    .await
                    .is_none()
            );
            window_fence.invalidate();
            assert!(matches!(
                futures_lite::future::poll_once(&mut revoked_fut).await,
                Some(None)
            ));
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn wire_inbox_fence_rejects_in_flight_and_blocked_publication_invalidation() {
        use super::{InboxReply, Lane, Reader, ReadingLane, demand};
        use crate::{
            backend::Backend, bounded, inbox::QueuedPrompt, prompt::Delivery, stream,
            transport::Event,
        };
        use std::{sync::Arc, time::Duration};
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            let (out_tx, _out_rx) = bounded(4);
            let (_in_tx, in_rx) = bounded(4);
            let (_demand_tx, demand_rx) = demand::open();
            let (reader_tx, reader_rx) = bounded(1);
            let reading = ReadingLane {
                demand: demand_rx,
                events: reader_tx.clone(),
                connection: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                on_session_deleted: None,
                revoked: Default::default(),
            };
            let wake: crate::Wake = Arc::new(|| {});
            let wire = Arc::new(stream::State::default());
            let mut reader = Reader::new();
            let lane = Lane {
                backend: &backend,
                reading: Some(&reading),
                rx: &in_rx,
                wire: &wire,
                out: &out_tx,
                wake: &wake,
            };
            let stale_item = QueuedPrompt {
                id: "q-stale".into(),
                delivery: Delivery::Queue,
                text: "stale".into(),
                parts: vec![],
                created: Some(1),
                editable: true,
            };

            // 1. Reader seq still matches, but SSE ingress already bumped wire.inbox -> rejected.
            let captured = wire.inbox.capture();
            let mark1 = wire.inbox.record_ingress();
            let _ = reader
                .finish_inbox_read(
                    &lane,
                    1,
                    InboxReply {
                        epoch: 1,
                        generation: reader.generation,
                        seq: reader.inbox_version,
                        sync_epoch: 0,
                        wire_inbox: captured,
                        result: Ok(Some(vec![stale_item.clone()])),
                    },
                )
                .await
                .unwrap();
            assert!(reader_rx.is_empty());
            assert!(reader.inbox_dirty && !reader.inbox_published);

            // 1b. Capturing an unapplied ingress watermark must also be rejected before recovery catches up.
            let captured_unapplied = wire.inbox.capture();
            let _ = reader
                .finish_inbox_read(
                    &lane,
                    1,
                    InboxReply {
                        epoch: 1,
                        generation: reader.generation,
                        seq: reader.inbox_version,
                        sync_epoch: 0,
                        wire_inbox: captured_unapplied,
                        result: Ok(Some(vec![stale_item.clone()])),
                    },
                )
                .await
                .unwrap();
            assert!(
                reader_rx.is_empty(),
                "snapshot must not be admitted while applied watermark lags ingress"
            );
            wire.inbox.advance_applied(mark1);

            // 2. Reader channel is full while finish_inbox_read awaits send; SSE bumps wire.inbox
            // before the slot drains -> emitted Event::Inbox carries an invalidated fence and reader reschedules.
            reader_tx.send((0, 0, Event::Done)).await.unwrap();
            let captured2 = wire.inbox.capture();
            let wire_for_bump = wire.clone();
            let rx_for_drain = reader_rx.clone();
            let unblocker = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                wire_for_bump.inbox.record_ingress();
                let first = rx_for_drain.recv().await.unwrap();
                assert!(matches!(first.2, Event::Done));
                rx_for_drain.recv().await.unwrap()
            });
            let _ = reader
                .finish_inbox_read(
                    &lane,
                    1,
                    InboxReply {
                        epoch: 1,
                        generation: reader.generation,
                        seq: reader.inbox_version,
                        sync_epoch: 0,
                        wire_inbox: captured2,
                        result: Ok(Some(vec![stale_item])),
                    },
                )
                .await
                .unwrap();
            let (_, _, queued_event) = tokio::time::timeout(Duration::from_secs(2), unblocker)
                .await
                .expect("blocked inbox publication unblocked")
                .unwrap();
            match queued_event {
                Event::Inbox {
                    authoritative: true,
                    fence: Some(fence),
                    ..
                } => assert!(
                    !fence.is_valid(),
                    "snapshot invalidated while blocked on full channel must report invalid fence"
                ),
                other => panic!("expected fenced authoritative Event::Inbox, got {other:?}"),
            }
            assert!(
                reader.inbox_dirty && !reader.inbox_published && reader.inbox.is_empty(),
                "invalidated publication must restore previous cache and schedule a replacement inbox GET"
            );
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn select_input_bounds_rx_burst_to_eight_before_ready_inbox_reply() {
        use super::super::{
            Input,
            transport::{MAX_RX_BURST_BEFORE_INBOX, select_input},
        };
        use super::InboxReply;
        use crate::bounded;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (rx_tx, rx) = bounded(32);
            let (inbox_tx, inbox_rx) = bounded(4);
            for i in 0..16u64 {
                rx_tx.send(Input::Hint(1, i + 1, 0)).await.unwrap();
            }
            inbox_tx
                .send(InboxReply {
                    epoch: 1,
                    generation: 0,
                    seq: 0,
                    sync_epoch: 0,
                    wire_inbox: crate::inbox::InboxStamp::default(),
                    result: Ok(Some(Vec::new())),
                })
                .await
                .unwrap();

            let mut rx_burst = 0u8;
            let mut rx_before_inbox = 0u8;
            loop {
                let (input, reply) =
                    select_input(&rx, &inbox_rx, &mut rx_burst, None, 0, true, None).await;
                if reply.is_some() {
                    break;
                }
                assert!(input.is_some());
                rx_before_inbox += 1;
                assert!(
                    rx_before_inbox <= MAX_RX_BURST_BEFORE_INBOX,
                    "rx burst exceeded hard bound"
                );
            }
            assert_eq!(rx_before_inbox, MAX_RX_BURST_BEFORE_INBOX);
            assert_eq!(rx_burst, 0);
            assert!(!rx.is_empty(), "remaining rx inputs must still be queued");
        });
    }

    #[test]
    fn dirty_history_and_applied_watermark_control_inbox_deadline() {
        let mut reader = super::Reader::new();
        reader.active_reader = true;
        reader.historical = false;
        reader.dirty = true;
        reader.parked = false;
        reader.inbox_dirty = true;
        let wire = crate::stream::State::default();
        wire.upstream
            .store(true, std::sync::atomic::Ordering::SeqCst);
        // Dirty unparked history must NOT block independent inbox scheduling.
        assert!(
            reader.inbox_deadline(true, &wire, None).is_some(),
            "dirty unparked history must not stall inbox refresh"
        );
        // Parked dirty history also allows inbox refresh.
        reader.parked = true;
        assert!(
            reader.next_sync_at(true, &wire, None).is_none(),
            "parked history reader must not schedule history sync"
        );
        assert!(
            reader.inbox_deadline(true, &wire, None).is_some(),
            "parked dirty history reader must still allow scheduled inbox refresh"
        );
        // Retry invalidates an already-valid published fence even with zero intervening SSE ingress.
        let valid_before_retry = wire.inbox.fence(wire.inbox.capture(), 0);
        assert!(valid_before_retry.is_valid());
        wire.inbox.invalidate_published();
        assert!(
            !valid_before_retry.is_valid(),
            "Retry invalidation must revoke a valid published fence without SSE ingress"
        );
        // Unapplied inbox ingress blocks starting a new GET until recovery drains the watermark.
        let mark1 = wire.inbox.record_ingress();
        let mark2 = wire.inbox.record_ingress();
        assert!(
            reader.inbox_deadline(true, &wire, None).is_none(),
            "inbox_deadline must wait while applied watermark lags ingress"
        );
        // Retry invalidates published state without jumping applied past buffered SSE frames.
        wire.inbox.invalidate_published();
        assert!(
            !wire.inbox.applied_caught_up(),
            "Retry invalidation must not mark buffered SSE frames as applied"
        );
        assert!(
            reader.inbox_deadline(true, &wire, None).is_none(),
            "inbox_deadline must remain blocked until buffered SSE frames are applied"
        );
        wire.inbox.advance_applied(mark1);
        assert!(
            reader.inbox_deadline(true, &wire, None).is_none(),
            "inbox_deadline must stay blocked until the latest buffered mark is applied"
        );
        wire.inbox.advance_applied(mark2);
        assert!(
            reader.inbox_deadline(true, &wire, None).is_some(),
            "inbox_deadline must resume once applied watermark catches up"
        );
    }
}

mod pages;
