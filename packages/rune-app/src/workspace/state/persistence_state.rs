use super::{Snapshot, StashedTemporary, Tab, Ui, drafts, entry, same_backend, same_project, tabs};
use crate::platform;

impl Ui {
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
        let open = || {
            self.entries.iter().filter_map(|entry| match &entry.saved {
                Tab::Workspace(saved) => Some(saved),
                _ => None,
            })
        };
        for saved in self.closed.iter().chain(open()) {
            let scope = super::ProjectScope::from_workspace(saved);
            for session in saved.view.pending_prompts.keys() {
                if open().any(|current| {
                    same_backend(current, saved)
                        && current.active_session_id.as_ref() == Some(session)
                }) || self
                    .startup_archived_probes
                    .iter()
                    .any(|(project, id)| project.same_scope(&scope) && id == session)
                {
                    continue;
                }
                self.startup_archived_probes
                    .push((scope.clone(), session.clone()));
            }
        }
        for item in &mut self.entries {
            let Tab::Workspace(saved) = &item.saved else {
                continue;
            };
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
        }
        if self.persistence.read_error
            || !self.ready
            || (stashed.is_none() && self.staged_revision == Some(self.revision))
        {
            return;
        }
        let Some(store) = &self.persistence.store else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if stashed.is_none() {
            if self.persistence.suppresses_snapshot(self.revision) {
                store.stage(&[], &[]);
            } else {
                store.stage_pending();
            }
            self.staged_revision = Some(self.revision);
            return;
        }
        let mut records: Vec<_> = self
            .entries
            .iter()
            .filter_map(|e| {
                Some((
                    e.binding.as_ref()?.base.clone(),
                    e.project.as_ref()?.id.clone(),
                ))
            })
            .collect();
        if let Some(stashed) = stashed {
            records.push((stashed.backend.base.clone(), stashed.project.id.clone()));
        }
        if self.persistence.suppresses_snapshot(self.revision) {
            store.stage(&[], &records);
            if stashed.is_none() {
                self.staged_revision = Some(self.revision);
            }
            return;
        }
        let bytes = match super::super::encode_for_save(&self.snapshot_with_stashed(stashed)) {
            Ok((bytes, partial)) => {
                self.persistence.partial = partial;
                bytes
            }
            Err(_) => {
                store.stage(&[], &[]);
                self.persistence.write_error = true;
                return;
            }
        };
        store.stage(&bytes, &records);
        if stashed.is_none() {
            self.staged_revision = Some(self.revision);
        }
    }

    pub(crate) fn persistence_store(&self) -> Option<platform::storage::Store> {
        self.persistence.store.clone()
    }

    pub(crate) fn is_primary_startup(&self) -> bool {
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
        documents: &crate::files::document::store::Store,
        outlines: &mut super::super::outlines::Cache,
        stashed: Option<&StashedTemporary>,
    ) {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        platform::window_placement::begin_startup_mutation();
        self.persistence
            .begin_startup_mutation(self.revision, documents, outlines);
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
