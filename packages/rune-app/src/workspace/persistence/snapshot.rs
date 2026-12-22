use super::super::{Snapshot, encode_for_save};
use super::Persistence;
#[cfg(not(target_arch = "wasm32"))]
use crate::files::document::store::Store as Documents;
use codenomad_client::{TryRecvError, bounded};

impl Persistence {
    pub fn dirty(&mut self, now: f64) {
        self.due = now + 0.25;
    }

    pub fn poll_save_ready(&mut self, revision: u64, now: f64, tx: &mut rune::Tx) -> bool {
        if let Some((started_seq, rx)) = &self.saving {
            match rx.try_recv() {
                Ok((saved, Ok(true))) => {
                    if saved != revision
                        || self
                            .store
                            .as_ref()
                            .is_none_or(|store| store.stage_seq() == *started_seq)
                    {
                        self.saved = self.saved.max(saved);
                    }
                }
                // Stashing a temporary tab can supersede a write at the same revision.
                Ok((_, Ok(false))) => {}
                Err(TryRecvError::Empty) => return false,
                _ => self.write_error = true,
            }
            self.saving = None;
        }
        if self.store.is_none()
            || self.loading
            || self.suppresses_snapshot(revision)
            || self.read_error
            || self.write_error
            || self.saved >= revision
        {
            return false;
        }
        if self
            .cleared_revision
            .is_some_and(|cleared| revision > cleared)
        {
            self.cleared_revision = None;
        }
        if now < self.due {
            tx.wake_at(self.due);
            return false;
        }
        true
    }

    pub fn start_save(&mut self, snapshot: &Snapshot, wake: rune::Waker) {
        let Some(store) = self.store.clone() else {
            return;
        };
        let bytes = match encode_for_save(snapshot) {
            Ok((bytes, partial)) => {
                self.partial = partial;
                bytes
            }
            Err(_) => {
                self.write_error = true;
                return;
            }
        };
        let (out, input) = bounded(1);
        let started_seq = store.stage_seq();
        self.saving = Some((started_seq, input));
        let revision = snapshot.revision;
        #[cfg(not(target_arch = "wasm32"))]
        let write = store.start_save_draft_snapshot::<Snapshot>(
            bytes,
            crate::platform::storage::draft_payloads(snapshot),
        );
        #[cfg(target_arch = "wasm32")]
        let write = store.start_save(bytes);
        crate::platform::spawn(async move {
            let _ = out.send((revision, write.await)).await;
            wake();
        });
    }

    #[cfg(test)]
    pub fn poll_save(
        &mut self,
        snapshot: &Snapshot,
        now: f64,
        tx: &mut rune::Tx,
        wake: rune::Waker,
    ) {
        if self.poll_save_ready(snapshot.revision, now, tx) {
            self.start_save(snapshot, wake);
        }
    }

    pub fn can_retry(&self) -> bool {
        !self.unbacked
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn mark_unbacked(&mut self, documents: &Documents) {
        if self.store.is_some() || self.loading || self.read_error {
            return;
        }
        self.unbacked = true;
        self.write_error = true;
        // Unbacked windows have no disk drafts to protect, so keep tracking live file edits
        // for closing recovery while surfacing save unavailability honestly.
        documents.block_file_draft_updates(false);
    }

    pub fn retry(&mut self) {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if self.profile_policy.is_none() {
            self.profile_policy = self
                .unapplied_policy
                .as_ref()
                .map(|unapplied| unapplied.policy.clone());
        }
        if self.store.is_none() {
            self.read_error = false;
        }
        if !self.unbacked {
            self.write_error = false;
        }
        self.due = 0.0;
        self.attempted_preview_history = self.saved_preview_history;
        self.preview_history_due = 0.0;
        self.attempted_file_drafts = self.saved_file_drafts;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.file_drafts_due = 0.0;
            self.file_draft_retry_requested = true;
        }
    }

    pub fn suppresses_snapshot(&self, current_revision: u64) -> bool {
        !self.restore_enabled || self.mutating || self.cleared_revision == Some(current_revision)
    }

    pub fn flush(&mut self, snapshot: &Snapshot) -> bool {
        if self.mutating || self.read_error || self.loading {
            return false;
        }
        if self.suppresses_snapshot(snapshot.revision) {
            return true;
        }
        let Some(store) = &self.store else {
            if self.unbacked {
                self.write_error = true;
                return false;
            }
            return true;
        };
        let Ok((bytes, partial)) = encode_for_save(snapshot) else {
            self.write_error = true;
            return false;
        };
        self.partial = partial;
        #[cfg(not(target_arch = "wasm32"))]
        let ok = store
            .save_draft_snapshot_exit::<Snapshot>(
                bytes,
                crate::platform::storage::draft_payloads(snapshot),
            )
            .is_ok();
        #[cfg(target_arch = "wasm32")]
        let ok = store.save_exit(bytes).is_ok();
        self.saving = None;
        self.write_error = !ok;
        if ok {
            self.saved = snapshot.revision;
        }
        ok && !partial
    }
}
