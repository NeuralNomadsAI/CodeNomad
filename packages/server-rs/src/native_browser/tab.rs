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
    /// The workspace of the tab the conversation's last message came from, as read when the current command began.
    noted: Option<String>,
    // Outer None refuses open; Some(None) names the native parent channel.
    open_window: Option<Option<Uuid>>,
    details: Value,
    diagnostics: Diagnostics,
    // A child is addressable only under the same winning window and preview registration.
    opener: Option<String>,
    popups: Vec<Tab<'a>>,
    focused: Option<String>,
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
            noted: None,
            open_window: None,
            details: Value::Null,
            diagnostics: Diagnostics::default(),
            opener: None,
            popups: Vec::new(),
            focused: None,
        }
    }

    pub(super) async fn refresh(&mut self, owners: &[String]) {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let session = self.session;
        let wrote = |workspace: &str| self.noted.as_deref() == Some(workspace);
        let order: Vec<_> = windows.iter().map(|window| (window.id, wrote(&window.workspace))).collect();
        let parent = legacy;
        let mut probes: FuturesUnordered<_> = windows
            .into_iter()
            .map(|candidate| (Some(candidate.id), wrote(&candidate.workspace), candidate.local, Some(candidate.window)))
            .chain(parent.then_some((None, false, true, None)))
            .enumerate()
            .map(|(rank, (id, noted, local, window))| async move {
                let result = if let Some(window) = &window {
                    window.call("browser.probe", json!({"sessionID":session,"workspaceIDs":owners}), PROBE).await
                } else {
                    native_preview("browser.probe", session, json!({"workspaceIDs":owners}), PROBE).await
                };
                (id, rank, noted, (window.map_or(0, |window| window.last_used()), local), result)
            })
            .collect();
        let mut next = None;
        let mut admitted = Vec::new();
        let mut missing_probe = false;
        let mut parent_admitted = false;
        while let Some((id, rank, noted, used, result)) = probes.next().await {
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
                // The tab the user wrote from first, then the preview in front of the user, on whichever
                // computer; then where the agent last worked. This computer only breaks a tie.
                let priority = (available, noted, value["activePreview"] == true, used, Reverse(rank));
                if next.as_ref().is_none_or(|(best, _, _)| priority > *best) {
                    next = Some((priority, id, value));
                }
            }
        }
        drop(probes);
        // A page first opens in the tab the user wrote from, whatever the others already show.
        let writer = match &next {
            Some(((_, true, ..), id, _)) => Some(*id),
            _ => order.iter().find(|(id, noted)| *noted && admitted.contains(id)).map(|(id, _)| Some(*id)),
        };
        self.open_window = writer.or_else(|| next.as_ref().map(|(_, id, _)| *id)).or_else(|| {
            if missing_probe {
                return None;
            }
            let first = order.iter().map(|(id, _)| *id).find(|id| admitted.contains(id));
            first.map(Some).or_else(|| parent_admitted.then_some(None))
        });
        let Some(((true, ..), window, next)) = next else {
            self.target = None;
            self.popups.clear();
            self.focused = None;
            self.window = None;
            return;
        };
        if let Some(opener) = &self.opener {
            let child = next["popups"]
                .as_array()
                .and_then(|items| items.iter().find(|p| p["registration"].as_str() == self.registration.as_deref()));
            if self.window == window
                && next["registration"] == *opener
                && next["proxied"] == false
                && next["popupCapable"] == true
                && let Some(child) = child.filter(|c| valid_popup(c))
            {
                self.observe(window, child);
            } else {
                self.target = None;
            }
            return;
        }
        self.observe(window, &next);
        self.details["popupCapable"] = json!(next["popupCapable"] == true && next["proxied"] == false);
        let mut previous = std::mem::take(&mut self.popups);
        if self.details["popupCapable"] == true
            && let Some(registration) = self.registration.as_deref().filter(|r| !r.is_empty())
            && let Some(children) = next["popups"].as_array()
        {
            for child in children.iter().take(8).filter(|child| valid_popup(child)) {
                let key = child["registration"].as_str().unwrap();
                if key == registration || self.popups.iter().any(|p| p.registration.as_deref() == Some(key)) {
                    continue;
                }
                let mut popup = previous
                    .iter()
                    .position(|p| {
                        p.window == window
                            && p.opener.as_deref() == Some(registration)
                            && p.registration.as_deref() == Some(key)
                    })
                    .map(|i| previous.swap_remove(i))
                    .unwrap_or_else(|| Self::new(self.session, self.holds));
                popup.opener = Some(registration.to_owned());
                popup.observe(window, child);
                self.popups.push(popup);
            }
        }
    }

    fn observe(&mut self, window: Option<Uuid>, next: &Value) {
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
            && action["tabID"].as_str().is_none_or(|id| id == self.id || self.popups.iter().any(|p| p.id == id))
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
        let chosen = id.and_then(|id| windows.iter().find(|candidate| candidate.id == id));
        if let Some(super::Candidate { window, .. }) = chosen {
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
            let tabs: Vec<_> = std::iter::once(self).chain(&self.popups).map(Self::tab).collect();
            let focused = self.focused.as_ref().filter(|id| self.popups.iter().any(|p| &p.id == *id));
            json!({"tabs": tabs, "focusedTabID": focused.unwrap_or(&self.id)})
        } else {
            json!({"tabs": [], "focusedTabID": null})
        }
    }

    pub(super) fn claim(&self, command: &Value, outcome: &Value) -> Option<Claim> {
        if outcome["type"] != "success" {
            return None;
        }
        let kind = command["action"]["type"].as_str()?;
        if matches!(kind, "tabs.list" | "tabs.close") {
            return None;
        }
        let id = if kind == "tabs.open" {
            outcome["result"]["value"]["id"].as_str()
        } else {
            command["action"]["tabID"].as_str()
        };
        let page = match id {
            Some(id) if id == self.id => self,
            Some(id) => self.popups.iter().find(|p| p.id == id)?,
            None => self,
        };
        Some(Claim(
            page.id.clone(),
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
            .then_some(page.generation),
        ))
    }

    pub(super) fn retains(&self, claim: Claim) -> bool {
        std::iter::once(self).chain(&self.popups).any(|p| {
            p.target.is_some() && p.id == claim.0 && claim.1.is_none_or(|generation| generation == p.generation)
        })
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

fn valid_popup(page: &Value) -> bool {
    page["proxied"] == false
        && page["available"] == true
        && page["registration"].as_str().is_some_and(|id| {
            Uuid::parse_str(id).is_ok()
                && page["target"]
                    .as_str()
                    .and_then(|key| key.split_once(':'))
                    .is_some_and(|(key, revision)| key == id && revision.parse::<u64>().is_ok())
        })
}
