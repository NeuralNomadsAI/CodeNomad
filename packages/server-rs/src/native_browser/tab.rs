use std::time::Duration;

use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::automation::browser::{native_preview, preview_command};

const PROBE: Duration = Duration::from_secs(5);
const COMMAND: Duration = Duration::from_secs(55);

pub(super) struct Tab<'a> {
    session: &'a str,
    holds: &'a super::Holds,
    id: String,
    generation: u64,
    registration: Option<String>,
    target: Option<String>,
    window: Option<Uuid>,
    open_window: Option<Uuid>,
    ambiguous: bool,
    details: Value,
}

pub(super) struct Claim(String, Option<u64>);

fn tab_id() -> String {
    format!("tab_{}", Uuid::new_v4())
}

impl<'a> Tab<'a> {
    pub(super) fn new(session: &'a str, holds: &'a super::Holds) -> Self {
        Self {
            session,
            holds,
            id: tab_id(),
            generation: 0,
            registration: None,
            target: None,
            window: None,
            open_window: None,
            ambiguous: false,
            details: Value::Null,
        }
    }

    pub(super) async fn refresh(&mut self, owners: &[String]) {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let session = self.session;
        let mut order: Vec<_> = windows.iter().map(|(id, _)| *id).collect();
        let parent = legacy;
        let mut probes: FuturesUnordered<_> = windows
            .into_iter()
            .map(|(id, window)| (Some(id), Some(window)))
            .chain(parent.then_some((None, None)))
            .map(|(id, window)| async move {
                let result = if let Some(window) = window {
                    window.call("browser.probe", json!({"sessionID":session,"workspaceIDs":owners}), PROBE).await
                } else {
                    native_preview("browser.probe", session, json!({"workspaceIDs":owners}), PROBE).await
                };
                (id, result)
            })
            .collect();
        let mut next = None;
        let mut admitted = Vec::new();
        self.ambiguous = false;
        while let Some((id, result)) = probes.next().await {
            let Ok(value) = result else {
                continue;
            };
            if let Some(id) = id
                && value["owns"] == true
            {
                admitted.push(id);
            }
            if value["available"] == true
                && value["target"].as_str().is_some_and(|target| !target.is_empty() && target.len() <= 512)
            {
                if next.is_some() {
                    self.ambiguous = true;
                    next = None;
                    break;
                }
                next = Some((id, value));
            }
        }
        drop(probes);
        self.open_window = order.drain(..).find(|id| admitted.contains(id));
        let Some((window, next)) = next else {
            self.target = None;
            self.window = None;
            return;
        };
        let registration = next["registration"].as_str();
        if self.registration.as_deref() != registration && self.registration.is_some() {
            self.id = tab_id();
            self.details = Value::Null;
        }
        self.registration = registration.map(str::to_owned);
        self.window = window;
        let target = next["target"].as_str().unwrap();
        if self.target.as_deref() != Some(target) {
            self.generation += 1;
            self.target = Some(target.to_owned());
            self.details = Value::Null;
        }
        self.details["loading"] = json!(next["loading"] == true);
        for field in ["url", "title", "canGoBack", "canGoForward"] {
            if let Some(value) = next.get(field) {
                self.details[field] = value.clone();
            }
        }
    }

    async fn dispatch(&self, command: Value, owners: &[String]) -> Result<Value, String> {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let opening = command["action"] == "open";
        if self.ambiguous {
            return Err("Several visible previews match this session".into());
        }
        let id = if opening && self.target.is_none() { self.open_window } else { self.window };
        let chosen = id.and_then(|id| windows.iter().find(|(candidate, _)| *candidate == id));
        if let Some((_, window)) = chosen {
            let mut params = json!({"sessionID":self.session,"workspaceIDs":owners,"command": command});
            if !opening {
                params["target"] = json!(self.target);
            }
            return window.call("browser.execute", params, COMMAND).await;
        }
        if id.is_some() || !legacy {
            return Err("The owning browser window changed".into());
        }
        preview_command(self.session, command, self.target.as_deref(), owners, COMMAND).await
    }

    fn tab(&self) -> Value {
        json!({
            "id": self.id,
            "generation": self.generation,
            "url": self.details["url"].as_str().unwrap_or("about:blank").chars().take(16_384).collect::<String>(),
            "title": self.details["title"].as_str().unwrap_or("").chars().take(2048).collect::<String>(),
            "loading": self.details["loading"] == true,
            "canGoBack": self.details["canGoBack"] == true,
            "canGoForward": self.details["canGoForward"] == true,
        })
    }

    pub(super) fn state(&self) -> Value {
        if self.target.is_some() {
            json!({"tabs": [self.tab()], "focusedTabID": self.id})
        } else {
            json!({"tabs": [], "focusedTabID": null})
        }
    }

    pub(super) fn claim(&self, command: &Value, outcome: &Value) -> Option<Claim> {
        let kind = command["action"]["type"].as_str()?;
        (outcome["type"] == "success" && kind != "tabs.list").then(|| {
            Claim(
                self.id.clone(),
                matches!(
                    kind,
                    "snapshot" | "find" | "screenshot" | "tabs.open" | "navigate" | "back" | "forward" | "reload"
                )
                .then_some(self.generation),
            )
        })
    }

    pub(super) fn retains(&self, claim: Claim) -> bool {
        self.target.is_some() && self.id == claim.0 && claim.1.is_none_or(|generation| generation == self.generation)
    }

    pub(super) async fn run(&mut self, input: &Value, owners: &[String]) -> Value {
        let action = &input["action"];
        let Some(kind) = action["type"].as_str() else {
            return failure("operation_failed", "Invalid browser command.");
        };
        if input["inspect"] == true {
            return unsupported("target inspection");
        }
        let Some(fields) = fields(kind) else {
            return unsupported(kind);
        };
        if action.as_object().is_some_and(|action| {
            action.iter().any(|(key, value)| {
                !matches!(key.as_str(), "type" | "tabID")
                    && !fields.contains(&key.as_str())
                    && !value.is_null()
                    && !default_option(key, value)
            })
        }) {
            return unsupported(kind);
        }

        self.refresh(owners).await;
        if kind == "tabs.list" {
            return success(self.state());
        }
        if kind != "tabs.open" {
            if self.target.is_none() || action["tabID"].as_str().is_some_and(|id| id != self.id) {
                return failure(
                    "operation_failed",
                    "No matching tab is shown. Call browser.tabs.list({}) or browser.tabs.open({ url }).",
                );
            }
            if kind != "navigate" && input["generation"].as_u64().is_some_and(|n| n != self.generation) {
                return failure("document_changed", "The page changed before this action ran; take a new snapshot.");
            }
        }
        if kind == "tabs.focus" {
            return success(self.tab());
        }
        if kind == "wait" && action["condition"] == "delay" {
            tokio::time::sleep(Duration::from_millis(action["timeoutMs"].as_u64().unwrap_or(10_000).min(30_000))).await;
            return success(self.tab());
        }
        let Some(command) = command(kind, action) else {
            return unsupported(kind);
        };
        let response = self.dispatch(command, owners).await;
        let done = match response {
            Ok(value) => value,
            Err(message)
                if message.contains("not implemented")
                    || message.contains("not supported")
                    || message.contains("unavailable in WebKit") =>
            {
                return unsupported(kind);
            }
            Err(message) if message.contains("stale") || message.contains("changed") => {
                return failure("document_changed", &message);
            }
            Err(message) => return failure("operation_failed", &message),
        };
        if matches!(kind, "tabs.open" | "navigate" | "back" | "forward" | "reload") {
            self.refresh(owners).await;
            if self.target.is_none()
                || done["registration"].as_str() != self.registration.as_deref()
                || done["target"].as_str().is_some_and(|target| Some(target) != self.target.as_deref())
            {
                return failure("document_changed", "The preview that loaded is no longer shown.");
            }
            if kind == "tabs.open" {
                self.id = tab_id();
            }
        }
        if let Some(url) = done["url"].as_str()
            && (!matches!(kind, "tabs.open" | "navigate" | "back" | "forward" | "reload")
                || self.details["url"].is_null())
        {
            self.details["url"] = json!(url);
        }
        match kind {
            "snapshot" | "find" => {
                let content = done["snapshot"].as_str().unwrap_or("");
                let max_lines = action["maxLines"].as_u64().filter(|&n| n > 0).unwrap_or(u64::MAX) as usize;
                let max_chars = action["maxChars"].as_u64().filter(|&n| n > 0).unwrap_or(20_000).min(100_000) as usize;
                let short = content.lines().take(max_lines).collect::<Vec<_>>().join("\n");
                let mut units = 0;
                let short: String = short
                    .chars()
                    .take_while(|c| {
                        units += c.len_utf16();
                        units <= max_chars
                    })
                    .collect();
                success(
                    json!({ "tab": self.tab(), "truncated": done["collapsed"].as_bool().unwrap_or(false) || short.len() < content.trim_end_matches('\n').len(), "content": short }),
                )
            }
            "screenshot" => {
                let Some(data) = done["image"]["data"].as_str() else {
                    return failure("operation_failed", "The screenshot is unavailable.");
                };
                let bytes =
                    data.len() * 3 / 4 - data.bytes().rev().take_while(|&b| b == b'=').count().min(data.len() * 3 / 4);
                if bytes > 5 * 1024 * 1024 || done["image"]["mime"] != "image/png" {
                    return failure(
                        "operation_failed",
                        "The screenshot is unavailable or exceeds the 5 MiB file limit.",
                    );
                }
                json!({"type": "success", "result": {"value": {"tab": self.tab()}, "files": [
                    {"id": format!("file_{}", Uuid::new_v4()), "name": "screenshot.png", "mime": "image/png", "data": data}
                ]}})
            }
            _ => success(self.tab()),
        }
    }
}

fn fields(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "tabs.list" | "tabs.focus" | "back" | "forward" | "reload" | "screenshot" => &[],
        "tabs.open" | "navigate" => &["url"],
        "snapshot" => &["ref", "maxChars", "maxLines"],
        "find" => &["text", "maxChars", "maxLines"],
        "wait" => &["condition", "timeoutMs"],
        _ => return None,
    })
}

fn default_option(key: &str, value: &Value) -> bool {
    match key {
        "focus" => *value == true,
        "ignoreCache" | "interactive" | "boxes" | "fullPage" => *value == false,
        "format" => *value == "png",
        _ => false,
    }
}

fn command(kind: &str, action: &Value) -> Option<Value> {
    Some(match kind {
        "tabs.open" | "navigate" => {
            let url = action["url"].as_str()?;
            let parsed = reqwest::Url::parse(url).ok()?;
            if !matches!(parsed.scheme(), "http" | "https")
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return None;
            }
            json!({"action": if kind == "tabs.open" { "open" } else { kind }, "url": url})
        }
        "snapshot" | "find" => {
            let mut command = json!({"action": "snapshot"});
            if let Some(reference) = action["ref"].as_str() {
                command["ref"] = json!(reference.trim_start_matches('@'));
            }
            if kind == "find" {
                command["query"] = json!(action["text"].as_str()?);
            }
            command["budget"] = json!(action["maxChars"].as_u64().filter(|&n| n > 0).unwrap_or(20_000).min(100_000));
            command
        }
        "back" | "forward" | "reload" | "screenshot" => json!({"action": kind}),
        _ => return None,
    })
}

fn unsupported(action: &str) -> Value {
    failure("unsupported", &format!("{action} is not available in the CodeNomad browser."))
}

fn success(value: Value) -> Value {
    json!({"type": "success", "result": {"value": value, "files": []}})
}

pub(super) fn failure(code: &str, message: &str) -> Value {
    json!({"type": "failure", "code": code, "message": message.chars().take(2_000).collect::<String>()})
}
