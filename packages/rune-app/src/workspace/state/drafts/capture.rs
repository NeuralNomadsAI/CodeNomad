use super::budget::oversized;
use super::delivery::{deliver_draft, sync_pending_closed_projections};
use super::receipts::{confirm_unconfirmed_for, finish_saved_command_for, settle_saved_command};
use super::{ClearAuthority, DraftCopy, saved_draft_fingerprint};
use crate::composer::draft_storage::SavedParts;
use crate::workspace::NO_SESSION_DRAFT_ID;
use crate::workspace::state::{State, Tab, Tx, Ui, same_backend};

pub fn capture(s: &mut State) {
    let Some(mut ui) = s.workspace.take() else {
        return;
    };
    let active = ui.active;
    let no_session_capture = s.no_session_composer_active() && s.composer.no_session_bound;
    let before = ui.entries.get(active).and_then(|item| match &item.saved {
        Tab::Workspace(w) => {
            let key = match w.active_session_id.as_deref() {
                Some(id) => Some(id),
                None if no_session_capture => Some(NO_SESSION_DRAFT_ID),
                None => None,
            }?;
            Some((
                crate::workspace::state::ProjectScope::from_workspace(w),
                key.to_owned(),
                item.clear_authority.get(key).cloned(),
            ))
        }
        Tab::Blank | Tab::SideCar(_) => None,
    });
    let captured = ui
        .entries
        .get_mut(active)
        .is_some_and(|item| capture_draft(item, s));
    let auth_changed = before.as_ref().is_some_and(|(_, id, prev)| {
        ui.entries
            .get(active)
            .is_some_and(|item| item.clear_authority.get(id) != prev.as_ref())
    });
    if captured || auth_changed {
        if let Some((scope, id, _)) = before {
            sync_pending_closed_projections(&mut ui, &scope, &id);
        }
        ui.changed();
    }
    ui.stage_with_stashed(s.temporary.stashed_for_snapshot());
    s.workspace = Some(ui);
    crate::workspace::hooks::abort_blank_cleanup_if_protected(s);
}

/// Hydrates the active project's `__no_session_draft__` into the composer when viewing a project
/// without a selected session.
pub(crate) fn sync_no_session_draft(s: &mut State) -> bool {
    if !s.no_session_composer_active()
        || s.composer.no_session_bound
        || s.pending_auto_session.is_some()
    {
        return false;
    }
    let Some(mut ui) = s.workspace.take() else {
        s.composer.no_session_bound = true;
        return false;
    };
    let active = ui.active;
    let is_no_session_tab = ui.entries.get(active).is_some_and(
        |item| matches!(&item.saved, Tab::Workspace(w) if w.active_session_id.is_none()),
    );
    if !is_no_session_tab {
        s.workspace = Some(ui);
        return false;
    }
    let mut loaded = false;
    if s.draft.text.is_empty() && s.composer.draft.attachments.is_empty() {
        let _ = deliver_draft(&mut ui, NO_SESSION_DRAFT_ID);
        let item = &ui.entries[active];
        if let Tab::Workspace(saved) = &item.saved {
            let live = item.live_drafts.get(NO_SESSION_DRAFT_ID);
            if let Some((draft, missing)) = live.and_then(|d| d.parts.as_ref()) {
                s.composer.draft = draft.clone();
                s.composer.attachments_missing = *missing;
                loaded |= !s.composer.draft.attachments.is_empty() || *missing;
            } else if let Some(parts) = saved.attachment_parts.get(NO_SESSION_DRAFT_ID) {
                (s.composer.draft, s.composer.attachments_missing) = parts.restore();
                loaded |=
                    !s.composer.draft.attachments.is_empty() || s.composer.attachments_missing;
            } else if saved.attachment_drafts.contains(NO_SESSION_DRAFT_ID) {
                s.composer.attachments_missing = true;
                loaded = true;
            }
            let text = live
                .and_then(|d| d.text.as_ref())
                .or_else(|| saved.drafts.get(NO_SESSION_DRAFT_ID))
                .cloned()
                .unwrap_or_default();
            if !text.is_empty() {
                s.draft = rune::edit::TextEdit::new(text);
                crate::composer::literal::restore(&mut s.draft, &s.composer.draft.literal_spans);
                loaded = true;
            }
        }
    }
    s.composer.no_session_bound = true;
    s.workspace = Some(ui);
    loaded
}

impl Ui {
    pub(in crate::workspace::state) fn entry_unconfirmed_drafts_full(
        &self,
        index: usize,
        s: &State,
    ) -> bool {
        let Some(item) = self.entries.get(index) else {
            return false;
        };
        let has_active_unconfirmed = if index == self.active {
            s.composer.unconfirmed_id().is_some() || s.composer.blocks_navigation()
        } else {
            item.cache.as_ref().is_some_and(|cache| {
                cache.unconfirmed_id().is_some() || cache.composer_blocks_navigation()
            })
        };
        if !has_active_unconfirmed {
            return false;
        }
        let Tab::Workspace(saved) = &item.saved else {
            return false;
        };
        let key = saved
            .active_session_id
            .as_deref()
            .unwrap_or(NO_SESSION_DRAFT_ID);
        let closed_full = self.closed_unconfirmed_count()
            >= crate::workspace::state::MAX_UNCONFIRMED_LOCKS
            && !self.has_closed_unconfirmed_for(saved, key);
        closed_full
            || item
                .live_drafts
                .iter()
                .filter(|(existing, draft)| existing.as_str() != key && draft.unconfirmed.is_some())
                .count()
                >= crate::workspace::MAX_DRAFTS
    }

    pub(crate) fn unconfirmed_drafts_full(&self, s: &State) -> bool {
        self.entry_unconfirmed_drafts_full(self.active, s)
    }

    pub(crate) fn can_change_session(&self, s: &State) -> bool {
        self.ready && !self.unconfirmed_drafts_full(s)
    }

    pub(in crate::workspace::state) fn entry_can_change_session(
        &self,
        index: usize,
        s: &State,
    ) -> bool {
        self.ready && !self.entry_unconfirmed_drafts_full(index, s)
    }
}

#[cfg(test)]
pub fn unconfirmed_drafts_full(s: &State) -> bool {
    s.workspace
        .as_ref()
        .is_some_and(|ui| ui.unconfirmed_drafts_full(s))
}

pub(in crate::workspace::state) fn capture_draft(
    item: &mut crate::workspace::state::Entry,
    s: &State,
) -> bool {
    let (edit, draft, missing) = crate::composer::recall::fresh(s);
    let shell_in_flight = s
        .composer
        .outgoing_attempt()
        .is_some_and(|(_, role)| role == "shell");
    let pending_draft =
        (edit.text.is_empty() && (draft.attachments.is_empty() || shell_in_flight) && !missing)
            .then(|| s.composer.pending_input_draft())
            .flatten();
    let (edit, draft, missing) =
        pending_draft.map_or((edit, draft, missing), |(edit, draft)| (edit, draft, false));
    let text = &edit.text;
    let mut changed = false;
    let no_session_capture = s.no_session_composer_active() && s.composer.no_session_bound;
    if let Tab::Workspace(saved) = &mut item.saved
        && let Some(key) = match saved.active_session_id.as_deref() {
            Some(key) if item.binding.as_ref().is_some_and(|b| b.session == key) => {
                Some(key.to_owned())
            }
            None if no_session_capture => Some(NO_SESSION_DRAFT_ID.to_owned()),
            _ => None,
        }
    {
        let key = key.as_str();
        if key != NO_SESSION_DRAFT_ID {
            if let Some((id, accepted)) = s.composer.settled_command() {
                changed |= settle_saved_command(saved, id, accepted);
            }
            if let Some((id, fingerprint, shell)) = s.composer.pending_command_receipt()
                && !saved.view.pending_commands.contains_key(id)
            {
                saved.view.pending_commands.insert(
                    id.to_owned(),
                    crate::workspace::SavedCommand {
                        session: key.to_owned(),
                        fingerprint,
                        draft_fingerprint: None,
                        shell,
                    },
                );
                changed = true;
            }
        }
        let too_long = oversized(text);
        let has_device_parts = draft.inline_usage().0 != 0;
        if !text.is_empty()
            && (s.composer.shell_mode && saved.view.shell_drafts.contains(key)
                || s.composer.holds_shell_draft(edit, draft, missing)
                || pending_draft.is_some()
                    && s.composer
                        .outgoing_attempt()
                        .is_some_and(|(_, role)| role == "shell"))
            && (saved.view.shell_drafts.contains(key)
                || saved.view.shell_drafts.len() < crate::workspace::MAX_DRAFTS)
        {
            changed |= saved.view.shell_drafts.insert(key.to_owned());
        } else {
            changed |= saved.view.shell_drafts.remove(key);
        }
        let unconfirmed = s.composer.clone_unconfirmed();
        let update_prompt = |saved: &mut crate::workspace::state::Workspace| {
            if key == NO_SESSION_DRAFT_ID {
                return false;
            }
            let next = s
                .composer
                .unconfirmed_state()
                .filter(|send| saved.view.pending_prompts.contains_key(key) || !send.is_edited())
                .map(|send| crate::workspace::SavedPrompt {
                    id: send.id().to_owned(),
                    draft_fingerprint: (!too_long && send.matches_live(edit, draft, missing))
                        .then(|| saved_draft_fingerprint(saved, key)),
                })
                .or_else(|| {
                    s.composer
                        .pending_prompt_id()
                        .map(|id| crate::workspace::SavedPrompt {
                            id: id.to_owned(),
                            draft_fingerprint: (pending_draft.is_some() && !too_long)
                                .then(|| saved_draft_fingerprint(saved, key)),
                        })
                });
            if saved.view.pending_prompts.get(key) == next.as_ref() {
                return false;
            }
            if let Some(prompt) = next {
                saved.view.pending_prompts.insert(key.into(), prompt);
            } else {
                saved.view.pending_prompts.remove(key);
            }
            true
        };
        if too_long || has_device_parts || unconfirmed.is_some() {
            let live = item.live_drafts.entry(key.into()).or_default();
            live.text = too_long.then(|| text.clone());
            live.parts = (too_long || has_device_parts).then(|| {
                let mut draft = draft.clone();
                draft.literal_spans = crate::composer::literal::ranges(edit).collect();
                (draft, missing)
            });
            live.unconfirmed = unconfirmed;
            live.restored_command = if too_long {
                if pending_draft.is_some()
                    && let Some((id, "shell")) = s.composer.outgoing_attempt()
                {
                    Some((
                        crate::composer::UnconfirmedPrompt::with_restored_draft(
                            id.to_owned(),
                            edit.clone(),
                            draft.clone(),
                        ),
                        true,
                    ))
                } else {
                    s.composer.restored_command_state()
                }
            } else {
                None
            };
        } else {
            item.live_drafts.remove(key);
        }
        let parts = if too_long {
            let previous = saved.attachment_parts.get(key);
            if cfg!(target_arch = "wasm32") {
                previous.cloned().or_else(|| {
                    saved
                        .attachment_drafts
                        .contains(key)
                        .then(SavedParts::missing)
                })
            } else {
                SavedParts::capture_oversized_devices(
                    draft,
                    missing || previous.is_none() && saved.attachment_drafts.contains(key),
                    previous,
                )
            }
        } else {
            SavedParts::capture_with_previous(draft, missing, edit, saved.attachment_parts.get(key))
        };
        let had_parts = parts.is_some();
        let mut parts_changed = false;
        parts_changed |= if had_parts {
            saved.attachment_drafts.insert(key.into())
        } else {
            saved.attachment_drafts.remove(key)
        };
        match parts {
            Some(parts) if saved.attachment_parts.get(key) != Some(&parts) => {
                saved.attachment_parts.insert(key.into(), parts);
                parts_changed = true;
            }
            None => parts_changed |= saved.attachment_parts.remove(key).is_some(),
            _ => {}
        }
        changed |= parts_changed;
        if too_long {
            item.restored_drafts.remove(key);
            item.superseded_on_delete.remove(key);
            item.cleared.remove(key);
            item.clear_authority.remove(key);
            return update_prompt(saved) || changed;
        }
        let restored_before = item.restored_drafts.get(key).cloned();
        let text_changed = if text.is_empty() {
            saved.drafts.remove(key).is_some()
        } else if saved.drafts.get(key).is_none_or(|value| value != text) {
            saved.drafts.insert(key.into(), text.clone());
            true
        } else {
            false
        };
        changed |= text_changed;
        if saved
            .view
            .pending_commands
            .values()
            .any(|receipt| receipt.session == key)
        {
            let fingerprint = saved_draft_fingerprint(saved, key);
            for (id, receipt) in &mut saved.view.pending_commands {
                if receipt.session == key {
                    let next = (s
                        .composer
                        .restored_command_matches(id, edit, draft, missing)
                        || pending_draft.is_some()
                            && s.composer
                                .outgoing_attempt()
                                .is_some_and(|(attempt, _)| attempt == id))
                    .then(|| fingerprint.clone());
                    if receipt.draft_fingerprint != next {
                        receipt.draft_fingerprint = next;
                        changed = true;
                    }
                }
            }
        }
        changed |= update_prompt(saved);
        let still_restored = (!has_device_parts || cfg!(not(target_arch = "wasm32")))
            && restored_before
                .as_ref()
                .is_some_and(|orig| DraftCopy::from_workspace(saved, key).as_ref() == Some(orig));
        if !still_restored && (parts_changed || text_changed || has_device_parts) {
            item.restored_drafts.remove(key);
            item.superseded_on_delete.remove(key);
        }
        let now_empty = text.is_empty() && !had_parts && !has_device_parts;
        if now_empty {
            if text_changed || parts_changed {
                item.cleared.insert(key.into());
                let auth = match item.derived_from.remove(key) {
                    Some(origin) => ClearAuthority::Copy(origin),
                    None => ClearAuthority::LocalOnly,
                };
                item.clear_authority.insert(key.into(), auth);
            }
        } else if !still_restored && (text_changed || parts_changed || has_device_parts) {
            item.cleared.remove(key);
            item.clear_authority.remove(key);
        }
    }
    changed
}
pub fn draft_changed(s: &mut State, _: &mut Tx) {
    if s.no_session_composer_active() {
        s.composer.no_session_bound = true;
    }
    s.composer.mark_edited();
    capture(s);
}

pub fn settle_unconfirmed_pending(s: &mut State) {
    crate::composer::settle_pending(s, crate::transport::PromptOutcome::Unconfirmed);
}

pub(in crate::workspace::state) struct OutgoingPrompt {
    scope: crate::workspace::state::ProjectScope,
    session: String,
    id: String,
    role: &'static str,
    incoming: codenomad_client::Receiver<crate::transport::Event>,
    reader: Option<crate::chat::reader::Reader>,
    outcome: Option<crate::transport::PromptOutcome>,
    awaiting_shell_post: bool,
    awaiting_user_post: bool,
    retain_after_post: bool,
}

impl Ui {
    pub(crate) fn prompt_post_pending(&self, id: &str) -> bool {
        self.outgoing_prompts
            .iter()
            .any(|prompt| prompt.id == id && prompt.awaiting_user_post)
            || self.entries.iter().any(|entry| {
                entry
                    .cache
                    .as_ref()
                    .is_some_and(|cache| cache.may_post_prompt(id))
            })
    }
}

#[cfg(test)]
pub fn prompt_post_pending(s: &State, id: &str) -> bool {
    s.composer.pending()
        || s.workspace
            .as_ref()
            .is_some_and(|ui| ui.prompt_post_pending(id))
}

pub(in crate::workspace::state) fn settle_outgoing_prompt(s: &mut State) {
    crate::composer::cancel_queued_input(s);
    if let Some(id) = s.composer.received_shell_id().map(str::to_owned) {
        s.command_receipts
            .retain_closed_shell(&id, s.incoming.take());
        s.composer.retire_received_shell();
        return;
    }
    let outgoing = s.composer.outgoing_attempt();
    let awaiting_shell_post = outgoing.is_some_and(|(_, role)| role == "shell");
    let awaiting_user_post = outgoing.is_some_and(|(_, role)| role == "user");
    let mut departed_shell = None;
    let attempt = s
        .composer
        .outgoing_attempt()
        .or_else(|| {
            s.composer
                .restored_shell_receipt_id()
                .map(|id| (id, "shell"))
        })
        .or_else(|| s.composer.unconfirmed_id().map(|id| (id, "user")));
    if let Some((id, role)) = attempt
        && let Some(ui) = s.workspace.as_mut()
        && let Tab::Workspace(saved) = &ui.entries[ui.active].saved
        && let Some(session) = saved.active_session_id.clone()
        && ui.entries[ui.active]
            .binding
            .as_ref()
            .is_some_and(|binding| binding.session == session)
        && (awaiting_user_post
            || ui.outgoing_prompts.len() < crate::workspace::state::MAX_UNCONFIRMED_LOCKS)
        && let Some(incoming) = s.incoming.take()
    {
        departed_shell = awaiting_shell_post.then(|| id.to_owned());
        let mut reader = s.reader.take();
        if let Some(reader) = &mut reader {
            reader.retire_for_prompt_receipt();
        }
        ui.outgoing_prompts.push(OutgoingPrompt {
            scope: crate::workspace::state::ProjectScope::from_workspace(saved),
            session,
            id: id.to_owned(),
            role,
            incoming,
            reader,
            outcome: None,
            awaiting_shell_post,
            awaiting_user_post,
            retain_after_post: ui.outgoing_prompts.len()
                < crate::workspace::state::MAX_UNCONFIRMED_LOCKS,
        });
    }
    crate::composer::settle_pending(s, crate::transport::PromptOutcome::Unconfirmed);
    if let Some(id) = departed_shell {
        s.command_receipts.awaiting_departed_post(&id);
    }
}

pub(in crate::workspace::state) fn poll_outgoing_prompts(s: &mut State, ui: &mut Ui) -> bool {
    use crate::transport::{Event, PromptOutcome};

    let mut pending = std::mem::take(&mut ui.outgoing_prompts);
    let mut changed = false;
    pending.retain_mut(|prompt| {
        let mut confirmed = prompt
            .reader
            .as_mut()
            .is_some_and(|reader| reader.take_departed_prompt_evidence(&prompt.id, prompt.role));
        let mut rejected = false;
        while let Ok(event) = prompt.incoming.try_recv() {
            confirmed |= crate::chat::events::confirms_prompt(&event, &prompt.id, prompt.role);
            match event {
                Event::PromptAcknowledged { attempted, outcome } if attempted == prompt.id => {
                    if prompt.awaiting_shell_post {
                        confirmed |= s.command_receipts.departed_post_settled(&prompt.id);
                    }
                    prompt.awaiting_shell_post = false;
                    changed |= std::mem::take(&mut prompt.awaiting_user_post);
                    confirmed |= matches!(outcome, PromptOutcome::Confirmed(_));
                    rejected |= matches!(outcome, PromptOutcome::Rejected);
                }
                _ => {}
            }
        }
        confirmed |= prompt
            .reader
            .as_mut()
            .is_some_and(|reader| reader.take_departed_prompt_evidence(&prompt.id, prompt.role));
        if prompt.awaiting_shell_post && prompt.incoming.is_closed() {
            prompt.awaiting_shell_post = false;
            confirmed |= s.command_receipts.departed_post_settled(&prompt.id);
        }
        if confirmed {
            prompt.outcome = Some(PromptOutcome::Confirmed(prompt.id.clone()));
        } else if rejected && prompt.outcome.is_none() {
            prompt.outcome = Some(PromptOutcome::Rejected);
        }
        if let Some(outcome) = prompt.outcome.take() {
            crate::composer::recall::settle_recall(s, &prompt.id);
            if prompt.role == "user" {
                let saved = ui
                    .entries
                    .iter()
                    .filter_map(|entry| match &entry.saved {
                        Tab::Workspace(saved) => Some(saved),
                        Tab::Blank | Tab::SideCar(_) => None,
                    })
                    .chain(ui.closed.iter())
                    .find(|saved| prompt.scope.matches(saved))
                    .cloned();
                if let Some(saved) = saved {
                    if matches!(outcome, PromptOutcome::Confirmed(_)) {
                        confirm_unconfirmed_for(s, ui, &saved, &prompt.session, &prompt.id);
                    } else {
                        reject_unconfirmed_for(s, ui, &saved, &prompt.session, &prompt.id);
                    }
                } else if s.temporary.stashed_for_snapshot().is_some_and(|stashed| {
                    matches!(&stashed.entry.saved, Tab::Workspace(saved) if prompt.scope.matches(saved))
                }) {
                    prompt.outcome = Some(outcome);
                    return true;
                }
            } else {
                finish_saved_command_for(
                    s.temporary.stashed_for_snapshot_mut(), ui, &prompt.id,
                    matches!(outcome, PromptOutcome::Confirmed(_)),
                );
                if prompt.awaiting_shell_post && confirmed {
                    s.command_receipts.retain_closed_shell(&prompt.id, Some(prompt.incoming.clone()));
                } else {
                    crate::composer::acknowledge(s, &prompt.id, outcome);
                }
            }
            changed = true;
            return false;
        }
        (prompt.retain_after_post || prompt.awaiting_user_post)
            && (!prompt.incoming.is_closed() || !prompt.incoming.is_empty())
    });
    ui.outgoing_prompts = pending;
    changed
}

pub fn release_prompt(s: &mut State, id: &str) {
    let Some(mut ui) = s.workspace.take() else {
        return;
    };
    if let Tab::Workspace(saved) = &ui.entries[ui.active].saved
        && let Some(session) = saved.active_session_id.clone()
    {
        let saved = saved.clone();
        finish_unconfirmed_for(s, &mut ui, &saved, &session, id, false);
    }
    s.workspace = Some(ui);
}

pub(super) fn reject_unconfirmed_for(
    s: &mut State,
    ui: &mut Ui,
    saved: &crate::workspace::state::Workspace,
    session: &str,
    id: &str,
) {
    finish_unconfirmed_for(s, ui, saved, session, id, true);
}

fn finish_unconfirmed_for(
    s: &mut State,
    ui: &mut Ui,
    saved: &crate::workspace::state::Workspace,
    session: &str,
    id: &str,
    failed: bool,
) {
    ui.forget_closed_unconfirmed(saved, session, id);
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        let Tab::Workspace(current) = &mut entry.saved else {
            continue;
        };
        if !same_backend(current, saved) {
            continue;
        }
        if current
            .view
            .pending_prompts
            .get(session)
            .is_some_and(|prompt| prompt.id == id)
        {
            current.view.pending_prompts.remove(session);
        }
        if let Some(live) = entry.live_drafts.get_mut(session)
            && live.unconfirmed_id() == Some(id)
        {
            live.unconfirmed = None;
        }
        if current.active_session_id.as_deref() == Some(session) {
            if index == ui.active {
                s.composer.finish_unconfirmed(id, failed);
            } else if let Some(cache) = &mut entry.cache {
                cache.finish_unconfirmed(id, failed);
            }
        }
    }
    for workspace in &mut ui.closed {
        if same_backend(workspace, saved)
            && workspace
                .view
                .pending_prompts
                .get(session)
                .is_some_and(|prompt| prompt.id == id)
        {
            workspace.view.pending_prompts.remove(session);
        }
    }
    let scope = crate::workspace::state::ProjectScope::from_workspace(saved);
    sync_pending_closed_projections(ui, &scope, session);
    ui.changed();
}
