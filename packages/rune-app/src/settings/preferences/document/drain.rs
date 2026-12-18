use super::{Choice, ChoiceValue, Document};
#[cfg(not(target_arch = "wasm32"))]
use super::{Flight, Operation};
use serde_json::Value;

impl Document {
    #[cfg(not(target_arch = "wasm32"))]
    fn flight_has_write(flight: &Option<Flight>) -> bool {
        matches!(
            flight.as_ref().map(|f| &f.operation),
            Some(Operation::Write(sent)) if !sent.is_empty()
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::settings::preferences) fn has_unconfirmed(&self) -> bool {
        !self.write.requested.is_empty()
            || !self.write.transcript_queue.is_empty()
            || Self::flight_has_write(&self.flight)
            || Self::flight_has_write(&self.barrier)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::settings::preferences) fn prepare_drain(
        &mut self,
        current_rev: Option<u64>,
        retry_failed: bool,
        atomic: bool,
        external_unconfirmed: bool,
    ) {
        let reading_rev = self.flight.as_ref().and_then(|flight| {
            (matches!(flight.operation, Operation::Read { .. })
                && flight.transport_epoch == self.transport_epoch)
                .then_some(flight.started_rev)
        });
        let needs_revalidation = (retry_failed && self.read.failed)
            || (retry_failed && !atomic && self.has_stale_sensitive_write())
            || (!self.read.failed
                && self.confirmed_epoch != self.transport_epoch
                && reading_rev.is_none());
        if needs_revalidation && self.has_unconfirmed() {
            self.invalidate();
        }
        if let Some(rev) = current_rev
            && (self.has_unconfirmed() || external_unconfirmed)
            && rev != self.snapshot_rev
            && reading_rev != Some(rev)
        {
            if external_unconfirmed {
                self.invalidate_authoritative();
            } else {
                self.invalidate();
            }
        }
    }

    pub(in crate::settings::preferences) fn needs_fresh_palette_snapshot(&self) -> bool {
        self.write.pending.contains(&Choice::PaletteMutation)
            && matches!(
                self.write.requested.get(&Choice::PaletteMutation),
                Some(ChoiceValue::Palette(mutation))
                    if mutation.needs_fresh_snapshot(self.snapshot.as_ref().unwrap_or(&Value::Null))
            )
    }

    pub(super) fn has_stale_sensitive_write(&self) -> bool {
        self.write
            .pending
            .iter()
            .any(|choice| matches!(choice, Choice::NotificationRoute(..)))
            || self.next_transcript_ready()
                && self.write.transcript_queue.front().is_some_and(|batch| {
                    batch.iter().any(|(choice, value)| match (choice, value) {
                        (Choice::TranscriptRow(row), ChoiceValue::Text(mode)) => {
                            row.needs_fresh_snapshot(mode)
                        }
                        _ => false,
                    })
                })
    }

    pub(super) fn needs_fresh_snapshot(&self) -> bool {
        (self
            .write
            .pending
            .iter()
            .any(|choice| matches!(choice, Choice::NotificationRoute(..)))
            && !self
                .snapshot
                .as_ref()
                .is_some_and(|doc| doc["settings"]["notificationRouting"].is_object()))
            || self.next_transcript_ready()
                && self.write.transcript_queue.front().is_some_and(|batch| {
                    batch.iter().any(|(choice, value)| match (choice, value) {
                        (Choice::TranscriptRow(row), ChoiceValue::Text(mode)) => {
                            row.needs_fresh_snapshot(mode)
                        }
                        _ => false,
                    })
                })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::settings::preferences) fn draining(&self) -> bool {
        let writes_allowed = !self.read.failed && self.confirmed_epoch == self.transport_epoch;
        self.has_unconfirmed()
            && (self.flight.is_some()
                || self.barrier.is_some()
                || !self.write.retry.is_empty()
                || self.read.queued
                || writes_allowed
                    && (!self.write.pending.is_empty() || self.next_transcript_ready()))
    }
}
