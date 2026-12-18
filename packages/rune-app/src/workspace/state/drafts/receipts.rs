use super::delivery::sync_pending_closed_projections;
use super::{ClearAuthority, LiveDraft, saved_draft_fingerprint};
use crate::composer::draft_storage::SavedParts;
use crate::workspace::state::{State, Tab, Ui, same_backend, same_project};

pub(in crate::workspace::state) fn note_unconfirmed_for(
    s: &mut State,
    ui: &mut Ui,
    saved: &crate::workspace::state::Workspace,
    key: &str,
    attempt_id: &str,
) {
    let already_confirmed = ui.entries.iter().enumerate().any(|(index, entry)| {
        matches!(
            &entry.saved,
            Tab::Workspace(current)
                if same_backend(current, saved)
                    && current.active_session_id.as_deref() == Some(key)
        ) && if index == ui.active {
            s.composer.has_confirmed_prompt(
                crate::composer::confirmed_rows(s.reader.as_ref(), &s.messages),
                s.transcript_display.queue.items(),
                attempt_id,
            )
        } else {
            entry
                .cache
                .as_ref()
                .is_some_and(|cache| cache.has_confirmed_user_message(attempt_id))
        }
    });
    if already_confirmed {
        confirm_unconfirmed_for(s, ui, saved, key, attempt_id);
        return;
    }
    let unconfirmed = s
        .composer
        .unconfirmed_state()
        .filter(|send| send.id() == attempt_id)
        .cloned()
        .or_else(|| {
            ui.entries.iter().enumerate().find_map(|(index, entry)| {
                if !matches!(&entry.saved, Tab::Workspace(current) if same_backend(current, saved))
                {
                    return None;
                }
                if index != ui.active
                    && let Some(found) = entry
                        .cache
                        .as_ref()
                        .and_then(crate::workspace::state::Cache::unconfirmed_state)
                        .filter(|send| send.id() == attempt_id)
                {
                    return Some(found.clone());
                }
                entry
                    .live_drafts
                    .get(key)
                    .and_then(LiveDraft::unconfirmed_state)
                    .filter(|send| send.id() == attempt_id)
                    .cloned()
            })
        })
        .unwrap_or_else(|| crate::composer::UnconfirmedPrompt::locked(attempt_id.to_owned()));
    ui.remember_closed_unconfirmed(saved, key.to_owned(), unconfirmed);
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        if matches!(&entry.saved, Tab::Workspace(current) if same_backend(current, saved)) {
            let same_active_session = matches!(
                &entry.saved,
                Tab::Workspace(current) if current.active_session_id.as_deref() == Some(key)
            );
            if index == ui.active {
                if same_active_session && s.composer.unconfirmed_state().is_none() {
                    s.composer
                        .restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
                            attempt_id.to_owned(),
                        ));
                }
            } else if same_active_session && let Some(cache) = &mut entry.cache {
                cache.restore_unconfirmed(crate::composer::UnconfirmedPrompt::locked(
                    attempt_id.to_owned(),
                ));
            }
            if let Some(live) = entry.live_drafts.get_mut(key)
                && live.unconfirmed.is_none()
            {
                live.unconfirmed = Some(crate::composer::UnconfirmedPrompt::locked(
                    attempt_id.to_owned(),
                ));
            }
        }
    }
}

pub fn note_unconfirmed(s: &mut State, attempt_id: &str) {
    let Some(mut ui) = s.workspace.take() else {
        return;
    };
    let target = ui.entries.get(ui.active).and_then(|item| {
        let Tab::Workspace(saved) = &item.saved else {
            return None;
        };
        let key = saved.active_session_id.as_deref()?;
        let owns = item.binding.as_ref().is_some_and(|b| b.session == key);
        owns.then(|| (saved.clone(), key.to_owned()))
    });
    if let Some((saved, key)) = target {
        note_unconfirmed_for(s, &mut ui, &saved, &key, attempt_id);
    }
    s.workspace = Some(ui);
    crate::workspace::hooks::abort_blank_cleanup_if_protected(s);
}

impl Ui {
    pub(crate) fn has_unconfirmed(&self) -> bool {
        let Some(item) = self.entries.get(self.active) else {
            return false;
        };
        let Tab::Workspace(saved) = &item.saved else {
            return false;
        };
        let Some(key) = saved.active_session_id.as_deref() else {
            return false;
        };
        if self.closed_unconfirmed_id(saved, key).is_some() {
            return true;
        }
        if self
            .closed
            .iter()
            .any(|other| same_project(other, saved) && other.view.pending_prompts.contains_key(key))
        {
            return true;
        }
        self.entries.iter().enumerate().any(|(index, entry)| {
            index != self.active
                && matches!(&entry.saved, Tab::Workspace(other) if same_backend(other, saved))
                && (matches!(
                    &entry.saved,
                    Tab::Workspace(other) if other.active_session_id.as_deref() == Some(key)
                ) && entry
                    .cache
                    .as_ref()
                    .is_some_and(|cache| cache.is_sending() || cache.unconfirmed_id().is_some())
                    || entry
                        .live_drafts
                        .get(key)
                        .is_some_and(|live| live.unconfirmed_id().is_some())
                    || matches!(&entry.saved, Tab::Workspace(other) if other.view.pending_prompts.contains_key(key)))
        })
    }

    pub(crate) fn pending_prompt_ids(&self) -> Vec<String> {
        let Tab::Workspace(saved) = &self.entries[self.active].saved else {
            return Vec::new();
        };
        let Some(key) = saved.active_session_id.as_deref() else {
            return Vec::new();
        };
        self.entries
            .iter()
            .filter_map(|entry| match &entry.saved {
                Tab::Workspace(workspace) => Some(workspace),
                Tab::Blank | Tab::SideCar(_) => None,
            })
            .chain(self.closed.iter())
            .filter(|workspace| same_backend(workspace, saved))
            .filter_map(|workspace| {
                workspace
                    .view
                    .pending_prompts
                    .get(key)
                    .map(|p| p.id.clone())
            })
            .chain(self.closed_unconfirmed_id(saved, key).map(str::to_owned))
            .collect()
    }

    pub(crate) fn prompt_receipts_full(&self, s: &State) -> bool {
        let open = || {
            self.entries.iter().filter_map(|entry| match &entry.saved {
                Tab::Workspace(workspace) => Some(workspace),
                Tab::Blank | Tab::SideCar(_) => None,
            })
        };
        open()
            .chain(self.closed.iter())
            .chain(s.temporary.stashed_for_snapshot().and_then(
                |stashed| match &stashed.entry.saved {
                    Tab::Workspace(workspace) => Some(workspace),
                    Tab::Blank | Tab::SideCar(_) => None,
                },
            ))
            .map(|workspace| {
                let visible = |session: &str| {
                    open().any(|tab| {
                        same_backend(tab, workspace)
                            && tab.active_session_id.as_deref() == Some(session)
                    })
                };
                workspace
                    .view
                    .pending_prompts
                    .keys()
                    .filter(|id| visible(id))
                    .count()
                    + workspace
                        .view
                        .pending_commands
                        .values()
                        .filter(|cmd| visible(&cmd.session))
                        .count()
            })
            .sum::<usize>()
            >= crate::workspace::state::MAX_UNCONFIRMED_LOCKS
    }

    pub(crate) fn has_saved_command(&self, s: &State) -> bool {
        let Tab::Workspace(owner) = &self.entries[self.active].saved else {
            return false;
        };
        let Some(session) = owner.active_session_id.as_deref() else {
            return false;
        };
        let has_pending = |workspace: &crate::workspace::state::Workspace| {
            same_backend(workspace, owner)
                && workspace
                    .view
                    .pending_commands
                    .values()
                    .any(|receipt| receipt.session == session)
        };
        self.entries
            .iter()
            .any(|entry| matches!(&entry.saved, Tab::Workspace(saved) if has_pending(saved)))
            || self.closed.iter().any(has_pending)
            || s.temporary.stashed_for_snapshot().is_some_and(
                |stashed| matches!(&stashed.entry.saved, Tab::Workspace(saved) if has_pending(saved)),
            )
    }

    pub(crate) fn matches_saved_command(&self, s: &State, fingerprint: &str) -> bool {
        let Tab::Workspace(owner) = &self.entries[self.active].saved else {
            return false;
        };
        let Some(session) = owner.active_session_id.as_deref() else {
            return false;
        };
        let matches =
            |workspace: &crate::workspace::state::Workspace| {
                same_backend(workspace, owner)
                    && workspace.view.pending_commands.values().any(|receipt| {
                        receipt.session == session && receipt.fingerprint == fingerprint
                    })
            };
        self.entries
            .iter()
            .any(|entry| matches!(&entry.saved, Tab::Workspace(saved) if matches(saved)))
            || self.closed.iter().any(matches)
            || s.temporary.stashed_for_snapshot().is_some_and(
                |stashed| matches!(&stashed.entry.saved, Tab::Workspace(saved) if matches(saved)),
            )
    }
}

#[cfg(test)]
pub fn has_unconfirmed(s: &State) -> bool {
    s.workspace.as_ref().is_some_and(Ui::has_unconfirmed)
}

#[cfg(test)]
pub fn pending_prompt_ids(s: &State) -> Vec<String> {
    s.workspace
        .as_ref()
        .map_or_else(Vec::new, Ui::pending_prompt_ids)
}

#[cfg(test)]
pub fn prompt_receipts_full(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.prompt_receipts_full(s))
}

#[cfg(test)]
pub fn matches_saved_command(s: &State, fingerprint: &str) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.matches_saved_command(s, fingerprint))
}

pub(super) fn settle_saved_command(
    saved: &mut crate::workspace::state::Workspace,
    id: &str,
    accepted: bool,
) -> bool {
    let Some(command) = saved.view.pending_commands.remove(id) else {
        return false;
    };
    if accepted
        && command
            .draft_fingerprint
            .as_ref()
            .is_some_and(|digest| *digest == saved_draft_fingerprint(saved, &command.session))
    {
        saved.drafts.remove(&command.session);
        if saved
            .attachment_parts
            .get_mut(&command.session)
            .is_some_and(SavedParts::clear_shell_text)
        {
            saved.attachment_drafts.remove(&command.session);
            saved.attachment_parts.remove(&command.session);
        }
        saved.view.shell_drafts.remove(&command.session);
    }
    true
}

pub fn finish_saved_command(s: &mut State, id: &str, accepted: bool) {
    let Some(ui) = s.workspace.as_mut() else {
        return;
    };
    finish_saved_command_for(s.temporary.stashed_for_snapshot_mut(), ui, id, accepted);
}

pub fn reconcile_saved_shells(s: &mut State, observed: Option<&str>) {
    let Some(ui) = s.workspace.as_ref() else {
        return;
    };
    let Tab::Workspace(owner) = &ui.entries[ui.active].saved else {
        return;
    };
    let Some(session) = owner.active_session_id.as_deref() else {
        return;
    };
    let rows = crate::composer::confirmed_rows(s.reader.as_ref(), &s.messages);
    let ids: std::collections::BTreeSet<_> =
        ui.entries
            .iter()
            .filter_map(|entry| match &entry.saved {
                Tab::Workspace(saved) => Some(saved),
                Tab::Blank | Tab::SideCar(_) => None,
            })
            .chain(ui.closed.iter())
            .chain(s.temporary.stashed_for_snapshot().and_then(
                |stashed| match &stashed.entry.saved {
                    Tab::Workspace(saved) => Some(saved),
                    Tab::Blank | Tab::SideCar(_) => None,
                },
            ))
            .filter(|saved| same_backend(owner, saved))
            .flat_map(|saved| saved.view.pending_commands.iter())
            .filter(|(id, receipt)| {
                receipt.shell
                    && receipt.session == session
                    && (observed == Some(id.as_str())
                        || observed.is_none()
                            && rows
                                .iter()
                                .any(|row| row.role == "shell" && row.id.as_str() == id.as_str()))
            })
            .map(|(id, _)| id.clone())
            .collect();
    for id in ids {
        crate::composer::confirm_shell(s, &id);
    }
}

pub(in crate::workspace::state) fn finish_saved_command_for(
    stashed: Option<&mut crate::workspace::state::StashedTemporary>,
    ui: &mut Ui,
    id: &str,
    accepted: bool,
) {
    let mut changed = false;
    let mut resync = Vec::new();
    for entry in &mut ui.entries {
        changed |= finish_entry_command(entry, id, accepted);
    }
    for saved in &mut ui.closed {
        let session = saved
            .view
            .pending_commands
            .get(id)
            .map(|command| command.session.clone());
        changed |= settle_saved_command(saved, id, accepted);
        if accepted && let Some(session) = session {
            resync.push((
                crate::workspace::state::ProjectScope::from_workspace(saved),
                session,
            ));
        }
    }
    if let Some(stashed) = stashed {
        changed |= finish_entry_command(&mut stashed.entry, id, accepted);
    }
    for (scope, session) in resync {
        sync_pending_closed_projections(ui, &scope, &session);
    }
    if changed {
        ui.changed();
    }
}

pub(in crate::workspace::state) fn finish_entry_command(
    entry: &mut crate::workspace::state::Entry,
    id: &str,
    accepted: bool,
) -> bool {
    let mut changed = false;
    if let Tab::Workspace(saved) = &mut entry.saved {
        if accepted
            && let Some(receipt) = saved.view.pending_commands.get(id)
            && let Some(live) = entry.live_drafts.get_mut(&receipt.session)
            && live.clear_confirmed_command(id)
        {
            let session = &receipt.session;
            saved.view.shell_drafts.remove(session);
            saved.drafts.remove(session);
            let parts = live.parts.as_ref().and_then(|(draft, missing)| {
                SavedParts::capture_with_previous(
                    draft,
                    *missing,
                    &rune::edit::TextEdit::default(),
                    saved.attachment_parts.get(session),
                )
            });
            if let Some(parts) = parts {
                saved.attachment_drafts.insert(session.clone());
                saved.attachment_parts.insert(session.clone(), parts);
            } else {
                saved.attachment_drafts.remove(session);
                saved.attachment_parts.remove(session);
            }
            if live
                .parts
                .as_ref()
                .is_some_and(|(draft, _)| draft.inline_usage().0 == 0)
            {
                live.parts = None;
            }
            if live.is_empty() {
                entry.live_drafts.remove(session);
            }
            changed = true;
        }
        changed |= settle_saved_command(saved, id, accepted);
    }
    if let Some(cache) = &mut entry.cache {
        if accepted {
            changed |= cache.clear_confirmed_command_draft(id);
        } else {
            cache.reject_restored_command(id);
        }
    }
    changed
}

fn settle_saved_prompt(
    saved: &mut crate::workspace::state::Workspace,
    key: &str,
    attempt_id: &str,
) -> Option<bool> {
    let prompt = saved
        .view
        .pending_prompts
        .get(key)
        .filter(|prompt| prompt.id == attempt_id)?;
    let owns = prompt
        .draft_fingerprint
        .as_ref()
        .is_some_and(|digest| *digest == saved_draft_fingerprint(saved, key));
    saved.view.pending_prompts.remove(key);
    Some(owns)
}

pub(in crate::workspace::state) fn confirm_unconfirmed_for(
    s: &mut State,
    ui: &mut Ui,
    saved: &crate::workspace::state::Workspace,
    key: &str,
    attempt_id: &str,
) {
    let mut matched = ui
        .forget_closed_unconfirmed(saved, key, attempt_id)
        .filter(|send| !send.is_edited());
    if matched.is_none() {
        matched = ui.entries.iter().enumerate().find_map(|(index, entry)| {
            if !matches!(&entry.saved, Tab::Workspace(current) if same_backend(current, saved)) {
                return None;
            }
            let active_or_cached = if index == ui.active {
                s.composer
                    .unconfirmed_state()
                    .filter(|send| send.id() == attempt_id && !send.is_edited())
                    .cloned()
            } else {
                entry
                    .cache
                    .as_ref()
                    .and_then(crate::workspace::state::Cache::unconfirmed_state)
                    .filter(|send| send.id() == attempt_id && !send.is_edited())
                    .cloned()
            };
            active_or_cached.or_else(|| {
                entry
                    .live_drafts
                    .get(key)
                    .and_then(LiveDraft::unconfirmed_state)
                    .filter(|send| send.id() == attempt_id && !send.is_edited())
                    .cloned()
            })
        });
    }
    let mut persisted_changed = false;
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        if matches!(&entry.saved, Tab::Workspace(current) if same_backend(current, saved)) {
            let same_active_session = matches!(
                &entry.saved,
                Tab::Workspace(current) if current.active_session_id.as_deref() == Some(key)
            );
            let mut cleared_draft = false;
            if index == ui.active {
                if same_active_session {
                    s.composer.mark_prompt_received(attempt_id);
                    cleared_draft |= s
                        .composer
                        .confirm_unconfirmed_matching(&mut s.draft, attempt_id);
                }
            } else if same_active_session && let Some(cache) = &mut entry.cache {
                cleared_draft |= cache.clear_unconfirmed_matching(attempt_id);
            }
            let (saved_text, saved_parts, saved_has_attachment_draft) = match &entry.saved {
                Tab::Workspace(current) => (
                    current.drafts.get(key).map(String::as_str),
                    current.attachment_parts.get(key),
                    current.attachment_drafts.contains(key),
                ),
                _ => (None, None, false),
            };
            if let Some(live) = entry.live_drafts.get_mut(key) {
                cleared_draft |= live.clear_unconfirmed_matching(
                    attempt_id,
                    saved_text,
                    saved_parts,
                    saved_has_attachment_draft,
                );
            }
            if entry.live_drafts.get(key).is_some_and(LiveDraft::is_empty) {
                entry.live_drafts.remove(key);
            }
            if let Tab::Workspace(current) = &mut entry.saved {
                let saved_confirmation = settle_saved_prompt(current, key, attempt_id);
                persisted_changed |= saved_confirmation.is_some();
                if !cleared_draft && saved_confirmation != Some(true) {
                    continue;
                }
                let mut removed_any = current.drafts.remove(key).is_some();
                removed_any |= current.attachment_drafts.remove(key);
                removed_any |= current.attachment_parts.remove(key).is_some();
                if removed_any {
                    entry.cleared.insert(key.into());
                    entry.restored_drafts.remove(key);
                    entry.superseded_on_delete.remove(key);
                    entry.derived_from.remove(key);
                    entry
                        .clear_authority
                        .insert(key.into(), ClearAuthority::LocalOnly);
                    persisted_changed = true;
                }
            }
        }
    }
    for (closed_idx, closed) in ui.closed.iter_mut().enumerate() {
        if same_project(closed, saved) {
            let saved_confirmation = settle_saved_prompt(closed, key, attempt_id);
            persisted_changed |= saved_confirmation.is_some();
            let owns_attempt = ui
                .closed_unconfirmed_attempts
                .get(closed_idx)
                .and_then(|attempts| attempts.get(key))
                .is_some_and(|recorded| recorded == attempt_id);
            if saved_confirmation == Some(true)
                || (owns_attempt
                    && matched.as_ref().is_some_and(|unconfirmed| {
                        unconfirmed.matches_saved(
                            closed.drafts.get(key).map(String::as_str),
                            closed.attachment_parts.get(key),
                            closed.attachment_drafts.contains(key),
                        )
                    }))
            {
                let mut removed_closed = closed.drafts.remove(key).is_some();
                removed_closed |= closed.attachment_drafts.remove(key);
                removed_closed |= closed.attachment_parts.remove(key).is_some();
                if let Some(restored) = ui.closed_restored.get_mut(closed_idx) {
                    restored.remove(key);
                }
                if let Some(derived) = ui.closed_derived_from.get_mut(closed_idx) {
                    derived.remove(key);
                }
                if let Some(attempts) = ui.closed_unconfirmed_attempts.get_mut(closed_idx) {
                    attempts.remove(key);
                }
                persisted_changed |= removed_closed;
            }
        }
    }
    if persisted_changed {
        let scope = crate::workspace::state::ProjectScope::from_workspace(saved);
        sync_pending_closed_projections(ui, &scope, key);
        ui.changed();
    }
}

pub fn confirm_unconfirmed(s: &mut State, attempt_id: &str) {
    let Some(mut ui) = s.workspace.take() else {
        return;
    };
    let target = ui.entries.get(ui.active).and_then(|item| {
        let Tab::Workspace(saved) = &item.saved else {
            return None;
        };
        let key = saved.active_session_id.as_deref()?;
        let owns = item.binding.as_ref().is_some_and(|b| b.session == key);
        owns.then(|| (saved.clone(), key.to_owned()))
    });
    if let Some((saved, key)) = target {
        confirm_unconfirmed_for(s, &mut ui, &saved, &key, attempt_id);
    }
    s.workspace = Some(ui);
}
