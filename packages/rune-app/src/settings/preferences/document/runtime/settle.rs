use super::super::{Choice, Choices, Document, Operation, is_transcript};
use super::merge_transcript_row;
use serde_json::Value;

impl Document {
    pub(super) fn settle(
        &mut self,
        operation: Operation,
        patched: bool,
        snapshot: Option<Value>,
        current: bool,
        flight_epoch: u64,
        defer_revoked: bool,
        stale_authoritative: bool,
    ) {
        // Any GET response (retry read, passive read, or fallback readback after a failed PATCH,
        // including a pre-reattach barrier readback or a read started before a transport outage)
        // predates newer server state and must not confirm writes, clear read errors,
        // publish a stale snapshot, or lose a pending Retry intent.
        let stale_read = !patched
            && (self.read.queued
                || stale_authoritative
                || (!current && self.read.reattach)
                || flight_epoch != self.transport_epoch);
        let defer_uncertain = !patched
            && stale_read
            && current
            && self.read.queued
            && (defer_revoked || flight_epoch == self.transport_epoch);
        if let Operation::Write(sent) = &operation {
            for (&choice, value) in sent {
                if defer_uncertain {
                    if is_transcript(choice) {
                        if !self.transcript_superseded(choice) {
                            self.write.requested.insert(choice, value.clone());
                            self.write.uncertain.insert(choice, value.clone());
                        }
                    } else if self.write.requested.get(&choice) == Some(value)
                        && !self.write.pending.contains(&choice)
                    {
                        self.write.uncertain.insert(choice, value.clone());
                    }
                    continue;
                }
                let confirmed = !stale_read
                    && snapshot
                        .as_ref()
                        .is_some_and(|data| choice.confirmed(value, data));
                if is_transcript(choice) {
                    if confirmed {
                        if self.write.requested.get(&choice) == Some(value) {
                            self.write.requested.remove(&choice);
                            self.write.failed.remove(&choice);
                        }
                        if choice == Choice::TranscriptPreset {
                            self.write.post_preset_rows.clear();
                        } else if self.write.failed.contains(&Choice::TranscriptPreset)
                            || self.write.uncertain.contains_key(&Choice::TranscriptPreset)
                        {
                            merge_transcript_row(
                                &mut self.write.post_preset_rows,
                                choice,
                                value.clone(),
                            );
                        }
                    } else if !self.transcript_superseded(choice) {
                        self.write.requested.insert(choice, value.clone());
                        self.write.failed.insert(choice);
                        self.notification_failure |= current && !choice.has_dedicated_error();
                    }
                } else if self.write.requested.get(&choice) == Some(value)
                    && !self.write.pending.contains(&choice)
                    && !confirmed
                {
                    self.write.failed.insert(choice);
                    self.notification_failure |= current && !choice.has_dedicated_error();
                }
            }
        }
        if stale_read {
            if let Operation::Read { retry } = operation {
                self.write.retry.extend(retry);
            }
            return;
        }
        if current
            && matches!(operation, Operation::Read { .. })
            && !self.write.uncertain.is_empty()
        {
            for (choice, value) in std::mem::take(&mut self.write.uncertain) {
                let confirmed = snapshot
                    .as_ref()
                    .is_some_and(|data| choice.confirmed(&value, data));
                if is_transcript(choice) {
                    if confirmed {
                        if self.write.requested.get(&choice) == Some(&value) {
                            self.write.requested.remove(&choice);
                            self.write.failed.remove(&choice);
                        }
                        if choice == Choice::TranscriptPreset {
                            self.write.post_preset_rows.clear();
                        } else if self.write.failed.contains(&Choice::TranscriptPreset)
                            || self.write.uncertain.contains_key(&Choice::TranscriptPreset)
                        {
                            merge_transcript_row(&mut self.write.post_preset_rows, choice, value);
                        }
                    } else if !self.transcript_superseded(choice) {
                        self.write.requested.insert(choice, value);
                        self.write.failed.insert(choice);
                        self.notification_failure |= !choice.has_dedicated_error();
                    }
                } else if self.write.requested.get(&choice) == Some(&value)
                    && !self.write.pending.contains(&choice)
                {
                    if confirmed {
                        self.write.requested.remove(&choice);
                        self.write.failed.remove(&choice);
                    } else {
                        self.write.failed.insert(choice);
                        self.notification_failure |= !choice.has_dedicated_error();
                    }
                }
            }
        }
        if current {
            self.read.failed = snapshot.is_none();
            // Release editors blocked behind a failed read. Keep their choices for explicit Retry.
            if self.read.failed {
                self.write.pending.retain(|&choice| {
                    if matches!(
                        choice,
                        Choice::UpdateFeed
                            | Choice::Environment
                            | Choice::OpenCodeBinary
                            | Choice::OpenCodeBinaries
                            | Choice::PaletteMutation
                            | Choice::SidecarsOverDirectHttps
                            | Choice::Advanced(_)
                            | Choice::Shortcut(_)
                            | Choice::ShortcutReset
                    ) {
                        self.write.failed.insert(choice);
                        return false;
                    }
                    true
                });
            }
        }
        if let Some(snapshot) = snapshot {
            self.write.requested.retain(|&choice, value| {
                // A response already in flight can predate a queued gesture, even for the same value.
                let eligible = !self.write.pending.contains(&choice)
                    && match &operation {
                        Operation::Write(sent) => sent.get(&choice) == Some(value),
                        Operation::Read { .. } => self.write.failed.contains(&choice),
                    };
                if eligible && choice.confirmed(value, &snapshot) {
                    self.write.pending.remove(&choice);
                    self.write.failed.remove(&choice);
                    if choice == Choice::TranscriptPreset {
                        self.write.post_preset_rows.clear();
                    } else if matches!(choice, Choice::TranscriptRow(_))
                        && self.write.failed.contains(&Choice::TranscriptPreset)
                    {
                        merge_transcript_row(
                            &mut self.write.post_preset_rows,
                            choice,
                            value.clone(),
                        );
                    }
                    false
                } else {
                    true
                }
            });
            if let Operation::Read { ref retry } = operation {
                let mut preset_retry = Choices::new();
                let mut row_retry = Choices::new();
                for &choice in retry.intersection(&self.write.failed) {
                    if is_transcript(choice) {
                        if let Some(value) = self.write.requested.get(&choice).cloned() {
                            if choice == Choice::TranscriptPreset {
                                preset_retry.insert(choice, value);
                            } else {
                                row_retry.insert(choice, value);
                            }
                        }
                    } else {
                        self.write.pending.insert(choice);
                    }
                }
                if !preset_retry.is_empty() {
                    let mut rows = std::mem::take(&mut self.write.post_preset_rows);
                    for (choice, value) in row_retry {
                        merge_transcript_row(&mut rows, choice, value);
                    }
                    for (&choice, value) in &rows {
                        self.write.requested.insert(choice, value.clone());
                    }
                    row_retry = rows;
                }
                if !row_retry.is_empty() {
                    for &choice in row_retry.keys() {
                        self.write.failed.remove(&choice);
                    }
                    self.requeue_transcript_front(row_retry);
                }
                if !preset_retry.is_empty() {
                    for &choice in preset_retry.keys() {
                        self.write.failed.remove(&choice);
                    }
                    self.requeue_transcript_front(preset_retry);
                }
            }
            if current {
                let stale_publish = (!patched && self.read.queued)
                    || stale_authoritative
                    || flight_epoch != self.transport_epoch;
                if !stale_publish || self.snapshot.is_none() {
                    self.snapshot = Some(snapshot);
                    self.publish_seq = self.publish_seq.wrapping_add(1);
                }
                if matches!(operation, Operation::Read { .. })
                    && flight_epoch == self.transport_epoch
                {
                    self.confirmed_epoch = flight_epoch;
                    self.read.recheck = false;
                    if !stale_publish {
                        self.read.fresh_for_write = true;
                    }
                }
            }
        }
    }

    pub(super) fn requeue_skipped_write(
        &mut self,
        sent: Choices,
        transport_lost: bool,
        prefs_transport_lost: bool,
    ) {
        self.read.fresh_for_write = false;
        if transport_lost {
            self.mark_transport_lost();
            if !prefs_transport_lost {
                self.invalidate();
            }
        } else {
            self.invalidate();
        }
        if sent.keys().any(|choice| is_transcript(*choice)) {
            self.requeue_transcript_front(sent);
        } else {
            for (choice, value) in sent {
                if self.write.requested.get(&choice) == Some(&value) {
                    self.write.pending.insert(choice);
                }
            }
        }
    }
}
