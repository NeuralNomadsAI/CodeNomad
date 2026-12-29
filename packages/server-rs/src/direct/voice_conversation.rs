//! Ordinary conversations read and prompted during a Direct call. Whatever session the model
//! names passes the ownership check of a Direct reply, and a request is a normal user message.
use std::{collections::HashMap, future::Future, pin::Pin, sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};

use super::{
    bridge_common::truncate_utf16,
    delivery,
    model::{MAX_TEXT_CHARS, new_opencode_message_id, now_ms, sanitize_text},
};
use crate::{
    Shared,
    auth::Principal,
    opencode_wire::{self, Endpoint},
    settings::Kind,
};

const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// Recent conversations looked at, to keep `LISTED` this server owns.
const SCANNED: &str = "40";
const LISTED: usize = 10;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const TITLE_CHARS: usize = 200;
const REPLY_CHARS: usize = 2_000;
const ERROR_CHARS: usize = 500;

/// An empty `session_id` means the conversation open on the user's screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConversationTool {
    List { title: String },
    Read { session_id: String },
    Send { session_id: String, text: String },
}

pub(super) async fn run(app: &Shared, principal: &Principal, open: Option<&str>, tool: ConversationTool) -> String {
    let result = match tool {
        ConversationTool::List { title } => list(app, open, &title).await,
        ConversationTool::Read { session_id } => read(app, named(&session_id, open)).await,
        ConversationTool::Send { session_id, text } => send(app, principal, named(&session_id, open), &text).await,
    };
    result.unwrap_or_else(|reason| json!({ "error": reason })).to_string()
}

pub(crate) type ScreenContext = Pin<Box<dyn Future<Output = String> + Send>>;

/// Tells the voice model which conversation is on screen. Its title is this server's own read of
/// the session, after the access check, quoted as data.
pub(crate) fn context(app: &Shared, open: Option<String>) -> ScreenContext {
    let app = app.clone();
    Box::pin(async move { describe_screen(&app, open).await })
}

async fn describe_screen(app: &Shared, open: Option<String>) -> String {
    let record = match open {
        Some(session) => match endpoint(app).await {
            Ok(endpoint) => owned(app, &endpoint, Some(&session)).await.ok(),
            Err(_) => None,
        },
        None => None,
    };
    let Some(record) = record else {
        return "[CodeNomad] No conversation is open on the user's screen now. When the user names no agent or thread, ask which one they mean.".to_owned();
    };
    let shown = json!({ "title": title(&record), "sessionId": record["id"] });
    format!(
        "[CodeNomad] Open on the user's screen now: the conversation {shown}. \
When the user names no agent or thread, they mean this one."
    )
}

fn title(record: &Value) -> String {
    truncate_utf16(record["title"].as_str().unwrap_or_default(), TITLE_CHARS)
}

fn named<'a>(session_id: &'a str, open: Option<&'a str>) -> Option<&'a str> {
    if session_id.is_empty() { open } else { Some(session_id) }
}

async fn endpoint(app: &Shared) -> Result<Arc<Endpoint>, &'static str> {
    if let Some(endpoint) = app.native.endpoint() {
        return Ok(endpoint);
    }
    let deadline = tokio::time::Instant::now() + crate::opencode::daemon::TIMEOUT;
    app.native.acquire(deadline).await.map_err(|_| "OpenCode is unavailable.")
}

const NOTICE_TIMEOUT: Duration = Duration::from_secs(3);

/// Verifies ownership of `session` (walking `parentID` up to 16 hops when `walk_parent` is true,
/// e.g. for subagent permission requests) and returns `(root_session_id, title)` if owned.
pub(crate) async fn owned_root(app: &Shared, session: &str, walk_parent: bool) -> Option<(String, String)> {
    let endpoint = app.native.endpoint()?;
    tokio::time::timeout(NOTICE_TIMEOUT, async {
        let mut id = session.to_owned();
        if walk_parent {
            let mut visited = std::collections::HashSet::new();
            let mut found_root = false;
            for _ in 0..16 {
                if !visited.insert(id.clone()) {
                    return None;
                }
                let record =
                    crate::opencode::session_record_with_timeout_at(app, &endpoint, &id, NOTICE_TIMEOUT).await.ok()?;
                if record["id"] != id.as_str() || opencode_wire::is_carrier_session(&id, &record) {
                    return None;
                }
                match record["parentID"].as_str().filter(|parent| opencode_wire::valid_id(parent)) {
                    Some(parent) => id = parent.to_owned(),
                    None => {
                        found_root = true;
                        break;
                    }
                }
            }
            if !found_root {
                return None;
            }
        }
        let record = delivery::verify_owned_session_at(app, &endpoint, &id).await.ok()?.2;
        Some((id, title(&record)))
    })
    .await
    .ok()
    .flatten()
}

/// The session's record, only when this server owns the conversation.
async fn owned(app: &Shared, endpoint: &Arc<Endpoint>, session: Option<&str>) -> Result<Value, &'static str> {
    let session = session.ok_or("No conversation is open. Use list_conversations and ask the user which one.")?;
    delivery::verify_owned_session_at(app, endpoint, session)
        .await
        .map(|(_, _, record)| record)
        .map_err(|_| "This conversation is not available. Use a sessionId from list_conversations.")
}

async fn get(app: &Shared, endpoint: &Endpoint, path: &str, query: &[(&str, &str)]) -> Option<Value> {
    let request = app.native.request_at(endpoint, Method::GET, path).query(query).timeout(READ_TIMEOUT);
    let response = request.send().await.ok()?;
    if response.status() != Status::OK {
        return None;
    }
    let mut body = opencode_wire::read_json(response, MAX_BYTES).await.ok()?;
    Some(body["data"].take())
}

/// The sessions OpenCode is running; `None` when it could not say.
async fn active(app: &Shared, endpoint: &Endpoint) -> Option<Value> {
    get(app, endpoint, "/api/session/active", &[]).await.filter(Value::is_object)
}

fn activity(active: Option<&Value>, session: &str) -> &'static str {
    match active {
        Some(active) if active.get(session).is_some() => "running",
        Some(_) => "idle",
        None => "unknown",
    }
}

/// What tells one conversation from another when the user names it.
fn summary(record: &Value, open: Option<&str>, active: Option<&Value>) -> Value {
    let id = record["id"].as_str().unwrap_or_default();
    let directory = record["location"]["directory"].as_str().unwrap_or_default();
    json!({
        "sessionId": id,
        "title": title(record),
        "folder": directory.rsplit(['/', '\\']).find(|part| !part.is_empty()),
        "status": activity(active, id),
        "open": open == Some(id),
    })
}

async fn list(app: &Shared, open: Option<&str>, title: &str) -> Result<Value, &'static str> {
    let endpoint = endpoint(app).await?;
    let title = truncate_utf16(title, TITLE_CHARS);
    let mut query = vec![("parentID", "null"), ("order", "desc"), ("limit", SCANNED)];
    if !title.is_empty() {
        query.push(("search", &title));
    }
    let records = get(app, &endpoint, "/api/session", &query).await;
    let records = records.as_ref().and_then(Value::as_array).ok_or("The conversations could not be read.")?;
    let active = active(app, &endpoint).await;
    let mut folders = HashMap::new();
    let mut rows = Vec::new();
    for record in records {
        let id = record["id"].as_str().unwrap_or_default();
        let location = &record["location"];
        let Some(directory) = location["directory"].as_str().filter(|_| location.get("workspaceID").is_none()) else {
            continue;
        };
        if opencode_wire::is_carrier_session(id, record) || !record["time"]["archived"].is_null() {
            continue;
        }
        if !folders.contains_key(directory) {
            let target = crate::worktrees::ownership::resolve_session_target(app, directory).await;
            folders.insert(directory, target.is_some());
        }
        if folders[directory] {
            rows.push(summary(record, open, active.as_ref()));
        }
        if rows.len() == LISTED {
            break;
        }
    }
    Ok(json!({ "conversations": rows }))
}

/// Whether a permission or a question of this session waits for the user.
async fn pending(app: &Shared, endpoint: &Endpoint, session: &str, kind: &str) -> bool {
    let rows = get(app, endpoint, &format!("/api/session/{session}/{kind}"), &[]).await;
    rows.as_ref().and_then(Value::as_array).is_some_and(|rows| !rows.is_empty())
}

async fn read(app: &Shared, session: Option<&str>) -> Result<Value, &'static str> {
    let endpoint = endpoint(app).await?;
    let record = owned(app, &endpoint, session).await?;
    let id = record["id"].as_str().unwrap_or_default();
    let status = if pending(app, &endpoint, id, "permission").await {
        "waiting_permission"
    } else if pending(app, &endpoint, id, "form").await {
        "waiting_question"
    } else {
        activity(active(app, &endpoint).await.as_ref(), id)
    };
    let path = format!("/api/session/{id}/message");
    let messages = get(app, &endpoint, &path, &[("order", "desc"), ("limit", "40")]).await;
    let messages = messages.as_ref().and_then(Value::as_array).ok_or("The messages could not be read.")?;
    Ok(json!({
        "sessionId": id,
        "title": title(&record),
        "status": status,
        "lastReply": last_reply(messages),
        "recentErrors": recent_errors(messages),
    }))
}

/// The text the user sees of the newest finished reply that has any; `messages` are newest first.
fn last_reply(messages: &[Value]) -> Option<String> {
    let visible = |part: &&Value| {
        part["type"] == "text" && part["synthetic"].as_bool() != Some(true) && part["ignored"].as_bool() != Some(true)
    };
    messages.iter().filter(|row| row["type"] == "assistant" && !row["time"]["completed"].is_null()).find_map(|row| {
        let parts = row["content"].as_array()?.iter().filter(visible);
        let texts: Vec<_> =
            parts.filter_map(|part| part["text"].as_str()).filter(|text| !text.trim().is_empty()).collect();
        (!texts.is_empty()).then(|| truncate_utf16(&texts.join("\n\n"), REPLY_CHARS))
    })
}

fn recent_errors(messages: &[Value]) -> Vec<String> {
    let mut errors: Vec<String> = Vec::new();
    for row in messages {
        let failed = match row["type"].as_str() {
            Some("assistant") => true,
            Some("compaction") => row["status"] == "failed",
            Some("idle") => row["outcome"] == "failed",
            _ => false,
        };
        let error = &row["error"];
        let message = [&error["data"]["message"], &error["message"], &error["type"]]
            .into_iter()
            .find_map(|value| value.as_str().map(str::trim).filter(|text| !text.is_empty()));
        if let Some(message) = message.filter(|_| failed).map(|text| truncate_utf16(text, ERROR_CHARS))
            && !errors.contains(&message)
        {
            errors.push(message);
        }
        if errors.len() == 3 {
            break;
        }
    }
    errors
}

/// Sends the request as the composer would: queued behind a running turn when the user chose so.
async fn send(app: &Shared, principal: &Principal, session: Option<&str>, text: &str) -> Result<Value, &'static str> {
    let text = sanitize_text(text, MAX_TEXT_CHARS).map_err(|_| "The request is empty or too long.")?;
    let endpoint = endpoint(app).await?;
    let record = owned(app, &endpoint, session).await?;
    let id = record["id"].as_str().unwrap_or_default();
    let message = new_opencode_message_id(now_ms()).map_err(|_| "The request was not sent.")?;
    let mut payload = json!({ "id": message, "text": text });
    if active(app, &endpoint).await.is_some_and(|active| active.get(id).is_some()) {
        let ui = app.settings.owner(Kind::Config, "ui");
        if ui.get("settings").is_some_and(|settings| settings["followUpBehavior"] == "queue") {
            payload["delivery"] = json!("queue");
            payload["resume"] = json!(false);
        } else {
            payload["delivery"] = json!("steer");
        }
    }
    if let Some(directory) = record["location"]["directory"].as_str() {
        let until = tokio::time::Instant::now() + crate::tool_link::WAIT;
        crate::tool_link::before_send(app, directory, until).await;
    }
    let mut attempted = false;
    let sent = delivery::send_guarded(app, &endpoint, principal, id, Method::POST, "prompt", &payload, || {
        attempted = true;
        Ok(())
    })
    .await;
    if sent.is_err() {
        return Err(if attempted {
            "It is not known whether the request arrived. Do not send it again unless the user asks."
        } else {
            "The request was not sent: this conversation cannot accept it now."
        });
    }
    Ok(json!({ "sent": true, "title": title(&record) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_gives_the_visible_reply_and_the_errors_of_messages_newest_first() {
        let hidden = json!({ "type": "text", "text": "hidden", "synthetic": true });
        let messages = [
            json!({ "type": "assistant", "time": {}, "content": [{ "type": "text", "text": "still writing" }] }),
            json!({ "type": "idle", "outcome": "failed", "error": { "message": "Provider failed" } }),
            json!({ "type": "assistant", "time": { "completed": 2 }, "content": [{ "type": "tool" }, hidden] }),
            json!({ "type": "assistant", "time": { "completed": 1 }, "content": [{ "type": "text", "text": "Done." }] }),
        ];
        assert_eq!(last_reply(&messages).as_deref(), Some("Done."));
        assert_eq!(recent_errors(&messages), ["Provider failed"]);
    }
}
