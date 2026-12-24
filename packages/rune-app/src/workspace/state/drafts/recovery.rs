use super::closed::{
    collect_closed_bundles_for_recovery, collect_open_clear_authorities, has_draft_content,
    insert_moved_draft, move_draft_between_keys, project_has_any_draft_key,
    project_has_draft_content, purge_closed_session, take_draft_for_move,
};
use super::{ClearAuthority, RecoveryOutcome};
use crate::workspace::cache::{Cache, has_composer_input};
use crate::workspace::state::{State, Tab, Ui, same_project};
use crate::workspace::{
    NO_SESSION_DRAFT_ID, RECOVERED_DRAFT_PREFIX, is_local_draft_id, is_uuid_recovered_draft_id,
};

pub(super) fn occurrence_in_active_chat_on(
    on_launcher: bool,
    ui: &Ui,
    index: usize,
    session_id: &str,
) -> bool {
    let Some(entry) = ui.entries.get(index) else {
        return false;
    };
    let Tab::Workspace(saved) = &entry.saved else {
        return false;
    };
    if saved.active_session_id.as_deref() != Some(session_id) {
        return false;
    }
    if index == ui.active {
        !on_launcher
    } else {
        entry
            .cache
            .as_ref()
            .is_some_and(|cache| !cache.is_launcher_visible())
    }
}

fn reserve_recovery_keys_with(
    ui: &Ui,
    scope: &crate::workspace::Workspace,
    count: usize,
    mut no_session_free: bool,
    mut next_uuid: impl FnMut() -> Option<String>,
) -> Option<Vec<String>> {
    let mut keys = Vec::with_capacity(count);
    for _ in 0..count {
        if no_session_free {
            keys.push(NO_SESSION_DRAFT_ID.into());
            no_session_free = false;
            continue;
        }
        let mut allocated = None;
        for _ in 0..8 {
            if let Some(uuid) = next_uuid() {
                let candidate = format!("{RECOVERED_DRAFT_PREFIX}{uuid}");
                if is_uuid_recovered_draft_id(&candidate)
                    && !project_has_any_draft_key(ui, scope, &candidate)
                    && !keys.contains(&candidate)
                {
                    allocated = Some(candidate);
                    break;
                }
            }
        }
        keys.push(allocated?);
    }
    Some(keys)
}

/// Records confirmed deletion of the active conversation (e.g. native `session.deleted`)
/// so it is left, and its authored draft recovered once unselected, switched, or closed.
pub fn note_session_deleted(s: &mut State) {
    let Some(id) = crate::workspace::state::active_session(s).map(str::to_owned) else {
        return;
    };
    if let Some(source) = s
        .workspace
        .as_ref()
        .and_then(Ui::active_binding)
        .map(Into::into)
    {
        crate::preview::on_session_deleted(s, &id, &source);
    }
    if s.screen.is_launcher() {
        recover_missing_session_draft(s, &id);
        return;
    }
    s.session_actions.note_deleted_elsewhere(&id);
    if let Some(ui) = &mut s.workspace
        && let Some(entry) = ui.entries.get_mut(ui.active)
    {
        entry.pending_deleted.insert(id);
    }
}

/// Recovers authored draft text and attachments from a confirmed-deleted session across
/// all occurrences of the originating project (including `ui.closed` and sibling tabs) into
/// `__no_session_draft__` (or collision-free `__recovered_draft__<uuid>`), matching Solid's
/// `recoverRemovedSessionDraft` (`stores/session-draft-recovery.ts`), and removes the dead
/// session ID from local and persisted draft storage.
pub fn recover_missing_session_draft(s: &mut State, session_id: &str) -> bool {
    recover_missing_session_draft_in(s, None, session_id)
}

pub(in crate::workspace::state) fn recover_missing_session_draft_in(
    s: &mut State,
    origin_tab: Option<usize>,
    session_id: &str,
) -> bool {
    recover_missing_session_draft_with_uuid_impl(s, origin_tab, None, session_id, || {
        codenomad_client::http::random_uuid_v4().ok()
    })
    .recovered
}

pub(in crate::workspace::state) fn recover_missing_session_draft_closing_with_uuid(
    s: &mut State,
    closing_tab: usize,
    session_id: &str,
    next_uuid: impl FnMut() -> Option<String>,
) -> RecoveryOutcome {
    recover_missing_session_draft_with_uuid_impl(
        s,
        Some(closing_tab),
        Some(closing_tab),
        session_id,
        next_uuid,
    )
}

#[cfg(test)]
pub(super) fn recover_missing_session_draft_with_uuid(
    s: &mut State,
    origin_tab: Option<usize>,
    session_id: &str,
    next_uuid: impl FnMut() -> Option<String>,
) -> bool {
    recover_missing_session_draft_with_uuid_impl(s, origin_tab, None, session_id, next_uuid)
        .recovered
}

pub(super) fn recover_missing_session_draft_with_uuid_impl(
    s: &mut State,
    origin_tab: Option<usize>,
    closing_tab: Option<usize>,
    session_id: &str,
    mut next_uuid: impl FnMut() -> Option<String>,
) -> RecoveryOutcome {
    if session_id.is_empty() || is_local_draft_id(session_id) {
        return RecoveryOutcome {
            recovered: false,
            deferred: false,
        };
    }
    let on_launcher = s.screen.is_launcher();
    let composing = s.composer.no_session_bound || s.no_session_composer_active();
    let (recovered, rebind) = {
        let Some(ui) = &mut s.workspace else {
            return RecoveryOutcome {
                recovered: false,
                deferred: false,
            };
        };
        let origin = origin_tab.unwrap_or(ui.active);
        let scope = match ui.entries.get(origin).map(|item| &item.saved) {
            Some(Tab::Workspace(saved)) => saved.clone(),
            _ => {
                return RecoveryOutcome {
                    recovered: false,
                    deferred: false,
                };
            }
        };
        let mut mutated = false;
        let mut recovered = false;

        let matching_tabs: Vec<usize> = ui
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                matches!(&entry.saved, Tab::Workspace(w) if same_project(&scope, w)).then_some(idx)
            })
            .collect();
        let preferred_sibling = matching_tabs
            .iter()
            .copied()
            .find(|&idx| {
                Some(idx) != closing_tab
                    && !ui.entries[idx].closing_deferred
                    && !occurrence_in_active_chat_on(on_launcher, ui, idx, session_id)
            })
            .or_else(|| {
                matching_tabs
                    .iter()
                    .copied()
                    .find(|&idx| Some(idx) != closing_tab && !ui.entries[idx].closing_deferred)
            })
            .or_else(|| {
                closing_tab
                    .and_then(|closing| matching_tabs.iter().copied().find(|&idx| idx != closing))
            });

        let project_scope = crate::workspace::state::ProjectScope::from_workspace(&scope);
        // Never deposit background recovery drafts onto a closing_deferred tab when no surviving
        // sibling exists yet; wait until a sibling opens or the user explicitly retries close.
        if closing_tab.is_none()
            && ui.entries[origin].closing_deferred
            && preferred_sibling.is_none()
        {
            ui.entries[origin].pending_deleted.insert(session_id.into());
            if !ui
                .closed_pending_deleted
                .iter()
                .any(|(existing_scope, existing_id)| {
                    existing_scope.same_scope(&project_scope) && existing_id == session_id
                })
            {
                ui.closed_pending_deleted
                    .push((project_scope.clone(), session_id.into()));
                ui.changed();
                ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
            }
            return RecoveryOutcome {
                recovered: false,
                deferred: true,
            };
        }
        let mut clear_authorities = collect_open_clear_authorities(ui, &project_scope, session_id);
        let (closed_bundles, closed_explicitly_cleared) =
            collect_closed_bundles_for_recovery(ui, &project_scope, session_id, &clear_authorities);
        if closed_explicitly_cleared {
            clear_authorities.push(ClearAuthority::Persisted);
        }

        let open_to_recover: Vec<usize> = matching_tabs
            .iter()
            .copied()
            .filter(|&idx| {
                if Some(idx) != closing_tab
                    && occurrence_in_active_chat_on(on_launcher, ui, idx, session_id)
                {
                    return false;
                }
                if ui.entries[idx].pending_drafts.contains(session_id) {
                    return false;
                }
                let restored = ui.entries[idx].restored_drafts.get(session_id);
                let superseded_restored =
                    (ui.entries[idx].superseded_on_delete.contains(session_id)
                        && restored.is_some())
                        || clear_authorities
                            .iter()
                            .any(|auth| auth.matches_restored(restored));
                !superseded_restored
                    && matches!(
                        &ui.entries[idx].saved,
                        Tab::Workspace(saved) if has_draft_content(&ui.entries[idx], saved, session_id)
                    )
            })
            .collect();

        // Reserve every recovery slot (both closed and open occurrences) atomically before
        // mutating any tab so a UUID allocation failure never partially modifies an open tab
        // or drops pending_deleted / clear_authority.
        let total_slots = closed_bundles.len() + open_to_recover.len();
        let no_session_free = total_slots != 0
            && !project_has_draft_content(ui, &scope, NO_SESSION_DRAFT_ID)
            && !matching_tabs.iter().any(|&idx| {
                if idx == ui.active {
                    composing && has_composer_input(&s.draft, &s.composer)
                } else {
                    ui.entries[idx]
                        .cache
                        .as_ref()
                        .is_some_and(Cache::has_no_session_input)
                }
            });
        let Some(all_targets) =
            reserve_recovery_keys_with(ui, &scope, total_slots, no_session_free, &mut next_uuid)
        else {
            ui.entries[origin].pending_deleted.insert(session_id.into());
            for &idx in &open_to_recover {
                ui.entries[idx].pending_deleted.insert(session_id.into());
            }
            let added_closed =
                !ui.closed_pending_deleted
                    .iter()
                    .any(|(existing_scope, existing_id)| {
                        existing_scope.same_scope(&project_scope) && existing_id == session_id
                    });
            if added_closed {
                ui.closed_pending_deleted
                    .push((project_scope.clone(), session_id.into()));
                if !closed_bundles.is_empty() {
                    ui.changed();
                    ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
                }
            }
            return RecoveryOutcome {
                recovered: false,
                deferred: true,
            };
        };

        let mut targets = all_targets.into_iter();
        if !closed_bundles.is_empty() {
            let closed_target_tab = if closing_tab == Some(origin)
                || ui.entries[origin].closing_deferred
                || occurrence_in_active_chat_on(on_launcher, ui, origin, session_id)
            {
                preferred_sibling.unwrap_or(origin)
            } else {
                origin
            };
            for bundle in closed_bundles {
                let target = targets.next().expect("reserved closed recovery key");
                if let Some(entry) = ui.entries.get_mut(closed_target_tab)
                    && let Tab::Workspace(saved) = &mut entry.saved
                {
                    if let Some(text) = bundle.text
                        && !text.is_empty()
                    {
                        saved.drafts.insert(target.clone(), text);
                    }
                    if bundle.attachment_draft || bundle.attachment_parts.is_some() {
                        saved.attachment_drafts.insert(target.clone());
                    }
                    if let Some(parts) = bundle.attachment_parts {
                        saved.attachment_parts.insert(target.clone(), parts);
                    }
                    entry.cleared.remove(&target);
                    entry.clear_authority.remove(&target);
                    entry.pending_drafts.remove(&target);
                    entry.restored_drafts.remove(&target);
                    entry.derived_from.remove(&target);
                    entry.superseded_on_delete.remove(&target);
                    recovered = true;
                    mutated = true;
                }
                if let Some(w) = ui.closed.get_mut(bundle.closed_idx) {
                    w.drafts.remove(session_id);
                    w.attachment_drafts.remove(session_id);
                    w.attachment_parts.remove(session_id);
                }
                if let Some(restored) = ui.closed_restored.get_mut(bundle.closed_idx) {
                    restored.remove(session_id);
                }
                if let Some(derived) = ui.closed_derived_from.get_mut(bundle.closed_idx) {
                    derived.remove(session_id);
                }
                if let Some(attempts) = ui.closed_unconfirmed_attempts.get_mut(bundle.closed_idx) {
                    attempts.remove(session_id);
                }
            }
        }

        mutated |= purge_closed_session(ui, &scope, session_id);
        // Clear undelivered copies from sibling pending_drafts before moving independent edits.
        for &idx in &matching_tabs {
            if Some(idx) != closing_tab
                && occurrence_in_active_chat_on(on_launcher, ui, idx, session_id)
            {
                continue;
            }
            let entry = &mut ui.entries[idx];
            if entry.pending_drafts.remove(session_id)
                && let Tab::Workspace(saved) = &mut entry.saved
            {
                mutated |= saved.drafts.remove(session_id).is_some();
                mutated |= saved.attachment_drafts.remove(session_id);
                mutated |= saved.attachment_parts.remove(session_id).is_some();
                mutated |= entry.live_drafts.remove(session_id).is_some();
                mutated |= entry.cleared.remove(session_id);
                entry.clear_authority.remove(session_id);
                entry.restored_drafts.remove(session_id);
                entry.derived_from.remove(session_id);
                entry.superseded_on_delete.remove(session_id);
            }
        }

        // Recover independent drafts (or clean remnants) across every same-project occurrence.
        for &idx in &matching_tabs {
            if Some(idx) != closing_tab
                && occurrence_in_active_chat_on(on_launcher, ui, idx, session_id)
            {
                ui.entries[idx].pending_deleted.insert(session_id.into());
                if clear_authorities.iter().any(|auth| {
                    auth.matches_restored(ui.entries[idx].restored_drafts.get(session_id))
                }) {
                    ui.entries[idx]
                        .superseded_on_delete
                        .insert(session_id.into());
                }
                continue;
            }
            let target = open_to_recover
                .contains(&idx)
                .then(|| targets.next().expect("reserved open recovery key"));
            ui.entries[idx].pending_deleted.remove(session_id);
            let entry = &mut ui.entries[idx];
            let Tab::Workspace(mut saved) = std::mem::replace(&mut entry.saved, Tab::Blank) else {
                continue;
            };
            mutated |= saved.view.pending_prompts.remove(session_id).is_some();
            mutated |= saved.view.shell_drafts.remove(session_id);
            let before = saved.view.pending_commands.len();
            saved
                .view
                .pending_commands
                .retain(|_, command| command.session != session_id);
            mutated |= before != saved.view.pending_commands.len();
            if saved.active_session_id.as_deref() == Some(session_id) {
                saved.active_session_id = None;
                if let Some(binding) = entry.binding.as_mut()
                    && binding.session == session_id
                {
                    binding.session.clear();
                }
                mutated = true;
            }
            if let Some(target) = target {
                if (Some(idx) == closing_tab || entry.closing_deferred)
                    && let Some(dest_idx) = preferred_sibling
                {
                    let moved = take_draft_for_move(entry, &mut saved, session_id);
                    entry.clear_authority.remove(session_id);
                    entry.restored_drafts.remove(session_id);
                    entry.derived_from.remove(session_id);
                    entry.superseded_on_delete.remove(session_id);
                    entry.saved = Tab::Workspace(saved);
                    if let Some(dest) = ui.entries.get_mut(dest_idx) {
                        let Tab::Workspace(mut dest_saved) =
                            std::mem::replace(&mut dest.saved, Tab::Blank)
                        else {
                            continue;
                        };
                        insert_moved_draft(dest, &mut dest_saved, &target, moved);
                        dest.clear_authority.remove(&target);
                        dest.pending_drafts.remove(&target);
                        dest.restored_drafts.remove(&target);
                        dest.derived_from.remove(&target);
                        dest.superseded_on_delete.remove(&target);
                        dest.saved = Tab::Workspace(dest_saved);
                    }
                    recovered = true;
                    mutated = true;
                    continue;
                }
                move_draft_between_keys(entry, &mut saved, session_id, &target);
                entry.clear_authority.remove(session_id);
                entry.clear_authority.remove(&target);
                entry.restored_drafts.remove(session_id);
                entry.restored_drafts.remove(&target);
                entry.derived_from.remove(session_id);
                entry.derived_from.remove(&target);
                entry.superseded_on_delete.remove(session_id);
                entry.superseded_on_delete.remove(&target);
                recovered = true;
                mutated = true;
            } else {
                mutated |= saved.drafts.remove(session_id).is_some();
                mutated |= saved.attachment_drafts.remove(session_id);
                mutated |= saved.attachment_parts.remove(session_id).is_some();
                mutated |= entry.live_drafts.remove(session_id).is_some();
                mutated |= entry.cleared.remove(session_id);
                mutated |= entry.pending_drafts.remove(session_id);
                entry.clear_authority.remove(session_id);
                entry.restored_drafts.remove(session_id);
                entry.derived_from.remove(session_id);
                entry.superseded_on_delete.remove(session_id);
            }
            entry.saved = Tab::Workspace(saved);
        }

        let any_eligible_deferred = matching_tabs.iter().any(|&idx| {
            ui.entries[idx].pending_deleted.contains(session_id)
                && (Some(idx) == closing_tab
                    || !occurrence_in_active_chat_on(on_launcher, ui, idx, session_id))
        });
        if !any_eligible_deferred {
            ui.closed_pending_deleted
                .retain(|(c_scope, c_id)| !(c_scope.matches(&scope) && c_id == session_id));
            ui.forget_closed_unconfirmed_session(&scope, session_id);
            for closed in &mut ui.closed {
                if same_project(closed, &scope) {
                    mutated |= closed.view.pending_prompts.remove(session_id).is_some();
                    mutated |= closed.view.shell_drafts.remove(session_id);
                    let before = closed.view.pending_commands.len();
                    closed
                        .view
                        .pending_commands
                        .retain(|_, command| command.session != session_id);
                    mutated |= before != closed.view.pending_commands.len();
                }
            }
        }

        if mutated {
            ui.changed();
            ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
        }
        // A cached empty field would clear the recovered bundle on the first capture after activation.
        let mut rebind = false;
        if no_session_free && let Some(idx) = matching_tabs.into_iter().find(|&idx| {
            let entry = &ui.entries[idx];
            matches!(&entry.saved, Tab::Workspace(w) if has_draft_content(entry, w, NO_SESSION_DRAFT_ID))
        }) {
            if idx == ui.active {
                rebind = s.composer.no_session_bound;
            } else if let Some(cache) = &mut ui.entries[idx].cache {
                cache.invalidate_no_session_binding();
            }
        }
        (recovered, rebind)
    };
    if rebind {
        // Hydrate before the next capture can mistake the old empty field for a clear.
        s.composer.no_session_bound = false;
        super::sync_no_session_draft(s);
    }
    if recovered {
        let message = crate::strings::with_locale(crate::settings::app_locale(s), || {
            crate::strings::t("sessionState.cleanup.draftRecovered")
        });
        crate::workspace::hooks::emit_notification(
            s,
            crate::settings::notification_routing::Category::Projects,
            None,
            message.to_owned(),
        );
    }
    RecoveryOutcome {
        recovered,
        deferred: false,
    }
}
