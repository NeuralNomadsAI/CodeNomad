use super::capture::{capture, settle_outgoing_prompt};
use super::closed::{
    collect_closed_bundles_for_recovery, collect_open_clear_authorities,
    peek_closed_state_for_scope,
};
use super::deletion::{adopt_recovered_draft, drain_window_deleted_sessions};
use super::probes::note_session_present_in_scope;
use super::recovery::recover_missing_session_draft;
use super::{ClearAuthority, DraftCopy, saved_draft_fingerprint};
use crate::workspace::state::{Backend, State, Tab, Ui, same_project};

#[cfg(any(test, target_arch = "wasm32", feature = "test-support"))]
pub fn bound(s: &mut State, backend: &Backend) -> String {
    bound_with_adopt_and_checkout(s, backend, false, false)
}

#[cfg(test)]
pub fn bound_with_adopt(s: &mut State, backend: &Backend, adopt_recovered: bool) -> String {
    bound_with_adopt_and_checkout(s, backend, adopt_recovered, false)
}

pub fn bound_with_adopt_and_checkout(
    s: &mut State,
    backend: &Backend,
    adopt_recovered: bool,
    reuse_checkout: bool,
) -> String {
    crate::workspace::hooks::abort_blank_cleanup_for_session(s, &backend.session);
    crate::composer::recall::restore(s);
    let picker = reuse_checkout.then(|| std::mem::take(&mut s.composer.picker));
    let previous = crate::workspace::state::active_session(s).map(str::to_owned);
    // A snapshot can select a session before its composer has been bound.
    let same_session = !s.screen.is_launcher()
        && previous.as_deref() == Some(backend.session.as_str())
        && s.workspace
            .as_ref()
            .and_then(|ui| ui.entries[ui.active].binding.as_ref())
            .is_some_and(|binding| binding.session == backend.session);
    let reloading_inflight = same_session && s.composer.pending();
    let stream_deleted = if previous.is_some() && (!same_session || reloading_inflight) {
        crate::chat::events::drain_outgoing_incoming_deleted(s)
    } else {
        false
    };
    if !same_session || reloading_inflight {
        settle_outgoing_prompt(s);
    }
    if !same_session {
        s.composer.clear_undo_prefill_marker();
    }
    capture(s);
    let outgoing_deleted = if !same_session {
        drain_window_deleted_sessions(s);
        if let Some(prev) = previous.as_deref() {
            let had_pending = s.workspace.as_mut().is_some_and(|ui| {
                let entry = &mut ui.entries[ui.active];
                let pending = entry.pending_deleted.remove(prev) || stream_deleted;
                if pending && let Tab::Workspace(saved) = &mut entry.saved {
                    saved.active_session_id = None;
                }
                pending
            });
            had_pending.then(|| prev.to_owned())
        } else {
            None
        }
    } else {
        None
    };
    if let Some(prev) = outgoing_deleted {
        recover_missing_session_draft(s, &prev);
    }
    if adopt_recovered {
        adopt_recovered_draft(s, &backend.session);
    }
    if !same_session {
        let voice_mode = s.composer.voice.mode;
        s.composer.voice.cancel_dictation();
        s.composer.live_voice.dismiss();
        s.composer.device.cancel();
        // The conversation on screen bound again after a reattachment keeps its open menu.
        let menu = (!s.surface_moved()).then(|| {
            let composer = &mut s.composer;
            let search = std::mem::take(&mut composer.agent_search);
            (composer.agent_picker, search, composer.thinking_picker)
        });
        s.composer = Default::default();
        s.composer.voice.mode = voice_mode;
        if let Some((agent, search, thinking)) = menu {
            s.composer.agent_picker = agent;
            s.composer.agent_search = search;
            s.composer.thinking_picker = thinking;
        }
    } else {
        s.composer.draft.literal_spans = crate::composer::literal::ranges(&s.draft).collect();
    }
    if let Some(picker) = picker {
        s.composer.picker.reuse_checkout(picker, backend);
    }
    let Some(ui) = &mut s.workspace else {
        return String::new();
    };
    let delivered = deliver_draft(ui, &backend.session);
    if let Some(Tab::Workspace(saved)) = ui.entries.get(ui.active).map(|e| &e.saved) {
        let scope = crate::workspace::state::ProjectScope::from_workspace(saved);
        let session = backend.session.clone();
        note_session_present_in_scope(ui, &scope, &session);
    }
    let closed_unconfirmed = match &ui.entries[ui.active].saved {
        Tab::Workspace(saved) => ui
            .closed_unconfirmed_entry(saved, &backend.session)
            .cloned(),
        Tab::Blank | Tab::SideCar(_) => None,
    };
    let item = &mut ui.entries[ui.active];
    item.binding = Some(backend.clone());
    let Tab::Workspace(saved) = &mut item.saved else {
        return String::new();
    };
    if !same_session
        && item.superseded_on_delete.remove(&backend.session)
        && item.restored_drafts.remove(&backend.session).is_some()
    {
        saved.drafts.remove(&backend.session);
        saved.attachment_drafts.remove(&backend.session);
        saved.attachment_parts.remove(&backend.session);
        item.live_drafts.remove(&backend.session);
        item.derived_from.remove(&backend.session);
    }
    if previous
        .as_deref()
        .or(saved.active_session_id.as_deref())
        .is_some_and(|expected| expected != backend.session)
    {
        item.restore_preview = false;
        item.restore_open_file = None;
    }
    saved.active_session_id = Some(backend.session.clone());
    saved.view.restore_parent_session = None;
    if reloading_inflight {
        ui.changed();
        return s.draft.text.clone();
    }
    let live = item.live_drafts.get(&backend.session);
    if !same_session {
        if let Some(unconfirmed) = live.and_then(|draft| draft.unconfirmed.as_ref()) {
            s.composer.restore_unconfirmed(unconfirmed.clone());
        } else if !saved.view.pending_prompts.contains_key(&backend.session)
            && let Some(unconfirmed) = closed_unconfirmed
        {
            // Preserve the erasable unconfirmed payload ONLY when this tab actually received the
            // closed tab that owned that attempt; otherwise restore an anti-replay lock only so
            // late confirmation cannot erase an independent draft with identical text.
            let owns_draft = matches!(
                &delivered,
                DeliveredClosed::OwnedAttempt(attempt) if attempt == unconfirmed.id()
            );
            let restored = if owns_draft {
                unconfirmed
            } else {
                crate::composer::UnconfirmedPrompt::locked(unconfirmed.id().to_owned())
            };
            s.composer.restore_unconfirmed(restored);
        }
    }
    if !same_session && let Some((draft, missing)) = live.and_then(|draft| draft.parts.as_ref()) {
        s.composer.draft = draft.clone();
        s.composer.attachments_missing = *missing;
    } else if !same_session && let Some(parts) = saved.attachment_parts.get(&backend.session) {
        (s.composer.draft, s.composer.attachments_missing) = parts.restore();
    } else if !same_session {
        s.composer.attachments_missing = saved.attachment_drafts.contains(&backend.session);
    }
    let draft = live
        .and_then(|draft| draft.text.as_ref())
        .or_else(|| saved.drafts.get(&backend.session))
        .cloned()
        .unwrap_or_default();
    if !same_session
        && s.composer.unconfirmed_id().is_none()
        && let Some(prompt) = saved.view.pending_prompts.get(&backend.session)
    {
        let restored = if prompt
            .draft_fingerprint
            .as_ref()
            .is_some_and(|digest| *digest == saved_draft_fingerprint(saved, &backend.session))
        {
            crate::composer::UnconfirmedPrompt::with_restored_draft(
                prompt.id.clone(),
                rune::edit::TextEdit::new(&draft),
                s.composer.draft.clone(),
            )
        } else {
            crate::composer::UnconfirmedPrompt::locked(prompt.id.clone())
        };
        s.composer.restore_unconfirmed(restored);
    }
    if let Some(restore) = live.and_then(|live| live.restored_command.as_ref()) {
        s.composer.restore_command_state(restore.clone());
    } else if live.is_none_or(|live| live.text.is_none())
        && let Some((id, receipt)) = saved.view.pending_commands.iter().find(|(_, receipt)| {
            receipt.session == backend.session
                && receipt.draft_fingerprint.as_ref().is_some_and(|digest| {
                    *digest == saved_draft_fingerprint(saved, &backend.session)
                })
        })
    {
        s.composer.restore_owned_command_draft(
            id.clone(),
            rune::edit::TextEdit::new(&draft),
            receipt.shell,
        );
    }
    if !same_session && saved.view.shell_drafts.contains(&backend.session) {
        s.composer.shell_mode = true;
    }
    ui.changed();
    draft
}
pub(super) enum DeliveredClosed {
    None,
    OwnedAttempt(String),
    Independent,
}

pub(super) fn deliver_draft(ui: &mut Ui, id: &str) -> DeliveredClosed {
    let item = &ui.entries[ui.active];
    let Tab::Workspace(scope) = &item.saved else {
        return DeliveredClosed::None;
    };
    if !item.pending_drafts.contains(id) {
        return DeliveredClosed::None;
    }
    let scope = scope.clone();
    let project_scope = crate::workspace::state::ProjectScope::from_workspace(&scope);
    let clear_authorities = collect_open_clear_authorities(ui, &project_scope, id);
    let closed = peek_closed_state_for_scope(ui, &project_scope, id, &clear_authorities);
    let mut delivered_copy = None;
    let mut delivered_origin = None;
    let mut delivered_closed_idx = None;
    let mut retired_siblings = Vec::new();
    for (index, item) in ui.entries.iter_mut().enumerate() {
        if !matches!(&item.saved, Tab::Workspace(w) if same_project(&scope, w))
            || !item.pending_drafts.remove(id)
        {
            continue;
        }
        if index != ui.active {
            retired_siblings.push(index);
        }
        let Tab::Workspace(saved) = &mut item.saved else {
            continue;
        };
        saved.drafts.remove(id);
        saved.attachment_drafts.remove(id);
        saved.attachment_parts.remove(id);
        item.live_drafts.remove(id);
        item.cleared.remove(id);
        item.clear_authority.remove(id);
        item.restored_drafts.remove(id);
        item.derived_from.remove(id);
        item.superseded_on_delete.remove(id);
        if index == ui.active {
            if let Some(bundle) = closed.bundle.as_ref() {
                if let Some(text) = bundle.text.as_ref()
                    && !text.is_empty()
                {
                    saved.drafts.insert(id.into(), text.clone());
                }
                if bundle.attachment_draft || bundle.attachment_parts.is_some() {
                    saved.attachment_drafts.insert(id.into());
                }
                if let Some(parts) = bundle.attachment_parts.as_ref() {
                    saved.attachment_parts.insert(id.into(), parts.clone());
                }
                delivered_copy = DraftCopy::from_workspace(saved, id);
                delivered_origin = bundle.derived_from.clone();
                delivered_closed_idx = Some(bundle.closed_idx);
                if let Some(origin) = bundle.derived_from.as_ref() {
                    item.derived_from.insert(id.into(), origin.clone());
                }
                if bundle.from_restored
                    && let Some(copy) = delivered_copy.as_ref()
                {
                    item.restored_drafts.insert(id.into(), copy.clone());
                    item.derived_from
                        .entry(id.into())
                        .or_insert_with(|| copy.clone());
                }
            } else if closed.explicitly_cleared {
                item.cleared.insert(id.into());
                item.clear_authority
                    .insert(id.into(), ClearAuthority::Persisted);
            }
        }
    }
    let delivered_outcome = match delivered_closed_idx {
        None => DeliveredClosed::None,
        Some(idx) => match ui
            .closed_unconfirmed_attempts
            .get(idx)
            .and_then(|attempts| attempts.get(id))
            .cloned()
        {
            Some(attempt_id) => DeliveredClosed::OwnedAttempt(attempt_id),
            None => DeliveredClosed::Independent,
        },
    };
    if let Some(index) = delivered_closed_idx
        && let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
        && !saved.view.pending_prompts.contains_key(id)
        && let Some(prompt) = ui.closed[index].view.pending_prompts.remove(id)
    {
        saved.view.pending_prompts.insert(id.to_owned(), prompt);
    }
    if let Some(index) = delivered_closed_idx
        && let Tab::Workspace(saved) = &mut ui.entries[ui.active].saved
    {
        let archived = &mut ui.closed[index];
        if archived.view.shell_drafts.remove(id)
            && saved.view.shell_drafts.len() < crate::workspace::MAX_DRAFTS
        {
            saved.view.shell_drafts.insert(id.to_owned());
        }
        let fingerprint = saved_draft_fingerprint(archived, id);
        let ids: Vec<_> = archived
            .view
            .pending_commands
            .iter()
            .filter(|(_, receipt)| {
                receipt.session == id && receipt.draft_fingerprint.as_ref() == Some(&fingerprint)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(receipt) = archived.view.pending_commands.remove(&id) {
                saved.view.pending_commands.insert(id, receipt);
            }
        }
    }
    let last_tombstone_idx = ui.closed.iter().enumerate().rev().find_map(|(idx, w)| {
        (same_project(&scope, w)
            && w.drafts.get(id).is_some_and(String::is_empty)
            && !w.attachment_drafts.contains(id)
            && !w.attachment_parts.contains_key(id))
        .then_some(idx)
    });
    for (idx, w) in ui.closed.iter_mut().enumerate() {
        if !same_project(&scope, w) {
            continue;
        }
        let is_restored = ui
            .closed_restored
            .get(idx)
            .is_none_or(|set| set.contains(id));
        let should_remove = if closed.explicitly_cleared {
            true
        } else if delivered_closed_idx == Some(idx)
            || last_tombstone_idx.is_some_and(|tomb| idx <= tomb)
        {
            true
        } else if is_restored {
            let copy = DraftCopy::from_workspace(w, id);
            copy.is_some()
                && (copy == delivered_copy
                    || (delivered_origin.is_some() && copy == delivered_origin)
                    || clear_authorities
                        .iter()
                        .any(|auth| auth.matches_restored(copy.as_ref())))
        } else {
            false
        };
        if should_remove {
            w.drafts.remove(id);
            w.attachment_drafts.remove(id);
            w.attachment_parts.remove(id);
            if let Some(restored) = ui.closed_restored.get_mut(idx) {
                restored.remove(id);
            }
            if let Some(derived) = ui.closed_derived_from.get_mut(idx) {
                derived.remove(id);
            }
            if let Some(attempts) = ui.closed_unconfirmed_attempts.get_mut(idx) {
                attempts.remove(id);
            }
        }
    }
    if !retired_siblings.is_empty()
        && peek_closed_state_for_scope(ui, &project_scope, id, &clear_authorities)
            .bundle
            .is_some()
    {
        for &idx in &retired_siblings {
            ui.entries[idx].pending_drafts.insert(id.into());
        }
        sync_pending_closed_projections(ui, &project_scope, id);
    }
    delivered_outcome
}

/// Projects each remaining admissible closed-tab draft 1-to-1 onto available open tabs that
/// still carry `id` in `pending_drafts`, so a restart before binding persists every distinct
/// closed draft once without duplicating a single closed source across multiple tabs.
pub(in crate::workspace::state) fn sync_pending_closed_projections(
    ui: &mut Ui,
    scope: &crate::workspace::state::ProjectScope,
    id: &str,
) {
    let pending_tabs: Vec<usize> = ui
        .entries
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            (entry.pending_drafts.contains(id)
                && matches!(&entry.saved, Tab::Workspace(w) if scope.matches(w)))
            .then_some(idx)
        })
        .collect();
    if pending_tabs.is_empty() {
        return;
    }
    for &idx in &pending_tabs {
        let entry = &mut ui.entries[idx];
        if let Tab::Workspace(saved) = &mut entry.saved {
            saved.drafts.remove(id);
            saved.attachment_drafts.remove(id);
            saved.attachment_parts.remove(id);
        }
        entry.live_drafts.remove(id);
        entry.cleared.remove(id);
        entry.clear_authority.remove(id);
        entry.restored_drafts.remove(id);
        entry.derived_from.remove(id);
        entry.superseded_on_delete.remove(id);
    }
    let clear_authorities = collect_open_clear_authorities(ui, scope, id);
    let (bundles, explicitly_cleared) =
        collect_closed_bundles_for_recovery(ui, scope, id, &clear_authorities);
    if bundles.is_empty() {
        if explicitly_cleared {
            for &idx in &pending_tabs {
                let entry = &mut ui.entries[idx];
                entry.cleared.insert(id.into());
                entry
                    .clear_authority
                    .insert(id.into(), ClearAuthority::Persisted);
            }
        }
        return;
    }
    for (idx, bundle) in pending_tabs.into_iter().zip(bundles) {
        let holder = &mut ui.entries[idx];
        if let Tab::Workspace(saved) = &mut holder.saved {
            if let Some(text) = bundle.text.as_ref()
                && !text.is_empty()
            {
                saved.drafts.insert(id.into(), text.clone());
            }
            if bundle.attachment_draft || bundle.attachment_parts.is_some() {
                saved.attachment_drafts.insert(id.into());
            }
            if let Some(parts) = bundle.attachment_parts.as_ref() {
                saved.attachment_parts.insert(id.into(), parts.clone());
            }
            if let Some(origin) = bundle.derived_from.as_ref() {
                holder.derived_from.insert(id.into(), origin.clone());
            }
            if bundle.from_restored
                && let Some(copy) = DraftCopy::from_workspace(saved, id)
            {
                holder.restored_drafts.insert(id.into(), copy.clone());
                holder.derived_from.entry(id.into()).or_insert(copy);
            }
        }
    }
}
