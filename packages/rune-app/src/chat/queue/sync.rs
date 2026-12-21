use super::{Outcome, restore_draft, same_conversation};
use crate::{State, strings::t, transport::Command};
use codenomad_client::inbox::{FenceState, InboxFence, InboxUnavailable, QueuedPrompt};
use rune::Tx;
use rune_theme_codenomad::layout;

fn request_sync(s: &mut State, epoch: u64, tx: &mut Tx) {
    let Some(commands) = &s.commands else {
        s.transcript_display.queue.pending_sync = None;
        return;
    };
    match commands.try_send(Command::SyncInbox(epoch)) {
        Ok(()) => s.transcript_display.queue.pending_sync = None,
        Err(err) if err.is_full() => {
            s.transcript_display.queue.pending_sync = Some(
                s.transcript_display
                    .queue
                    .pending_sync
                    .map_or(epoch, |prior| prior.max(epoch)),
            );
            tx.wake_after(std::time::Duration::from_millis(16));
        }
        Err(_) => {
            s.transcript_display.queue.pending_sync = None;
        }
    }
}

pub(in crate::chat) fn receive_authoritative(
    s: &mut State,
    mut items: Vec<QueuedPrompt>,
    fence: Option<InboxFence>,
) -> bool {
    if let Some(fence) = fence {
        if fence.sync_epoch() < s.transcript_display.queue.mutation_epoch {
            return false;
        }
        match fence.check() {
            FenceState::Invalid => return false,
            FenceState::Deferred => {
                s.transcript_display.queue.deferred_snapshot = Some((items, fence));
                return false;
            }
            FenceState::Valid => {}
        }
    } else if s.transcript_display.queue.mutation_epoch > 0 {
        return false;
    }
    s.transcript_display.queue.deferred_snapshot = None;
    let replaced: Vec<String> = items
        .iter()
        .filter(|item| s.composer.is_optimistic(&item.id))
        .map(|item| item.id.clone())
        .collect();
    for opt in replaced {
        s.composer.clear_optimistic(Some(&opt));
        if let Some(index) = s.messages.iter().position(|row| row.id == opt) {
            s.messages.remove(index);
        }
    }
    items.retain(|item| {
        !s.messages
            .iter()
            .any(|row| row.id == item.id && !s.composer.is_optimistic(&row.id))
    });
    super::super::reader::preserve_anchor_on_inbox_change(s, &items);
    super::super::reader::reconcile_queued_bookmark(s, &items);
    let replay_replacement = s
        .transcript_display
        .reading()
        .queue_replay_replacement(s.transcript_display.queue.items(), &items);
    let changed = s.transcript_display.queue.set_items(items);
    if changed {
        s.transcript_display
            .reading_mut()
            .note_queue_layout_change(replay_replacement);
    }
    (s.composer.chat_hooks().reconcile)(s);
    changed
}

pub(crate) fn prune_committed(s: &mut State) -> bool {
    let has_committed = s.transcript_display.queue.items().iter().any(|item| {
        s.messages
            .iter()
            .any(|row| row.id == item.id && !s.composer.is_optimistic(&row.id))
    });
    if !has_committed {
        return false;
    }
    let next: Vec<QueuedPrompt> = s
        .transcript_display
        .queue
        .items()
        .iter()
        .filter(|item| {
            !s.messages
                .iter()
                .any(|row| row.id == item.id && !s.composer.is_optimistic(&row.id))
        })
        .cloned()
        .collect();
    super::super::reader::preserve_anchor_on_inbox_change(s, &next);
    let replay_replacement = s
        .transcript_display
        .reading()
        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
    s.transcript_display.queue.apply_preview(next);
    s.transcript_display
        .reading_mut()
        .note_queue_layout_change(replay_replacement);
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let before_queue = s.transcript_display.queue.content_revision();
    let before_messages = s.messages.len();
    let mut changed = poll_inner(s, tx);
    if s.transcript_display.queue.content_revision() != before_queue
        || s.messages.len() != before_messages
    {
        changed |= super::super::media::reconcile_preview(s);
    }
    changed
}

fn poll_inner(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(epoch) = s.transcript_display.queue.pending_sync {
        request_sync(s, epoch, tx);
    }
    if let Some((items, fence)) = s.transcript_display.queue.deferred_snapshot.take()
        && receive_authoritative(s, items, Some(fence))
    {
        changed = true;
    }
    if let Some((copied_id, until)) = &s.transcript_display.queue.copied {
        let exists = s
            .transcript_display
            .queue
            .items
            .iter()
            .any(|item| item.id == *copied_id);
        if !exists || tx.clock() >= *until {
            s.transcript_display.queue.copied = None;
            s.revision += 1;
            changed = true;
        } else {
            tx.wake_at(*until);
        }
    }
    if let Some(error) = s.transcript_display.queue.announce_error.take() {
        layout::announce_alert(tx, t(error));
        changed = true;
    }
    let result = match s.transcript_display.queue.busy.as_ref() {
        Some(job) => match job.returned.try_recv() {
            Ok(result) => Some(result),
            Err(codenomad_client::TryRecvError::Closed) => None,
            Err(codenomad_client::TryRecvError::Empty) => return changed,
        },
        None => return changed,
    };
    let Some(job) = s.transcript_display.queue.busy.take() else {
        return changed;
    };
    let job_suspended = job.suspended;
    let draft_unchanged = (job.draft_at_start)(s);
    let same_session = s
        .transcript_display
        .queue
        .backend
        .as_ref()
        .is_some_and(|current| same_conversation(&job.owner, current));
    if !same_session {
        return true;
    }
    match result {
        Some(Ok(outcome)) => {
            // Advance the publication fence before applying the local mutation so already-queued
            // older snapshots cannot undo the settled change or resurrect a canceled row.
            let epoch = s.transcript_display.queue.advance_mutation_epoch();
            request_sync(s, epoch, tx);
            match outcome {
                Outcome::UpdatedDelivery { id, delivery } => {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &id);
                    if let Some(item) = s
                        .transcript_display
                        .queue
                        .items
                        .iter_mut()
                        .find(|item| item.id == id)
                    {
                        item.delivery = delivery;
                    }
                    s.revision += 1;
                }
                Outcome::Edited { id, text } => {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &id);
                    let next: Vec<_> = s
                        .transcript_display
                        .queue
                        .items()
                        .iter()
                        .filter(|item| item.id != id)
                        .cloned()
                        .collect();
                    let replay_replacement = s
                        .transcript_display
                        .reading()
                        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
                    s.transcript_display.queue.replace_items(next);
                    s.transcript_display
                        .reading_mut()
                        .note_queue_layout_change(replay_replacement);
                    s.revision += 1;
                    // Text typed while the prompt was being withdrawn stays; the prompt waits
                    // in the recovery slot instead.
                    if !job_suspended
                        && draft_unchanged
                        && !s.screen.is_launcher()
                        && !s.composer.device.busy()
                    {
                        s.transcript_display.queue.saved_edit = None;
                        restore_draft(s, &text, tx);
                    } else {
                        s.transcript_display.queue.saved_edit = Some(text);
                    }
                }
                Outcome::Removed { id } => {
                    (s.composer.chat_hooks().confirm_unconfirmed_id)(s, &id);
                    let next: Vec<_> = s
                        .transcript_display
                        .queue
                        .items()
                        .iter()
                        .filter(|item| item.id != id)
                        .cloned()
                        .collect();
                    let replay_replacement = s
                        .transcript_display
                        .reading()
                        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
                    s.transcript_display.queue.replace_items(next);
                    s.transcript_display
                        .reading_mut()
                        .note_queue_layout_change(replay_replacement);
                    s.revision += 1;
                }
            }
        }
        Some(Err(err)) => {
            let key = if err.is::<InboxUnavailable>() {
                "session.messageActions.serverUnavailable"
            } else {
                "promptQueue.error.message"
            };
            mutation_failed(s, key, tx);
        }
        None => {
            mutation_failed(s, "promptQueue.error.message", tx);
        }
    }
    true
}

fn mutation_failed(s: &mut State, key: &'static str, tx: &mut Tx) {
    s.revision += 1;
    let queue = &s.transcript_display.queue;
    let epoch = queue.mutation_epoch;
    let item_visible = queue.error_item.as_deref().is_some_and(|id| {
        s.transcript_display
            .reading()
            .row_end_is_visible(id, s.tool_diff_preferences.history_bounds.get())
    });
    if !item_visible {
        s.transcript_display.queue.error_item = None;
    }
    s.transcript_display.queue.error = Some(key);
    request_sync(s, epoch, tx);
    layout::announce_alert(tx, t(key));
}
