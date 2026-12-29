//! Sending a thread's reply: the field's text and files, a choice, or a failed message again.

use super::{InFlightSend, PendingDraftRetry, View, files, latest_unanswered_agent_message};
use crate::{State, composer::draft::Attachment, platform};
use codenomad_client::{
    bounded,
    direct::{self, DirectMessage, ReplyRequest, SourceRef},
};
use rune::{Tx, edit::TextEdit};
use rune_theme_codenomad::shell::direct as theme;

/// Takes the delivered text out of the field in place: its caret, composition and undo history
/// stay. A longer text is a new reply, unless the talk wrote words beside the delivered one.
pub(super) fn clear_sent(draft: &mut TextEdit, pending: &PendingDraftRetry) {
    let (field, sent) = (draft.text.trim(), pending.text.as_str());
    let end = draft.text.trim_end().len();
    // What is left, and how far the caret moves back.
    let (rest, cut) = if field == sent {
        (String::new(), end)
    } else if !pending.followed {
        return;
    } else if let Some(rest) = field
        .strip_prefix(sent)
        .filter(|rest| rest.starts_with(' '))
    {
        let rest = rest.trim_start();
        (rest.to_owned(), end - rest.len())
    } else if let Some(rest) = field.strip_suffix(sent).filter(|rest| rest.ends_with(' ')) {
        (rest.trim_end().to_owned(), 0)
    } else {
        return;
    };
    let (anchor, focus) = (draft.anchor, draft.focus);
    draft.amend_text(rest);
    draft.set_selection(anchor.saturating_sub(cut), focus.saturating_sub(cut));
}

/// The agent message a reply sent now answers, and its source.
pub(super) fn reply_target(s: &State, thread_id: &str) -> (Option<String>, Option<SourceRef>) {
    let target = s
        .shell
        .direct
        .details
        .get(thread_id)
        .and_then(latest_unanswered_agent_message);
    (
        target.map(|m| m.id.clone()),
        target.and_then(|m| m.source_ref.clone()),
    )
}

pub(super) fn submit_draft_reply(s: &mut State, tx: &mut Tx) {
    let View::Thread(thread_id) = s.shell.direct.view.clone() else {
        return;
    };
    // A file still being read would be left behind.
    if s.shell.direct.is_sending(&thread_id) || s.shell.direct.files.is_reading(&thread_id) {
        return;
    }
    let text = s
        .shell
        .direct
        .drafts
        .get(&thread_id)
        .map(|d| d.text.trim().to_owned())
        .unwrap_or_default();
    let files = s.shell.direct.files.field(&thread_id).to_vec();
    if text.is_empty() && files.is_empty() {
        return;
    }
    let (in_reply_to, source_ref) = reply_target(s, &thread_id);
    let reused_id = s
        .shell
        .direct
        .pending_retry_client_id
        .get(&thread_id)
        .filter(|prev| {
            prev.text == text
                && prev.in_reply_to == in_reply_to
                && prev.source_ref == source_ref
                && s.shell.direct.files.sent(&prev.client_message_id) == files.as_slice()
        })
        .map(|prev| prev.client_message_id.clone());
    dispatch_reply(
        s,
        thread_id,
        text.clone(),
        files,
        in_reply_to,
        None,
        source_ref,
        reused_id,
        Some(text),
        None,
        tx,
    );
}

pub(super) fn submit_choice_reply(
    s: &mut State,
    thread_id: String,
    message_id: String,
    choice_id: String,
    choice_label: String,
    source_ref: Option<SourceRef>,
    tx: &mut Tx,
) {
    if s.shell.direct.is_sending(&thread_id) || s.shell.direct.unread.contains(&thread_id) {
        return;
    }
    let choice_key = (thread_id.clone(), message_id.clone(), choice_id.clone());
    let reused_id = s
        .shell
        .direct
        .pending_choice_client_id
        .get(&choice_key)
        .cloned();
    dispatch_reply(
        s,
        thread_id,
        choice_label,
        Vec::new(),
        Some(message_id),
        Some(choice_id),
        source_ref,
        reused_id,
        None,
        Some(choice_key),
        tx,
    );
    focus_reply(s, tx);
}

/// The pressed button goes away with the delivery: the keyboard goes on from the field.
fn focus_reply(s: &State, tx: &mut Tx) {
    if !s.shell.touch() && tx.focus_visible() {
        tx.focus(theme::REPLY_INPUT_KEY, true);
    }
}

pub(super) fn retry_failed_message(
    s: &mut State,
    thread_id: String,
    msg: DirectMessage,
    tx: &mut Tx,
) {
    if s.shell.direct.is_sending(&thread_id) {
        return;
    }
    let id = msg.client_message_id.as_deref().unwrap_or_default();
    let files = s.shell.direct.files.sent(id).to_vec();
    dispatch_reply(
        s,
        thread_id,
        msg.text,
        files,
        msg.in_reply_to,
        msg.choice_id,
        msg.source_ref,
        msg.client_message_id,
        None,
        None,
        tx,
    );
    focus_reply(s, tx);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_reply(
    s: &mut State,
    thread_id: String,
    text: String,
    files: Vec<Attachment>,
    in_reply_to: Option<String>,
    choice_id: Option<String>,
    source_ref: Option<SourceRef>,
    explicit_client_id: Option<String>,
    draft_text: Option<String>,
    choice_key: Option<(String, String, String)>,
    tx: &mut Tx,
) {
    let Some(backend) = super::bound_active_backend(s) else {
        s.shell.direct.send_error = Some((thread_id, "direct.error.send"));
        tx.instant();
        return;
    };
    let client_message_id = explicit_client_id
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| s.shell.direct.next_client_message_id(&backend));
    if let Some(ref sent) = draft_text {
        s.shell.direct.pending_retry_client_id.insert(
            thread_id.clone(),
            PendingDraftRetry {
                text: sent.clone(),
                in_reply_to: in_reply_to.clone(),
                source_ref: source_ref.clone(),
                client_message_id: client_message_id.clone(),
                followed: false,
            },
        );
    }
    if let Some(ref ckey) = choice_key {
        s.shell
            .direct
            .pending_choice_client_id
            .insert(ckey.clone(), client_message_id.clone());
    }
    s.shell
        .direct
        .files
        .record_sent(&thread_id, &client_message_id, &files);
    let request = ReplyRequest {
        client_message_id: client_message_id.clone(),
        text,
        files: files.iter().filter_map(files::prompt_file).collect(),
        in_reply_to,
        choice_id,
        source_ref,
        // With the microphone on, the answer is read aloud.
        spoken: s.shell.direct.talk.is_some(),
    };
    #[cfg(test)]
    {
        s.shell
            .direct
            .test_reply_requests
            .push((thread_id.clone(), request.clone()));
    }
    if s.shell
        .direct
        .send_error
        .as_ref()
        .is_some_and(|(id, _)| id == &thread_id)
    {
        s.shell.direct.send_error = None;
    }
    let generation = s.shell.direct.generation;
    let wake = s.wake.clone();
    let (out, rx) = bounded(1);
    let tid = thread_id.clone();
    s.shell.direct.send_in_flight.insert(
        thread_id,
        InFlightSend {
            generation,
            client_message_id,
            draft_text,
            spoken: None,
            choice_key,
            rx,
        },
    );
    platform::spawn(async move {
        let res = direct::send_reply(&backend, &tid, &request).await;
        let _ = out.send(res).await;
        wake();
    });
    tx.instant();
}
