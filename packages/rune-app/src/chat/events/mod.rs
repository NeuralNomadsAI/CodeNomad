pub(crate) mod connection;
mod content;
mod dispatch;
mod drain;
mod outgoing;
mod sync;
mod workspace;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(crate) use outgoing::drain_outgoing_incoming_deleted;
pub(crate) use sync::reuse_unchanged_rows;

use crate::{
    State, chat,
    transport::{self, Event},
};

#[derive(Clone, Copy)]
pub(super) enum Step {
    Applied,
    Skip,
    SkipChanged,
}

pub(crate) fn confirms_prompt(event: &Event, id: &str, role: &str) -> bool {
    use codenomad_client::inbox::InboxDelta;
    let matches_row = |row: &crate::Message| row.id == id && row.role == role;
    match event {
        Event::ShellObserved { id: observed } => role == "shell" && observed == id,
        Event::Message(row) => matches_row(row),
        Event::History(rows) => rows.iter().any(|row| matches_row(row)),
        Event::Proven(_, _, page) => confirms_prompt(page, id, role),
        Event::Sync(page) | Event::ReaderSync { page, .. } => {
            page.rows.iter().any(|row| matches_row(row))
        }
        Event::GuardedReaderSync { page, fence, .. } => {
            fence.is_current() && page.rows.iter().any(|row| matches_row(row))
        }
        Event::ReaderNavigation {
            page,
            fence,
            preview: false,
            ..
        } => fence.is_current() && page.rows.iter().any(|row| matches_row(row)),
        Event::Inbox {
            items,
            authoritative: true,
            fence,
        } if role == "user" => {
            fence.as_ref().is_none_or(|fence| fence.is_valid())
                && items.iter().any(|item| item.id == id)
        }
        Event::InboxDelta(InboxDelta::Upsert(item)) if role == "user" => item.id == id,
        Event::InboxDelta(
            InboxDelta::Delivery { id: native, .. } | InboxDelta::Removed(native),
        ) if role == "user" => native == id,
        _ => false,
    }
}

pub(super) fn defer_prompt_receipt(
    s: &State,
    attempted: &str,
    outcome: &transport::PromptOutcome,
) -> bool {
    s.composer.pending_prompt_id() == Some(attempted)
        && match outcome {
            transport::PromptOutcome::Rejected => true,
            transport::PromptOutcome::Confirmed(id) => id != attempted,
            transport::PromptOutcome::Unconfirmed => false,
        }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ChatPoll {
    pub(crate) changed: bool,
    pub(crate) has_more: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct HiddenChatPoll {
    pub(crate) changed: bool,
    pub(crate) deleted: bool,
    pub(crate) has_more: bool,
}

fn note_session_deleted(s: &mut State) {
    let f = s.workspace_hooks.chat().note_session_deleted;
    f(s);
}

pub(crate) fn poll_chat(s: &mut State, limit: usize) -> bool {
    let (changed, deleted, _) = drain::drain_chat(s, limit, true, true, false, false, None, None);
    if deleted {
        note_session_deleted(s);
    }
    changed
}

#[cfg(test)]
pub(crate) fn poll_hidden_chat(
    s: &mut State,
    limit: usize,
    active_has_stream: bool,
) -> (bool, bool) {
    let (changed, deleted, _) = drain::drain_chat(
        s,
        limit,
        false,
        !active_has_stream,
        false,
        false,
        None,
        None,
    );
    (changed, deleted)
}

pub(crate) fn poll_hidden_chat_with_peer(
    s: &mut State,
    limit: usize,
    active_has_stream: bool,
    other_same_backend_healthy: bool,
    workspace_attention: bool,
) -> HiddenChatPoll {
    let (changed, deleted, has_more) = drain::drain_chat(
        s,
        limit,
        false,
        !active_has_stream,
        other_same_backend_healthy,
        false,
        None,
        Some(workspace_attention),
    );
    HiddenChatPoll {
        changed,
        deleted,
        has_more,
    }
}

pub(crate) fn poll_chat_for_window(
    s: &mut State,
    limit: usize,
    defer_reader_sync: bool,
    clock: f64,
) -> ChatPoll {
    let (changed, deleted, has_more) = drain::drain_chat(
        s,
        limit,
        true,
        true,
        false,
        defer_reader_sync,
        Some(clock),
        None,
    );
    if deleted {
        note_session_deleted(s);
    }
    ChatPoll { changed, has_more }
}

/// Applies all queued conversation events on the active tab during tab closure without discarding
/// non-deletion updates if closure is deferred, returning whether `Event::SessionDeleted` arrived.
pub(crate) fn drain_active_incoming_deleted(s: &mut State) -> bool {
    let _ = chat::reader::settle_discarded_inbox(s);
    drain::drain_chat(s, 1024, true, true, false, false, None, None).1
}
