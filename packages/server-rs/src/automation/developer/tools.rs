//! `inspect`, `act` (restart included) and `screenshot` as this server gives them to OpenCode: the choice of one
//! window per conversation, the words and the results.
use std::{
    collections::{HashMap, VecDeque},
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{Target, pins::SESSIONS};
use crate::{Shared, automation::actions};

const RANKS: [&str; 4] = ["visible", "open", "elsewhere", "unknown"];
const BAD_TARGET: &str = "Use a window identifier returned by inspect({targets:true})";
/// How long a restart is awaited, and between tries.
const RESTART_WAIT: Duration = Duration::from_secs(95);
const RETRY: Duration = Duration::from_millis(250);
const STALE: &str = "stale-inspection: A newer inspection selected the window";
const COLLAPSED: &str = "A line ending in (+N hidden) collapses that element: inspect its ref to expand it. (+N more) \
                         stands for omitted siblings: inspect their parent's ref, or use query to find them.";

/// The tool definitions. The three are listed together: acting and capturing need an inspection.
pub(crate) fn definitions() -> [Value; 3] {
    let source = include_str!("tools.json");
    let mut source: Value = serde_json::from_str(source).expect("shipped definitions");
    ["inspect", "act", "screenshot"].map(|name| source[name].take())
}

/// The window each conversation inspected, with the receipt to act on it.
pub(crate) struct Selections {
    /// With a sequence, orders the inspections of this server among themselves (`Pins::begin`).
    source: Uuid,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    sequence: u64,
    /// The newest choice of a window under way.
    choosing: HashMap<String, u64>,
    /// The latest inspection of each conversation, the oldest first and forgotten first, as pins are.
    inspected: VecDeque<(String, Inspected)>,
}

#[derive(Clone, PartialEq)]
struct Inspected {
    target: Target,
    pin: Option<String>,
}

impl Default for Selections {
    fn default() -> Self {
        Self { source: Uuid::new_v4(), state: Default::default() }
    }
}

impl Selections {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, session: &str) -> Option<Inspected> {
        let state = self.lock();
        state.inspected.iter().find(|(id, _)| id == session).map(|(_, inspected)| inspected.clone())
    }

    fn forget(&self, session: &str) {
        self.lock().inspected.retain(|(id, _)| id != session);
    }

    /// The user moved to another tab: neither an inspection nor a choice under way allows an action any more.
    pub(crate) fn follow(&self, session: &str) {
        self.lock().choosing.remove(session);
        self.forget(session);
    }

    fn choose<'a>(&'a self, session: &'a str) -> Choice<'a> {
        let mut state = self.lock();
        state.sequence += 1;
        let ticket = state.sequence;
        state.choosing.insert(session.to_owned(), ticket);
        Choice { selections: self, session, ticket }
    }
}

/// A choice of window under way, forgotten however it ends, a cancelled call included.
struct Choice<'a> {
    selections: &'a Selections,
    session: &'a str,
    ticket: u64,
}

impl Choice<'_> {
    fn order(&self) -> String {
        format!("{}/{}", self.selections.source, self.ticket)
    }

    fn newest(&self) -> bool {
        self.selections.lock().choosing.get(self.session) == Some(&self.ticket)
    }

    fn publish(&self, inspected: Inspected) -> bool {
        let mut state = self.selections.lock();
        let newest = state.choosing.get(self.session) == Some(&self.ticket);
        if newest {
            state.inspected.retain(|(id, _)| id != self.session);
            state.inspected.push_back((self.session.to_owned(), inspected));
            if state.inspected.len() > SESSIONS {
                state.inspected.pop_front();
            }
        }
        newest
    }
}

impl Drop for Choice<'_> {
    fn drop(&mut self) {
        let mut state = self.selections.lock();
        if state.choosing.get(self.session) == Some(&self.ticket) {
            state.choosing.remove(self.session);
        }
    }
}

/// Answers a call of `session` with the MCP content of its result, or the words of its error.
pub(crate) async fn call(
    app: &Shared,
    session: &str,
    name: &str,
    input: &Value,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    match name {
        "inspect" => inspect(app, session, input).await,
        "act" if input["action"] == "restart" => restart(app, session, cancel).await,
        "act" => on_inspected(app, session, actions::developer(input)?).await,
        "screenshot" => on_inspected(app, session, json!({ "action": "screenshot" })).await,
        _ => Err("Unknown tool".into()),
    }
}

async fn inspect(app: &Shared, session: &str, input: &Value) -> Result<Value, String> {
    let mut value = input.as_object().cloned().unwrap_or_default();
    let selector = value.get("target").map(|target| Target::parse(target).ok_or(BAD_TARGET)).transpose()?;
    let list = value.get("targets") == Some(&Value::Bool(true));
    let has_ref = value.contains_key("ref");
    if list && (selector.is_some() || has_ref || value.contains_key("query")) || selector.is_some() && has_ref {
        return Err("List targets or inspect a window; use a ref only in the inspected window".into());
    }
    value.insert("action".into(), "inspect".into());
    let command = actions::developer(&Value::Object(value))?;
    if list {
        return Ok(text(listing(&windows(app, session).await)));
    }
    let selections = &app.automation_selections;
    if command.get("ref").is_some() {
        let before = selections.get(session);
        let answer = on_inspected(app, session, command).await?;
        return if selections.get(session) == before { Ok(answer) } else { Err(STALE.into()) };
    }
    let choice = selections.choose(session);
    let order = choice.order();
    let body = json!({ "mode": "developer-execute", "sessionID": session, "command": command, "order": order });
    select(app, session, body, selector, &choice).await
}

/// On the window of the conversation's last inspection, with its receipt.
async fn on_inspected(app: &Shared, session: &str, command: Value) -> Result<Value, String> {
    let inspected = app
        .automation_selections
        .get(session)
        .ok_or("inspect-required: Run codenomad.inspect before acting on or restarting CodeNomad")?;
    let pin = inspected.pin.ok_or(
        "inspect-required: The backend did not return an inspection receipt; update CodeNomad and inspect again",
    )?;
    let body = json!({ "mode": "developer-execute", "sessionID": session, "command": command, "pin": pin });
    Ok(content(&execute(app, body).await?))
}

/// `restartDesktop`: the inspected application is relaunched once, then its successor is inspected.
async fn restart(app: &Shared, session: &str, cancel: &CancellationToken) -> Result<Value, String> {
    let selections = &app.automation_selections;
    let Some(Inspected { target, pin: Some(pin) }) = selections.get(session) else {
        return Err("inspect-required: Run codenomad.inspect before restarting CodeNomad".into());
    };
    let choice = selections.choose(session);
    selections.forget(session);
    let mut command = json!(target);
    command["restartId"] = json!(Uuid::new_v4());
    let body = json!({ "mode": "developer-restart", "sessionID": session, "command": command, "pin": pin });
    let (status, answer) = bridge(app, body).await;
    // Only the successor confirms, even when its predecessor acknowledged.
    if status == Status::OK || status == Status::BAD_GATEWAY && answer["code"] == "restart-outcome-unknown" {
        return successor(app, session, command, &choice, cancel).await;
    }
    // A refused restart can consume the receipt: the window is kept for a fresh inspection.
    if status == Status::CONFLICT && answer["error"].as_str().is_some_and(|error| !error.is_empty()) {
        choice.publish(Inspected { target, pin: None });
    }
    Err(failure("Native restart failed", status, &answer))
}

/// `waitForRestart`: asks for the relaunched window until it is inspected, its fate is known or the call is cancelled.
async fn successor(
    app: &Shared,
    session: &str,
    command: Value,
    choice: &Choice<'_>,
    cancel: &CancellationToken,
) -> Result<Value, String> {
    let done = |words: &str| -> Result<Value, String> { Ok(text(words.to_owned())) };
    let superseded = "CodeNomad restarted; the original inspection was not restored. Inspect again.";
    let order = choice.order();
    let deadline = Instant::now() + RESTART_WAIT;
    let mut restarted = false;
    while Instant::now() < deadline {
        let mut body =
            json!({ "mode": "developer-reconnect", "sessionID": session, "command": command, "order": order });
        if !choice.newest() {
            body["purpose"] = json!("confirm");
        }
        let asked = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("Cancelled".into()),
            asked = tokio::time::timeout_at(deadline, bridge(app, body)) => asked,
        };
        let Ok((status, mut answer)) = asked else { break };
        // `Reconnect::read` holds the window it names to what `isRestartSuccessor` asks.
        let target = serde_json::from_value::<Target>(answer["developerTarget"].take()).ok();
        if let Some(target) = target.filter(|_| status == Status::OK) {
            restarted = true;
            if answer["windowState"] == "superseded" || !choice.newest() {
                return done(superseded);
            }
            if answer["windowState"] == "missing" {
                return done("CodeNomad restarted, but the inspected window was not restored.");
            }
            let result = &answer["result"];
            let pin = result["pin"].as_str().filter(|pin| !pin.is_empty()).map(str::to_owned);
            let incarnate = command["windowInstance"].is_null() || target.window.window_instance.is_some();
            if answer["windowState"] == "inspected"
                && pin.is_some()
                && incarnate
                && target.window.matches(&result["context"])
            {
                return if choice.publish(Inspected { target, pin }) { Ok(content(result)) } else { done(superseded) };
            }
        }
        tokio::time::sleep(RETRY).await;
    }
    if restarted {
        done("CodeNomad restarted, but the inspected window could not be inspected again.")
    } else {
        Err("CodeNomad restart could not be confirmed. Inspect again before retrying.".into())
    }
}

/// A new inspection: of the named window, else of the last one inspected, else of the best one for this conversation.
async fn select(
    app: &Shared,
    session: &str,
    mut body: Value,
    selector: Option<Target>,
    choice: &Choice<'_>,
) -> Result<Value, String> {
    let target = match (selector, app.automation_selections.get(session)) {
        (Some(target), _) => {
            available(app, session, &target).await?;
            body["target"] = json!(target.selector());
            target
        }
        (None, Some(Inspected { target, pin: Some(pin) })) => {
            body["pin"] = json!(pin);
            target
        }
        (None, last) => {
            let target = match last {
                Some(last) => last.target,
                None => best(app, session).await?,
            };
            body["target"] = json!(target.selector());
            target
        }
    };
    if !choice.newest() {
        return Err(STALE.into());
    }
    let result = execute(app, body).await?;
    if !target.window.matches(&result["context"]) {
        return Err("target-gone: The inspection returned a different window; list the targets again".into());
    }
    let pin = result["pin"].as_str().filter(|pin| !pin.is_empty()).map(str::to_owned);
    if !choice.publish(Inspected { target, pin }) {
        return Err(STALE.into());
    }
    Ok(content(&result))
}

/// One request to the bridge: its status and body.
async fn bridge(app: &Shared, body: Value) -> (Status, Value) {
    let response = super::super::session(app.clone(), body).await;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap_or_default();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

async fn execute(app: &Shared, body: Value) -> Result<Value, String> {
    let (status, mut body) = bridge(app, body).await;
    if status == Status::OK {
        return Ok(body["result"].take());
    }
    Err(failure("Native automation failed", status, &body))
}

/// The words of an answer that is not a success.
fn failure(what: &str, status: Status, body: &Value) -> String {
    let message = body["error"]
        .as_str()
        .filter(|message| !message.is_empty())
        .map_or_else(|| format!("{what} ({})", status.as_u16()), str::to_owned);
    match body["code"].as_str() {
        Some(code) => format!("{code}: {message}"),
        None => message,
    }
}

async fn available(app: &Shared, session: &str, target: &Target) -> Result<(), String> {
    let probe = json!({
        "mode": "developer-probe", "sessionID": session, "purpose": "target", "target": target.selector(),
    });
    let (status, body) = bridge(app, probe).await;
    let found = serde_json::from_value::<Target>(body["result"].clone()).ok();
    if status == Status::OK && body["result"]["available"] == true && found.as_ref() == Some(target) {
        Ok(())
    } else {
        Err("target-gone: The selected window is unavailable; list the targets again".into())
    }
}

/// The windows this conversation can be shown in, each with its identifier. None when it has none to drive.
async fn windows(app: &Shared, session: &str) -> Vec<(String, Value)> {
    let probe = json!({ "mode": "developer-probe", "sessionID": session, "purpose": "targets" });
    let (status, mut body) = bridge(app, probe).await;
    let found = body["result"].take();
    let (Some(native), Some(run)) = (found["nativeIdentity"].as_str(), found["runId"].as_str()) else {
        return Vec::new();
    };
    if status != Status::OK || found["available"] != true {
        return Vec::new();
    }
    let rows = found["windows"].as_array().into_iter().flatten();
    rows.filter_map(|row| {
        let id = row["windowId"].as_str()?;
        row["session"].as_str().filter(|session| RANKS.contains(session))?;
        let instance = row["windowInstance"].as_str().map(|instance| format!("/{instance}")).unwrap_or_default();
        let own = || format!("{native}/{run}/{id}{instance}");
        Some((row["target"].as_str().map_or_else(own, str::to_owned), row.clone()))
    })
    .collect()
}

/// On the tab the last message came from; else where the conversation shows, else is open, on this computer
/// before another.
async fn best(app: &Shared, session: &str) -> Result<Target, String> {
    let windows = windows(app, session).await;
    let noted = app.native_browser.last_tabs.get(session);
    let rank = |row: &Value| {
        let elsewhere = noted.is_none() || row["workspaceId"].as_str() != noted.as_deref();
        let shown = RANKS.iter().position(|rank| row["session"] == *rank).unwrap_or(RANKS.len());
        (elsewhere, shown + if row["remote"] == true { RANKS.len() } else { 0 })
    };
    let Some((selector, chosen)) = windows.iter().min_by_key(|(_, row)| rank(row)) else {
        return Err("no-window: No ready CodeNomad window for this session".into());
    };
    let parse = |selector: &str| Target::parse(&json!(selector));
    let target = parse(selector).ok_or(BAD_TARGET)?;
    // Windows of one application share its run; the first is the main one.
    let another = windows.iter().any(|(selector, row)| {
        rank(row) == rank(chosen) && parse(selector).is_none_or(|other| other.run_id != target.run_id)
    });
    if another {
        return Err("ambiguous-target: Several CodeNomad windows match; choose one in inspect({targets:true})".into());
    }
    Ok(target)
}

/// `{"targets": [...]}` as `JSON.stringify(value, null, 2)` writes it, `target` first.
fn listing(windows: &[(String, Value)]) -> String {
    let rows: Vec<String> = windows
        .iter()
        .map(|(target, row)| {
            let others = row.as_object().into_iter().flatten().filter(|(key, _)| *key != "target");
            let fields = others.map(|(key, value)| format!("      {}: {value}", json!(key)));
            let first = format!("      \"target\": {}", json!(target));
            let fields: Vec<String> = std::iter::once(first).chain(fields).collect();
            format!("    {{\n{}\n    }}", fields.join(",\n"))
        })
        .collect();
    if rows.is_empty() {
        "{\n  \"targets\": []\n}".into()
    } else {
        format!("{{\n  \"targets\": [\n{}\n  ]\n}}", rows.join(",\n"))
    }
}

/// `formatBridgeResult`, as MCP content.
fn content(result: &Value) -> Value {
    if let Some(inspection) = inspection(result) {
        return text(inspection);
    }
    match result.get("image").filter(|image| !image.is_null()) {
        Some(image) => json!([
            { "type": "text", "text": "Captured the connected CodeNomad build." },
            { "type": "image", "data": image["data"], "mimeType": image["mime"] },
        ]),
        None => text(serde_json::to_string_pretty(result).unwrap_or_default()),
    }
}

fn text(text: String) -> Value {
    // OpenCode hands a script an object for a text that starts like JSON.
    let pad = if text.starts_with(['{', '[']) { " " } else { "" };
    json!([{ "type": "text", "text": format!("{pad}{text}") }])
}

/// `formatInspection`: an indented outline reads far cheaper than the same tree as indented JSON.
fn inspection(result: &Value) -> Option<String> {
    let snapshot = result["snapshot"].as_str()?;
    let target = result.get("target").filter(|target| !target.is_null())?;
    let context = result.get("context").filter(|context| !context.is_null())?;
    let diagnostics = result["diagnostics"].as_array()?;
    let js = |value: &Value| value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    let or_none = |value: &Value| if value.is_null() { "none".into() } else { js(value) };
    let named = |value: &Value| value.as_str().filter(|value| !value.is_empty()).map(str::to_owned);

    let mut window = format!("CodeNomad window {}", js(&context["windowId"]));
    if let Some(computer) = named(&result["computer"]) {
        window += &format!(" on another computer ({computer})");
    }
    if let Some(tab) = named(&context["tabId"]) {
        window += &format!(" · tab {tab}");
    }
    let (workspace, conversation) = (or_none(&context["instanceId"]), or_none(&context["sessionId"]));
    window += &format!(" · workspace {workspace} · conversation {conversation}");
    let title = format!("{} — {}", js(&target["title"]), js(&target["url"]));
    let mut lines = vec![window, title, String::new(), snapshot.to_owned()];
    if result["collapsed"].as_f64().is_some_and(|hidden| hidden > 0.0) {
        lines.extend([String::new(), COLLAPSED.into()]);
    }
    if !diagnostics.is_empty() {
        lines.extend([String::new(), "Runtime diagnostics:".into()]);
        lines.extend(diagnostics.iter().map(|item| format!("- {}: {}", js(&item["level"]), js(&item["text"]))));
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
