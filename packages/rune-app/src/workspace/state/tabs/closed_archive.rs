use super::super::super::MAX_RECENT_ARCHIVES;
use super::super::{Cache, Entry, ProjectScope, Tab, Ui, Workspace, drafts, same_project};

pub(in crate::workspace::state) fn normalize_closed_parallel_vecs(ui: &mut Ui) {
    while ui.closed_restored.len() < ui.closed.len() {
        let idx = ui.closed_restored.len();
        let w = &ui.closed[idx];
        let keys: std::collections::HashSet<String> = w
            .drafts
            .iter()
            .filter_map(|(id, text)| (!text.is_empty()).then_some(id.clone()))
            .chain(w.attachment_drafts.iter().cloned())
            .chain(w.attachment_parts.keys().cloned())
            .collect();
        ui.closed_restored.push(keys);
    }
    while ui.closed_restored.len() > ui.closed.len() {
        ui.closed_restored.pop();
    }
    while ui.closed_derived_from.len() < ui.closed.len() {
        ui.closed_derived_from.push(Default::default());
    }
    while ui.closed_derived_from.len() > ui.closed.len() {
        ui.closed_derived_from.pop();
    }
    while ui.closed_unconfirmed_attempts.len() < ui.closed.len() {
        ui.closed_unconfirmed_attempts.push(Default::default());
    }
    while ui.closed_unconfirmed_attempts.len() > ui.closed.len() {
        ui.closed_unconfirmed_attempts.pop();
    }
}

pub(in crate::workspace::state) fn purge_closed_scope(
    ui: &mut Ui,
    scope: &ProjectScope,
    extra_sessions: impl IntoIterator<Item = String>,
) {
    let other_open = ui
        .entries
        .iter()
        .any(|entry| matches!(&entry.saved, Tab::Workspace(other) if scope.matches(other)));
    if other_open {
        return;
    }
    normalize_closed_parallel_vecs(ui);
    let mut purge_sessions: std::collections::BTreeSet<String> =
        extra_sessions.into_iter().collect();
    let mut i = 0;
    while i < ui.closed.len() {
        if scope.matches(&ui.closed[i]) {
            let dropped = ui.closed.remove(i);
            purge_sessions.extend(dropped.drafts.into_keys());
            purge_sessions.extend(dropped.active_session_id);
            ui.closed_restored.remove(i);
            ui.closed_derived_from.remove(i);
            purge_sessions.extend(ui.closed_unconfirmed_attempts.remove(i).into_keys());
        } else {
            i += 1;
        }
    }
    ui.closed_pending_deleted
        .retain(|(s, _)| !s.same_scope(scope));
    ui.forget_closed_unconfirmed_for_project_scope(scope);
    for session_id in purge_sessions {
        ui.forget_closed_unconfirmed_for_scope(scope, &session_id);
    }
}

pub(in crate::workspace::state) fn propagate_closed_locks_to_entries(
    ui: &mut Ui,
    propagate_locks: &[(Workspace, String, String)],
) {
    for (saved, session_id, attempt_id) in propagate_locks {
        for entry in &mut ui.entries {
            if matches!(&entry.saved, Tab::Workspace(current) if same_project(current, saved)
                && current.active_session_id.as_deref() == Some(session_id.as_str()))
                && let Some(cache) = &mut entry.cache
            {
                cache.restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
                    attempt_id.clone(),
                ));
            }
        }
    }
}

pub(in crate::workspace::state) fn archive_or_purge_closed_workspace(
    ui: &mut Ui,
    removed: Entry,
    mut saved: Workspace,
    keep_drafts: bool,
    active: bool,
    next_active: usize,
) -> (Option<String>, Vec<(Workspace, String, String)>) {
    let mut propagate_to_active: Option<String> = None;
    let mut propagate_locks: Vec<(Workspace, String, String)> = Vec::new();
    let active_matches = |ui: &Ui, saved: &Workspace, session_id: &str| {
        !active
            && ui.entries.get(next_active).is_some_and(|entry| {
                matches!(&entry.saved, Tab::Workspace(current) if same_project(current, saved)
                    && current.active_session_id.as_deref() == Some(session_id))
            })
    };
    if keep_drafts {
        let mut closed_unconfirmed_attempts: std::collections::BTreeMap<String, String> =
            Default::default();
        // Preserve unconfirmed attempt locks alongside the archived drafts.
        for (session_id, live) in &removed.live_drafts {
            if !removed.pending_drafts.contains(session_id)
                && let Some(unconfirmed) = live.unconfirmed_state()
            {
                let attempt_id = unconfirmed.id().to_owned();
                if !unconfirmed.is_edited() {
                    closed_unconfirmed_attempts.insert(session_id.clone(), attempt_id.clone());
                }
                ui.remember_closed_unconfirmed(&saved, session_id.clone(), unconfirmed.clone());
                propagate_locks.push((saved.clone(), session_id.clone(), attempt_id.clone()));
                if active_matches(ui, &saved, session_id) {
                    propagate_to_active = Some(attempt_id);
                }
            }
        }
        if let Some(session_id) = &saved.active_session_id
            && !removed.pending_drafts.contains(session_id)
            && let Some(unconfirmed) = removed.cache.as_ref().and_then(Cache::unconfirmed_state)
        {
            let attempt_id = unconfirmed.id().to_owned();
            if !unconfirmed.is_edited() {
                closed_unconfirmed_attempts.insert(session_id.clone(), attempt_id.clone());
            }
            ui.remember_closed_unconfirmed(&saved, session_id.clone(), unconfirmed.clone());
            propagate_locks.push((saved.clone(), session_id.clone(), attempt_id.clone()));
            if active_matches(ui, &saved, session_id) {
                propagate_to_active = Some(attempt_id);
            }
        }
        // Undelivered copies still belong to their closed source.
        saved
            .drafts
            .retain(|id, _| !removed.pending_drafts.contains(id));
        saved
            .attachment_drafts
            .retain(|id| !removed.pending_drafts.contains(id));
        saved
            .attachment_parts
            .retain(|id, _| !removed.pending_drafts.contains(id));
        // Exclude untouched restored copies already superseded by a previously closed sibling.
        for id in &removed.superseded_on_delete {
            if removed.restored_drafts.contains_key(id) {
                saved.drafts.remove(id);
                saved.attachment_drafts.remove(id);
                saved.attachment_parts.remove(id);
            }
        }
        // Apply clear authority against matching restored copies in ui.closed and open siblings
        // directly instead of writing blanket "" tombstones that could overwrite independent drafts.
        normalize_closed_parallel_vecs(ui);
        let scope = ProjectScope::from_workspace(&saved);
        for id in removed.pending_deleted {
            if !ui
                .closed_pending_deleted
                .iter()
                .any(|(existing_scope, existing_id)| {
                    existing_scope.same_scope(&scope) && existing_id == &id
                })
            {
                ui.closed_pending_deleted.push((scope.clone(), id));
            }
        }
        for (id, auth) in &removed.clear_authority {
            if !removed.cleared.contains(id) || removed.pending_drafts.contains(id) {
                continue;
            }
            for (idx, closed_w) in ui.closed.iter_mut().enumerate() {
                if !same_project(&saved, closed_w) {
                    continue;
                }
                if !ui.closed_restored[idx].contains(id) {
                    continue;
                }
                let copy = drafts::DraftCopy::from_workspace(closed_w, id);
                if auth.matches_restored(copy.as_ref()) {
                    closed_w.drafts.remove(id);
                    closed_w.attachment_drafts.remove(id);
                    closed_w.attachment_parts.remove(id);
                    ui.closed_restored[idx].remove(id);
                    ui.closed_derived_from[idx].remove(id);
                    ui.closed_unconfirmed_attempts[idx].remove(id);
                }
            }
            for other in &mut ui.entries {
                if !matches!(&other.saved, Tab::Workspace(w) if same_project(&saved, w)) {
                    continue;
                }
                if auth.matches_restored(other.restored_drafts.get(id)) {
                    other.superseded_on_delete.insert(id.clone());
                }
            }
        }
        let mut sync_keys: std::collections::BTreeSet<String> =
            removed.pending_drafts.iter().cloned().collect();
        sync_keys.extend(saved.drafts.keys().cloned());
        sync_keys.extend(saved.attachment_drafts.iter().cloned());
        sync_keys.extend(saved.attachment_parts.keys().cloned());
        sync_keys.extend(removed.clear_authority.keys().cloned());
        let restored_keys: std::collections::HashSet<String> = removed
            .restored_drafts
            .keys()
            .filter(|id| !removed.pending_drafts.contains(*id))
            .cloned()
            .collect();
        let derived_from: std::collections::BTreeMap<String, drafts::DraftCopy> = removed
            .derived_from
            .into_iter()
            .filter(|(id, _)| !removed.pending_drafts.contains(id))
            .collect();
        saved.view.archived_for_prompt_receipts |= saved.view.has_pending_inputs();
        ui.closed.push(saved);
        ui.closed_restored.push(restored_keys);
        ui.closed_derived_from.push(derived_from);
        ui.closed_unconfirmed_attempts
            .push(closed_unconfirmed_attempts);
        let evicted = if ui
            .closed
            .iter()
            .filter(|saved| !saved.view.has_pending_inputs())
            .count()
            > MAX_RECENT_ARCHIVES
            && let Some(index) = ui
                .closed
                .iter()
                .position(|saved| !saved.view.has_pending_inputs())
        {
            let old = ui.closed.remove(index);
            ui.closed_restored.remove(index);
            ui.closed_derived_from.remove(index);
            ui.closed_unconfirmed_attempts.remove(index);
            let old_scope = ProjectScope::from_workspace(&old);
            let old_keys: std::collections::BTreeSet<String> = old
                .drafts
                .keys()
                .chain(old.attachment_drafts.iter())
                .chain(old.attachment_parts.keys())
                .cloned()
                .collect();
            Some((old_scope, old_keys))
        } else {
            None
        };
        let entries = &ui.entries;
        let closed = &ui.closed;
        ui.closed_pending_deleted.retain(|(s, id)| {
            closed.iter().any(|w| {
                s.matches(w)
                    && (w.drafts.get(id).is_some_and(|t| !t.is_empty())
                        || w.attachment_drafts.contains(id)
                        || w.attachment_parts.contains_key(id))
            }) || entries
                .iter()
                .any(|e| matches!(&e.saved, Tab::Workspace(w) if s.matches(w)))
        });
        for id in &sync_keys {
            drafts::sync_pending_closed_projections(ui, &scope, id);
        }
        if let Some((old_scope, old_keys)) = evicted {
            for id in &old_keys {
                drafts::sync_pending_closed_projections(ui, &old_scope, id);
            }
        }
    } else {
        let scope = ProjectScope::from_workspace(&saved);
        purge_closed_scope(
            ui,
            &scope,
            removed
                .live_drafts
                .into_keys()
                .chain(saved.active_session_id),
        );
    }
    (propagate_to_active, propagate_locks)
}
