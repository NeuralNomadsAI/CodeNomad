use super::{
    Intent, Job, Outcome, PruneConfirmation, ReturnFocus, Window, available, can_revert, forks,
    menu, revert::stage_prompt,
};
use crate::{State, platform};
use codenomad_client::{bounded, message_actions::PruneUnavailable};
use rune::Tx;
use std::rc::Rc;

pub(super) fn start(s: &mut State, intent: Intent, return_focus: Option<ReturnFocus>) {
    let allowed = match &intent {
        Intent::Edit(_) => can_revert(s),
        _ => available(s),
    };
    if !allowed {
        return;
    }
    if s.transcript_display.messages.backend.is_none() {
        return;
    }
    let owner = &mut s.transcript_display.messages;
    let Some(backend) = owner.backend.clone() else {
        return;
    };
    let (error_title, error, reread, pruning_turns, pruning_parts) = match &intent {
        Intent::Edit(_) => (
            "sessionView.alerts.revertFailed.title",
            "sessionView.alerts.revertFailed.message",
            true,
            Vec::new(),
            Vec::new(),
        ),
        Intent::Restore if owner.can_restore() => (
            "commands.redoLastMessage.failed.title",
            "commands.redoLastMessage.failed.message",
            true,
            Vec::new(),
            Vec::new(),
        ),
        Intent::PreviewPrune(id) => (
            "messageItem.actions.deleteTechnicalParts.failedTitle",
            "messageItem.actions.deleteTechnicalParts.failedMessage",
            false,
            vec![id.clone()],
            Vec::new(),
        ),
        Intent::Prune(confirmed) => (
            "messageItem.actions.deleteTechnicalParts.failedTitle",
            "messageItem.actions.deleteTechnicalParts.failedMessage",
            true,
            vec![confirmed.anchor.clone()],
            Vec::new(),
        ),
        Intent::PruneParts(targets) => (
            "messagePart.actions.deleteFailedTitle",
            "messagePart.actions.deleteFailedMessage",
            true,
            Vec::new(),
            targets.clone(),
        ),
        _ => return,
    };
    let (cancel, cancelled) = bounded(1);
    let (done, returned) = bounded(1);
    let draft_at_start = s.composer.draft_unchanged_check(&s.draft);
    let reads = s.reads.clone();
    let owner = &mut s.transcript_display.messages;
    let fence = backend.history_fence();
    if matches!(intent, Intent::Edit(_) | Intent::Restore) {
        owner.track_revert_read(cancel.clone());
    }
    owner.job = Some(Job {
        scope: Rc::downgrade(&s.input_scope),
        cancel,
        returned,
        error_title,
        error,
        reread,
        pruning_turns,
        pruning_parts,
        return_focus,
        draft_at_start,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            if cancelled.is_closed() {
                return Err("message action scope expired".into());
            }
            Ok(match intent {
                Intent::Edit(row) => {
                    let (id, text) =
                        stage_prompt(&backend, &row, &fence, &cancelled, &reads).await?;
                    Outcome::Edit { id, text }
                }
                Intent::Restore => {
                    if !fence.is_current() {
                        return Err("message action scope expired".into());
                    }
                    backend.clear_message_revert().await?;
                    Outcome::Restore
                }
                Intent::PreviewPrune(anchor) => {
                    let previews = backend.preview_response_prune(&anchor, &cancelled).await?;
                    Outcome::PreviewPrune(PruneConfirmation { anchor, previews })
                }
                Intent::Prune(confirmed) => {
                    for preview in confirmed.previews {
                        if cancelled.is_closed() {
                            return Err("pruning cancelled".into());
                        }
                        backend.prune_message(preview).await?;
                    }
                    Outcome::Pruned
                }
                Intent::PruneParts(targets) => {
                    backend.prune_selected_parts(&targets, &cancelled).await?;
                    Outcome::Pruned
                }
            })
        }
        .await;
        let _ = done.send(result).await;
        wake();
    });
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = menu::poll(s, tx) | super::super::speech::poll(s) | forks::poll(s, tx);
    let owner = &mut s.transcript_display.messages;
    if owner
        .confirmation
        .as_ref()
        .is_some_and(|(scope, ..)| !scope.ptr_eq(&Rc::downgrade(&s.input_scope)))
    {
        owner.confirmation = None;
        changed = true;
    }
    let poll_job = match s.transcript_display.messages.job.as_ref() {
        Some(job) => match job.returned.try_recv() {
            Ok(result) => Some(Some(result)),
            Err(codenomad_client::TryRecvError::Closed) => Some(None),
            Err(codenomad_client::TryRecvError::Empty) => None,
        },
        None => None,
    };
    if let Some(result) = poll_job
        && let Some(job) = s.transcript_display.messages.job.take()
    {
        if let Some(result) = result {
            let current =
                job.scope.ptr_eq(&Rc::downgrade(&s.input_scope)) && !s.screen.is_launcher();
            let draft_unchanged = (job.draft_at_start)(s);
            if job.reread {
                let owner = &mut s.transcript_display.messages;
                if matches!(&result, Ok(Outcome::Edit { .. } | Outcome::Restore)) {
                    owner.invalidate_boundary();
                } else {
                    owner.refresh();
                }
                if current {
                    super::super::reader::refresh_after_message_action(s);
                }
            }
            if current {
                match result {
                    Ok(Outcome::Edit { id, text }) => {
                        s.transcript_display.messages.boundary = Some(id);
                        s.revision += 1;
                        if draft_unchanged && !s.composer.device.busy() {
                            s.composer.exit_shell_mode();
                            s.composer.draft = Default::default();
                            s.composer.attachments_missing = false;
                            s.composer.recall = None;
                            s.composer.builtin_slash.notice = None;
                            s.draft.replace_text(&text);
                            s.composer.draft_was_empty.set(s.draft.text.is_empty());
                            (s.composer.chat_hooks().record_undo_prefill)(s);
                            s.composer.picker.changed(
                                &s.draft,
                                &s.composer.draft,
                                &s.reads,
                                &s.wake,
                            );
                            tx.focus("composer", false);
                            crate::chat::capture_workspace(s);
                        }
                    }
                    Ok(Outcome::Restore) => {
                        s.transcript_display.messages.boundary = None;
                        s.revision += 1;
                        (s.composer.chat_hooks().clear_undo_prefill)(s);
                    }
                    Ok(Outcome::PreviewPrune(confirmation)) => {
                        s.transcript_display.messages.confirmation = Some((
                            Rc::downgrade(&s.input_scope),
                            confirmation,
                            job.return_focus,
                        ));
                    }
                    Err(err) => {
                        let scope = s.input_scope.clone();
                        let message = if err.is::<PruneUnavailable>() {
                            "session.messageActions.serverUnavailable"
                        } else {
                            job.error
                        };
                        s.transcript_display.messages.set_error(
                            &scope,
                            job.error_title,
                            message,
                            job.return_focus,
                        );
                    }
                    _ => (),
                }
            }
        }
        changed = true;
    }
    let owner = &mut s.transcript_display.messages;
    if let Some((fence, read)) = &owner.read {
        // A sender can queue the reply and close immediately after an empty poll.
        let receipt = read.try_recv();
        if let Ok(result) = receipt {
            let current = fence.is_current();
            owner.read = None;
            if !current && !owner.refresh_boundary && !owner.retried_boundary {
                owner.refresh_boundary = true;
                owner.retried_boundary = true;
            }
            // Nothing else asks again, and what is undone would stay on screen.
            if current && result.is_err() && !owner.refresh_boundary && !owner.retried_boundary {
                owner.retried_boundary = true;
                let (due, retry) = bounded(1);
                owner.retry = Some(retry);
                let wake = s.wake.clone();
                platform::spawn(async move {
                    platform::sleep(std::time::Duration::from_secs(2)).await;
                    if due.send(()).await.is_ok() {
                        wake();
                    }
                });
            }
            if current
                && let Ok(boundary) = result
                && !owner.refresh_boundary
            {
                let changed_boundary = owner.boundary != boundary;
                let unheard = std::mem::take(&mut owner.unheard);
                owner.confirm_boundary(boundary);
                // Stands for the event never received: the rows saved before it go.
                if unheard && changed_boundary {
                    crate::chat::session_cache::invalidate_current(s);
                }
                drop_undone_preview(s);
                let owner = &mut s.transcript_display.messages;
                // Detached pages do not receive a tail sync. RevertChanged can
                // already have started a replacement, or it may have arrived first.
                // What a lost connection hid, an undo already committed too, only
                // shows by reading the page again.
                if s.history_detached
                    && (unheard
                        || matches!(owner.window, Window::Unverified)
                            && (changed_boundary || owner.boundary.is_some()))
                    && s.reader
                        .as_ref()
                        .is_some_and(super::super::reader::Reader::has_visible_window)
                {
                    super::super::reader::refresh_window(s);
                }
                s.revision += 1;
            }
            changed = true;
        } else if let Err(codenomad_client::TryRecvError::Closed) = receipt {
            owner.read = None;
        }
    }
    let owner = &mut s.transcript_display.messages;
    if owner
        .retry
        .as_ref()
        .is_some_and(|due| due.try_recv().is_ok())
    {
        owner.retry = None;
        owner.refresh_boundary = true;
    }
    if !s.screen.is_launcher()
        && owner.job.is_none()
        && owner.read.is_none()
        && owner.refresh_boundary
        && let Some(backend) = owner.backend.clone()
    {
        let fence = backend.history_fence();
        if !fence.is_current() {
            return changed;
        }
        owner.refresh_boundary = false;
        let (done, read) = bounded(1);
        owner.read = Some((fence, read));
        // A failed palette redo invalidates the page without requesting a
        // replacement. Let the broker recover it independently of this GET.
        if matches!(owner.window, Window::Invalidated)
            && s.reader
                .as_ref()
                .is_some_and(super::super::reader::Reader::has_visible_window)
        {
            super::super::reader::refresh_window(s);
        }
        let wake = s.wake.clone();
        platform::spawn(async move {
            let _ = done.send(backend.staged_revert().await).await;
            wake();
        });
    }
    changed
}

/// A preview of which the confirmed undo leaves nothing is no row at all: it goes. The confirmed
/// rows set aside for it come back in place, or else the last messages are asked for.
fn drop_undone_preview(s: &mut State) {
    let messages = &s.transcript_display.messages;
    if s.messages.is_empty() || !messages.visible(&s.messages).is_empty() {
        return;
    }
    let backend = messages.backend().cloned();
    let Some(reader) = s.reader.as_mut().filter(|reader| reader.provisional()) else {
        return;
    };
    (s.messages, s.can_older) = reader.drop_preview();
    if s.messages.is_empty() {
        reader.anchor_in_place(crate::chat::reading::Bookmark::Latest);
        reader.want_last_messages();
        if let Some(backend) = backend {
            reader.read_last_messages(&backend, &s.wake);
        }
    }
    s.transcript_display.note_session_candidates_changed();
    crate::timeline::structure_changed(s);
}
