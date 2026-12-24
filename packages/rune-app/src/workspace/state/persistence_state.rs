use super::{Snapshot, StashedTemporary, Tab, Ui, drafts, entry, same_project, tabs};
use crate::{
    platform,
    workspace::{MAX_EXPANDED_SESSIONS, valid_expansion_id},
};
use std::collections::{BTreeSet, HashSet};

impl Ui {
    pub(crate) fn save_expanded_sessions(&mut self, project: &str, expanded: &HashSet<String>) {
        let Tab::Workspace(saved) = &mut self.entries[self.active].saved else {
            return;
        };
        if saved.workspace_id.as_deref() != Some(project) {
            return;
        }
        let mut bounded = BTreeSet::new();
        for id in expanded.iter().filter(|id| valid_expansion_id(id)) {
            bounded.insert(id);
            if bounded.len() > MAX_EXPANDED_SESSIONS {
                bounded.pop_last();
            }
        }
        let ids = bounded.into_iter().cloned().collect();
        if saved.view.expanded_session_ids != ids {
            saved.view.expanded_session_ids = ids;
            self.changed();
        }
    }

    pub(super) fn hydrate(&mut self, saved: Snapshot) {
        if self.touched {
            self.persistence.read_error = true;
            return;
        }
        let (open, archived): (Vec<_>, Vec<_>) = saved.tabs.into_iter().partition(
            |tab| !matches!(tab, Tab::Workspace(w) if w.view.archived_for_prompt_receipts),
        );
        self.closed = archived
            .into_iter()
            .filter_map(|tab| {
                let Tab::Workspace(workspace) = tab else {
                    return None;
                };
                Some(workspace)
            })
            .collect();
        tabs::normalize_closed_parallel_vecs(self);
        for index in 0..self.closed.len() {
            // A reloaded archive is a distinct source; its text cannot prove it was
            // copied from another occurrence.
            self.closed_restored[index].clear();
            let saved = self.closed[index].clone();
            for (session, prompt) in &saved.view.pending_prompts {
                let owns = prompt.draft_fingerprint.as_ref().is_some_and(|digest| {
                    *digest == drafts::saved_draft_fingerprint(&saved, session)
                });
                let restored = if owns {
                    self.closed_unconfirmed_attempts[index]
                        .insert(session.clone(), prompt.id.clone());
                    let (draft, _) = saved
                        .attachment_parts
                        .get(session)
                        .map_or_else(Default::default, |parts| parts.restore());
                    crate::composer::UnconfirmedPrompt::with_restored_draft(
                        prompt.id.clone(),
                        rune::edit::TextEdit::new(
                            saved.drafts.get(session).map_or("", String::as_str),
                        ),
                        draft,
                    )
                } else {
                    crate::composer::UnconfirmedPrompt::locked(prompt.id.clone())
                };
                self.remember_closed_unconfirmed(&saved, session.clone(), restored);
            }
        }
        self.entries = open
            .into_iter()
            .enumerate()
            .map(|(i, tab)| entry(format!("tab-{i}"), tab))
            .collect();
        for item in &mut self.entries {
            let Tab::Workspace(saved) = &item.saved else {
                continue;
            };
            item.restore_open_file = saved.view.open_file.clone();
            item.restore_preview = saved.view.preview_open && saved.active_session_id.is_some();
            for archive in self
                .closed
                .iter()
                .filter(|archive| same_project(archive, saved))
            {
                for id in archive
                    .drafts
                    .keys()
                    .chain(archive.attachment_drafts.iter())
                    .chain(archive.attachment_parts.keys())
                {
                    if !saved.drafts.contains_key(id)
                        && !saved.attachment_drafts.contains(id)
                        && !item.cleared.contains(id)
                        && !saved.view.pending_prompts.contains_key(id)
                    {
                        item.pending_drafts.insert(id.clone());
                    }
                }
            }
        }
        if self.entries.is_empty() {
            self.entries.push(entry("tab-0".into(), Tab::Blank));
        }
        self.active = saved.active.unwrap_or(0).min(self.entries.len() - 1);
        self.selection_clock += 1;
        self.entries[self.active].last_selected = self.selection_clock;
        self.next_key = self.entries.len() as u64;
        self.revision = saved.revision;
        self.saved_at = saved.saved_at;
        self.panel_widths = saved.panel_widths;
        self.file_wrap = saved.file_wrap;
    }

    pub(in crate::workspace) fn release_all_with_stashed(
        &self,
        stashed: Option<&StashedTemporary>,
    ) {
        let mut records: Vec<_> = self
            .entries
            .iter()
            .filter_map(|item| Some((item.binding.clone()?, item.project.as_ref()?.id.clone())))
            .collect();
        if let Some(stashed) = stashed {
            records.push((stashed.backend.clone(), stashed.project.id.clone()));
        }
        platform::release_records_on_exit(records, self.openings.clone());
    }

    pub(in crate::workspace) fn stage_with_stashed(&mut self, stashed: Option<&StashedTemporary>) {
        #[cfg(target_arch = "wasm32")]
        if let Some(store) = &self.persistence.store {
            store.watch_openings(self.openings.clone());
            // In-memory-only drafts can change without altering the serialized revision.
            store.retain_records(self.persistence.partial || self.has_unsaved_large_drafts());
        }
        let stashed_key = stashed.map(|s| (s.tab_key.as_str(), s.project.id.as_str()));
        let same_stashed = self
            .staged_stashed
            .as_ref()
            .map(|(k, p)| (k.as_str(), p.as_str()))
            == stashed_key;
        if self.persistence.read_error
            || !self.ready
            || (self.staged_revision == Some(self.revision) && same_stashed)
        {
            return;
        }
        let Some(store) = &self.persistence.store else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.persistence.suppresses_snapshot(self.revision) {
                store.stage(&[], &[]);
            } else {
                store.stage_pending();
            }
            self.staged_revision = Some(self.revision);
            self.staged_stashed = stashed.map(|s| (s.tab_key.clone(), s.project.id.clone()));
        }
        #[cfg(target_arch = "wasm32")]
        {
            let mut records: Vec<_> = self
                .entries
                .iter()
                .filter_map(|e| Some((e.binding.clone()?, e.project.as_ref()?.id.clone())))
                .collect();
            if let Some(stashed) = stashed {
                records.push((stashed.backend.clone(), stashed.project.id.clone()));
            }
            if self.persistence.suppresses_snapshot(self.revision) {
                store.stage(&[], &records);
                self.staged_revision = Some(self.revision);
                self.staged_stashed = stashed.map(|s| (s.tab_key.clone(), s.project.id.clone()));
                return;
            }
            let bytes = match super::super::encode_for_save(&self.snapshot_with_stashed(stashed)) {
                Ok((bytes, partial)) => {
                    self.persistence.partial = partial;
                    bytes
                }
                Err(_) => {
                    store.stage(&[], &[]);
                    store.retain_records(true);
                    self.persistence.write_error = true;
                    return;
                }
            };
            store.stage(&bytes, &records);
            store.retain_records(self.persistence.partial || self.has_unsaved_large_drafts());
            self.staged_revision = Some(self.revision);
            self.staged_stashed = stashed.map(|s| (s.tab_key.clone(), s.project.id.clone()));
        }
    }

    pub(crate) fn persistence_store(&self) -> Option<platform::storage::Store> {
        self.persistence.store.clone()
    }

    pub(crate) fn is_primary_startup(&self) -> bool {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if self.persistence.mutating || self.persistence.loading {
            return false;
        }
        self.ready
            && self.persistence.store.as_ref().is_some_and(|store| {
                #[cfg(not(target_arch = "wasm32"))]
                return store.manages_startup_state();
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = store;
                    true
                }
            })
    }

    pub(crate) fn can_retry_persistence(&self) -> bool {
        self.persistence.can_retry()
    }

    #[cfg(test)]
    pub(crate) fn fixture_primary_store(&mut self, store: platform::storage::Store) {
        self.ready = true;
        self.persistence.store = Some(store);
    }

    #[cfg(test)]
    pub(crate) fn fixture_unreadable_restore(&mut self) {
        self.touched = false;
        self.persistence.restore_enabled = false;
        self.persistence.restore_read_error = true;
        self.persistence.read_error = true;
        self.persistence.file_draft_read_error = true;
    }

    #[cfg(test)]
    pub(crate) fn persistence_loading(&self) -> bool {
        self.persistence.loading
    }

    #[cfg(test)]
    pub(crate) fn workspace_revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn restore_enabled(&self) -> bool {
        self.persistence.restore_enabled
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn transcript_cache_store(&self) -> Option<&crate::platform::storage::Store> {
        self.persistence
            .store
            .as_ref()
            .filter(|_| self.persistence.restore_enabled && !self.persistence.mutating)
    }

    pub(crate) fn transcript_cache_readable(&self) -> bool {
        !self.persistence.mutating
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn forget_transcript_cache(&mut self) {
        for cache in self
            .entries
            .iter_mut()
            .filter_map(|entry| entry.cache.as_mut())
        {
            cache.forget_transcript_cache();
        }
    }

    pub(crate) fn begin_startup_mutation(
        &mut self,
        preview_revision: u64,
        documents: &crate::files::document::store::Store,
        outlines: &mut super::super::outlines::Cache,
        stashed: Option<&StashedTemporary>,
    ) {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        platform::window_placement::begin_startup_mutation();
        self.persistence.begin_startup_mutation(
            self.revision,
            preview_revision,
            documents,
            outlines,
        );
        self.staged_revision = None;
        self.stage_with_stashed(stashed);
    }

    pub(crate) fn cancel_startup_mutation(
        &mut self,
        outlines: &mut super::super::outlines::Cache,
        stashed: Option<&StashedTemporary>,
    ) {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        platform::window_placement::finish_startup_mutation();
        self.persistence.cancel_startup_mutation(outlines);
        self.staged_revision = None;
        self.stage_with_stashed(stashed);
    }

    pub(crate) fn apply_restore_enabled(
        &mut self,
        enabled: bool,
        documents: &crate::files::document::store::Store,
        outlines: &mut super::super::outlines::Cache,
        wake: rune::Waker,
        stashed: Option<&StashedTemporary>,
    ) {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        platform::window_placement::finish_startup_mutation();
        if self
            .persistence
            .apply_restore_enabled(enabled, self.revision, documents, outlines, wake)
        {
            self.changed();
        }
        self.staged_revision = None;
        self.stage_with_stashed(stashed);
    }

    pub(crate) fn mark_preview_history_cleared(&mut self) {
        self.persistence.mark_preview_history_cleared();
    }

    pub(crate) fn apply_startup_cleared(
        &mut self,
        outcome: platform::storage::ClearOutcome,
        documents: &crate::files::document::store::Store,
        outlines: &mut super::super::outlines::Cache,
        stashed: Option<&StashedTemporary>,
    ) {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        platform::window_placement::finish_startup_mutation();
        self.persistence
            .apply_cleared(outcome, self.revision, documents, outlines);
        self.staged_revision = None;
        self.stage_with_stashed(stashed);
    }
}
