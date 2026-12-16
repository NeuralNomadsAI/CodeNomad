use super::super::super::hooks;
use super::super::{
    Cache, MAX_UNCONFIRMED_LOCKS, ProjectScope, State, Tab, Tx, Ui, busy, capture, drafts, entry,
    history_budget, idle_markers, observation, temporary,
};
use super::activation::{activate, stash};
use super::closed_archive::{archive_or_purge_closed_workspace, propagate_closed_locks_to_entries};
use super::navigation::select;
use super::sidecar::poll_sidecar_activation;
use crate::platform;

pub fn close(s: &mut State, id: &str, tx: &mut Tx) {
    close_with_uuid(s, id, tx, || codenomad_client::http::random_uuid_v4().ok());
}

pub(in crate::workspace::state) fn close_with_uuid(
    s: &mut State,
    id: &str,
    tx: &mut Tx,
    next_uuid: impl FnMut() -> Option<String>,
) {
    hooks::dismiss_outside_panels(s, tx);
    capture(s);
    if busy(s) {
        return;
    }
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    if close_blocked(s, index) {
        return;
    }
    if temporary::temporary_tab_info(s, id).is_some() {
        let _ = hooks::temporary_request_close(s, id, tx);
        return;
    }
    let can_restore_unopened_temporary = s.workspace.as_ref().is_some_and(|ui| {
        if ui.active == index {
            return false;
        }
        let Some(entry) = ui.entries.get(index) else {
            return false;
        };
        if entry.binding.is_some() || entry.project.is_some() || entry.cache.is_some() {
            return false;
        }
        let Tab::Workspace(saved) = &entry.saved else {
            return false;
        };
        if !saved.temporary || saved.folder.trim().is_empty() {
            return false;
        }
        s.screen.launcher().is_some_and(|l| {
            l.saved_server.is_none()
                && !l.authentication_required
                && l.connection.as_ref().is_some_and(|backend| {
                    backend.client.supports("temporary-workspaces")
                        && !(l.server_id.is_none() && backend.client.needs_capability_recheck())
                })
                && crate::launcher::matches_saved_backend(l, saved)
        })
    });
    if can_restore_unopened_temporary {
        select(s, id, tx);
        hooks::temporary_queue_close_after_restore(s, id);
        return;
    }
    close_ordinary_with_uuid(s, id, tx, next_uuid);
}

pub fn close_ordinary(s: &mut State, id: &str, tx: &mut Tx) {
    close_ordinary_with_uuid(s, id, tx, || codenomad_client::http::random_uuid_v4().ok());
}

fn close_ordinary_with_uuid(
    s: &mut State,
    id: &str,
    tx: &mut Tx,
    next_uuid: impl FnMut() -> Option<String>,
) {
    capture(s);
    if busy(s) {
        return;
    }
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    if close_blocked(s, index) {
        return;
    }
    detach_entry(s, id, true, true, tx, next_uuid);
}

pub(in crate::workspace::state) fn detach_local_without_release(
    s: &mut State,
    id: &str,
    keep_drafts: bool,
    tx: &mut Tx,
) {
    detach_entry(s, id, keep_drafts, false, tx, || {
        codenomad_client::http::random_uuid_v4().ok()
    });
}

fn detach_entry(
    s: &mut State,
    id: &str,
    keep_drafts: bool,
    release_on_server: bool,
    tx: &mut Tx,
    mut next_uuid: impl FnMut() -> Option<String>,
) {
    let Some(index) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.iter().position(|e| e.key == id))
    else {
        return;
    };
    let active = s.workspace.as_ref().is_some_and(|ui| ui.active == index);
    if keep_drafts {
        // Drain queued confirmations on the closing tab (active or cached inactive) before capturing
        // or recovering drafts from an ingress session.deleted hook so an already-confirmed prompt is
        // never resurrected.
        let closing_incoming_deleted = if active {
            crate::chat::events::drain_active_incoming_deleted(s)
        } else {
            observation::drain_inactive_for_close(s, index)
        };
        capture(s);
        let _ =
            drafts::drain_window_deleted_sessions_closing_with_uuid(s, Some(index), &mut next_uuid);
        let active_visit_deleted: Vec<String> = if active {
            s.screen
                .launcher_mut()
                .map(|l| l.visits.poll_checks().deleted)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let pending_deleted: std::collections::BTreeSet<String> = s
            .workspace
            .as_mut()
            .map(|ui| {
                let mut ids: std::collections::BTreeSet<String> =
                    active_visit_deleted.into_iter().collect();
                let scope = ui.entries.get(index).and_then(|entry| match &entry.saved {
                    Tab::Workspace(saved) => Some(ProjectScope::from_workspace(saved)),
                    Tab::Blank | Tab::SideCar(_) => None,
                });
                if let Some(scope) = scope.as_ref() {
                    for (c_scope, c_id) in &ui.closed_pending_deleted {
                        if c_scope.same_scope(scope) {
                            ids.insert(c_id.clone());
                        }
                    }
                }
                if let Some(entry) = ui.entries.get_mut(index) {
                    ids.extend(entry.visits.poll_checks().deleted);
                    if closing_incoming_deleted
                        && let Tab::Workspace(saved) = &entry.saved
                        && let Some(active_id) = saved.active_session_id.as_deref()
                    {
                        ids.insert(active_id.to_owned());
                    }
                    ids.extend(std::mem::take(&mut entry.pending_deleted));
                }
                ids
            })
            .unwrap_or_default();
        let mut deferred = false;
        for deleted_id in pending_deleted {
            let outcome = drafts::recover_missing_session_draft_closing_with_uuid(
                s,
                index,
                &deleted_id,
                &mut next_uuid,
            );
            if outcome.deferred {
                if let Some(ui) = &mut s.workspace
                    && let Some(entry) = ui.entries.get_mut(index)
                {
                    entry.pending_deleted.insert(deleted_id);
                }
                deferred = true;
            }
        }
        if deferred {
            if let Some(ui) = &mut s.workspace
                && let Some(entry) = ui.entries.get_mut(index)
                && !entry.closing_deferred
            {
                entry.closing_deferred = true;
                ui.changed();
                ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
            }
            return;
        }
        if let Some(ui) = &mut s.workspace
            && let Some(entry) = ui.entries.get_mut(index)
        {
            entry.closing_deferred = false;
        }
    }
    if active {
        s.notifications.supersede_navigation();
        stash(s);
    }
    crate::composer::recall::forget_tab(s, id);
    crate::preview::on_tab_closed(s, id);
    idle_markers::flush_before_close(s, index, release_on_server);
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let mut removed = ui.entries.remove(index);
    if let Some(in_flight) = removed.background_restore.take() {
        ui.openings.revoke_intent(in_flight.intent());
    }
    if let Some(cache) = &mut removed.cache {
        cache.retain_confirmed_shell_on_close(&mut s.command_receipts);
    }
    let (removed_binding, removed_project) = (removed.binding.take(), removed.project.take());
    let removed_workspace_id =
        removed_project
            .as_ref()
            .map(|p| p.id.clone())
            .or_else(|| match &removed.saved {
                Tab::Workspace(w) => w.workspace_id.clone(),
                _ => None,
            });
    if let Some(workspace_id) = removed_workspace_id.as_deref()
        && !ui.entries.iter().any(|entry| {
            entry
                .project
                .as_ref()
                .map(|p| p.id.as_str())
                .or_else(|| match &entry.saved {
                    Tab::Workspace(w) => w.workspace_id.as_deref(),
                    _ => None,
                })
                == Some(workspace_id)
        })
    {
        s.session_snapshots.remove_workspace(workspace_id);
    }
    let next_active = selection_after_removal(ui, index);
    s.notifications.forget_tab(id);
    let (propagate_to_active, propagate_locks) =
        if let Tab::Workspace(saved) = std::mem::replace(&mut removed.saved, Tab::Blank) {
            archive_or_purge_closed_workspace(ui, removed, saved, keep_drafts, active, next_active)
        } else {
            (None, Vec::new())
        };
    let release_target = if release_on_server {
        removed_binding.zip(removed_project)
    } else {
        None
    };
    propagate_closed_locks_to_entries(ui, &propagate_locks);
    if ui.entries.is_empty() {
        ui.entries
            .push(entry(format!("tab-{}", ui.next_key), Tab::Blank));
        ui.next_key += 1;
    }
    ui.active = next_active;
    ui.changed();
    if let Some((backend, project)) = release_target {
        hooks::abort_blank_cleanup_for_project(s, &project.id);
        platform::spawn(async move {
            let _ = backend.release_project(&project.id).await;
        });
    }
    if let Some(attempt_id) = propagate_to_active
        && s.composer.unconfirmed_state().is_none()
    {
        s.composer
            .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(attempt_id));
    }
    if active {
        activate(s, tx);
        poll_sidecar_activation(s, tx);
    } else {
        tx.instant();
    }
    history_budget::enforce(s);
    capture(s);
}

pub(in crate::workspace::state) fn selection_after_removal(ui: &Ui, index: usize) -> usize {
    match index.cmp(&ui.active) {
        std::cmp::Ordering::Less => ui.active - 1,
        std::cmp::Ordering::Greater => ui.active,
        std::cmp::Ordering::Equal => ui
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.last_selected > 0)
            .max_by_key(|(_, entry)| entry.last_selected)
            .map_or_else(|| index.saturating_sub(1), |(index, _)| index),
    }
}

pub(in crate::workspace::state) fn close_blocked(s: &State, index: usize) -> bool {
    let Some(ui) = &s.workspace else {
        return false;
    };
    if s.documents.has_tab_edits(&ui.entries[index].key) {
        return true;
    }
    if ui.entries[index].has_unsaved_large_drafts() {
        return true;
    }
    if let Tab::Workspace(saved) = &ui.entries[index].saved {
        let mut added = std::collections::BTreeSet::new();
        for (session_id, live) in &ui.entries[index].live_drafts {
            if !ui.entries[index].pending_drafts.contains(session_id)
                && live.unconfirmed_id().is_some()
                && !ui.has_closed_unconfirmed_for(saved, session_id)
            {
                added.insert(session_id.as_str());
            }
        }
        if let Some(session_id) = saved.active_session_id.as_deref()
            && !ui.entries[index].pending_drafts.contains(session_id)
            && !ui.has_closed_unconfirmed_for(saved, session_id)
        {
            let active_unconfirmed = if ui.active == index {
                s.composer.unconfirmed_id().is_some()
            } else {
                ui.entries[index]
                    .cache
                    .as_ref()
                    .and_then(Cache::unconfirmed_id)
                    .is_some()
            };
            if active_unconfirmed {
                added.insert(session_id);
            }
        }
        if !added.is_empty() && ui.closed_unconfirmed_count() + added.len() > MAX_UNCONFIRMED_LOCKS
        {
            return true;
        }
    }
    if ui.active == index {
        s.composer.blocks_tab_close() || crate::agent::navigation_blocked(s)
    } else {
        ui.entries[index]
            .cache
            .as_ref()
            .is_some_and(Cache::tab_close_blocked)
    }
}
