use super::super::{
    ChildUpdate, MAX_PENDING_BYTES, MAX_PENDING_EVENTS,
    snapshot::{same_synthetic_report, snapshot_with_frozen},
};
use codenomad_client::content::{ToolEventOutcome, apply_tool_event};
use std::{collections::HashMap, time::Duration};

#[derive(Clone, Copy)]
pub(super) struct FetchFlags {
    pub(super) settled: bool,
    pub(super) running: bool,
    pub(super) failed: bool,
}

pub(super) struct PendingEvent {
    pub(super) age: u8,
    pub(super) message: Option<String>,
    pub(super) kind: String,
    pub(super) data: serde_json::Value,
    pub(super) at: Option<u64>,
    pub(super) bytes: usize,
}

impl PendingEvent {
    pub(super) fn new(
        message: Option<String>,
        kind: String,
        data: serde_json::Value,
        at: Option<u64>,
        bytes: usize,
    ) -> Self {
        Self {
            age: 0,
            message,
            kind,
            data,
            at,
            bytes,
        }
    }
}

#[derive(Default)]
pub(super) struct WatcherState {
    pub(super) owed_calls: HashMap<(Option<String>, String), (u8, Option<u64>)>,
    pub(super) frozen_ends: HashMap<(Option<String>, String), u64>,
    pub(super) pending_events: Vec<PendingEvent>,
    pub(super) pending_bytes: usize,
    pub(super) owed_synthetics: Vec<(u8, usize, crate::history::Row)>,
    pub(super) synthetic_owed: u8,
    pub(super) execution_owed: u8,
    pub(super) last_exec_end: Option<u64>,
    pub(super) live_page: Option<crate::history::Page>,
}

impl WatcherState {
    pub(super) fn reset(&mut self) {
        self.owed_calls.clear();
        self.frozen_ends.clear();
        self.pending_events.clear();
        self.pending_bytes = 0;
        self.owed_synthetics.clear();
        self.synthetic_owed = 0;
        self.execution_owed = 0;
        self.last_exec_end = None;
        self.live_page = None;
    }

    pub(super) fn record_call_end(
        &mut self,
        message: Option<String>,
        call: String,
        ended: Option<u64>,
    ) {
        let key = (message, call);
        if let Some(ts) = ended {
            self.record_frozen_end(key.clone(), ts);
        }
        if self.owed_calls.contains_key(&key) || self.owed_calls.len() < 64 {
            let entry = self.owed_calls.entry(key).or_insert((0, ended));
            if entry.1.is_none() {
                entry.1 = ended;
            }
        }
    }

    pub(super) fn record_execution_ended(&mut self, ended_at: Option<u64>) {
        self.execution_owed = 3;
        self.last_exec_end = ended_at.or(Some(crate::platform::storage::unix_millis()));
    }

    pub(super) fn apply_drain_synthetics(&mut self, synthetics: Vec<crate::history::Row>) -> bool {
        if synthetics.is_empty() {
            self.synthetic_owed = 3;
        }
        let mut live_changed = false;
        for row in synthetics {
            let prior_matches = self.live_page.as_ref().map_or(0, |page| {
                page.rows
                    .iter()
                    .filter(|p| same_synthetic_report(p, &row))
                    .count()
            });
            if self.owed_synthetics.len() < 16
                && !self.owed_synthetics.iter().any(|(_, _, r)| r.id == row.id)
            {
                self.owed_synthetics.push((0, prior_matches, row.clone()));
            }
            if let Some(page) = self.live_page.as_mut()
                && page.rows.len() < codenomad_client::history::MAX_ROWS
                && !page.rows.iter().any(|p| p.id == row.id)
            {
                page.rows.push(row);
                if codenomad_client::history::check(&page.rows).is_err() {
                    page.rows.pop();
                } else {
                    live_changed = true;
                }
            }
        }
        live_changed
    }

    pub(super) fn apply_drain_events(
        &mut self,
        events: impl IntoIterator<Item = PendingEvent>,
        live_changed: &mut bool,
    ) {
        let mut overflowed = false;
        for ev in events {
            let outcome = self
                .live_page
                .as_mut()
                .map_or(ToolEventOutcome::Pending, |page| {
                    apply_tool_event(
                        &mut page.rows,
                        ev.message.as_deref(),
                        &ev.kind,
                        &ev.data,
                        ev.at,
                    )
                });
            match outcome {
                ToolEventOutcome::Applied => {
                    if self
                        .live_page
                        .as_ref()
                        .is_some_and(|page| codenomad_client::history::check(&page.rows).is_err())
                    {
                        self.live_page = None;
                        overflowed = true;
                        break;
                    }
                    *live_changed = true;
                }
                ToolEventOutcome::Drop => {}
                ToolEventOutcome::Pending => {
                    self.push_pending_event(ev);
                }
            }
        }
        if overflowed {
            *live_changed = false;
        }
    }

    pub(super) fn live_update(&self, generation: u64, rev_before: u64) -> Option<ChildUpdate> {
        let page = self.live_page.as_ref()?;
        let mut snap = snapshot_with_frozen(page.clone(), &self.frozen_ends);
        snap.file_epoch = (generation, rev_before);
        Some(ChildUpdate::Loaded {
            snapshot: snap,
            settled: false,
            unavailable: false,
        })
    }

    pub(super) fn next_retry_delay(&mut self) -> Option<Duration> {
        let mut max_attempt = 0u8;
        self.owed_calls.retain(|_, (attempts, _)| {
            *attempts = attempts.saturating_add(1);
            if *attempts <= 3 {
                max_attempt = max_attempt.max(*attempts);
                true
            } else {
                false
            }
        });
        self.owed_synthetics.retain_mut(|(attempts, _, _)| {
            *attempts = attempts.saturating_add(1);
            if *attempts <= 3 {
                max_attempt = max_attempt.max(*attempts);
                true
            } else {
                false
            }
        });
        self.has_owed_work()
            .then(|| Duration::from_millis(100 * u64::from(max_attempt.max(1))))
    }

    pub(super) fn should_emit_settled(&self, flags: FetchFlags) -> bool {
        !flags.settled
            && !flags.running
            && self.pending_events.is_empty()
            && (self.live_page.is_some() || flags.failed)
    }

    pub(super) fn release_idle_page(&mut self, flags: FetchFlags) {
        if !flags.running && !flags.failed && self.pending_events.is_empty() {
            // Release full HTTP page buffer while idle; next wake re-fetches fresh.
            self.live_page = None;
        }
    }

    pub(super) fn record_frozen_end(&mut self, key: (Option<String>, String), ts: u64) {
        if self.frozen_ends.contains_key(&key) || self.frozen_ends.len() < 128 {
            self.frozen_ends.entry(key).or_insert(ts);
        }
    }

    pub(super) fn has_owed_work(&self) -> bool {
        !self.owed_calls.is_empty()
            || !self.owed_synthetics.is_empty()
            || self.synthetic_owed > 0
            || self.execution_owed > 0
            || !self.pending_events.is_empty()
    }

    fn push_pending_event(&mut self, ev: PendingEvent) {
        if self.pending_events.len() < MAX_PENDING_EVENTS
            && self.pending_bytes.saturating_add(ev.bytes) <= MAX_PENDING_BYTES
        {
            self.pending_bytes = self.pending_bytes.saturating_add(ev.bytes);
            self.pending_events.push(ev);
        }
    }
}
