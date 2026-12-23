//! Direct threads read and answered during a voice call.
use serde_json::{Value, json};

use super::{
    bridge_common::truncate_utf16,
    model::{DeliveryStatus, DirectMessage, DirectThread, MAX_TEXT_CHARS, Sender, new_id, now_ms, sanitize_text},
    routes::emit_thread_updated,
    store::ReplyInput,
    submit_user_reply,
};
use crate::{Shared, auth::Principal};

/// Kept below the voice provider's message size, JSON escaping included.
const OUTPUT_BYTES: usize = 12 * 1024;
const PREVIEW_CHARS: usize = 300;
const MESSAGE_CHARS: usize = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DirectTool {
    List,
    Read { thread_id: String },
    Reply { thread_id: String, text: String },
}

/// Runs one tool and returns the JSON the voice model reads, errors included.
pub(crate) async fn run(app: &Shared, principal: &Principal, device: Option<String>, tool: DirectTool) -> String {
    if principal.live().is_err() {
        return failure("This device is no longer connected.");
    }
    match tool {
        DirectTool::List => list(app),
        DirectTool::Read { thread_id } => read(app, &thread_id),
        DirectTool::Reply { thread_id, text } => reply(app, principal, device, thread_id, &text).await,
    }
}

fn failure(message: &str) -> String {
    json!({ "error": message }).to_string()
}

fn unknown_thread() -> String {
    failure("Unknown thread. Use a threadId from list_direct_threads.")
}

fn list(app: &Shared) -> String {
    let Ok(threads) = app.direct.list_summaries() else { return failure("Direct is unavailable.") };
    let total = threads.len();
    let rows = fitting(threads.iter().map(|thread| {
        json!({
            "threadId": thread.id,
            "title": thread.title,
            "agent": thread.label,
            "unread": thread.unread_count,
            "waitingForReply": thread.needs_reply,
            "lastMessage": thread.last_message.as_ref().map(|message| describe(message, PREVIEW_CHARS)),
        })
    }));
    json!({ "threads": rows, "total": total }).to_string()
}

fn read(app: &Shared, thread_id: &str) -> String {
    let Ok(thread) = app.direct.get_thread(thread_id) else { return unknown_thread() };
    let mut messages = fitting(thread.messages.iter().rev().map(|message| describe(message, MESSAGE_CHARS)));
    messages.reverse();
    if !messages.is_empty()
        && let Some(last) = thread.messages.last()
        && let Ok((updated, true)) = app.direct.mark_read(thread_id, Some(&last.id))
    {
        emit_thread_updated(app, &updated);
    }
    json!({ "title": thread.title, "agent": thread.label, "messages": messages }).to_string()
}

async fn reply(app: &Shared, principal: &Principal, device: Option<String>, thread_id: String, text: &str) -> String {
    let Ok(text) = sanitize_text(text, MAX_TEXT_CHARS) else {
        return failure("The reply is empty or too long.");
    };
    let Ok(thread) = app.direct.get_thread(&thread_id) else { return unknown_thread() };
    let Ok(client_message_id) = new_id("voice_") else { return failure("The reply was not sent.") };
    let input = ReplyInput {
        in_reply_to: open_question(&thread),
        thread_id,
        text,
        choice_id: None,
        source_ref: None,
        client_message_id,
        device_id: device,
    };
    let sent = submit_user_reply(app, principal, input).await.is_ok_and(|outcome| {
        outcome.message.delivery.is_some_and(|delivery| delivery.status == DeliveryStatus::Delivered)
    });
    if sent { json!({ "sent": true }).to_string() } else { failure("The agent did not receive the reply.") }
}

/// The latest question or decision, forms aside, that no reply has followed.
fn open_question(thread: &DirectThread) -> Option<String> {
    let last =
        thread.messages.iter().rev().find(|message| {
            message.sender == Sender::User || (message.kind.expects_reply() && message.form.is_none())
        })?;
    (last.sender == Sender::Agent).then(|| last.id.clone())
}

fn describe(message: &DirectMessage, chars: usize) -> Value {
    let mut out = json!({
        "from": if message.sender == Sender::User { "user" } else { "agent" },
        "minutesAgo": now_ms().saturating_sub(message.created_at) / 60_000,
        "text": truncate_utf16(&message.text, chars),
    });
    if !message.choices.is_empty() {
        out["choices"] = message.choices.iter().map(|choice| choice.label.as_str()).collect();
    }
    if message.has_pending_form() {
        out["questionForm"] = json!("waiting for an answer in CodeNomad");
    }
    out
}

/// The first rows that fit in one tool output.
fn fitting(rows: impl Iterator<Item = Value>) -> Vec<Value> {
    let mut left = OUTPUT_BYTES;
    rows.map_while(|row| {
        left = left.checked_sub(row.to_string().len())?;
        Some(row)
    })
    .collect()
}
