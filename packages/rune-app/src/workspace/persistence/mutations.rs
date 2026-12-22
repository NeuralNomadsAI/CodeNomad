use super::Persistence;
use crate::{files::document::store::Store as Documents, platform::storage::ClearOutcome};
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use codenomad_client::{TryRecvError, bounded};

impl Persistence {
    pub fn begin_startup_mutation(
        &mut self,
        current_revision: u64,
        preview_revision: u64,
        documents: &Documents,
        outlines: &mut super::super::outlines::Cache,
    ) {
        self.mutating = true;
        self.preview_history_base = preview_revision;
        self.loaded = None;
        self.loading = false;
        self.saving = None;
        self.saving_preview_history = None;
        self.loaded_preview_history = None;
        self.retrying_file_drafts = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.saving_file_drafts = None;
            self.file_drafts_first_dirty = None;
        }
        if let Some(store) = &self.store {
            store.begin_startup_mutation();
            #[cfg(target_arch = "wasm32")]
            store.stage_pending_file_drafts(documents.live_file_draft_bytes());
        }
        let outlines_version = outlines.begin_freeze();
        self.mutation_baseline = Some((
            current_revision,
            documents.file_draft_revision(),
            outlines_version,
        ));
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(in super::super) fn poll_profile_policy(
        &mut self,
        revision: u64,
        documents: &Documents,
        outlines: &mut super::super::outlines::Cache,
        wake: rune::Waker,
        exit_wait: Option<std::time::Duration>,
    ) -> bool {
        use super::ProfileUpdate;

        let Some(reset) = &self.resetting_profile else {
            return false;
        };
        let result = if let Some(timeout) = exit_wait {
            let Ok(result) = crate::platform::block_on(async {
                tokio::time::timeout(timeout, reset.recv()).await
            }) else {
                // A second close callback must leave the unconfirmed reset frozen.
                self.resetting_profile = None;
                return false;
            };
            result.ok()
        } else {
            match reset.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Closed) => None,
                Err(TryRecvError::Empty) => return false,
            }
        };
        self.resetting_profile = None;
        match result {
            Some(Ok(ProfileUpdate::Superseded)) => {
                self.unapplied_policy = None;
                self.cancel_startup_mutation(outlines);
            }
            Some(Ok(ProfileUpdate::Cleared { policy, outcome })) => {
                let applied = outcome.all_ok();
                self.restore_enabled = policy.enabled && applied;
                self.restore_read_error = !applied;
                self.cleared_transcripts = Some(outcome.transcripts_ok);
                self.cleared_preview_history = outcome.preview_history_ok;
                self.apply_cleared(outcome, revision, documents, outlines);
                if applied {
                    self.unapplied_policy = None;
                }
                if applied && policy.reactivated {
                    self.rearm_live_state(documents, outlines);
                    self.reactivated = true;
                }
            }
            Some(Ok(ProfileUpdate::Reload)) => {
                // Resume this policy after the load: it may still have open content to rearm.
                if self.profile_policy.is_none() {
                    self.profile_policy = self
                        .unapplied_policy
                        .as_ref()
                        .map(|unapplied| unapplied.policy.clone());
                }
                // Keep all writers idle until poll_load delivers the saved data.
                self.mutating = false;
                self.mutation_baseline = None;
                self.restore_enabled = false;
                outlines.restore_after_failed_mutation();
                if let Some(store) = self.store.clone() {
                    self.reload_from_store(store, wake);
                }
            }
            Some(Err(_)) | None => {
                self.cancel_startup_mutation(outlines);
                self.restore_enabled = false;
                self.restore_read_error = true;
                self.read_error = true;
                self.file_draft_read_error = true;
                documents.block_file_draft_updates(true);
            }
        }
        true
    }

    /// Starts the latest policy once the previous result has reached the whole window:
    /// a later clear must take its baseline after the live state is marked for saving.
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(in super::super) fn start_profile_policy(
        &mut self,
        revision: u64,
        preview_revision: u64,
        documents: &Documents,
        outlines: &mut super::super::outlines::Cache,
        wake: rune::Waker,
    ) -> bool {
        let Some(store) = self
            .store
            .clone()
            .filter(|_| !self.mutating && !self.loading)
        else {
            return false;
        };
        let Some(policy) = self.profile_policy.take() else {
            return false;
        };
        let unapplied = self
            .unapplied_policy
            .take()
            .filter(|failed| failed.policy.generation == policy.generation);
        if !store.needs_profile_policy(&policy) {
            // A reload already turned restoration on, but this window still suppresses the
            // content it kept open when it accepted the generation.
            if unapplied.is_some() && policy.reactivated && self.cleared_revision.is_some() {
                self.rearm_live_state(documents, outlines);
                self.reactivated = true;
                wake();
                return true;
            }
            return false;
        }
        self.begin_startup_mutation(revision, preview_revision, documents, outlines);
        if let Some(failed) = unapplied {
            self.mutation_baseline = failed.baseline;
            self.preview_history_base = failed.preview_history_base;
        }
        let (out, input) = bounded(1);
        self.resetting_profile = Some(input);
        self.unapplied_policy = Some(super::UnappliedPolicy {
            policy: policy.clone(),
            baseline: self.mutation_baseline,
            preview_history_base: self.preview_history_base,
        });
        crate::platform::spawn(async move {
            let _ = out.send(store.apply_profile_policy(policy).await).await;
            wake();
        });
        true
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(in super::super) fn take_cleared_transcripts(&mut self) -> Option<bool> {
        self.cleared_transcripts.take()
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(in super::super) fn take_cleared_preview_history(&mut self) -> bool {
        std::mem::take(&mut self.cleared_preview_history)
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(in super::super) fn take_reactivated(&mut self) -> bool {
        std::mem::take(&mut self.reactivated)
    }

    pub fn cancel_startup_mutation(&mut self, outlines: &mut super::super::outlines::Cache) {
        self.mutating = false;
        self.mutation_baseline = None;
        self.saving = None;
        self.due = 0.0;
        self.attempted_preview_history = self.saved_preview_history;
        self.preview_history_due = 0.0;
        self.attempted_file_drafts = self.saved_file_drafts;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.saving_file_drafts = None;
            self.file_drafts_due = 0.0;
            self.file_draft_retry_requested = true;
        }
        if self.restore_enabled {
            outlines.restore_after_failed_mutation();
        }
    }

    /// Applies a confirmed restore-enabled change. Returns `true` when the workspace should
    /// immediately mark itself dirty to write live state; returns `false` when repairing an
    /// unreadable marker triggered a reload that must finish before unblocking writes.
    pub fn apply_restore_enabled(
        &mut self,
        enabled: bool,
        current_revision: u64,
        documents: &Documents,
        outlines: &mut super::super::outlines::Cache,
        wake: rune::Waker,
    ) -> bool {
        let was_unreadable = self.restore_read_error;
        self.mutating = false;
        self.mutation_baseline = None;
        self.restore_enabled = enabled;
        self.restore_read_error = false;
        self.saving = None;
        self.saving_preview_history = None;
        self.loaded_preview_history = None;
        self.retrying_file_drafts = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.saving_file_drafts = None;
            self.file_drafts_first_dirty = None;
        }
        if enabled && was_unreadable {
            // Existing state/drafts on disk were never loaded while the marker was unreadable.
            // Keep writes blocked and reload them before allowing the live window to overwrite disk.
            self.read_error = true;
            self.file_draft_read_error = true;
            documents.block_file_draft_updates(true);
            outlines.restore_after_failed_mutation();
            if let Some(store) = self.store.clone() {
                self.reload_from_store(store, wake);
            }
            return false;
        }
        self.read_error = false;
        self.write_error = false;
        self.partial = false;
        self.file_draft_error = false;
        self.file_draft_read_error = false;
        documents.block_file_draft_updates(false);
        if enabled {
            self.rearm_live_state(documents, outlines);
            true
        } else {
            documents.discard_unopened_saved_drafts();
            outlines.clear_saved();
            let drafts_rev = documents.file_draft_revision();
            self.saved = current_revision;
            self.cleared_revision = Some(current_revision);
            self.cleared_file_drafts_revision = None;
            self.saved_file_drafts = drafts_rev;
            self.attempted_file_drafts = drafts_rev;
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.file_drafts_dirty_revision = drafts_rev;
                self.file_draft_retry_requested = false;
            }
            false
        }
    }

    /// Marks everything still open in this window for saving after its files were removed.
    fn rearm_live_state(
        &mut self,
        documents: &Documents,
        outlines: &mut super::super::outlines::Cache,
    ) {
        self.cleared_revision = None;
        self.cleared_file_drafts_revision = None;
        documents.mark_file_drafts_dirty_if_nonempty();
        outlines.mark_dirty_if_nonempty();
        self.saved = 0;
        self.saved_preview_history = 0;
        self.attempted_preview_history = 0;
        self.preview_history_dirty_revision = 0;
        self.preview_history_due = 0.0;
        self.saved_file_drafts = 0;
        self.attempted_file_drafts = 0;
        self.due = 0.0;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.file_drafts_dirty_revision = documents.file_draft_revision();
            self.file_drafts_due = 0.0;
            self.file_draft_retry_requested = true;
        }
    }

    pub fn apply_cleared(
        &mut self,
        outcome: ClearOutcome,
        current_revision: u64,
        documents: &Documents,
        outlines: &mut super::super::outlines::Cache,
    ) {
        self.mutating = false;
        self.saving = None;
        self.saving_preview_history = None;
        self.loaded_preview_history = None;
        self.retrying_file_drafts = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.saving_file_drafts = None;
            self.file_drafts_first_dirty = None;
        }
        let (base_rev, base_drafts, base_outlines) = self.mutation_baseline.take().unwrap_or((
            current_revision,
            documents.file_draft_revision(),
            outlines.version(),
        ));
        if outcome.state_ok {
            self.read_error = self.restore_read_error;
            self.write_error = false;
            self.partial = false;
            if current_revision > base_rev {
                // Workspace edits arrived while Clear was running: re-arm persistence instead of
                // swallowing them into the cleared baseline.
                self.saved = base_rev;
                self.cleared_revision = None;
                self.due = 0.0;
            } else {
                self.saved = current_revision;
                self.cleared_revision = Some(current_revision);
            }
        } else {
            self.due = 0.0;
        }
        if outcome.outlines_ok {
            outlines.clear_saved_before(base_outlines);
        } else if self.restore_enabled {
            outlines.restore_after_failed_mutation();
        }
        if outcome.drafts_ok {
            documents.discard_unopened_saved_drafts();
            let drafts_rev = documents.file_draft_revision();
            self.file_draft_error = false;
            self.file_draft_read_error = self.restore_read_error;
            if drafts_rev > base_drafts {
                // File edits arrived while Clear was running: keep them dirty so they checkpoint
                // and trigger recovery if unsaved on exit.
                self.cleared_file_drafts_revision = None;
                self.saved_file_drafts = base_drafts;
                self.attempted_file_drafts = base_drafts;
                #[cfg(target_arch = "wasm32")]
                if !self.file_draft_read_error
                    && let Some(store) = &self.store
                {
                    let staged = documents
                        .file_draft_snapshot(base_drafts)
                        .map(|(_, bytes)| bytes);
                    store.stage_pending_file_drafts(staged);
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.file_drafts_dirty_revision = drafts_rev;
                    self.file_drafts_due = 0.0;
                    self.file_draft_retry_requested = true;
                }
            } else if documents.has_saved_file_drafts() {
                // Clear removed saved drafts from disk, but open dirty editors still hold unsaved
                // edits: stay quiet while idle, yet leave them unpersisted so exit flushes them
                // (or opens recovery on failure).
                documents.mark_file_drafts_dirty_if_nonempty();
                let next_rev = documents.file_draft_revision();
                self.cleared_file_drafts_revision = Some(next_rev);
                self.saved_file_drafts = drafts_rev;
                self.attempted_file_drafts = drafts_rev;
                #[cfg(target_arch = "wasm32")]
                if !self.file_draft_read_error
                    && let Some(store) = &self.store
                {
                    let staged = documents
                        .file_draft_snapshot(drafts_rev)
                        .map(|(_, bytes)| bytes);
                    store.stage_pending_file_drafts(staged);
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.file_drafts_dirty_revision = next_rev;
                    self.file_draft_retry_requested = false;
                }
            } else {
                self.cleared_file_drafts_revision = None;
                self.saved_file_drafts = drafts_rev;
                self.attempted_file_drafts = drafts_rev;
                #[cfg(target_arch = "wasm32")]
                if let Some(store) = &self.store {
                    store.stage_pending_file_drafts(None);
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.file_drafts_dirty_revision = drafts_rev;
                    self.file_draft_retry_requested = false;
                }
            }
            if !self.restore_read_error {
                documents.block_file_draft_updates(false);
            }
        } else {
            // Re-arm any file draft write cancelled by the partial Clear so live edits persist.
            self.attempted_file_drafts = self.saved_file_drafts;
            #[cfg(target_arch = "wasm32")]
            if !self.file_draft_read_error
                && let Some(store) = &self.store
            {
                let staged = documents
                    .file_draft_snapshot(self.saved_file_drafts)
                    .map(|(_, bytes)| bytes);
                store.stage_pending_file_drafts(staged);
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.file_drafts_due = 0.0;
                self.file_draft_retry_requested = true;
            }
        }
    }
}
