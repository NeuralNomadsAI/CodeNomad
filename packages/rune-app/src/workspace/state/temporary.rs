mod lifecycle;
mod reconcile;
#[cfg(test)]
mod tests;

pub(crate) use lifecycle::{finish_discarded, restore_stashed, stash_for_discard};
pub(crate) use reconcile::{
    clear_temporary_mark, close_after_keep, detach_dead_temporary, detach_stopped_temporary,
    reconcile_temporary_folders,
};

use super::{Backend, Entry, Project, State, Tab, Ui, drafts::LiveDraft, tabs};

pub(crate) struct TemporaryTabInfo {
    pub tab_key: String,
    pub folder: String,
    pub project_name: Option<String>,
    pub backend_id: Option<String>,
    pub server_id: Option<String>,
    pub backend: Backend,
    pub project: Project,
    pub untouched: bool,
}

pub(crate) struct StashedTemporary {
    pub tab_key: String,
    pub(super) original_index: usize,
    pub(super) was_active: bool,
    pub(super) created_blank_key: Option<String>,
    pub(super) entry: Entry,
    pub backend: Backend,
    pub project: Project,
    pub folder: String,
    pub backend_id: Option<String>,
    pub server_id: Option<String>,
    pub return_focus: Option<String>,
}

impl StashedTemporary {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn forget_transcript_cache(&mut self) {
        if let Some(cache) = &mut self.entry.cache {
            cache.forget_transcript_cache();
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn revoke_pairing(&mut self) {
        if let Some(cache) = &mut self.entry.cache {
            cache.revoke_pairing();
        }
    }

    pub(crate) fn is_temporary(&self) -> bool {
        matches!(&self.entry.saved, Tab::Workspace(w) if w.temporary)
    }

    pub(crate) fn clear_temporary(&mut self) {
        if let Tab::Workspace(w) = &mut self.entry.saved {
            w.temporary = false;
        }
        self.entry.unmarked_by_registry = false;
        if let Some(project) = &mut self.entry.project {
            project.temporary = false;
        }
        self.project.temporary = false;
    }

    pub(crate) fn clear_dead_binding(&mut self) {
        let dead_id = self.project.id.clone();
        self.entry.project = None;
        self.entry.binding = None;
        if let Tab::Workspace(w) = &mut self.entry.saved {
            w.workspace_id = None;
        }
        if let Some(cache) = &mut self.entry.cache {
            cache.disconnect_dead_workspace(&dead_id);
        }
    }
}

pub(crate) fn stashed_has_in_memory_state(s: &State, stashed: &StashedTemporary) -> bool {
    s.documents.has_tab_edits(&stashed.tab_key)
        || stashed.entry.has_in_memory_only_drafts()
        || stashed
            .entry
            .cache
            .as_ref()
            .is_some_and(|cache| cache.navigation_blocked() || cache.has_unsaved_form_drafts())
}

pub(crate) fn has_temporary_tabs(s: &State) -> bool {
    s.temporary.stashed_for_snapshot().is_some()
        || s.workspace.as_ref().is_some_and(|ui| {
            ui.entries
                .iter()
                .any(|item| matches!(&item.saved, Tab::Workspace(w) if w.temporary))
        })
        || s.screen
            .launcher()
            .and_then(|l| l.project.as_ref())
            .is_some_and(|p| p.temporary)
}

pub(crate) fn temporary_tab_info(s: &State, tab_key: &str) -> Option<TemporaryTabInfo> {
    let ui = s.workspace.as_ref()?;
    let index = ui.entries.iter().position(|e| e.key == tab_key)?;
    let item = &ui.entries[index];
    let Tab::Workspace(saved) = &item.saved else {
        return None;
    };
    if !saved.temporary {
        return None;
    }
    let backend = item.binding.clone()?;
    let project = item.project.clone()?;
    let is_active = ui.active == index;
    let no_conversations = saved.active_session_id.is_none()
        && if is_active {
            s.screen.launcher().is_some_and(|l| {
                l.sessions.is_empty()
                    && l.listed_sessions.is_empty()
                    && l.next.is_none()
                    && !l.is_listing()
                    && !l.creation_uncertain
            })
        } else {
            !item.background_only
                && item.sessions.is_empty()
                && item.listed_sessions.is_empty()
                && item.next.is_none()
                && !item.creation_uncertain
        };
    let no_drafts = saved.drafts.values().all(|text| text.trim().is_empty())
        && saved.attachment_drafts.is_empty()
        && saved.attachment_parts.is_empty()
        && !item.live_drafts.values().any(LiveDraft::has_content)
        && (!is_active
            || (s.draft.text.trim().is_empty() && s.composer.draft.attachments.is_empty()));
    let no_edits = !s.documents.has_tab_edits(&item.key);
    Some(TemporaryTabInfo {
        tab_key: item.key.clone(),
        folder: saved.folder.clone(),
        project_name: saved.project_name.clone(),
        backend_id: saved.backend_id.clone(),
        server_id: saved.server_id.clone(),
        backend,
        project,
        untouched: no_conversations && no_drafts && no_edits,
    })
}

pub(crate) fn active_temporary_workspace(s: &State) -> Option<TemporaryTabInfo> {
    let key = s.workspace.as_ref()?.active_key().to_owned();
    temporary_tab_info(s, &key)
}

pub(crate) fn next_temporary_name(ui: &Ui, base: &str) -> String {
    let existing: std::collections::HashSet<String> = ui
        .entries
        .iter()
        .filter_map(|item| match &item.saved {
            Tab::Workspace(w) => Some(
                w.project_name
                    .as_deref()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| tabs::path_basename(&w.folder))
                    .to_owned(),
            ),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .collect();
    if !existing.contains(base) {
        return base.to_owned();
    }
    let mut suffix = 2u32;
    loop {
        let candidate = format!("{base} ({suffix})");
        if !existing.contains(&candidate) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}
