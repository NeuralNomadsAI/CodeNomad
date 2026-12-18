use super::{COPY_FEEDBACK_SECONDS, Job, Outcome};
use crate::{Phase, State, platform};
use codenomad_client::{bounded, inbox::QueuedPrompt, prompt::Delivery};
use rune::Tx;

enum Intent {
    UpdateDelivery { id: String, delivery: Delivery },
    Edit { id: String, text: String },
    Remove { id: String },
}

pub(in crate::chat) fn available(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && !s.screen.is_launcher()
        && !s.history_detached
        && !crate::git::placement_unconfirmed(s)
        && crate::workspace::input_ready(s)
        && s.reader.as_ref().is_none_or(|reader| !reader.blocks_send())
        && !s.transcript_display.queue.stale
        && !s.transcript_display.queue.pending()
        && s.transcript_display.queue.backend.is_some()
}

pub(in crate::chat) fn can_edit(s: &State) -> bool {
    !s.composer.device.busy() && !s.transcript_display.queue.has_saved_edit()
}

pub(in crate::chat) fn pending_row<'a>(s: &'a State, id: &str) -> Option<&'a QueuedPrompt> {
    if s.history_detached
        || s.transcript_display
            .messages
            .visible(&s.messages)
            .iter()
            .any(|row| row.id == id)
    {
        return None;
    }
    s.transcript_display
        .queue
        .items()
        .iter()
        .find(|item| item.id == id)
}

pub(in crate::chat) fn can_copy(item: &QueuedPrompt) -> bool {
    !item.text.trim().is_empty()
}

pub(in crate::chat) fn is_copied(s: &State, id: &str) -> bool {
    s.transcript_display
        .queue
        .copied
        .as_ref()
        .is_some_and(|(copied_id, _)| copied_id == id)
}

#[derive(Clone, Copy)]
pub(in crate::chat) enum Action {
    Copy,
    Delivery(Delivery),
    Edit,
    Remove,
}

pub(in crate::chat) fn invoke(s: &mut State, id: &str, action: Action, tx: &mut Tx) {
    let Some(item) = pending_row(s, id) else {
        return;
    };
    let intent = match action {
        Action::Copy => {
            if can_copy(item) {
                let source = item.text.clone();
                s.transcript_display.children.cancel_copy();
                tx.copy(source);
                let until = tx.clock() + COPY_FEEDBACK_SECONDS;
                s.transcript_display.queue.copied = Some((id.to_owned(), until));
                tx.wake_at(until);
                s.revision += 1;
            }
            return;
        }
        Action::Delivery(delivery) if delivery != item.delivery => Intent::UpdateDelivery {
            id: id.to_owned(),
            delivery,
        },
        Action::Delivery(_) => return,
        Action::Edit => Intent::Edit {
            id: id.to_owned(),
            text: item.text.clone(),
        },
        Action::Remove => Intent::Remove { id: id.to_owned() },
    };
    start(s, intent);
}

fn start(s: &mut State, intent: Intent) {
    if !available(s) {
        return;
    }
    if let Intent::Edit { id, .. } = &intent
        && (!can_edit(s)
            || !s
                .transcript_display
                .queue
                .items
                .iter()
                .any(|item| &item.id == id && item.editable))
    {
        return;
    }
    let draft_at_start = super::super::message_actions::draft_snapshot(&s.draft, &s.composer);
    let owner = &mut s.transcript_display.queue;
    let Some(backend) = owner.backend.clone() else {
        return;
    };
    let (cancel, cancelled) = bounded(1);
    let (done, returned) = bounded(1);
    owner.error = None;
    owner.error_item = Some(match &intent {
        Intent::UpdateDelivery { id, .. } | Intent::Edit { id, .. } | Intent::Remove { id } => {
            id.clone()
        }
    });
    owner.announce_error = None;
    owner.busy = Some(Job {
        owner: backend.clone(),
        cancel,
        returned,
        suspended: false,
        draft_at_start,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            if cancelled.is_closed() {
                return Err("queued prompt scope expired".into());
            }
            Ok(match intent {
                Intent::UpdateDelivery { id, delivery } => {
                    backend.update_queued_prompt_delivery(&id, delivery).await?;
                    Outcome::UpdatedDelivery { id, delivery }
                }
                Intent::Edit { id, text } => {
                    backend.cancel_queued_prompt(&id).await?;
                    Outcome::Edited { id, text }
                }
                Intent::Remove { id } => {
                    backend.cancel_queued_prompt(&id).await?;
                    Outcome::Removed { id }
                }
            })
        }
        .await;
        let _ = done.send(result).await;
        wake();
    });
}
