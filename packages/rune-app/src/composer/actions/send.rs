use super::{PendingSend, reconcile::settle_pending};
use crate::{
    Message, Phase, State,
    composer::{
        auto_session, btw,
        command_receipts::{self, CommandAttempt, CommandKind},
        draft::{Attachment, Draft},
        recall, slash_builtin,
    },
    transport::{Command, PromptOutcome},
};
use codenomad_client::prompt::{Delivery, message_id};
use rune::{Tx, edit::TextEdit};

fn command_held_inner(s: &State, unconfirmed_only: bool) -> bool {
    (!s.composer.shell_mode
        && s.composer.holds_shell_draft(
            &s.draft,
            &s.composer.draft,
            s.composer.attachments_missing,
        ))
        || if unconfirmed_only {
            command_receipts::repeats_unconfirmed(s)
        } else {
            command_receipts::repeats(s)
        }
        || s.command_receipts.full()
            && (s.composer.shell_mode
                || s.composer.picker.selected_command(&s.draft.text).is_some())
}

pub(crate) fn command_held(s: &State) -> bool {
    command_held_inner(s, true)
}

fn input_blocked(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    s.pending_auto_session.is_some()
}

/// From an older page, Enter goes to the latest messages and keeps what was typed: nothing is
/// sent. `/btw` leaves the page as it is.
fn goes_to_latest(s: &State) -> bool {
    s.history_detached
        && if s.composer.shell_mode {
            s.composer.draft.can_send_shell(&s.draft)
        } else {
            btw::parse_btw(&s.draft.text).is_none() && s.composer.draft.can_send(&s.draft)
        }
}

pub fn can_send(s: &State) -> bool {
    if input_blocked(s) {
        return false;
    }
    if s.no_session_composer_active() {
        return auto_session::can_send_no_session(s);
    }
    if goes_to_latest(s) {
        return true;
    }
    if !s.composer.shell_mode {
        if let Some(args) = btw::parse_btw(&s.draft.text) {
            return btw::can_launch(s)
                && (args.trim().is_empty() || !s.composer.aside.pending())
                && !s.composer.picker.blocks_send()
                && !s.composer.device.busy()
                && !s.composer.attachments_missing
                && s.agent.as_ref().is_none_or(|a| !a.blocks_prompt(false));
        }
        if let Some((kind, _)) = slash_builtin::BuiltinKind::parse(&s.draft.text)
            && s.composer.picker.selected_command(&s.draft.text).is_none()
        {
            return slash_builtin::can_run(s, kind)
                && !s.composer.picker.blocks_send()
                && !s.composer.device.busy()
                && !s.composer.attachments_missing
                && s.agent.as_ref().is_none_or(|a| !a.blocks_prompt(false));
        }
    }
    let payload_ready = if s.composer.shell_mode {
        s.composer.draft.can_send_shell(&s.draft)
    } else {
        !s.composer.picker.command_pending(&s.draft.text)
            && (s.composer.picker.attachments_supported()
                || !s.composer.draft.requires_attachment_support())
            && s.composer.draft.can_send(&s.draft)
    };
    payload_ready
        && !s.composer.picker.blocks_send()
        && !s.composer.device.busy()
        && !s.composer.attachments_missing
        && !command_held_inner(s, false)
        && session_accepts_input(s)
}

fn session_accepts_input(s: &State) -> bool {
    let stream_disconnected =
        s.stream_offline && matches!(s.phase, Phase::StreamDisconnected { .. });
    (stream_disconnected || matches!(s.phase, Phase::Ready | Phase::Streaming))
        && !s
            .screen
            .launcher()
            .is_some_and(crate::launcher::Launcher::blocks_prompt)
        && !s.history_detached
        && !s.status_permissions.settling()
        && !crate::git::placement_unconfirmed(s)
        && s.reader
            .as_ref()
            .is_none_or(|reader| !reader.blocks_send_while(s.stream_offline))
        && s.composer.sending.is_none()
        && !s.composer.builtin_slash.pending()
        && !s.transcript_display.messages.pending()
        && s.composer.unconfirmed.is_none()
        && !crate::composer::has_unconfirmed(s)
        && !crate::composer::prompt_receipts_full(s)
        && s.commands.as_ref().is_some_and(|tx| !tx.is_closed())
        && s.agent
            .as_ref()
            .is_none_or(|a| !a.blocks_prompt(stream_disconnected))
}

pub(crate) fn refuse_send(s: &mut State) {
    if s.composer.pending()
        || s.composer.unconfirmed.is_some()
        || crate::composer::has_unconfirmed(s)
        || crate::composer::prompt_receipts_full(s)
        || command_held(s)
    {
        return;
    }
    s.composer.send_error = true;
    eprintln!("Composer submission failed locally");
}

const QUEUED_INPUT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

pub(in crate::composer) fn refuse_send_if_transport_failed(s: &mut State) {
    if matches!(s.phase, Phase::Failed) || s.commands.as_ref().is_some_and(|tx| tx.is_closed()) {
        refuse_send(s);
    }
}

pub(crate) fn send_button(s: &mut State, tx: &mut Tx) {
    if can_send(s) || crate::composer::speech::awaits_words(s) {
        send(s, tx, false);
    } else {
        refuse_send_if_transport_failed(s);
    }
}

fn enqueue_input(s: &mut State, command: Command) -> bool {
    crate::chat::reader::cancel_backfill(s, true);
    let Some(pipe) = &s.commands else {
        return false;
    };
    match pipe.try_send(command) {
        Ok(()) => {
            crate::launcher::touch_active_recent(s);
            true
        }
        Err(error) if error.is_full() => {
            // Only one composer submission can wait; refreshes share the bounded command pipe.
            s.composer.queued_input = Some((
                pipe.clone(),
                error.into_inner(),
                codenomad_client::runtime::Instant::now(),
            ));
            (s.wake)();
            crate::launcher::touch_active_recent(s);
            true
        }
        Err(_) => false,
    }
}

pub(crate) fn poll_queued_input(s: &mut State, tx: &mut Tx) -> bool {
    let Some((pipe, command, queued_at)) = s.composer.queued_input.take() else {
        return false;
    };
    if queued_at.elapsed() >= QUEUED_INPUT_TIMEOUT {
        eprintln!(
            "Composer queued submission timed out after {:?} waiting for command pipe",
            QUEUED_INPUT_TIMEOUT
        );
    } else if s
        .commands
        .as_ref()
        .is_some_and(|active| active.same_channel(&pipe))
    {
        match pipe.try_send(command) {
            Ok(()) => return true,
            Err(error) if error.is_full() => {
                s.composer.queued_input = Some((pipe, error.into_inner(), queued_at));
                tx.wake_after(std::time::Duration::from_millis(16));
                return false;
            }
            Err(_) => {}
        }
    }
    settle_pending(s, PromptOutcome::Rejected);
    true
}

pub(crate) fn cancel_queued_input(s: &mut State) {
    if s.composer.input_waiting() {
        settle_pending(s, PromptOutcome::Rejected);
        s.composer.send_error = false;
        crate::composer::capture_workspace(s);
    }
}

pub(crate) fn interrupt(s: &mut State, _: &mut Tx) {
    if let Some(agent) = &mut s.agent {
        agent.stop();
        cancel_queued_input(s);
    }
}

pub(crate) fn current_session_instructions(
    s: &State,
) -> codenomad_client::session_instructions::SessionInstructions {
    codenomad_client::session_instructions::SessionInstructions {
        voice_mode: crate::chat::speech::is_conversation_mode(s),
        default_worktree_directory: crate::git::default_worktree_directory(s),
    }
}

/// Dispatches a message submitted by the Live Voice Conversation `send_to_agent` tool
/// without clobbering the user's current composer draft.
pub(crate) fn send_voice_prompt(
    s: &mut State,
    raw_text: &str,
) -> Result<&'static str, &'static str> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err("Empty message.");
    }
    if s.screen.is_launcher()
        || s.no_session_composer_active()
        || !matches!(s.phase, Phase::Ready | Phase::Streaming)
        || input_blocked(s)
        || !session_accepts_input(s)
    {
        return Err("This conversation cannot accept a message now.");
    }
    let Ok(id) = message_id() else {
        return Err("Failed to allocate message identifier.");
    };
    let was_running = s.phase.running();
    let delivery = follow_up_delivery(was_running, crate::settings::queues_follow_ups(s), false);
    let prompt = codenomad_client::prompt::Prompt {
        id: Some(id.clone()),
        text: trimmed.to_owned(),
        delivery: was_running.then_some(delivery),
        resume: (delivery == Delivery::Queue).then_some(false),
        instructions: Some(current_session_instructions(s)),
        ..Default::default()
    };
    // Voice tools have no editable draft to restore if local admission is revoked.
    crate::chat::reader::cancel_backfill(s, true);
    if !s
        .commands
        .as_ref()
        .is_some_and(|pipe| pipe.try_send(Command::Prompt(prompt)).is_ok())
    {
        return Err("This conversation cannot accept a message now.");
    }
    s.composer.send_error = false;
    s.composer.sending = Some(PendingSend {
        id,
        edit: TextEdit::default(),
        draft: Draft::default(),
        optimistic_running: None,
        refocus: false,
        command: None,
        edited: true,
        stashed: false,
        recallable: true,
        received: false,
    });
    crate::composer::capture_workspace(s);
    Ok(if was_running && delivery == Delivery::Queue {
        "queued"
    } else {
        "submitted"
    })
}

pub fn send(s: &mut State, tx: &mut Tx, alternate: bool) {
    if crate::composer::speech::send_after_words(s, alternate) {
        return;
    }
    // A phone's keyboard is never opened for the person.
    let refocus = !s.shell.touch() && tx.focus_within("composer");
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    s.composer.model_picker_active = None;
    if let Some(agent) = s.agent.as_mut() {
        agent.close_picker();
    }
    if s.no_session_composer_active() {
        auto_session::start(s, alternate);
        return;
    }
    if goes_to_latest(s) && !input_blocked(s) {
        // Asked once: again would start the read over.
        if s.history_error || !s.reader.as_ref().is_some_and(|r| r.resuming_latest()) {
            crate::latest(s, tx);
        }
        return;
    }
    if !s.composer.shell_mode {
        if let Some(raw_args) = btw::parse_btw(&s.draft.text) {
            if !can_send(s) {
                return;
            }
            let question = if raw_args.is_empty() {
                String::new()
            } else {
                let Some(resolved) = s.composer.draft.resolve_args(&s.draft, raw_args) else {
                    refuse_send(s);
                    return;
                };
                resolved
            };
            if btw::launch(s, &question, tx) {
                s.draft.clear();
                s.draft.focused = false;
                s.composer
                    .draft
                    .attachments
                    .retain(|part| !matches!(part, Attachment::Pasted { .. }));
                s.composer.draft_was_empty.set(true);
                recall::restore(s);
                s.composer.picker.reset();
                renew_editor(s, tx);
                crate::composer::capture_workspace(s);
                s.composer.send_error = false;
                s.composer.builtin_slash.notice = None;
            }
            return;
        }
        if let Some((kind, _)) = slash_builtin::BuiltinKind::parse(&s.draft.text)
            && s.composer.picker.selected_command(&s.draft.text).is_none()
        {
            if !can_send(s) {
                return;
            }
            if slash_builtin::execute(s, kind, tx) {
                let _ = recall::record(s, format!("/{}", kind.name()), true);
                s.draft.clear();
                s.composer.picker.restore_command(&s.draft.text, None);
                s.composer
                    .draft
                    .attachments
                    .retain(|part| !matches!(part, Attachment::Pasted { .. }));
                s.composer.draft_was_empty.set(true);
                recall::restore(s);
                s.composer.picker.reset();
                renew_editor(s, tx);
                crate::composer::capture_workspace(s);
                s.composer.send_error = false;
            }
            return;
        }
    }
    if !can_send(s) {
        let has_payload = if s.composer.shell_mode {
            s.composer.draft.can_send_shell(&s.draft)
        } else {
            s.composer.draft.can_send(&s.draft)
        };
        if has_payload {
            refuse_send_if_transport_failed(s);
        }
        return;
    }
    let Ok(id) = message_id() else {
        refuse_send(s);
        return;
    };
    if s.composer.shell_mode {
        let Some(command_text) = s.composer.draft.resolve_shell(&s.draft) else {
            refuse_send(s);
            return;
        };
        let Some(target) = recall::command_target(s) else {
            refuse_send(s);
            return;
        };
        let attempt = CommandAttempt {
            target,
            kind: CommandKind::Shell {
                command: command_text.clone(),
            },
        };
        let command = Command::Shell {
            attempt: id.clone(),
            command: command_text.clone(),
            instructions: Some(current_session_instructions(s)),
        };
        if !s
            .command_receipts
            .reserve_shell(id.clone(), attempt.clone())
        {
            refuse_send(s);
            return;
        }
        if enqueue_input(s, command) {
            let recallable = recall::record_command_attempt(s, &id, command_text);
            s.composer.sending = Some(PendingSend {
                id,
                edit: s.draft.clone(),
                draft: s.composer.draft.clone(),
                optimistic_running: None,
                command: Some(attempt),
                edited: recall::is_active(s),
                stashed: false,
                recallable,
                received: false,
                refocus,
            });
            s.composer.shell_mode = false;
            s.draft.clear();
            s.composer
                .draft
                .attachments
                .retain(|part| !matches!(part, Attachment::Pasted { .. }));
            s.composer.draft_was_empty.set(true);
            recall::restore(s);
            s.composer.picker.reset();
            show_conversation_after_send(s, tx);
            renew_editor(s, tx);
            crate::composer::capture_workspace(s);
            s.composer.send_error = false;
            s.composer.builtin_slash.notice = None;
        } else {
            s.command_receipts.release_in_flight(&id);
            refuse_send(s);
        }
        return;
    }
    if let Some((name, text)) = s.composer.picker.selected_command(&s.draft.text) {
        let name = name.to_owned();
        let Some(text) = s.composer.draft.resolve_args(&s.draft, text) else {
            refuse_send(s);
            return;
        };
        let Some(target) = recall::command_target(s) else {
            refuse_send(s);
            return;
        };
        let slash = CommandAttempt {
            target,
            kind: CommandKind::Slash {
                name: name.clone(),
                args: text.clone(),
            },
        };
        let command = Command::Slash {
            attempt: id.clone(),
            name: name.clone(),
            text: text.clone(),
            instructions: Some(current_session_instructions(s)),
        };
        if !s.command_receipts.reserve(id.clone()) {
            refuse_send(s);
            return;
        }
        if enqueue_input(s, command) {
            let recallable = recall::record_command_attempt(s, &id, format!("/{name} {text}"));
            s.composer.picker.remember_command(&name);
            s.composer.sending = Some(PendingSend {
                id,
                edit: s.draft.clone(),
                draft: s.composer.draft.clone(),
                optimistic_running: None,
                command: Some(slash),
                edited: recall::is_active(s),
                stashed: false,
                recallable,
                received: false,
                refocus,
            });
            s.draft.clear();
            s.composer
                .draft
                .attachments
                .retain(|part| !matches!(part, Attachment::Pasted { .. }));
            recall::restore(s);
            s.composer.picker.reset();
            show_conversation_after_send(s, tx);
            renew_editor(s, tx);
            crate::composer::capture_workspace(s);
            s.composer.send_error = false;
            s.composer.builtin_slash.notice = None;
        } else {
            s.command_receipts.release_in_flight(&id);
            refuse_send(s);
        }
        return;
    }
    let was_running = s.phase.running();
    let delivery = follow_up_delivery(
        was_running,
        crate::settings::queues_follow_ups(s),
        alternate,
    );
    let queued = delivery == Delivery::Queue;
    let Some((mut prompt, parts)) = s.composer.draft.prepare(&s.draft, &id, delivery) else {
        refuse_send(s);
        return;
    };
    prompt.instructions = Some(current_session_instructions(s));
    let body = prompt.text.clone();
    if !enqueue_input(s, Command::Prompt(prompt)) {
        refuse_send(s);
        return;
    }
    s.composer.send_error = false;
    s.composer.builtin_slash.notice = None;
    let recallable = recall::record_prompt_attempt(s, &id, body.clone());
    s.composer.sending = Some(PendingSend {
        id: id.clone(),
        edit: s.draft.clone(),
        draft: std::mem::take(&mut s.composer.draft),
        optimistic_running: (!was_running).then_some(s.composer.running_revision),
        command: None,
        edited: recall::is_active(s),
        stashed: false,
        recallable,
        received: false,
        refocus,
    });
    s.draft.clear();
    recall::restore(s);
    s.composer.picker.reset();
    if !queued {
        s.composer.record_optimistic(id.clone());
        if let Some(reader) = &mut s.reader {
            reader.clear_sync_undo();
        }
        s.messages.push(
            Message {
                completed: true,
                id,
                role: "user".into(),
                body,
                usage: None,
                parts,
            }
            .into(),
        );
        s.revision += 1;
        s.phase = optimistic_phase(&s.phase, true);
    }
    // After the new row, so the return to the end includes it.
    show_conversation_after_send(s, tx);
    renew_editor(s, tx);
    crate::composer::capture_workspace(s);
}

pub(in crate::composer) fn follow_up_delivery(
    running: bool,
    prefer_queue: bool,
    alternate: bool,
) -> Delivery {
    if running && (prefer_queue != alternate) {
        Delivery::Queue
    } else {
        Delivery::Steer
    }
}

pub(super) fn optimistic_phase(phase: &Phase, running: bool) -> Phase {
    if matches!(phase, Phase::StreamDisconnected { .. }) {
        Phase::StreamDisconnected { running }
    } else if running {
        Phase::Streaming
    } else {
        Phase::Ready
    }
}

fn show_conversation_after_send(s: &mut State, tx: &mut Tx) {
    crate::chat::reader::follow_sent(s, tx);
    if !s.shell.touch() {
        s.draft.focused = false;
        tx.focus("history", false);
    }
}

fn renew_editor(s: &mut State, _tx: &mut Tx) {
    s.composer.clear_undo_prefill_marker();
    s.composer.bump_draft_epoch(&s.draft);
    #[cfg(target_arch = "wasm32")]
    {
        s.rotate_composer_input();
        if s.draft.focused {
            _tx.focus_when_shown("composer", false);
        }
    }
}
