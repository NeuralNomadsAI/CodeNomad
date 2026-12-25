use super::{UnconfirmedPrompt, send::optimistic_phase};
use crate::{
    State,
    composer::{command_receipts::CommandKind, recall},
    transport::PromptOutcome,
};

pub(crate) fn confirmed_rows<'a>(
    reader: Option<&crate::chat::reader::Reader>,
    rows: &'a [crate::history::Row],
) -> &'a [crate::history::Row] {
    if reader.is_some_and(crate::chat::reader::Reader::provisional) {
        &[]
    } else {
        rows
    }
}

pub fn acknowledge(s: &mut State, attempted: &str, outcome: PromptOutcome) {
    if !matches!(outcome, PromptOutcome::Unconfirmed) {
        recall::settle_recall(s, attempted);
    }
    // A late exact receipt can settle its own hold even after the composer moved on.
    let command = s.command_receipts.has_attempt(attempted)
        || s.composer.restored_shell_receipt_id() == Some(attempted)
        || s.composer
            .outgoing_attempt()
            .is_some_and(|(id, role)| id == attempted && role != "user");
    let active_target = recall::command_target(s);
    let target_matches = s
        .command_receipts
        .target_matches(attempted, active_target.as_ref());
    let rows = confirmed_rows(s.reader.as_ref(), &s.messages);
    let observed = s
        .command_receipts
        .settle(attempted, &outcome, rows, target_matches)
        || s.composer.received_shell_id() == Some(attempted);
    if command && (observed || !matches!(outcome, PromptOutcome::Unconfirmed)) {
        let accepted = observed || matches!(outcome, PromptOutcome::Confirmed(_));
        s.composer.settled_slash = Some((attempted.to_owned(), accepted));
        let finish = s.workspace_hooks.composer().finish_saved_command;
        finish(s, attempted, accepted);
        recall::prune_stale(s);
        if accepted {
            s.composer
                .clear_confirmed_command_draft(&mut s.draft, attempted);
        } else {
            s.composer.reject_restored_command(&s.draft, attempted);
        }
    }
    if !s
        .composer
        .sending
        .as_ref()
        .is_some_and(|send| send.id == attempted)
    {
        return;
    }
    let Some(send) = s.composer.sending.take() else {
        return;
    };
    if ((observed || send.received && send.command.is_some())
        && !matches!(outcome, PromptOutcome::Confirmed(_)))
        || (send.command.is_none()
            && (send.received
                || s.composer.has_confirmed_prompt(
                    confirmed_rows(s.reader.as_ref(), &s.messages),
                    s.transcript_display.queue.items(),
                    attempted,
                )))
    {
        recall::settle_recall(s, attempted);
        s.composer.clear_optimistic(Some(attempted));
        s.composer.send_error = false;
        s.composer.announce_unconfirmed = false;
        if send.command.is_none() && s.workspace.is_some() {
            let hooks = s.workspace_hooks.composer();
            (hooks.confirm_unconfirmed)(s, attempted);
            (hooks.capture)(s);
        }
        return;
    }
    let may_restore = !send.edited
        && !recall::is_active(s)
        && s.draft.text.is_empty()
        && !s.composer.device.busy();
    if let Some(command) = &send.command
        && may_restore
        && matches!(outcome, PromptOutcome::Unconfirmed)
    {
        s.composer.restored_command = Some((
            UnconfirmedPrompt::from_send(&send),
            matches!(command.kind, CommandKind::Shell { .. }),
        ));
    }
    if let Some(command) = send.command {
        let is_shell = matches!(command.kind, CommandKind::Shell { .. });
        if is_shell && matches!(outcome, PromptOutcome::Unconfirmed) {
            if may_restore {
                recall::replace_edit(s, send.edit);
                s.composer.draft = send.draft;
                if !send.stashed {
                    s.composer.shell_mode = true;
                }
                s.composer.restored = true;
                s.composer.owes_focus = send.refocus;
            }
            s.command_receipts.hold(send.id, command);
            s.composer.announce_unconfirmed = true;
            s.composer.send_error = false;
            return;
        }
        if matches!(
            outcome,
            PromptOutcome::Rejected | PromptOutcome::Unconfirmed
        ) && may_restore
        {
            recall::replace_edit(s, send.edit);
            s.composer.draft = send.draft;
            if is_shell && !send.stashed {
                s.composer.shell_mode = true;
            }
            s.composer.restored = true;
            s.composer.owes_focus = send.refocus;
        }
        if matches!(outcome, PromptOutcome::Unconfirmed) {
            s.command_receipts.hold(send.id, command);
            s.composer.announce_unconfirmed = true;
        }
        let rejected = matches!(outcome, PromptOutcome::Rejected);
        s.composer.send_error = rejected;
        return;
    }
    if matches!(outcome, PromptOutcome::Unconfirmed) {
        s.composer.send_error = false;
        let unconfirmed = if may_restore && s.composer.draft.attachments.is_empty() {
            let unconfirmed = UnconfirmedPrompt::from_send(&send);
            recall::replace_edit(s, send.edit);
            s.composer.draft = send.draft;
            unconfirmed
        } else {
            UnconfirmedPrompt::locked(send.id)
        };
        s.composer.unconfirmed = Some(unconfirmed);
        s.composer.restored = true;
        s.composer.owes_focus = send.refocus;
        s.composer.announce_unconfirmed = true;
        let note = s.workspace_hooks.composer().note_unconfirmed;
        note(s, attempted);
        return;
    }
    let row = s.messages.iter().position(|row| row.id == attempted);
    if row.is_some()
        && let Some(reader) = &mut s.reader
    {
        reader.clear_sync_undo();
    }
    if let PromptOutcome::Confirmed(confirmed) = outcome {
        s.composer.send_error = false;
        if confirmed != attempted {
            crate::chat::reader::settle_bookmark(s, attempted, Some(&confirmed));
        }
        if let Some(index) = row {
            if confirmed != attempted && s.messages.iter().any(|row| row.id == confirmed) {
                s.composer.clear_optimistic(Some(attempted));
                s.messages.remove(index);
                s.transcript_display.note_session_candidates_changed();
            } else {
                let row = std::sync::Arc::make_mut(&mut s.messages[index]);
                for part in &mut row.parts {
                    let id = match part {
                        crate::content::Part::Skill(skill) => &mut skill.id,
                        crate::content::Part::File(file) => &mut file.id,
                        _ => continue,
                    };
                    if let Some(suffix) = id.strip_prefix(attempted) {
                        *id = format!("{confirmed}{suffix}");
                    }
                }
                row.id = confirmed.clone();
                s.transcript_display.note_session_candidates_changed();
                if s.composer.is_optimistic(attempted) {
                    s.composer.replace_optimistic(attempted, confirmed);
                }
            }
        } else {
            s.composer.clear_optimistic(Some(attempted));
        }
        return;
    }
    s.composer.clear_optimistic(Some(attempted));
    crate::chat::reader::settle_bookmark(s, attempted, None);
    if let Some(index) = row {
        s.messages.remove(index);
        s.transcript_display.note_session_candidates_changed();
    }
    s.composer.send_error = true;
    if may_restore && s.composer.draft.attachments.is_empty() {
        recall::replace_edit(s, send.edit);
        s.composer.draft = send.draft;
        s.composer.restored = true;
        s.composer.owes_focus = send.refocus;
    }
    if s.phase.running() && send.optimistic_running == Some(s.composer.running_revision) {
        s.phase = optimistic_phase(&s.phase, false);
    }
}

pub fn settle_pending(s: &mut State, outcome: PromptOutcome) {
    let outcome = if s.composer.queued_input.take().is_some() {
        PromptOutcome::Rejected
    } else {
        outcome
    };
    if let Some(id) = s.composer.sending.as_ref().map(|send| send.id.clone()) {
        acknowledge(s, &id, outcome);
        if s.workspace.is_some() && std::mem::take(&mut s.composer.restored) {
            crate::composer::capture_workspace(s);
        }
    }
}

pub(crate) fn confirm_unconfirmed_id(s: &mut State, attempt_id: &str) -> bool {
    recall::settle_recall(s, attempt_id);
    s.composer.mark_prompt_received(attempt_id);
    let had_local = s.composer.unconfirmed_id() == Some(attempt_id);
    if had_local {
        recall::prune_stale(s);
        s.composer
            .confirm_unconfirmed_matching(&mut s.draft, attempt_id);
    }
    let had_workspace = s.workspace.is_some() && (had_local || crate::composer::has_unconfirmed(s));
    if had_workspace {
        let hooks = s.workspace_hooks.composer();
        (hooks.confirm_unconfirmed)(s, attempt_id);
        (hooks.capture)(s);
    }
    had_local || had_workspace
}

pub(crate) fn confirm_shell(s: &mut State, id: &str) {
    recall::settle_recall(s, id);
    s.command_receipts.confirm_shell(id);
    let local_attempt = s.composer.mark_shell_received(id);
    let restored = s.composer.restored_shell_receipt_id() == Some(id);
    if local_attempt || restored {
        s.composer.settled_slash = Some((id.to_owned(), true));
    }
    let finish = s.workspace_hooks.composer().finish_saved_command;
    finish(s, id, true);
    recall::prune_stale(s);
    if s.composer.clear_confirmed_command_draft(&mut s.draft, id) || local_attempt {
        crate::composer::capture_workspace(s);
    }
}

pub(crate) fn observe_shell(s: &mut State, id: &str) {
    let target = recall::command_target(s);
    if s.composer.outgoing_attempt() == Some((id, "shell"))
        || s.composer.restored_shell_receipt_id() == Some(id)
        || s.command_receipts.target_matches(id, target.as_ref())
    {
        confirm_shell(s, id);
    } else {
        let reconcile_shells = s.workspace_hooks.composer().reconcile_saved_shells;
        reconcile_shells(s, Some(id));
    }
}

pub fn reconcile(s: &mut State) {
    let reconcile_shells = s.workspace_hooks.composer().reconcile_saved_shells;
    reconcile_shells(s, None);
    let rows = confirmed_rows(s.reader.as_ref(), &s.messages);
    let target = recall::command_target(s);
    let ids: std::collections::BTreeSet<_> = s
        .command_receipts
        .confirmed_shells(target.as_ref(), rows)
        .into_iter()
        .chain(
            s.composer
                .outgoing_attempt()
                .filter(|(id, role)| {
                    *role == "shell" && s.composer.received_shell_id() != Some(*id)
                })
                .map(|(id, _)| id)
                .into_iter()
                .chain(s.composer.restored_shell_receipt_id())
                .filter(|id| rows.iter().any(|row| row.role == "shell" && row.id == *id)),
        )
        .map(str::to_owned)
        .collect();
    for id in ids {
        confirm_shell(s, &id);
    }
    let rows = confirmed_rows(s.reader.as_ref(), &s.messages);
    let pending = s
        .composer
        .sending
        .as_ref()
        .filter(|send| send.command.is_none() && !send.received)
        .map(|send| send.id.as_str());
    let attempts = s
        .workspace
        .as_ref()
        .map_or_else(Vec::new, |ui| ui.pending_prompt_ids());
    let confirmed: std::collections::BTreeSet<_> = s
        .composer
        .unconfirmed_id()
        .or(pending)
        .into_iter()
        .chain(attempts.iter().map(String::as_str))
        .filter(|id| {
            s.composer
                .has_confirmed_prompt(rows, s.transcript_display.queue.items(), id)
        })
        .map(str::to_owned)
        .collect();
    for id in confirmed {
        confirm_unconfirmed_id(s, &id);
    }
}

/// A send that failed hands its text back: the field gets the keyboard again, unless it went
/// elsewhere since the send left it on the conversation.
pub(crate) fn return_focus(s: &mut State, tx: &mut rune::Tx) -> bool {
    if !s.composer.owes_focus {
        return false;
    }
    let left = matches!(tx.focused(), None | Some("history")) && s.composer_active();
    if left && s.composer_editing_locked() {
        return false;
    }
    s.composer.owes_focus = false;
    if left {
        s.draft.focused = true;
        tx.focus("composer", false);
    }
    left
}
