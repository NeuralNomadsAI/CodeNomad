use super::UnconfirmedPrompt;
use crate::{
    State,
    composer::{command_receipts::CommandKind, recall},
    transport::PromptOutcome,
    workspace,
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
    if matches!(outcome, PromptOutcome::Unconfirmed)
        && s.composer.outgoing_attempt() == Some((attempted, "user"))
    {
        s.prompt_post_settled
            .insert(attempted.into(), codenomad_client::runtime::Instant::now());
    }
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
        workspace::finish_saved_command(s, attempted, accepted);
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
        if !command && !matches!(outcome, PromptOutcome::Unconfirmed) {
            settle_unconfirmed(s, attempted, outcome);
        }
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
            workspace::confirm_unconfirmed(s, attempted);
            workspace::capture(s);
        }
        return;
    }
    let may_restore = !send.edited
        && s.composer.recall.is_none()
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
        s.composer.announce_unconfirmed = true;
        workspace::note_unconfirmed(s, attempted);
        return;
    }
    let row = s.messages.iter().position(|row| row.id == attempted);
    if row.is_some()
        && let Some(reader) = &mut s.reader
    {
        reader.clear_sync_undo();
    }
    if let PromptOutcome::Confirmed(confirmed) = outcome {
        s.composer.mark_prompt_received(attempted);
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
    }
    s.composer
        .rollback_optimistic_running(&mut s.phase, attempted);
}

fn settle_unconfirmed(s: &mut State, attempted: &str, outcome: PromptOutcome) {
    let local = s.composer.unconfirmed_id() == Some(attempted);
    let saved = workspace::pending_prompt_ids(s)
        .iter()
        .any(|id| id == attempted);
    if !local && !saved {
        return;
    }
    match outcome {
        PromptOutcome::Confirmed(id) if id == attempted => {
            confirm_unconfirmed_id(s, attempted);
        }
        PromptOutcome::Rejected => {
            release_unconfirmed(s, attempted, true);
        }
        _ => {}
    }
}

fn release_unconfirmed(s: &mut State, attempted: &str, failed: bool) {
    if failed {
        forget_prompt_check(s, attempted);
    } else {
        s.composer.idle_prompt_proofs.remove(attempted);
        s.prompt_post_settled.remove(attempted);
    }
    s.composer
        .rollback_optimistic_running(&mut s.phase, attempted);
    s.composer.reject_unconfirmed(attempted, failed);
    workspace::reject_unconfirmed(s, attempted, failed);
    s.composer.remove_unconfirmed_row(
        &mut s.messages,
        &mut s.transcript_display,
        s.reader.as_mut(),
        &mut s.revision,
        attempted,
    );
    workspace::capture(s);
}

pub(in crate::composer) fn releasable_prompt(s: &State) -> Option<String> {
    s.composer
        .unconfirmed_id()
        .map(str::to_owned)
        .or_else(|| workspace::pending_prompt_ids(s).into_iter().next())
        .filter(|id| {
            !workspace::prompt_post_pending(s, id)
                && s.composer.idle_prompt_proofs.get(id).is_some_and(|proof| {
                    proof.is_current()
                        && s.prompt_post_settled
                            .get(id)
                            .is_none_or(|settled| proof.started_at() > *settled)
                })
        })
}

pub(in crate::composer) fn keep_unconfirmed_draft(s: &mut State, id: &str, tx: &mut rune::Tx) {
    if releasable_prompt(s).as_deref() == Some(id) {
        // Consume queued confirmation before allowing an explicit local override.
        crate::chat::events::poll_chat(s, 64);
        if releasable_prompt(s).as_deref() != Some(id)
            || s.incoming.as_ref().is_some_and(|rx| !rx.is_empty())
            || !s.commands.as_ref().is_some_and(|commands| {
                commands
                    .try_send(crate::transport::Command::ForgetPrompt(id.into()))
                    .is_ok()
            })
        {
            return;
        }
        release_unconfirmed(s, id, false);
        tx.focus("composer", false);
    }
}

fn forget_prompt_check(s: &mut State, id: &str) {
    s.prompt_post_settled.remove(id);
    s.composer
        .forget_prompt_probe(s.commands.as_ref(), s.conversation_client_id.is_some(), id);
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
            workspace::capture(s);
        }
    }
}

pub(crate) fn confirm_unconfirmed_id(s: &mut State, attempt_id: &str) -> bool {
    recall::settle_recall(s, attempt_id);
    s.composer.mark_prompt_received(attempt_id);
    let had_local = s.composer.unconfirmed_id() == Some(attempt_id);
    if had_local {
        s.composer
            .confirm_unconfirmed_matching(&mut s.draft, attempt_id);
    }
    let had_workspace = s.workspace.is_some()
        && (had_local
            || workspace::has_unconfirmed(s)
                && workspace::pending_prompt_ids(s)
                    .iter()
                    .any(|id| id == attempt_id));
    if had_workspace {
        workspace::confirm_unconfirmed(s, attempt_id);
        workspace::capture(s);
    }
    if had_local || had_workspace {
        forget_prompt_check(s, attempt_id);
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
    workspace::finish_saved_command(s, id, true);
    if s.composer.clear_confirmed_command_draft(&mut s.draft, id) || local_attempt {
        workspace::capture(s);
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
        workspace::reconcile_saved_shells(s, Some(id));
    }
}

pub fn reconcile(s: &mut State) {
    workspace::reconcile_saved_shells(s, None);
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
    let attempts = workspace::pending_prompt_ids(s);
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
