//! Demand generations, suspended reading, pagination and authoritative snapshots.
mod backfill;
mod dedup;
mod events;
mod fence;
mod inbox;
mod pages;
mod reconcile;
mod sync;
#[cfg(test)]
mod tests;

pub(super) use dedup::OverlapKind;
use dedup::OverlapSnapshot;
pub(crate) use dedup::Seen;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(in crate::recovery) use dedup::preserve_live_appended_rows;
pub(super) use dedup::{can_restart, same_synthetic_report};
pub use events::ReadingLane;
pub(super) use events::{reader_event, reader_event_deferred, reader_inbox_delta};
pub use fence::InitialWindow;
pub(super) use inbox::InboxReply;
pub(super) use reconcile::EXECUTION_SETTLEMENT_ATTEMPTS;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) use reconcile::{REPAIR_COOLDOWN, SETTLEMENT_BACKOFF_MS, settlement_delay};
use sync::SyncFlight;
pub(super) use sync::SyncReply;

use super::{Input, demand};
use crate::{
    Receiver, Sender, Wake, backend::Backend, history, runtime::Instant, stream, transport::Event,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

pub(super) enum Turn {
    Process,
    Next,
    Stop,
    AuthenticationExpired,
}

pub(super) struct Lane<'a> {
    pub(super) backend: &'a Backend,
    pub(super) reading: Option<&'a ReadingLane>,
    pub(super) rx: &'a Receiver<Input>,
    pub(super) wire: &'a Arc<stream::State>,
    pub(super) out: &'a Sender<Event>,
    pub(super) wake: &'a Wake,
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
    first: Option<(String, usize)>,
    older: Option<Value>,
    newer: Option<Value>,
    pub(super) last_repair_at: Option<Instant>,
    pub(super) read_retries: u8,
    pub(super) settlement_reads: u8,
    pub(super) dirty: bool,
    pub(super) parked: bool,
    /// The history can never be read: live rows are all there is.
    pub(super) unreadable: bool,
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
    pub(super) overlap_snapshot: OverlapSnapshot,
    pub(super) streaming_reconcile: bool,
    /// Stamp of the first read installed since events may have been missed, which also read the
    /// text no window holds yet; `None` until there is one.
    pub(super) caught_up: Option<u64>,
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
    pub(super) applied_version: u64,
    pub(super) observed_activity_version: u64,
    sync_version: u64,
    sync_flight: Option<SyncFlight>,
}

impl Reader {
    pub(in crate::recovery) fn has_sync_flight(&self) -> bool {
        self.sync_flight.is_some()
    }

    pub(in crate::recovery) fn invalidate_sync_flight(&mut self) {
        self.sync_version = self.sync_version.wrapping_add(1);
        if let Some(flight) = self.sync_flight.take() {
            flight.cancel.close();
        }
    }

    pub(in crate::recovery) fn note_live_row_appended(&mut self, id: &str) {
        if let Some(flight) = &mut self.sync_flight
            && flight.appended_rows.len() < history::MAX_ROWS
            && !flight.appended_rows.iter().any(|existing| existing == id)
        {
            flight.appended_rows.push(id.to_owned());
        }
    }

    pub(super) fn latest_snapshot_pending(&self) -> bool {
        self.anchored == Some(demand::Target::JumpLatest)
    }

    pub(super) fn clear_overlap(&mut self) {
        self.overlap_fence = None;
        self.overlap_snapshot.clear();
    }

    pub(super) fn needs_settlement(&self) -> bool {
        self.execution_settlement > 0
            || !self.owed_tools.is_empty()
            || !self.owed_synthetics.is_empty()
    }

    /// Notes text only a read can repair or settle; `false` once too much of it is due.
    pub(super) fn owe_text(&mut self, id: &str, ordinal: usize) -> bool {
        // No read will repair an unreadable history.
        if self.unreadable {
            return true;
        }
        let key = (id.to_owned(), ordinal);
        if self.owed.len() >= 4096 && !self.owed.contains(&key) {
            return false;
        }
        self.owed.insert(key);
        true
    }

    pub(super) fn schedule_repair(&mut self) -> bool {
        self.schedule_repair_at(Instant::now(), false)
    }

    pub(super) fn schedule_repair_at(&mut self, now: Instant, override_reconcile: bool) -> bool {
        let was_reconcile = override_reconcile && std::mem::take(&mut self.streaming_reconcile);
        let Some(target) =
            reconcile::compute_repair_target(now, self.last_repair_at, self.dirty, was_reconcile)
        else {
            return false;
        };
        self.last_repair_at = Some(target);
        if !self.dirty || self.quiet > target {
            self.quiet = target;
        }
        self.dirty = true;
        true
    }

    pub(super) fn request_latest_resync(&mut self) {
        self.invalidate_sync_flight();
        if self.resident.len() > 1 {
            self.first = None;
        }
        self.schedule_repair_at(Instant::now(), true);
    }

    pub(super) fn replace_resident(&mut self, rows: Vec<history::Row>) {
        self.totals = history::RowTotals::of_rows(&rows);
        self.resident = rows;
    }

    /// The screen keeps an older page which no read has replaced yet. Its read stays owed, live
    /// rows wait for it, and only asking for the end gives the page up.
    pub(super) fn owes_older_page(&self) -> bool {
        self.historical && self.anchored.is_some()
    }

    /// No window will follow: live events must not wait for one, and no read trims or repairs
    /// what they add.
    pub(super) fn live_without_window(&mut self) {
        if self.owes_older_page() && !self.latest_snapshot_pending() {
            return;
        }
        self.historical = false;
        self.anchored = None;
        self.unreadable = true;
        self.owed.clear();
        self.trim_unread();
    }

    /// Without a window, only the newest rows are kept, with the replies still under way.
    pub(super) fn trim_unread(&mut self) {
        /// Rows kept for the deltas still due.
        const KEPT: usize = 64;
        /// Half the budget, so the newest reply can still grow.
        const BYTES: usize = history::MAX_BYTES / 2;
        if !self.unreadable {
            return;
        }
        let mut over = self.resident.len().saturating_sub(KEPT);
        let mut bytes = history::RowTotals::of_rows(&self.resident).resident;
        if over == 0 && bytes <= BYTES {
            return;
        }
        let newest = self.resident.len().saturating_sub(1);
        let mut rows = std::mem::take(&mut self.resident);
        let mut index = 0;
        rows.retain(|row| {
            // Nothing repairs a reply under way which lost its row.
            let dropped = index < newest && row.completed && (over > 0 || bytes > BYTES);
            index += 1;
            if dropped {
                over = over.saturating_sub(1);
                bytes = bytes.saturating_sub(history::RowTotals::of_row(row).resident);
                self.known.remove(&row.id);
            }
            !dropped
        });
        self.replace_resident(rows);
    }

    /// Without a window, only live events say a reply is complete: `id`, or every one of them.
    pub(super) fn settle_unread(&mut self, id: Option<&str>) {
        if !self.unreadable {
            return;
        }
        for row in &mut self.resident {
            if !row.completed && id.is_none_or(|id| row.id == id) {
                Arc::make_mut(row).completed = true;
            }
        }
        self.trim_unread();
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
            unreadable: false,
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
            overlap_snapshot: OverlapSnapshot::default(),
            streaming_reconcile: false,
            caught_up: None,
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
            applied_version: 0,
            observed_activity_version: 0,
            sync_version: 0,
            sync_flight: None,
        }
    }

    /// Events may have been missed: unlike the reconcile of a reply being written, the read now
    /// owed does not wait for the stream to pause.
    pub(super) fn read_after(&mut self, delay: Duration) {
        self.invalidate_sync_flight();
        self.caught_up = None;
        self.streaming_reconcile = false;
        self.dirty = true;
        self.quiet = Instant::now() + delay;
    }

    /// Whether a signal stamped `version` may stand for events no installed read made up for. A read
    /// which started before the signal was handled, without knowing of it, is not one.
    pub(super) fn missed_since(&self, version: u64) -> bool {
        self.caught_up.is_none_or(|read| version > read)
    }

    pub(super) fn stream_opened(&mut self, immediate: bool) {
        self.read_after(if immediate {
            Duration::ZERO
        } else {
            Duration::from_millis(100)
        });
        // Another OpenCode or CodeNomad may answer.
        self.unreadable = false;
        self.unpark();
        self.last_repair_at = None;
        self.schedule_inbox_sync(Duration::from_millis(100));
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
                self.historical = want.older_page && self.active_reader;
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
                self.applied_version = 0;
                self.first = None;
                self.older = None;
                self.newer = None;
                self.last_repair_at = None;
                self.read_retries = 0;
                self.settlement_reads = 0;
                self.dirty = self.active_reader;
                self.parked = false;
                self.unreadable = false;
                self.quiet = Instant::now();
                self.clear_overlap();
                self.streaming_reconcile = false;
                self.invalidate_sync_flight();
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

    pub(super) fn restore_anchor(&self) -> (Option<&str>, usize) {
        self.first
            .as_ref()
            .map_or((None, 0), |(id, count)| (Some(id.as_str()), *count))
    }

    pub(super) fn unpark(&mut self) {
        self.parked = false;
        self.read_retries = 0;
    }

    pub(super) fn clear_window(&mut self) {
        self.invalidate_sync_flight();
        self.caught_up = None;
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
        self.clear_overlap();
        self.streaming_reconcile = false;
    }

    pub(super) fn clear_window_on_revert(&mut self) {
        self.invalidate_sync_flight();
        self.caught_up = None;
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
        self.clear_overlap();
        self.streaming_reconcile = false;
        self.schedule_inbox_sync(Duration::ZERO);
    }

    pub(super) fn next_sync_at(
        &self,
        opened: bool,
        wire: &stream::State,
        reading: Option<&ReadingLane>,
    ) -> Option<Instant> {
        reconcile::can_start_sync(reconcile::SyncScheduleInput {
            active_reader: self.active_reader,
            demand_closed: reading.is_some_and(|reading| reading.demand.is_closed()),
            dirty: self.dirty,
            parked: self.parked,
            awaiting_anchor: self.anchored == Some(demand::Target::AwaitAnchor),
            opened,
            upstream: wire.upstream.load(SeqCst),
            stream_closed: wire.is_stream_closed(),
            placement_changed: wire.is_placement_changed(),
            // An older page shown before its read still has to be read.
            historical: self.historical && self.anchored.is_none(),
            has_flight: self.sync_flight.is_some(),
        })
        .then(|| {
            wire.hello_by()
                .map_or(self.quiet, |hello| self.quiet.max(hello))
        })
    }
}
