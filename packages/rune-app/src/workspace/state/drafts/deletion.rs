use super::RecoveryOutcome;
use super::closed::{
    earliest_recovered_draft_id, has_draft_content, move_draft_between_keys,
    other_project_has_draft_content, workspace_has_draft_content,
};
use super::delivery::deliver_draft;
use super::recovery::{occurrence_in_active_chat_on, recover_missing_session_draft_with_uuid_impl};
use crate::workspace::state::{State, Tab, same_project};
use crate::workspace::{NO_SESSION_DRAFT_ID, is_local_draft_id};

impl crate::workspace::state::Ui {
    pub(crate) fn session_deleted_hook(
        &self,
        wake: &std::sync::Arc<dyn Fn() + Send + Sync>,
        backend: &crate::backend::Backend,
    ) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
        let session_id = &backend.session;
        if session_id.is_empty() || is_local_draft_id(session_id) {
            return None;
        }
        let Tab::Workspace(saved) = &self.entries.get(self.active)?.saved else {
            return None;
        };
        let scope = crate::workspace::state::ProjectScope::from_workspace(saved);
        let tx = self.deleted_sessions.0.clone();
        let wake = wake.clone();
        let deletion = (scope, session_id.to_owned(), backend.into());
        Some(std::sync::Arc::new(move || {
            let _ = tx.try_send(deletion.clone());
            wake();
        }))
    }
}

#[cfg(test)]
pub fn session_deleted_hook(
    s: &State,
    session_id: &str,
) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
    let ui = s.workspace.as_ref()?;
    let mut backend = ui.active_binding()?.clone();
    backend.session = session_id.to_owned();
    ui.session_deleted_hook(&s.wake, &backend)
}

pub(in crate::workspace::state) fn drain_window_deleted_sessions(s: &mut State) -> bool {
    drain_window_deleted_sessions_closing_with_uuid(s, None, || {
        codenomad_client::http::random_uuid_v4().ok()
    })
    .recovered
}

pub(in crate::workspace::state) fn drain_window_deleted_sessions_closing_with_uuid(
    s: &mut State,
    closing_tab: Option<usize>,
    mut next_uuid: impl FnMut() -> Option<String>,
) -> RecoveryOutcome {
    let incoming = {
        let Some(ui) = &s.workspace else {
            return RecoveryOutcome {
                recovered: false,
                deferred: false,
            };
        };
        let mut items = Vec::new();
        while let Ok(item) = ui.deleted_sessions.1.try_recv() {
            items.push(item);
        }
        items
    };
    let mut recovered = false;
    let mut deferred = false;
    for (scope, id, source) in incoming {
        crate::preview::on_session_deleted(s, &id, &source);
        let event_closing_tab = closing_tab.filter(|&idx| {
            s.workspace
                .as_ref()
                .and_then(|ui| ui.entries.get(idx))
                .is_some_and(|entry| matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)))
        });
        let open_idx = s.workspace.as_ref().and_then(|ui| {
            ui.entries
                .iter()
                .enumerate()
                .find_map(|(idx, entry)| {
                    (Some(idx) != event_closing_tab
                        && !entry.closing_deferred
                        && matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)))
                    .then_some(idx)
                })
                .or_else(|| {
                    ui.entries.iter().position(
                        |entry| matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)),
                    )
                })
        });
        if let Some(idx) = open_idx {
            let outcome = recover_missing_session_draft_with_uuid_impl(
                s,
                Some(idx),
                event_closing_tab,
                &id,
                &mut next_uuid,
            );
            recovered |= outcome.recovered;
            if closing_tab.is_none() || event_closing_tab.is_some() {
                deferred |= outcome.deferred;
            }
        } else if let Some(ui) = &mut s.workspace {
            ui.forget_closed_unconfirmed_for_scope(&scope, &id);
            if ui
                .closed
                .iter()
                .any(|w| scope.matches(w) && workspace_has_draft_content(w, &id))
                && !ui
                    .closed_pending_deleted
                    .iter()
                    .any(|(existing_scope, existing_id)| {
                        existing_scope.same_scope(&scope) && existing_id == &id
                    })
            {
                ui.closed_pending_deleted.push((scope, id));
                ui.changed();
                ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
            }
        }
    }
    RecoveryOutcome {
        recovered,
        deferred,
    }
}

/// Retries any deferred deletion recoveries (e.g. after temporary UUID entropy failure or
/// reopening a project whose closed occurrence carried pending deletion proof) once eligible.
pub(in crate::workspace::state) fn poll_pending_deleted(s: &mut State) -> bool {
    let on_launcher = s.screen.is_launcher();
    let eligible: Vec<(usize, String)> = {
        let Some(ui) = &s.workspace else {
            return false;
        };
        let mut work: Vec<(usize, String)> = Vec::new();
        let seen = |work: &[(usize, String)], idx: usize, id: &str| {
            let Tab::Workspace(scope) = &ui.entries[idx].saved else {
                return true;
            };
            work.iter().any(|(other_idx, existing)| {
                existing == id
                    && matches!(&ui.entries[*other_idx].saved, Tab::Workspace(w) if same_project(scope, w))
            })
        };
        let surviving_for = |idx: usize, id: &str| -> Option<usize> {
            let Tab::Workspace(scope) = &ui.entries[idx].saved else {
                return None;
            };
            ui.entries.iter().enumerate().find_map(|(other, entry)| {
                (!entry.closing_deferred
                    && matches!(&entry.saved, Tab::Workspace(w) if same_project(scope, w))
                    && !occurrence_in_active_chat_on(on_launcher, ui, other, id))
                .then_some(other)
            })
        };
        for (idx, entry) in ui.entries.iter().enumerate() {
            for id in &entry.pending_deleted {
                let target_idx = if entry.closing_deferred {
                    surviving_for(idx, id)
                } else if !occurrence_in_active_chat_on(on_launcher, ui, idx, id) {
                    Some(idx)
                } else {
                    None
                };
                if let Some(target) = target_idx
                    && !seen(&work, target, id)
                {
                    work.push((target, id.clone()));
                }
            }
        }
        for (scope, id) in &ui.closed_pending_deleted {
            if let Some(idx) = ui.entries.iter().enumerate().find_map(|(idx, entry)| {
                (!entry.closing_deferred
                    && matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w))
                    && !occurrence_in_active_chat_on(on_launcher, ui, idx, id))
                .then_some(idx)
            }) && !seen(&work, idx, id)
            {
                work.push((idx, id.clone()));
            }
        }
        work
    };
    let mut changed = false;
    for (idx, id) in eligible {
        changed |= recover_missing_session_draft_with_uuid_impl(s, Some(idx), None, &id, || {
            codenomad_client::http::random_uuid_v4().ok()
        })
        .recovered;
    }
    changed
}

/// Adopts the next recovered draft (`__no_session_draft__`, or the earliest queued
/// `__recovered_draft__<uuid>`) into a newly created blank session so it opens directly
/// in the conversation composer, promoting any next queued recovered draft into
/// `__no_session_draft__`.
pub fn adopt_recovered_draft(s: &mut State, session_id: &str) -> bool {
    if session_id.is_empty() || is_local_draft_id(session_id) {
        return false;
    }
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let pending_local: Vec<String> = ui
        .entries
        .get(ui.active)
        .map(|item| {
            item.pending_drafts
                .iter()
                .filter(|id| is_local_draft_id(id))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    for id in pending_local {
        deliver_draft(ui, &id);
    }
    let active_idx = ui.active;
    let scope = match ui.entries.get(active_idx).map(|item| &item.saved) {
        Some(Tab::Workspace(saved)) => saved.clone(),
        _ => return false,
    };
    let no_session_occupied_elsewhere =
        other_project_has_draft_content(ui, active_idx, &scope, NO_SESSION_DRAFT_ID);
    let Some(item) = ui.entries.get_mut(active_idx) else {
        return false;
    };
    let Tab::Workspace(mut saved) = std::mem::replace(&mut item.saved, Tab::Blank) else {
        return false;
    };
    if has_draft_content(item, &saved, session_id) {
        item.saved = Tab::Workspace(saved);
        return false;
    }
    let source = if has_draft_content(item, &saved, NO_SESSION_DRAFT_ID) {
        Some(NO_SESSION_DRAFT_ID.to_owned())
    } else {
        earliest_recovered_draft_id(item, &saved)
    };
    let Some(source) = source else {
        item.saved = Tab::Workspace(saved);
        return false;
    };
    move_draft_between_keys(item, &mut saved, &source, session_id);
    item.clear_authority.remove(&source);
    item.clear_authority.remove(session_id);
    item.restored_drafts.remove(&source);
    item.restored_drafts.remove(session_id);
    item.derived_from.remove(&source);
    item.derived_from.remove(session_id);
    item.superseded_on_delete.remove(&source);
    item.superseded_on_delete.remove(session_id);
    if !no_session_occupied_elsewhere
        && !has_draft_content(item, &saved, NO_SESSION_DRAFT_ID)
        && let Some(next_recovered) = earliest_recovered_draft_id(item, &saved)
    {
        move_draft_between_keys(item, &mut saved, &next_recovered, NO_SESSION_DRAFT_ID);
        item.clear_authority.remove(&next_recovered);
        item.clear_authority.remove(NO_SESSION_DRAFT_ID);
        item.restored_drafts.remove(&next_recovered);
        item.restored_drafts.remove(NO_SESSION_DRAFT_ID);
        item.derived_from.remove(&next_recovered);
        item.derived_from.remove(NO_SESSION_DRAFT_ID);
        item.superseded_on_delete.remove(&next_recovered);
        item.superseded_on_delete.remove(NO_SESSION_DRAFT_ID);
    }
    item.saved = Tab::Workspace(saved);
    ui.changed();
    ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
    true
}
