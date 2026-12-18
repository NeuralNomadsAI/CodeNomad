use super::super::{
    ProjectScope, State, Tab, Tx, activate, busy, capture, close_blocked, drafts, entry, tabs,
};
use super::StashedTemporary;
use crate::platform;

pub(crate) fn stash_for_discard(
    s: &mut State,
    tab_key: &str,
    return_focus: Option<String>,
    tx: &mut Tx,
) -> Option<StashedTemporary> {
    crate::workspace::hooks::dismiss_outside_panels(s, tx);
    if busy(s) {
        return None;
    }
    let index = s
        .workspace
        .as_ref()?
        .entries
        .iter()
        .position(|e| e.key == tab_key)?;
    if close_blocked(s, index) {
        return None;
    }
    let was_active = s.workspace.as_ref().is_some_and(|ui| ui.active == index);
    if was_active {
        s.notifications.supersede_navigation();
        tabs::stash(s);
    } else {
        capture(s);
    }
    let ui = s.workspace.as_mut()?;
    let mut removed = ui.entries.remove(index);
    if let Some(in_flight) = removed.background_restore.take() {
        ui.openings.revoke_intent(in_flight.intent());
    }
    let (Some(backend), Some(project), Tab::Workspace(saved)) = (
        removed.binding.clone(),
        removed.project.clone(),
        &removed.saved,
    ) else {
        ui.entries.insert(index, removed);
        return None;
    };
    let folder = saved.folder.clone();
    let backend_id = saved.backend_id.clone();
    let server_id = saved.server_id.clone();
    let mut created_blank_key = None;
    if ui.entries.is_empty() {
        let blank_key = format!("tab-{}", ui.next_key);
        ui.entries.push(entry(blank_key.clone(), Tab::Blank));
        ui.next_key += 1;
        created_blank_key = Some(blank_key);
    }
    ui.active = tabs::selection_after_removal(ui, index);
    if was_active {
        activate(s, tx);
    } else {
        tx.instant();
    }
    Some(StashedTemporary {
        tab_key: tab_key.to_owned(),
        original_index: index,
        was_active,
        created_blank_key,
        entry: removed,
        backend,
        project,
        folder,
        backend_id,
        server_id,
        return_focus,
    })
}

/// Restores a stashed temporary tab into the tab strip.
///
/// Returns `true` when the active neighbour is idle (so follow-up modal prompts
/// may open safely), or `false` when the active neighbour is busy and must not
/// be interrupted.
pub(crate) fn restore_stashed(
    s: &mut State,
    stashed: StashedTemporary,
    restore_focus: bool,
    tx: &mut Tx,
) -> bool {
    if stashed.was_active {
        // A pending restore can itself block shortcuts while appearance loads.
        let intent = s
            .workspace
            .as_ref()
            .map(|ui| ui.active_key().to_owned())
            .unwrap_or_else(|| "launcher".into());
        if let Some(l) = s.screen.launcher_mut() {
            let _ = l.cancel_pending_restore(&intent);
        }
    }
    let active_busy = crate::workspace::hooks::modal_open(s)
        || s.status_permissions.settling()
        || s.transcript_display.messages.pending()
        || s.screen.launcher().is_some_and(|l| l.pending)
        || s.composer.blocks_navigation()
        || crate::agent::navigation_blocked(s);
    let activate_restored = stashed.was_active && !active_busy;
    if activate_restored {
        // Avoid stashing an empty cache onto an unopened neighbour so selecting it later
        // still runs launcher::restore cleanly, while still preserving live in-memory state
        // on a tab whose dead server binding was detached.
        let active_should_stash = s
            .workspace
            .as_ref()
            .and_then(|ui| ui.entries.get(ui.active))
            .is_some_and(|entry| {
                (entry.project.is_some() && !entry.background_only)
                    || !s.screen.is_launcher()
                    || !s.draft.text.is_empty()
                    || !s.composer.draft.attachments.is_empty()
                    || s.agent
                        .as_ref()
                        .is_some_and(crate::agent::Ui::has_unsaved_form_drafts)
            });
        if active_should_stash {
            tabs::stash(s);
        }
    }
    let focus_target = (restore_focus && !active_busy).then(|| {
        stashed
            .return_focus
            .clone()
            .unwrap_or_else(|| format!("t-{}", stashed.tab_key))
    });
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    if activate_restored
        && let Some(blank_key) = &stashed.created_blank_key
        && let Some(pos) = ui
            .entries
            .iter()
            .position(|e| e.key == *blank_key && matches!(e.saved, Tab::Blank))
    {
        ui.entries.remove(pos);
        if ui.active > pos {
            ui.active -= 1;
        }
    }
    let insert_at = stashed.original_index.min(ui.entries.len());
    ui.entries.insert(insert_at, stashed.entry);
    if let Tab::Workspace(w) = &ui.entries[insert_at].saved
        && !ui.entries[insert_at].pending_drafts.is_empty()
    {
        let scope = ProjectScope::from_workspace(w);
        let ids: Vec<String> = ui.entries[insert_at]
            .pending_drafts
            .iter()
            .cloned()
            .collect();
        for id in ids {
            drafts::sync_pending_closed_projections(ui, &scope, &id);
        }
    }
    if activate_restored {
        ui.active = insert_at;
        ui.changed();
        activate(s, tx);
    } else {
        if insert_at <= ui.active {
            ui.active += 1;
        }
        ui.changed();
        tx.instant();
    }
    capture(s);
    if let Some(target) = focus_target
        && tx.focused().is_none()
    {
        tx.return_focus(target, tx.focus_visible());
    }
    !active_busy
}

pub(crate) fn finish_discarded(
    s: &mut State,
    mut stashed: StashedTemporary,
    keep_drafts: bool,
    release_on_server: bool,
    tx: &mut Tx,
) {
    crate::composer::recall::forget_tab(s, &stashed.tab_key);
    s.notifications.forget_tab(&stashed.tab_key);
    crate::preview::on_tab_closed(s, &stashed.tab_key);
    if keep_drafts && let Some(cache) = &mut stashed.entry.cache {
        cache.retain_confirmed_shell_on_close(&mut s.command_receipts);
    }
    let mut propagate_to_active = None;
    if let Some(ui) = &mut s.workspace {
        let workspace_id = stashed.project.id.clone();
        if !ui.entries.iter().any(|entry| {
            entry
                .project
                .as_ref()
                .map(|p| p.id.as_str())
                .or_else(|| match &entry.saved {
                    Tab::Workspace(w) => w.workspace_id.as_deref(),
                    _ => None,
                })
                == Some(workspace_id.as_str())
        }) {
            s.session_snapshots.remove_workspace(&workspace_id);
        }
        let entry = std::mem::replace(&mut stashed.entry, entry(String::new(), Tab::Blank));
        if let Tab::Workspace(mut saved) = entry.saved.clone() {
            if keep_drafts {
                saved.temporary = false;
            }
            let active_idx = ui.active;
            let (to_active, locks) = tabs::archive_or_purge_closed_workspace(
                ui,
                entry,
                saved,
                keep_drafts,
                false,
                active_idx,
            );
            tabs::propagate_closed_locks_to_entries(ui, &locks);
            propagate_to_active = to_active;
        } else if !keep_drafts {
            let scope = ProjectScope {
                backend_id: stashed.backend_id.clone(),
                server_id: if stashed.backend_id.is_some() {
                    stashed.server_id.clone()
                } else {
                    None
                },
                folder: stashed.folder.clone(),
            };
            tabs::purge_closed_scope(ui, &scope, entry.live_drafts.into_keys());
        }
        ui.changed();
    }
    if let Some(attempt_id) = propagate_to_active
        && s.composer.unconfirmed_state().is_none()
    {
        s.composer
            .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(attempt_id));
    }
    if release_on_server {
        crate::workspace::hooks::abort_blank_cleanup_for_project(s, &stashed.project.id);
        let backend = stashed.backend.clone();
        let project_id = stashed.project.id.clone();
        platform::spawn(async move {
            let _ = backend.release_project(&project_id).await;
        });
    }
    stashed.entry.project = None;
    stashed.entry.binding = None;
    capture(s);
    tx.instant();
}
