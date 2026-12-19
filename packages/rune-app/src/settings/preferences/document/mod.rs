mod choice;
mod drain;
mod runtime;
mod staging;
mod transcript;

pub(super) use choice::Choice;
use choice::{ChoiceValue, Choices, is_transcript};
pub(in crate::settings) use choice::{
    OpenCodeBinariesOp, OpenCodeBinaryEntry, env_var_is_masked, normalize_opencode_binary,
    parse_opencode_binaries,
};

use codenomad_client::{
    Receiver,
    http::{ClientDropWatch, Http},
};
use serde_json::Value;
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
struct Write {
    requested: Choices,
    pending: BTreeSet<Choice>,
    transcript_queue: VecDeque<Choices>,
    post_preset_rows: Choices,
    uncertain: Choices,
    failed: BTreeSet<Choice>,
    retry: BTreeSet<Choice>,
}

#[derive(Default)]
struct Read {
    queued: bool,
    failed: bool,
    reattach: bool,
    authoritative_required: bool,
    recheck: bool,
    fresh_for_write: bool,
}

enum Operation {
    Read { retry: BTreeSet<Choice> },
    Write(Choices),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Skip {
    None,
    Transport,
    Stale,
}

type FlightOutcome = (bool, bool, Skip, (u64, u64, u64, u64), Option<Value>);

struct Flight {
    operation: Operation,
    client: Http,
    reply: Receiver<FlightOutcome>,
    transport_epoch: u64,
    #[cfg(not(target_arch = "wasm32"))]
    started_rev: u64,
    _drop_watch: ClientDropWatch,
}

#[derive(Default)]
pub(super) struct Document {
    pub(super) snapshot: Option<Value>,
    read: Read,
    write: Write,
    flight: Option<Flight>,
    barrier: Option<Flight>,
    notification_failure: bool,
    transport_epoch: u64,
    epoch_guard: Arc<AtomicU64>,
    invalidation_seq: Arc<AtomicU64>,
    publish_seq: u64,
    confirmed_epoch: u64,
    snapshot_rev: u64,
    #[cfg(test)]
    pre_patch_gate: Option<Receiver<()>>,
    #[cfg(test)]
    appearance_locked: bool,
}

impl Document {
    #[cfg(test)]
    pub(super) fn set_pre_patch_gate(&mut self, gate: Receiver<()>) {
        self.pre_patch_gate = Some(gate);
    }

    #[cfg(test)]
    pub(super) fn set_appearance_locked(&mut self, locked: bool) {
        self.appearance_locked = locked;
        if locked {
            self.purge_appearance_writes();
        }
    }

    pub(super) fn appearance_locked(&self) -> bool {
        #[cfg(test)]
        {
            self.appearance_locked
        }
        #[cfg(not(test))]
        {
            super::env_theme_override().is_some()
        }
    }

    pub(super) fn purge_appearance_writes(&mut self) {
        self.write.requested.retain(|c, _| !c.is_appearance());
        self.write.pending.retain(|c| !c.is_appearance());
        self.write.retry.retain(|c| !c.is_appearance());
        self.write.uncertain.retain(|c, _| !c.is_appearance());
        self.write.failed.retain(|c| !c.is_appearance());
    }

    pub(super) fn mark_transport_lost(&mut self) {
        self.transport_epoch += 1;
        self.read.recheck = true;
        self.epoch_guard
            .store(self.transport_epoch, Ordering::Release);
    }

    pub(super) fn transport_revalidated(&self) -> bool {
        self.snapshot.is_some() && !self.read.failed && self.confirmed_epoch == self.transport_epoch
    }

    pub(super) fn retry_revalidation(&mut self, force: bool) {
        let reading_current = self.flight.as_ref().is_some_and(|flight| {
            matches!(flight.operation, Operation::Read { .. })
                && flight.transport_epoch == self.transport_epoch
        });
        if (force || !self.transport_revalidated())
            && self.write.retry.is_empty()
            && !reading_current
        {
            self.invalidate();
        }
    }
    pub(super) fn take_notification_failure(&mut self) -> bool {
        std::mem::take(&mut self.notification_failure)
    }
    pub(super) fn refreshing(&self) -> bool {
        self.read.queued
            || self.read.reattach
            || (self.read.authoritative_required && !self.read.failed)
            || self.flight.is_some()
            || self.barrier.is_some()
    }

    pub(super) fn read_refreshing(&self) -> bool {
        self.read.queued
            || self.read.reattach
            || (self.read.authoritative_required && !self.read.failed)
            || matches!(
                self.flight.as_ref().map(|flight| &flight.operation),
                Some(Operation::Read { .. })
            )
            || matches!(
                self.barrier.as_ref().map(|flight| &flight.operation),
                Some(Operation::Read { .. })
            )
    }

    pub(super) fn confirmed(&self) -> Option<&Value> {
        if self.read.queued
            || self.read.reattach
            || self.read.authoritative_required
            || self.read.failed
            || self.flight.is_some()
            || self.barrier.is_some()
        {
            return None;
        }
        self.snapshot.as_ref()
    }

    pub(super) fn rebind(&mut self, same_address: bool) {
        if !same_address {
            self.epoch_guard.fetch_add(1, Ordering::Release);
            *self = Self::default();
            return;
        }
        if let Some(flight) = self.flight.take() {
            match flight.operation {
                Operation::Write(_) => self.barrier = Some(flight),
                Operation::Read { retry } => self.write.retry.extend(retry),
            }
        }
        self.read.reattach = true;
        self.mark_transport_lost();
        self.read.recheck = false;
    }

    pub(super) fn invalidate(&mut self) {
        self.read.queued = true;
        self.invalidation_seq.fetch_add(1, Ordering::Release);
    }

    pub(super) fn invalidate_authoritative(&mut self) {
        self.read.queued = true;
        self.read.authoritative_required = true;
        self.invalidation_seq.fetch_add(1, Ordering::Release);
    }

    pub(super) fn invalidate_from_sse(&mut self) {
        self.read.queued = true;
    }

    pub(super) fn retry(&mut self, accepts: impl Fn(Choice) -> bool) {
        let appearance_locked = self.appearance_locked();
        let operation = self.flight.as_ref().map(|flight| &flight.operation);
        self.write
            .retry
            .extend(self.write.failed.iter().copied().filter(|choice| {
            !(appearance_locked && choice.is_appearance())
                && accepts(*choice)
                && !self.write.pending.contains(choice)
                && !matches!(operation, Some(Operation::Write(sent)) if sent.contains_key(choice))
                && !matches!(operation, Some(Operation::Read { retry }) if retry.contains(choice))
        }));
        if self.read.failed
            && self.write.retry.is_empty()
            && !matches!(operation, Some(Operation::Read { .. }))
        {
            self.invalidate();
        }
    }

    #[cfg(test)]
    pub(super) fn set_read_failed(&mut self, failed: bool) {
        self.read.failed = failed;
    }

    pub(super) fn read_failed(&self) -> bool {
        self.read.failed
    }

    pub(super) fn invalidation_seq(&self) -> u64 {
        self.invalidation_seq.load(Ordering::Acquire)
    }

    pub(super) fn invalidation_seq_guard(&self) -> (Arc<AtomicU64>, u64) {
        (
            self.invalidation_seq.clone(),
            self.invalidation_seq.load(Ordering::Acquire),
        )
    }

    pub(super) fn publish_seq(&self) -> u64 {
        self.publish_seq
    }

    pub(super) fn write_authority(&self) -> (Arc<AtomicU64>, u64) {
        (self.epoch_guard.clone(), self.transport_epoch)
    }

    pub(super) fn busy_for_external_write(&self) -> bool {
        self.refreshing()
            || !self.write.pending.is_empty()
            || self.next_transcript_ready()
            || !self.write.retry.is_empty()
            || !self.write.uncertain.is_empty()
            || self.confirmed_epoch != self.transport_epoch
            || self.read.failed
    }

    pub(super) fn apply_authoritative_mutation_snapshot(&mut self, snapshot: Value) {
        self.snapshot = Some(snapshot);
        self.read.failed = false;
        self.publish_seq = self.publish_seq.wrapping_add(1);
        self.invalidate_authoritative();
    }

    pub(super) fn apply_external_snapshot(
        &mut self,
        snapshot: Value,
        expected_seq: Option<u64>,
        expected_publish_seq: Option<u64>,
    ) -> bool {
        if self.read.reattach
            || self.read.queued
            || self.flight.is_some()
            || expected_seq.is_some_and(|seq| seq != self.invalidation_seq.load(Ordering::Acquire))
            || expected_publish_seq.is_some_and(|seq| seq != self.publish_seq)
        {
            self.invalidate();
            return false;
        }
        self.snapshot = Some(snapshot);
        self.read.failed = false;
        self.read.authoritative_required = false;
        self.invalidation_seq.fetch_add(1, Ordering::Release);
        self.publish_seq = self.publish_seq.wrapping_add(1);
        true
    }

    #[cfg(test)]
    pub(super) fn seed_external_snapshot(&mut self, snapshot: Value) {
        self.snapshot = Some(snapshot);
        self.read.failed = false;
        self.read.authoritative_required = false;
        self.invalidation_seq.fetch_add(1, Ordering::Release);
        self.publish_seq = self.publish_seq.wrapping_add(1);
    }

    pub(super) fn awaiting_initial_read(&self) -> bool {
        self.snapshot.is_none() && !self.read.failed
    }

    #[cfg(test)]
    pub(super) fn write_failed(&self) -> bool {
        !self.write.failed.is_empty()
    }

    pub(super) fn any_failure(&self, accepts: impl Fn(Choice) -> bool) -> bool {
        self.write.failed.iter().copied().any(accepts)
    }

    #[cfg(test)]
    pub(super) fn write_failed_other_than(&self, choice: Choice) -> bool {
        self.write.failed.iter().any(|failed| *failed != choice)
    }

    pub(super) fn transport_epoch(&self) -> u64 {
        self.transport_epoch
    }

    pub(super) fn requested(&self, choice: Choice) -> Option<&'static str> {
        match self.write.requested.get(&choice)? {
            ChoiceValue::Text(value) => Some(*value),
            ChoiceValue::CustomPreset(_) => Some("custom"),
            ChoiceValue::Shortcut(_)
            | ChoiceValue::Palette(_)
            | ChoiceValue::Environment { .. }
            | ChoiceValue::OpenCodeBinary(_)
            | ChoiceValue::OpenCodeBinaries(_)
            | ChoiceValue::ModelList(_)
            | ChoiceValue::Bool(_)
            | ChoiceValue::OwnedText(_)
            | ChoiceValue::OptionalText(_) => None,
        }
    }

    pub(super) fn choice_failed(&self, choice: Choice) -> bool {
        self.write.failed.contains(&choice)
    }

    pub(super) fn choice_pending(&self, choice: Choice) -> bool {
        let in_flight = |flight: &Option<Flight>| match flight.as_ref().map(|f| &f.operation) {
            Some(Operation::Write(sent)) => sent.contains_key(&choice),
            Some(Operation::Read { retry }) => retry.contains(&choice),
            None => false,
        };
        self.write.pending.contains(&choice)
            || self.write.retry.contains(&choice)
            || self.write.uncertain.contains_key(&choice)
            || self
                .write
                .transcript_queue
                .iter()
                .any(|batch| batch.contains_key(&choice))
            || in_flight(&self.flight)
            || in_flight(&self.barrier)
    }

    pub(super) fn unsettled(&self) -> bool {
        self.flight.is_some()
            || self.barrier.is_some()
            || !self.write.pending.is_empty()
            || self.next_transcript_ready()
            || !self.write.retry.is_empty()
            || (self.read.queued && !self.write.requested.is_empty())
    }
}

impl Flight {
    fn result(&self) -> Option<FlightOutcome> {
        match self.reply.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(_) if self.reply.is_closed() && self.reply.is_empty() => {
                Some((false, false, Skip::None, (0, 0, 0, 0), None))
            }
            Err(_) => None,
        }
    }
}

fn merge_json(target: &mut Value, patch: Value) {
    match (target, patch) {
        (Value::Object(dst), Value::Object(src)) => {
            for (key, value) in src {
                merge_json(dst.entry(key).or_insert(Value::Null), value);
            }
        }
        (slot, value) => *slot = value,
    }
}
