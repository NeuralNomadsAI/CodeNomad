//! `tools.codenomad.direct` as this server gives it: the definition and input checks of the plugin over the same
//! `bridge` as the plugin's requests, with the plugin's words.
use axum::Json;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::model::{valid_mission_id, valid_thread_id, valid_token};
use crate::Shared;

const DEFINITION: &str = include_str!("../../../opencode-plugins/src/opencode/direct/tool.json");
/// As memory: a longer result would not fit the frame of the link and would close it for every tool.
const MAX_RESULT: usize = 512 * 1024;
/// The checks and the words below: keep in step with `opencode/direct/desktop-plugin.ts`.
const INVALID: &str = "Invalid direct message input. Use action 'publish' with text (and optional kind/title/label/choices/sourceRef/clientMessageId) or action 'read' (with optional threadId).";

pub fn definition() -> Value {
    serde_json::from_str(DEFINITION).expect("the shared tool definition")
}

/// The JSON the plugin returns, or its error. `reaches` is asked before a publication only: whether a `direct-probe`
/// would say that this server takes the conversation.
pub async fn call(
    app: &Shared,
    session: &str,
    input: &Value,
    cancel: CancellationToken,
    reaches: impl Future<Output = bool>,
) -> Result<String, String> {
    let (mode, command) = command(input)?;
    let one_thread = command.get("threadId").is_some();
    let done = tokio::select! {
        biased;
        // Dropped before the message is written: a cancelled publication is not made.
        _ = cancel.cancelled() => return Err("Cancelled".to_owned()),
        done = run(app, session, mode, command, reaches) => done,
    };
    let mut result = done.map_err(|message| {
        format!(
            "Direct channel unavailable: {message}. Continuing without CodeNomad direct channel does not block session or Mission execution."
        )
    })?;
    let mut text = result.to_string();
    if text.len() > MAX_RESULT && mode == "direct-publish" {
        // Written already: an error would have the agent publish it again.
        if let Some(thread) = result["thread"].as_object_mut() {
            thread.remove("messages");
        }
        text = result.to_string();
    }
    match text.len() > MAX_RESULT {
        false => Ok(text),
        true if one_thread => Err("The direct result is too large: this thread is too long to read.".to_owned()),
        true => Err("The direct result is too large. Read one thread by its threadId.".to_owned()),
    }
}

async fn run(
    app: &Shared,
    session: &str,
    mode: &str,
    command: Value,
    reaches: impl Future<Output = bool>,
) -> Result<Value, String> {
    // As the plugin, which first asks whether a server may take a publication.
    if mode == "direct-publish" && !reaches.await {
        return Err("No owning CodeNomad backend is reachable for this session".to_owned());
    }
    match super::bridge(app, mode, session, Some(command)).await {
        Ok(Json(mut body)) => Ok(body["result"].take()),
        Err((status, Json(body))) => {
            Err(body["error"].as_str().map_or_else(|| format!("HTTP {}", status.as_u16()), str::to_owned))
        }
    }
}

type Check = fn(&Value) -> bool;

/// An object with the required fields, and no other field than these, each as checked. None of them takes a null.
fn shaped(value: &Value, required: &[&str], fields: &[(&str, Check)]) -> bool {
    value.as_object().is_some_and(|object| {
        required.iter().all(|name| object.contains_key(*name))
            && object.iter().all(|(name, value)| fields.iter().any(|(field, check)| field == name && check(value)))
    })
}

/// A string of 1 to `most` UTF-16 units, as the plugin counts.
fn sized(value: &Value, most: usize) -> bool {
    value.as_str().is_some_and(|text| (1..=most).contains(&text.encode_utf16().count()))
}

fn choice(value: &Value) -> bool {
    let id: Check = |value| value.as_str().is_some_and(|id| valid_token(id, 64));
    shaped(value, &["id", "label"], &[("id", id), ("label", |value| sized(value, 120))])
}

/// What the plugin sends to the bridge for this input: its mode and command.
fn command(input: &Value) -> Result<(&'static str, Value), &'static str> {
    let mut command = input.clone();
    let action = command.as_object_mut().and_then(|command| command.remove("action"));
    let thread: Check = |value| value.as_str().is_some_and(valid_thread_id);
    let (mode, valid) = match action.as_ref().and_then(Value::as_str) {
        Some("read") => ("direct-read", shaped(&command, &[], &[("threadId", thread)])),
        Some("publish") => {
            let fields: [(&str, Check); 9] = [
                ("text", |value| sized(value, 4000)),
                ("kind", |value| matches!(value.as_str(), Some("info" | "update" | "question" | "decision"))),
                ("threadId", thread),
                ("title", |value| sized(value, 120)),
                ("label", |value| sized(value, 64)),
                ("missionId", |value| value.as_str().is_some_and(valid_mission_id)),
                ("choices", |value| value.as_array().is_some_and(|choices| choices.iter().all(choice))),
                ("sourceRef", |value| {
                    let part: Check = |value| sized(value, 128);
                    shaped(value, &["kind", "id"], &[("kind", part), ("id", part), ("version", part)])
                }),
                ("clientMessageId", |value| value.as_str().is_some_and(|id| valid_token(id, 128))),
            ];
            ("direct-publish", shaped(&command, &["text"], &fields))
        }
        _ => return Err(INVALID),
    };
    if !valid {
        return Err(INVALID);
    }
    if command["choices"].as_array().is_some_and(|choices| choices.len() > 8) {
        return Err("Invalid direct message input: at most 8 choices are allowed.");
    }
    Ok((mode, command))
}
