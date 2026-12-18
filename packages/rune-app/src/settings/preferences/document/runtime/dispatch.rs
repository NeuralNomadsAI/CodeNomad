use super::super::{Choice, ChoiceValue, Document, Flight, Operation, Skip};
use crate::settings::{
    notification_routing,
    preferences::{Backend, Owner, platform},
};
use codenomad_client::{bounded, settings::PatchOutcome};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::Ordering},
};

impl Document {
    pub(super) fn dispatch_next(
        &mut self,
        backend: &Backend,
        owner: Owner,
        active_client_ids: &[String],
        seen_drops: u64,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
        changed: &mut bool,
    ) -> bool {
        if self.appearance_locked() {
            self.purge_appearance_writes();
        }
        let writes_allowed = !self.read.failed && self.confirmed_epoch == self.transport_epoch;
        let atomic = backend.client.supports_atomic_settings_patches();
        let Some(operation) =
            self.select_operation(backend, owner, writes_allowed, atomic, changed)
        else {
            return false;
        };
        self.spawn_flight(
            operation,
            atomic,
            backend,
            owner,
            active_client_ids,
            seen_drops,
            main,
            window,
        );
        true
    }

    fn select_operation(
        &mut self,
        backend: &Backend,
        owner: Owner,
        writes_allowed: bool,
        atomic: bool,
        changed: &mut bool,
    ) -> Option<Operation> {
        if writes_allowed
            && !atomic
            && !backend.client.needs_capability_recheck()
            && self.write.pending.contains(&Choice::Environment)
            && self
                .write
                .requested
                .get(&Choice::Environment)
                .is_some_and(ChoiceValue::needs_atomic_mask)
        {
            self.write.pending.remove(&Choice::Environment);
            self.write.failed.insert(Choice::Environment);
            *changed = true;
        }
        let sse_stale = backend.client.preferences_revision(owner) != self.snapshot_rev;
        let binaries_need_fresh = self.write.pending.contains(&Choice::OpenCodeBinaries);
        let palette_needs_fresh = self.needs_fresh_palette_snapshot();
        let needs_fresh_on_stale = (!atomic && self.has_stale_sensitive_write())
            || self.write.pending.iter().any(|c| c.depends_on_snapshot())
            || self
                .write
                .transcript_queue
                .front()
                .is_some_and(|batch| batch.contains_key(&Choice::TranscriptPreset));
        let needs_fresh_on_disk = !atomic && self.needs_fresh_snapshot();
        let operation = if !self.write.retry.is_empty() {
            self.read.reattach = false;
            self.read.queued = false;
            Operation::Read {
                retry: std::mem::take(&mut self.write.retry),
            }
        } else if std::mem::take(&mut self.read.reattach)
            || (self.read.authoritative_required && (!self.read.failed || self.read.queued))
            || (writes_allowed
                && ((needs_fresh_on_stale
                    && (self.read.queued || sse_stale || self.snapshot.is_none()))
                    || ((needs_fresh_on_disk || binaries_need_fresh || palette_needs_fresh)
                        && !self.read.fresh_for_write)
                    || ((binaries_need_fresh || palette_needs_fresh)
                        && (self.read.queued || sse_stale))
                    || (!self.write.uncertain.is_empty() && self.read.queued)))
        {
            self.read.queued = false;
            Operation::Read {
                retry: BTreeSet::new(),
            }
        } else if writes_allowed && !self.write.pending.is_empty() {
            self.read.fresh_for_write = false;
            if self.write.pending.contains(&Choice::PaletteMutation)
                && matches!(
                    self.write.requested.get(&Choice::PaletteMutation),
                    Some(ChoiceValue::Palette(mutation))
                        if mutation
                            .reject_before_send(self.snapshot.as_ref().unwrap_or(&Value::Null))
                )
            {
                self.write.pending.remove(&Choice::PaletteMutation);
                self.write.failed.insert(Choice::PaletteMutation);
                *changed = true;
                if self.write.pending.is_empty() {
                    return None;
                }
            }
            let pending = std::mem::take(&mut self.write.pending);
            Operation::Write(
                pending
                    .into_iter()
                    .filter_map(|choice| {
                        let value = self.write.requested.get_mut(&choice)?;
                        if let ChoiceValue::ModelList(list) = value {
                            list.rebase(choice, self.snapshot.as_ref().unwrap_or(&Value::Null));
                        }
                        Some((choice, value.clone()))
                    })
                    .collect(),
            )
        } else if writes_allowed && self.next_transcript_ready() {
            loop {
                let Some(mut batch) = self.write.transcript_queue.pop_front() else {
                    return None;
                };
                // Freeze the first restore after coalescing. Retry must replay those exact rows.
                if let Some(value @ ChoiceValue::Text("custom")) =
                    batch.get_mut(&Choice::TranscriptPreset)
                {
                    let saved = &self.snapshot.as_ref().unwrap_or(&Value::Null)["settings"];
                    let rows = value.preset_patch(saved);
                    if rows.as_object().is_none_or(|fields| fields.is_empty()) {
                        *changed = true;
                        continue;
                    }
                    *value = ChoiceValue::CustomPreset(rows);
                }
                self.read.fresh_for_write = false;
                break Operation::Write(batch);
            }
        } else if std::mem::take(&mut self.read.queued) {
            Operation::Read {
                retry: BTreeSet::new(),
            }
        } else {
            return None;
        };
        Some(operation)
    }

    fn build_patch(&self, operation: &Operation, atomic: bool) -> (Option<Value>, bool, bool) {
        let Operation::Write(sent) = operation else {
            return (None, false, false);
        };
        let mut patch = json!({});
        let relies_on_atomic = sent.iter().any(|(choice, value)| match (choice, value) {
            (Choice::NotificationRoute(..), _) => true,
            (Choice::TranscriptRow(row), ChoiceValue::Text(mode)) => row.needs_fresh_snapshot(mode),
            (Choice::Environment, value) => value.needs_atomic_mask(),
            _ => false,
        });
        let binaries_sensitive = sent.contains_key(&Choice::OpenCodeBinaries);
        let palette_sensitive = sent.get(&Choice::PaletteMutation).is_some_and(|value| {
            matches!(
                value,
                ChoiceValue::Palette(mutation)
                    if mutation
                        .needs_fresh_snapshot(self.snapshot.as_ref().unwrap_or(&Value::Null))
            )
        });
        let needs_fresh = (!atomic && relies_on_atomic)
            || binaries_sensitive
            || palette_sensitive
            || sent.keys().any(|c| c.depends_on_snapshot());
        if !atomic
            && sent
                .keys()
                .any(|choice| matches!(choice, Choice::NotificationRoute(..)))
            && let Some(before) = self.snapshot.as_ref()
            && !before["settings"]["notificationRouting"].is_object()
        {
            patch["settings"]["notificationRouting"] = notification_routing::seed(before);
        }
        let appearance_locked = self.appearance_locked();
        for (&choice, value) in sent {
            if appearance_locked && choice.is_appearance() {
                continue;
            }
            choice.put(
                &mut patch,
                value,
                self.snapshot.as_ref().unwrap_or(&Value::Null),
                atomic,
            );
        }
        (Some(patch), needs_fresh, atomic && relies_on_atomic)
    }

    fn spawn_flight(
        &mut self,
        operation: Operation,
        atomic: bool,
        backend: &Backend,
        owner: Owner,
        active_client_ids: &[String],
        seen_drops: u64,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) {
        let (patch, write_needs_fresh, atomic_bound) = self.build_patch(&operation, atomic);
        let recheck_capabilities = patch.is_none()
            && self.confirmed_epoch != self.transport_epoch
            && (backend.client.needs_capability_recheck()
                || (self.read.recheck && backend.client.tracks_server_attestation()));
        let prepared_atomic = atomic;
        let prepared_gen = backend.client.drop_generation();
        let drop_watch = backend.client.watch_drops(active_client_ids);
        let (sender, reply) = bounded(1);
        let transport_epoch = self.transport_epoch;
        let epoch_guard = Arc::clone(&self.epoch_guard);
        let invalidation_seq = Arc::clone(&self.invalidation_seq);
        let prepared_inv = self.invalidation_seq.load(Ordering::Acquire);
        let snapshot_rev = self.snapshot_rev;
        #[cfg(not(target_arch = "wasm32"))]
        let started_rev = backend.client.preferences_revision(owner);
        self.flight = Some(Flight {
            operation,
            client: backend.client.clone(),
            reply,
            transport_epoch,
            #[cfg(not(target_arch = "wasm32"))]
            started_rev,
            _drop_watch: drop_watch,
        });
        let (backend, main, window) = (backend.clone(), main.clone(), window.clone());
        let active_client_ids = active_client_ids.to_vec();
        #[cfg(test)]
        let pre_patch_gate = if patch.is_some() {
            self.pre_patch_gate.take()
        } else {
            None
        };
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(test)]
            if let Some(gate) = pre_patch_gate {
                let _ = gate.recv().await;
            }
            let mut snapshot = None;
            let mut patched = false;
            let mut rejected = false;
            let mut uncertain_transport = false;
            let mut skipped = Skip::None;
            let mut read_rev = backend.client.preferences_revision(owner);
            let mut read_inv = invalidation_seq.load(Ordering::Acquire);
            let mut read_drops = backend.client.transport_drops_sum(&active_client_ids);
            let mut read_gen = backend.client.drop_generation();
            let had_patch = patch.is_some();
            if let Some(patch) = patch {
                let mut pre_patch_ok = epoch_guard.load(Ordering::Acquire) == transport_epoch
                    && read_drops == seen_drops
                    && read_gen == prepared_gen
                    && !backend.client.needs_capability_recheck()
                    && prepared_atomic == backend.client.supports_atomic_settings_patches();
                if pre_patch_ok
                    && backend.client.tracks_server_attestation()
                    && backend.client.has_unattested_stream_drop()
                {
                    if backend.attest_server().await.is_err() {
                        pre_patch_ok = false;
                    } else {
                        read_drops = backend.client.transport_drops_sum(&active_client_ids);
                        read_gen = backend.client.drop_generation();
                        pre_patch_ok = epoch_guard.load(Ordering::Acquire) == transport_epoch
                            && read_drops == seen_drops
                            && read_gen == prepared_gen
                            && !backend.client.needs_capability_recheck()
                            && !backend.client.has_unattested_stream_drop()
                            && prepared_atomic == backend.client.supports_atomic_settings_patches();
                    }
                }
                if !pre_patch_ok {
                    skipped = Skip::Transport;
                } else {
                    read_rev = backend.client.preferences_revision(owner);
                    read_inv = invalidation_seq.load(Ordering::Acquire);
                    if write_needs_fresh && (read_rev != snapshot_rev || read_inv != prepared_inv) {
                        skipped = Skip::Stale;
                    } else {
                        #[cfg(mobile)]
                        let marker_ok =
                            crate::platform::storage::persist_unconfirmed_preference_writes(
                                marker_gen,
                            )
                            .await
                            .is_ok();
                        #[cfg(not(mobile))]
                        let marker_ok = true;
                        if !marker_ok {
                            rejected = true;
                        } else {
                            // Recheck transport, capability, and document freshness after marker
                            // persistence so an invalidation or disconnect during disk I/O never
                            // admits a stale write.
                            read_drops = backend.client.transport_drops_sum(&active_client_ids);
                            read_gen = backend.client.drop_generation();
                            let post_marker_ok = epoch_guard.load(Ordering::Acquire)
                                == transport_epoch
                                && read_drops == seen_drops
                                && read_gen == prepared_gen
                                && !backend.client.needs_capability_recheck()
                                && (!backend.client.tracks_server_attestation()
                                    || !backend.client.has_unattested_stream_drop())
                                && prepared_atomic
                                    == backend.client.supports_atomic_settings_patches();
                            read_rev = backend.client.preferences_revision(owner);
                            read_inv = invalidation_seq.load(Ordering::Acquire);
                            if !post_marker_ok {
                                skipped = Skip::Transport;
                            } else if write_needs_fresh
                                && (read_rev != snapshot_rev || read_inv != prepared_inv)
                            {
                                skipped = Skip::Stale;
                            } else {
                                match owner.patch(&backend, &patch, atomic_bound).await {
                                    PatchOutcome::Applied(value) => {
                                        snapshot = Some(value);
                                        patched = true;
                                    }
                                    PatchOutcome::Rejected => {
                                        rejected = true;
                                    }
                                    PatchOutcome::Uncertain => {}
                                }
                            }
                        }
                    }
                }
            }
            // A lost receipt gets one readback, never an automatic replay.
            if skipped == Skip::None && !rejected && snapshot.is_none() {
                let transport_changed = epoch_guard.load(Ordering::Acquire) != transport_epoch
                    || backend.client.transport_drops_sum(&active_client_ids) != seen_drops
                    || (had_patch
                        && backend.client.tracks_server_attestation()
                        && (backend.client.drop_generation() != read_gen
                            || backend.client.needs_capability_recheck()));
                if transport_changed {
                    if !had_patch {
                        skipped = Skip::Transport;
                    } else {
                        uncertain_transport = true;
                    }
                } else {
                    let must_attest = recheck_capabilities
                        || backend.client.needs_capability_recheck()
                        || (backend.client.tracks_server_attestation()
                            && backend.client.has_unattested_stream_drop());
                    let attested = !must_attest
                        || (backend.attest_server().await.is_ok()
                            && !backend.client.needs_capability_recheck()
                            && !backend.client.has_unattested_stream_drop());
                    let still_current = epoch_guard.load(Ordering::Acquire) == transport_epoch
                        && backend.client.transport_drops_sum(&active_client_ids) == seen_drops;
                    if attested && still_current {
                        read_rev = backend.client.preferences_revision(owner);
                        read_inv = invalidation_seq.load(Ordering::Acquire);
                        read_drops = backend.client.transport_drops_sum(&active_client_ids);
                        read_gen = backend.client.drop_generation();
                        snapshot = owner.read(&backend).await.ok();
                    } else if attested && !had_patch {
                        skipped = Skip::Transport;
                    } else if had_patch {
                        uncertain_transport = true;
                    }
                }
            }
            let _ = sender
                .send((
                    patched,
                    uncertain_transport,
                    skipped,
                    (read_rev, read_inv, read_drops, read_gen),
                    snapshot,
                ))
                .await;
            for wake in [main, window].into_iter().flatten() {
                wake();
            }
        });
    }
}
