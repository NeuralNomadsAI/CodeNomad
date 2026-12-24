//! Direct threads, and the conversations of `voice_conversation`, used during a voice call.
use axum::http::StatusCode as Status;
use serde_json::{Value, json};

use super::{
    bridge_common::truncate_utf16,
    forms,
    model::{DeliveryStatus, DirectMessage, DirectThread, MAX_TEXT_CHARS, Sender, new_id, now_ms, sanitize_text},
    routes::emit_thread_updated,
    store::ReplyInput,
    submit_user_reply,
    voice_conversation::{self, ConversationTool},
    voice_form,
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
    AnswerForm { thread_id: String, form_id: String, answers: Value },
    Conversation(ConversationTool),
}

/// Runs one tool and returns the JSON the voice model reads, errors included. `open` is the
/// conversation on the user's screen.
pub(crate) async fn run(
    app: &Shared,
    principal: &Principal,
    device: Option<String>,
    open: Option<String>,
    tool: DirectTool,
) -> String {
    if principal.live().is_err() {
        return failure("This device is no longer connected.");
    }
    match tool {
        DirectTool::List => list(app),
        DirectTool::Read { thread_id } => read(app, &thread_id),
        DirectTool::Reply { thread_id, text } => reply(app, principal, device, thread_id, &text).await,
        DirectTool::AnswerForm { thread_id, form_id, answers } => {
            answer_form(app, principal, &thread_id, &form_id, &answers).await
        }
        DirectTool::Conversation(tool) => voice_conversation::run(app, principal, open.as_deref(), tool).await,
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

/// The threads the user has not dealt with yet.
pub(crate) fn waiting_threads(app: &Shared) -> Vec<String> {
    let threads = app.direct.list_summaries().unwrap_or_default();
    let waiting = threads.into_iter().filter(|thread| thread.unread_count > 0 || thread.needs_reply);
    waiting.map(|thread| thread.id).collect()
}

/// Tells the voice model which of these threads still wait. The agents' own words only reach it
/// through its tools, whose results it never takes as instructions.
pub(crate) fn news(app: &Shared, thread_ids: &[String]) -> Option<String> {
    let mut waiting = waiting_threads(app);
    waiting.retain(|id| thread_ids.contains(id));
    (!waiting.is_empty()).then(|| format!("[CodeNomad] New messages wait in these threads: {}.", waiting.join(", ")))
}

fn read(app: &Shared, thread_id: &str) -> String {
    let Ok(thread) = app.direct.get_thread(thread_id) else { return unknown_thread() };
    let mut messages = fitting(thread.messages.iter().rev().map(|message| {
        let mut row = describe(message, MESSAGE_CHARS);
        if let Some(questions) = voice_form::questions(message) {
            row["questionForm"] = questions;
        }
        row
    }));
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

async fn answer_form(app: &Shared, principal: &Principal, thread: &str, form: &str, spoken: &Value) -> String {
    let Ok(card) = app.direct.form_card(thread, form) else {
        return failure("Unknown form. Use the formId from read_direct_thread.");
    };
    let answer = match voice_form::answer(&card, spoken) {
        Ok(answer) => answer,
        Err(reason) => return failure(&reason),
    };
    match forms::respond(app, principal, thread, form, Some(answer)).await {
        Ok(_) => json!({ "sent": true }).to_string(),
        Err((Status::CONFLICT, _)) => failure("This question is already closed."),
        Err((_, body)) => failure(body.0["error"].as_str().unwrap_or("The answer was not sent.")),
    }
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
        "text": truncate_utf16(&message.readable_text(), chars),
    });
    if !message.choices.is_empty() {
        out["choices"] = message.choices.iter().map(|choice| choice.label.as_str()).collect();
    }
    if message.has_pending_form() {
        out["questionForm"] = json!("waiting for an answer");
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
