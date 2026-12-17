mod dispatch;
mod settle;
#[cfg(test)]
mod tests;

use super::{Choice, ChoiceValue, Choices, Document, Operation, Skip};
use crate::settings::{
    preferences::{Backend, Owner},
    transcript_preset::Row,
};
use std::sync::atomic::Ordering;

pub(super) fn merge_transcript_row(rows: &mut Choices, choice: Choice, value: ChoiceValue) {
    let thinking = Choice::TranscriptRow(Row::Thinking);
    let thinking_default = Choice::TranscriptRow(Row::ThinkingDefault);
    let thinking_visible = Choice::TranscriptRow(Row::ThinkingVisible);
    let usage = Choice::TranscriptRow(Row::Usage);
    let usage_default = Choice::TranscriptRow(Row::UsageDefault);
    let usage_visible = Choice::TranscriptRow(Row::UsageVisible);
    match (choice, &value) {
        (Choice::TranscriptRow(Row::UsageVisible), _)
        | (Choice::TranscriptRow(Row::Usage), ChoiceValue::Text("hidden")) => {
            if let Some(ChoiceValue::Text(mode @ ("collapsed" | "expanded"))) = rows.remove(&usage)
            {
                rows.insert(usage_default, ChoiceValue::Text(mode));
            }
            if choice == usage {
                rows.remove(&usage_visible);
            }
        }
        (Choice::TranscriptRow(Row::Usage), _) => {
            rows.remove(&usage_default);
            rows.remove(&usage_visible);
        }
        (Choice::TranscriptRow(Row::ThinkingVisible), _)
        | (Choice::TranscriptRow(Row::Thinking), ChoiceValue::Text("hidden")) => {
            if let Some(ChoiceValue::Text(mode @ ("collapsed" | "expanded"))) =
                rows.remove(&thinking)
            {
                rows.insert(thinking_default, ChoiceValue::Text(mode));
            }
            if choice == thinking {
                rows.remove(&thinking_visible);
            }
        }
        (Choice::TranscriptRow(Row::ThinkingDefault), _) => {
            if let Some(ChoiceValue::Text(mode)) = rows.remove(&thinking) {
                let mode = if mode == "hidden" {
                    "hidden"
                } else {
                    "visible"
                };
                rows.insert(thinking_visible, ChoiceValue::Text(mode));
            }
        }
        (Choice::TranscriptRow(Row::Thinking), _) => {
            rows.remove(&thinking_default);
            rows.remove(&thinking_visible);
        }
        _ => {}
    }
    rows.insert(choice, value);
}

impl Document {
    pub(in crate::settings::preferences) fn poll(
        &mut self,
        backend: &Backend,
        owner: Owner,
        active_client_ids: &[String],
        seen_drops: u64,
        prefs_transport_lost: bool,
        external_write_in_flight: bool,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) -> (bool, bool) {
        let mut changed = false;
        let mut settled = false;
        if backend.client.transport_drops_sum(active_client_ids) != seen_drops
            || (self.transport_revalidated() && backend.client.attestation_revoked())
        {
            let was_confirmed = self.confirmed_epoch == self.transport_epoch;
            self.mark_transport_lost();
            if was_confirmed {
                changed = true;
            }
        }
        if let Some(flight) = &self.barrier {
            let Some((
                patched,
                _uncertain_transport,
                skipped,
                (read_rev, _read_inv, read_drops, read_gen),
                snapshot,
            )) = flight.result()
            else {
                return (false, false);
            };
            if let Some(flight) = self.barrier.take() {
                if skipped != Skip::None {
                    match flight.operation {
                        Operation::Write(sent) => self.requeue_skipped_write(
                            sent,
                            skipped == Skip::Transport,
                            prefs_transport_lost,
                        ),
                        Operation::Read { retry } => {
                            self.write.retry.extend(retry);
                            self.invalidate();
                        }
                    }
                } else {
                    let flight_client = &flight.client;
                    let revoked = snapshot.is_some()
                        && flight_client.tracks_server_attestation()
                        && (flight_client.drop_generation() != read_gen
                            || flight_client.needs_capability_recheck()
                            || flight_client.has_unattested_stream_drop());
                    if revoked {
                        self.mark_transport_lost();
                        self.invalidate();
                    } else if flight_client.preferences_revision(owner) != read_rev
                        || flight_client.transport_drops_sum(active_client_ids) != read_drops
                    {
                        self.invalidate();
                    }
                    let snapshot = if revoked { None } else { snapshot };
                    let patched = patched && !revoked;
                    self.settle(
                        flight.operation,
                        patched,
                        snapshot,
                        false,
                        flight.transport_epoch,
                        false,
                        false,
                    );
                }
                changed = true;
                settled = true;
            }
        }
        if let Some(flight) = &self.flight {
            let Some((
                patched,
                uncertain_transport,
                skipped,
                (read_rev, read_inv, read_drops, read_gen),
                snapshot,
            )) = flight.result()
            else {
                return (changed, settled);
            };
            if let Some(flight) = self.flight.take() {
                if skipped != Skip::None {
                    match flight.operation {
                        Operation::Write(sent) => self.requeue_skipped_write(
                            sent,
                            skipped == Skip::Transport,
                            prefs_transport_lost,
                        ),
                        Operation::Read { retry } => {
                            self.write.retry.extend(retry);
                            self.invalidate();
                        }
                    }
                } else {
                    let flight_client = &flight.client;
                    let revoked = snapshot.is_some()
                        && flight_client.tracks_server_attestation()
                        && (flight_client.drop_generation() != read_gen
                            || flight_client.needs_capability_recheck()
                            || flight_client.has_unattested_stream_drop());
                    let rev_changed = flight_client.preferences_revision(owner) != read_rev;
                    let drops_changed =
                        flight_client.transport_drops_sum(active_client_ids) != read_drops;
                    if revoked || uncertain_transport {
                        self.mark_transport_lost();
                        self.invalidate();
                    } else if rev_changed || drops_changed {
                        self.invalidate();
                    } else if !patched
                        && snapshot.is_some()
                        && flight.transport_epoch == self.transport_epoch
                        && self.invalidation_seq.load(Ordering::Acquire) == read_inv
                    {
                        self.read.queued = false;
                    }
                    let stale_authoritative = self.read.authoritative_required
                        && self.invalidation_seq.load(Ordering::Acquire) != read_inv;
                    let defer_revoked = (revoked && patched) || uncertain_transport;
                    let snapshot = if revoked { None } else { snapshot };
                    let patched = patched && !revoked;
                    let fresh_publish = !revoked
                        && !uncertain_transport
                        && !self.read.queued
                        && !stale_authoritative
                        && flight.transport_epoch == self.transport_epoch
                        && !rev_changed
                        && !drops_changed;
                    let has_snapshot = snapshot.is_some();
                    let is_read = matches!(flight.operation, Operation::Read { .. });
                    self.settle(
                        flight.operation,
                        patched,
                        snapshot,
                        true,
                        flight.transport_epoch,
                        defer_revoked,
                        stale_authoritative,
                    );
                    if has_snapshot && fresh_publish {
                        self.snapshot_rev = read_rev;
                        if is_read {
                            self.read.authoritative_required = false;
                        }
                    }
                }
                changed = true;
                settled = true;
            }
        }
        if external_write_in_flight {
            return (changed, settled);
        }
        if self.dispatch_next(
            backend,
            owner,
            active_client_ids,
            seen_drops,
            main,
            window,
            &mut changed,
        ) {
            changed = true;
        }
        (changed, settled)
    }
}
