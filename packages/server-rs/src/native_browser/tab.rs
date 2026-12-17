mod actions;
mod command;
mod protocol;
#[cfg(test)]
mod tests;

use std::{cmp::Reverse, time::Duration};

use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) use self::protocol::{check_state, failure, key_refusal, matches_url};
use super::diagnostics::Diagnostics;
use crate::automation::browser::{native_preview, preview_command};

const PROBE: Duration = Duration::from_secs(5);
const COMMAND: Duration = Duration::from_secs(55);
const MAX_FILE_BYTES: usize = 5 * 1024 * 1024;
const URL_GUIDANCE: &str = "Pass a credential-free HTTP(S) URL as url.";

pub(super) struct Tab<'a> {
    session: &'a str,
    holds: &'a super::Holds,
    id: String,
    generation: u64,
    registration: Option<String>,
    target: Option<String>,
    window: Option<Uuid>,
    // Outer None refuses open; Some(None) names the native parent channel.
    open_window: Option<Option<Uuid>>,
    details: Value,
    diagnostics: Diagnostics,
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
            details: Value::Null,
            diagnostics: Diagnostics::default(),
        }
    }

    pub(super) async fn refresh(&mut self, owners: &[String]) {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let session = self.session;
        let order: Vec<_> = windows.iter().map(|(id, _)| *id).collect();
        let parent = legacy;
        let mut probes: FuturesUnordered<_> = windows
            .into_iter()
            .map(|(id, window)| (Some(id), Some(window)))
            .chain(parent.then_some((None, None)))
            .enumerate()
            .map(|(rank, (id, window))| async move {
                let result = if let Some(window) = &window {
                    window.call("browser.probe", json!({"sessionID":session,"workspaceIDs":owners}), PROBE).await
                } else {
                    native_preview("browser.probe", session, json!({"workspaceIDs":owners}), PROBE).await
                };
                (id, rank, window.map_or(0, |window| window.last_used()), result)
            })
            .collect();
        let mut next = None;
        let mut admitted = Vec::new();
        let mut missing_probe = false;
        let mut parent_admitted = false;
        while let Some((id, rank, last_used, result)) = probes.next().await {
            let Ok(value) = result else {
                missing_probe = true;
                continue;
            };
            match id {
                Some(id) if value["owns"] == true => admitted.push(id),
                None if value["owns"] != false => parent_admitted = true,
                _ => {}
            }
            if value["hasPreview"] == true || value["available"] == true {
                let available = value["available"] == true
                    && value["target"].as_str().is_some_and(|target| !target.is_empty() && target.len() <= 512);
                let priority = (available, value["activePreview"] == true, last_used, Reverse(rank));
                if next.as_ref().is_none_or(|(best, _, _)| priority > *best) {
                    next = Some((priority, id, value));
                }
            }
        }
        drop(probes);
        self.open_window = next.as_ref().map(|(_, id, _)| *id).or_else(|| {
            if missing_probe {
                return None;
            }
            order.into_iter().find(|id| admitted.contains(id)).map(Some).or_else(|| parent_admitted.then_some(None))
        });
        let Some(((true, ..), window, next)) = next else {
            self.target = None;
            self.window = None;
            return;
        };
        let registration = next["registration"].as_str();
        if self.registration.as_deref() != registration && self.registration.is_some()
            || self.target.is_some() && self.window != window
        {
            self.id = tab_id();
            // Diagnostic epochs and cursors are local to the preview process.
            self.diagnostics = Diagnostics::default();
            self.details = Value::Null;
            self.target = None;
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
        self.details["fileUpload"] = json!(next["fileUpload"] == true);
        self.details["proxied"] = next["proxied"].clone();
        for field in ["url", "title", "canGoBack", "canGoForward"] {
            if let Some(value) = next.get(field) {
                self.details[field] = value.clone();
            }
        }
    }

    fn supports_file_upload(&self) -> bool {
        self.window.is_some() && self.details["fileUpload"] == true
    }

    fn file_attachment_hint(&self, action: &Value) -> &'static str {
        if self.supports_file_upload()
            && self.details["proxied"] == false
            && action["tabID"].as_str().is_none_or(|id| id == self.id)
        {
            "If the page offers an <input type=file>, use files.upload with that input's ref. Otherwise attach the file manually."
        } else {
            "Attach the file manually in the preview."
        }
    }

    async fn dispatch(&self, command: Value, owners: &[String]) -> Result<Value, String> {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let opening = command["action"] == "open";
        let id = if opening {
            self.open_window.ok_or("Could not verify the session's preview owner. Reconnect its project and retry.")?
        } else {
            self.window
        };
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
                    "snapshot"
                        | "find"
                        | "evaluate"
                        | "screenshot"
                        | "console"
                        | "network.list"
                        | "network.get"
                        | "tabs.open"
                        | "navigate"
                        | "back"
                        | "forward"
                        | "reload"
                )
                .then_some(self.generation),
            )
        })
    }

    pub(super) fn retains(&self, claim: Claim) -> bool {
        self.target.is_some() && self.id == claim.0 && claim.1.is_none_or(|generation| generation == self.generation)
    }

    fn note_url(&mut self, value: &Value) {
        if let Some(url) = value["url"].as_str()
            && !url.is_empty()
        {
            self.details["url"] = json!(url);
        }
    }

    async fn pull_diagnostics(&mut self, owners: &[String]) -> Result<(), String> {
        for _ in 0..16 {
            let read =
                self.dispatch(json!({ "action": "diagnostics", "after": self.diagnostics.cursor }), owners).await?;
            if !self.diagnostics.ingest(&read) {
                continue;
            }
            if read["more"] != true {
                return Ok(());
            }
        }
        Ok(())
    }
}
