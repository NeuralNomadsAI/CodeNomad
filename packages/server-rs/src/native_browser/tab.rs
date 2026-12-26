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
use super::{channel::Window, diagnostics::Diagnostics};
use crate::automation::browser::{native_preview, preview_command};

const PROBE: Duration = Duration::from_secs(5);
const COMMAND: Duration = Duration::from_secs(55);
const MAX_FILE_BYTES: usize = 5 * 1024 * 1024;
const URL_GUIDANCE: &str = "Pass a credential-free HTTP(S) URL as url.";
const MANUAL_ATTACHMENT: &str = "Attach the file manually in the preview.";
const NO_TAB: &str = "No matching tab is available: it may be closed or its window disconnected. Call browser.tabs.list({}) or browser.tabs.open({ url }).";

/// A conversation's browser: the page of every tab that holds it.
pub(super) struct Tab<'a> {
    session: &'a str,
    holds: &'a super::Holds,
    /// The agent's tab first, each page followed by its child windows; then, unlisted, the pages whose window
    /// did not answer.
    pages: Vec<Page<'a>>,
    // Outer None refuses open; Some(None) names the native parent channel.
    open_window: Option<Option<Uuid>>,
    focused: Option<String>,
}

/// One page of one tab. Its ID lasts as long as its registration, through a reconnection of the tab.
struct Page<'a> {
    session: &'a str,
    holds: &'a super::Holds,
    id: String,
    generation: u64,
    registration: Option<String>,
    /// The page's witness while its window reports it; a page without one is not listed.
    target: Option<String>,
    /// The witness of the document `generation` and `details` describe.
    document: Option<String>,
    window: Option<Uuid>,
    details: Value,
    diagnostics: Diagnostics,
    // The registration of the page a child window came from.
    opener: Option<String>,
}

pub(super) struct Claim(String, Option<u64>);

fn tab_id() -> String {
    format!("tab_{}", Uuid::new_v4())
}

async fn probe(session: &str, owners: &[String], window: Option<&Window>) -> Result<Value, String> {
    match window {
        Some(window) => window.call("browser.probe", json!({"sessionID":session,"workspaceIDs":owners}), PROBE).await,
        None => native_preview("browser.probe", session, json!({"workspaceIDs":owners}), PROBE).await,
    }
}

impl<'a> Tab<'a> {
    pub(super) fn new(session: &'a str, holds: &'a super::Holds) -> Self {
        Self { session, holds, pages: Vec::new(), open_window: None, focused: None }
    }

    pub(super) async fn refresh(&mut self, owners: &[String]) {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let noted = self.holds.last_tabs.get(self.session);
        let session = self.session;
        let mut probes: FuturesUnordered<_> = windows
            .into_iter()
            .map(|candidate| {
                let wrote = noted.as_deref() == Some(candidate.workspace.as_str());
                (Some(candidate.id), wrote, candidate.local, Some(candidate.window))
            })
            .chain(legacy.then_some((None, false, true, None)))
            .enumerate()
            .map(|(rank, (id, wrote, local, window))| async move {
                let result = probe(session, owners, window.as_deref()).await;
                (id, rank, wrote, (window.map_or(0, |window| window.last_used()), local), result)
            })
            .collect();
        let mut replies = Vec::new();
        let mut missing_probe = false;
        let mut writer_silent = false;
        while let Some((window, rank, wrote, used, result)) = probes.next().await {
            let Ok(value) = result else {
                missing_probe = true;
                writer_silent |= wrote;
                continue;
            };
            // A window admits the conversation by saying so; the native parent, unless it says otherwise.
            let admits = window.map_or(value["owns"] != false, |_| value["owns"] == true);
            let shown = available(&value);
            let held = shown || value["hasPreview"] == true;
            // The tab the user wrote from first, then the preview in front of the user, on whichever
            // computer; then where the agent last worked. This computer only breaks a tie.
            let wrote = wrote && (admits || held);
            let order = (wrote, shown, held, value["activePreview"] == true, used, Reverse(rank));
            replies.push((order, window, admits, value));
        }
        drop(probes);
        replies.sort_by_key(|reply| Reverse(reply.0));
        // A page first opens in the tab the user wrote from, whatever the others already show; nowhere else
        // while its window is there and does not answer.
        self.open_window = replies
            .iter()
            .find(|((wrote, _, held, ..), _, admits, _)| *wrote || *held || *admits && !missing_probe)
            .filter(|((wrote, ..), ..)| *wrote || !writer_silent)
            .map(|(_, window, ..)| *window);
        let mut previous = std::mem::take(&mut self.pages);
        for (_, window, _, value) in replies.iter().filter(|(.., value)| available(value)) {
            let capable = value["popupCapable"] == true && value["proxied"] == false;
            let Some(page) = self.adopt(&mut previous, *window, None, value) else { continue };
            page.details["popupCapable"] = json!(capable);
            if capable
                && let Some(opener) = page.registration.clone().filter(|r| !r.is_empty())
                && let Some(children) = value["popups"].as_array()
            {
                for child in children.iter().take(8).filter(|child| valid_popup(child)) {
                    self.adopt(&mut previous, *window, Some(&opener), child);
                }
            }
        }
        // A page whose window did not answer keeps its ID, unlisted, until that window or the reconnected
        // tab answers. Sixteen bounds what closed tabs leave behind; a page never reported leaves at once.
        let silent = |page: &Page| {
            page.generation > 0
                && replies
                    .iter()
                    .find(|(_, window, ..)| *window == page.window)
                    .is_none_or(|(.., value)| !available(value) && value["hasPreview"] == true)
        };
        self.pages.extend(previous.into_iter().filter(silent).take(16).map(|mut page| {
            page.target = None;
            page
        }));
    }

    /// Lists a reported page, with the ID it already had. Two holds can report the same one.
    fn adopt(
        &mut self,
        previous: &mut Vec<Page<'a>>,
        window: Option<Uuid>,
        opener: Option<&str>,
        value: &Value,
    ) -> Option<&mut Page<'a>> {
        let registration = value["registration"].as_str();
        if registration.is_some() && self.pages.iter().any(|p| p.registration.as_deref() == registration) {
            return None;
        }
        let known = previous.iter().position(|p| {
            p.opener.as_deref() == opener
                && p.registration.as_deref() == registration
                && (registration.is_some() || p.window == window)
        });
        let mut page = known.map_or_else(|| Page::new(self.session, self.holds), |at| previous.remove(at));
        page.opener = opener.map(str::to_owned);
        page.observe(window, value);
        self.pages.push(page);
        self.pages.last_mut()
    }

    /// The listed page named by `id`, else the agent's.
    fn at(&self, id: Option<&str>) -> Option<usize> {
        match id {
            Some(id) => self.pages.iter().position(|p| p.id == id && p.target.is_some()),
            None => (!self.pages.is_empty()).then_some(0),
        }
    }

    pub(super) fn state(&self) -> Value {
        let listed: Vec<_> = self.pages.iter().filter(|p| p.target.is_some()).collect();
        // Focus shows a child window of the agent's tab only.
        let focused = listed.first().map(|first| {
            let child = listed.iter().find(|p| p.window == first.window && Some(&p.id) == self.focused.as_ref());
            child.unwrap_or(first).id.as_str()
        });
        json!({"tabs": listed.iter().map(|p| p.tab()).collect::<Vec<_>>(), "focusedTabID": focused})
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
            Some(id) => self.pages.iter().find(|p| p.id == id)?,
            None => self.pages.first()?,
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
        self.pages.iter().any(|p| {
            p.target.is_some() && p.id == claim.0 && claim.1.is_none_or(|generation| generation == p.generation)
        })
    }
}

impl<'a> Page<'a> {
    fn new(session: &'a str, holds: &'a super::Holds) -> Self {
        Self {
            session,
            holds,
            id: tab_id(),
            generation: 0,
            registration: None,
            target: None,
            document: None,
            window: None,
            details: Value::Null,
            diagnostics: Diagnostics::default(),
            opener: None,
        }
    }

    /// Reads this page again from its own window.
    async fn refresh(&mut self, owners: &[String]) {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let channel = windows.into_iter().find(|c| Some(c.id) == self.window).map(|c| c.window);
        let reply = match channel {
            None if self.window.is_some() || !legacy => None,
            channel => probe(self.session, owners, channel.as_deref()).await.ok(),
        };
        let found = reply.as_ref().filter(|reply| available(reply)).and_then(|reply| match &self.opener {
            None => Some(reply),
            Some(opener) => reply["popups"]
                .as_array()
                .filter(|_| {
                    reply["registration"] == *opener && reply["proxied"] == false && reply["popupCapable"] == true
                })
                .and_then(|children| {
                    children.iter().find(|p| p["registration"].as_str() == self.registration.as_deref())
                })
                .filter(|child| valid_popup(child)),
        });
        match found {
            Some(next) => self.observe(self.window, next),
            None => self.target = None,
        }
    }

    fn observe(&mut self, window: Option<Uuid>, next: &Value) {
        let registration = next["registration"].as_str();
        if self.registration.as_deref() != registration && self.registration.is_some() {
            self.id = tab_id();
            // Diagnostic epochs and cursors are local to the preview process.
            self.diagnostics = Diagnostics::default();
            self.details = Value::Null;
            self.document = None;
        }
        self.registration = registration.map(str::to_owned);
        self.window = window;
        let target = next["target"].as_str().unwrap();
        self.target = Some(target.to_owned());
        if self.document != self.target {
            self.generation += 1;
            self.document.clone_from(&self.target);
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
        self.target.is_some() && self.window.is_some() && self.details["fileUpload"] == true
    }

    fn file_attachment_hint(&self) -> &'static str {
        if self.supports_file_upload() && self.details["proxied"] == false {
            "If the page offers an <input type=file>, use files.upload with that input's ref. Otherwise attach the file manually."
        } else {
            MANUAL_ATTACHMENT
        }
    }

    async fn dispatch(&self, command: Value, owners: &[String]) -> Result<Value, String> {
        let (windows, legacy) = self.holds.windows(self.session, owners);
        let chosen = windows.iter().find(|candidate| Some(candidate.id) == self.window);
        if let Some(super::Candidate { window, .. }) = chosen {
            let opening = command["action"] == "open";
            let mut params = json!({"sessionID":self.session,"workspaceIDs":owners,"command": command});
            if !opening {
                params["target"] = json!(self.target);
            }
            return window.call("browser.execute", params, COMMAND).await;
        }
        if self.window.is_some() || !legacy {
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

fn available(page: &Value) -> bool {
    page["available"] == true && page["target"].as_str().is_some_and(|target| !target.is_empty() && target.len() <= 512)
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
