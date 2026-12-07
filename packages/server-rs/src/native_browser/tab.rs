use std::{
    cmp::Reverse,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use uuid::Uuid;

use super::diagnostics::{Diagnostics, ResponseBodyPlan};
use crate::automation::browser::{native_preview, preview_command};

const PROBE: Duration = Duration::from_secs(5);
const COMMAND: Duration = Duration::from_secs(55);
const MAX_WAIT_MS: u64 = 30_000;
const PAGE_WAIT_MS: u64 = 15_000;
const LOAD_POLL: Duration = Duration::from_millis(100);
const MAX_FILE_BYTES: usize = 5 * 1024 * 1024;
const MAX_SCRIPT_UNITS: usize = 100_000;
const MAX_EVALUATION_BYTES: usize = 100 * 1024;
const PRESS_GUIDANCE: &str = "Use press for keys; use fill or fill_form to enter text.";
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
    diagnostics_tab: String,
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
            diagnostics_tab: String::new(),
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
        if self.diagnostics_tab != self.id {
            self.diagnostics.forget();
            self.diagnostics_tab = self.id.clone();
        }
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

    async fn run_check(&mut self, target_ref: &str, wanted: bool, owners: &[String]) -> Value {
        let snap = match self.dispatch(json!({ "action": "snapshot", "ref": target_ref }), owners).await {
            Ok(v) => v,
            Err(msg) => return map_error("check", &msg),
        };
        self.note_url(&snap);
        let line = snap["snapshot"].as_str().unwrap_or("").lines().next().unwrap_or("");
        let Some(state) = check_state(line, target_ref) else {
            return failure("operation_failed", &format!("{target_ref} is not a checkbox or radio control"));
        };
        let native = match self.dispatch(json!({ "action": "checked", "ref": target_ref }), owners).await {
            Ok(v) => v["checked"].as_bool(),
            Err(msg) => return map_error("check", &msg),
        };
        let current = native.unwrap_or(state == "checked");
        if current == wanted {
            return success(self.tab());
        }
        let trimmed = line.trim_start();
        if (trimmed.starts_with("- radio ") || trimmed == "- radio") && !wanted {
            return failure(
                "operation_failed",
                "A selected radio button cannot be unchecked; check another option in its group.",
            );
        }
        if let Err(msg) =
            self.dispatch(json!({ "action": "click", "ref": target_ref, "noFilePicker": true }), owners).await
        {
            return map_error("check", &msg);
        }
        let after = match self.dispatch(json!({ "action": "snapshot", "ref": target_ref }), owners).await {
            Ok(v) => v,
            Err(msg) => return map_error("check", &msg),
        };
        self.note_url(&after);
        let after_line = after["snapshot"].as_str().unwrap_or("").lines().next().unwrap_or("");
        let after_state = check_state(after_line, target_ref);
        let after_native = if after_state.is_some() {
            match self.dispatch(json!({ "action": "checked", "ref": target_ref }), owners).await {
                Ok(v) => v["checked"].as_bool(),
                Err(msg) => return map_error("check", &msg),
            }
        } else {
            None
        };
        let kept = after_state
            .is_some_and(|st| after_native.map_or(st == if wanted { "checked" } else { "unchecked" }, |b| b == wanted));
        if !kept {
            return failure(
                "operation_failed",
                &format!(
                    "{target_ref} did not stay {}; the page kept its previous state.",
                    if wanted { "checked" } else { "unchecked" }
                ),
            );
        }
        success(self.tab())
    }

    async fn run_wait(&mut self, action: &Value, owners: &[String]) -> Value {
        let timeout_ms = action["timeoutMs"].as_u64().unwrap_or(10_000).min(MAX_WAIT_MS);
        let condition = action["condition"].as_str().unwrap_or("");
        let tab = self.id.clone();
        let started = Instant::now();
        let gone_err = || failure("operation_failed", "This tab is no longer available. Call browser.tabs.list({}).");

        match condition {
            "delay" => {
                tokio::time::sleep(Duration::from_millis(timeout_ms)).await;
                success(self.tab())
            }
            "load" => loop {
                self.refresh(owners).await;
                if self.target.is_none() || self.id != tab {
                    return gone_err();
                }
                if self.details["loading"] != true {
                    return success(self.tab());
                }
                if started.elapsed().as_millis() as u64 >= timeout_ms {
                    return failure("condition_unmet", "The page is still loading.");
                }
                tokio::time::sleep(LOAD_POLL).await;
            },
            "url" => {
                let pattern = action["url"].as_str().unwrap_or("");
                loop {
                    self.refresh(owners).await;
                    if self.target.is_none() || self.id != tab {
                        return gone_err();
                    }
                    let current = self.details["url"].as_str().unwrap_or("");
                    if !current.is_empty() && matches_url(current, pattern) {
                        return success(self.tab());
                    }
                    if started.elapsed().as_millis() as u64 >= timeout_ms {
                        return failure("condition_unmet", &format!("The address did not match {pattern} in time."));
                    }
                    tokio::time::sleep(LOAD_POLL).await;
                }
            }
            "text" | "textGone" => {
                let Some(text) = action["text"].as_str().filter(|t| !t.is_empty()) else {
                    return failure("operation_failed", "wait requires text.");
                };
                let gone = condition == "textGone";
                loop {
                    let elapsed = started.elapsed().as_millis() as u64;
                    let remaining = timeout_ms.saturating_sub(elapsed);
                    if self.target.is_none() {
                        return gone_err();
                    }
                    let step = json!({
                        "action": "wait",
                        "text": text,
                        "gone": gone,
                        "timeout": remaining.min(PAGE_WAIT_MS),
                        "literal": true,
                    });
                    match self.dispatch(step, owners).await {
                        Ok(done) => {
                            self.note_url(&done);
                            return success(self.tab());
                        }
                        Err(msg) => {
                            let moved = is_page_moved(&msg);
                            let timed_out =
                                msg.contains("did not appear within") || msg.contains("is still shown after");
                            if !moved && !timed_out {
                                return map_error("wait", &msg);
                            }
                            if started.elapsed().as_millis() as u64 >= timeout_ms {
                                return failure(
                                    "condition_unmet",
                                    if moved { "The page changed and the text did not appear in time." } else { &msg },
                                );
                            }
                            if moved {
                                tokio::time::sleep(LOAD_POLL).await;
                                self.refresh(owners).await;
                                if self.target.is_none() || self.id != tab {
                                    return gone_err();
                                }
                            }
                        }
                    }
                }
            }
            _ => unavailable("This wait condition", "Use load, url, text, textGone or delay."),
        }
    }

    pub(super) async fn run(&mut self, input: &Value, owners: &[String]) -> Value {
        let action = &input["action"];
        let Some(kind) = action["type"].as_str() else {
            return failure("operation_failed", "Invalid browser command.");
        };
        if input["inspect"] == true {
            return unsupported("target inspection");
        }
        if matches!(kind, "preview" | "navigate.path") {
            // OpenCode replaces `unsupported` for navigate.path with advice to retry by path.
            return failure(
                "preview_unavailable",
                &format!("Opening workspace files is not available in the CodeNomad browser. {URL_GUIDANCE}"),
            );
        }
        if kind == "files.drop" {
            self.refresh(owners).await;
            return unavailable("browser.files.drop", self.file_attachment_hint(action));
        }
        let Some(fields) = fields(kind) else {
            return unsupported(kind);
        };
        if let Some((key, _)) = action.as_object().and_then(|action| {
            action.iter().find(|(key, value)| {
                !matches!(key.as_str(), "type" | "tabID")
                    && !fields.contains(&key.as_str())
                    && !value.is_null()
                    && !default_option(key, value)
            })
        }) {
            let hint = match (kind, key.as_str()) {
                ("tabs.open", "focus") => "Omit focus: false. The preview opens without switching conversations.",
                ("tabs.open" | "navigate", _) => URL_GUIDANCE,
                ("click", _) => "Use click({tabID, ref}) for one left click.",
                ("press", _) => PRESS_GUIDANCE,
                ("snapshot", _) => "Use snapshot({tabID}) for the full outline or find to narrow by text.",
                ("screenshot", _) => {
                    "On Windows Rune, use screenshot({tabID}) for PNG. Use snapshot or find to inspect the page."
                }
                _ => "Omit this option; see the browser skill for the action's inputs.",
            };
            return unavailable(&format!("browser.{kind} with {key}"), hint);
        }

        self.refresh(owners).await;
        if kind == "tabs.list" {
            return success(self.state());
        }
        if kind != "tabs.open" {
            let tab_id = action["tabID"].as_str();
            if self.target.is_none()
                || tab_id.is_some_and(|id| id != self.id)
                || (kind == "evaluate" && tab_id.is_none())
            {
                return failure(
                    "operation_failed",
                    "No matching tab is available. Call browser.tabs.list({}) or browser.tabs.open({ url }).",
                );
            }
            if !matches!(kind, "navigate" | "wait")
                && input["generation"].as_u64().is_some_and(|n| n != self.generation)
            {
                return failure("document_changed", "The page changed before this action ran; take a new snapshot.");
            }
        }
        if kind == "tabs.focus" {
            return success(self.tab());
        }
        if kind == "wait" {
            return self.run_wait(action, owners).await;
        }
        if kind == "press" {
            let Some(chord) = action["key"].as_str().filter(|k| !k.is_empty()) else {
                return failure("operation_failed", &format!("press requires key. {PRESS_GUIDANCE}"));
            };
            if let Some(refusal) = key_refusal(chord) {
                return failure("operation_failed", refusal);
            }
        }
        if kind == "check" {
            let Some(target_ref) = action["ref"].as_str().map(clean_ref).filter(|r| !r.is_empty()) else {
                return failure("operation_failed", "check requires ref.");
            };
            let wanted = action["checked"].as_bool().unwrap_or(false);
            return self.run_check(target_ref, wanted, owners).await;
        }
        if kind == "fill_form" {
            let Some(items) = action["fields"].as_array() else {
                return failure("operation_failed", "fill_form requires fields.");
            };
            for field in items {
                let Some(target_ref) = field["ref"].as_str().map(clean_ref).filter(|r| !r.is_empty()) else {
                    return failure("operation_failed", "fill_form field requires ref.");
                };
                match field["type"].as_str() {
                    Some("text") => {
                        let text = field["value"].as_str().unwrap_or("");
                        match self
                            .dispatch(
                                json!({ "action": "type", "ref": target_ref, "text": text, "clear": true }),
                                owners,
                            )
                            .await
                        {
                            Ok(done) => self.note_url(&done),
                            Err(msg) => return map_error("fill_form", &msg),
                        }
                    }
                    Some("select") => {
                        let values: Vec<String> = field["values"]
                            .as_array()
                            .map(|arr| {
                                arr.iter().map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).collect()
                            })
                            .unwrap_or_default();
                        match self
                            .dispatch(
                                json!({ "action": "select", "ref": target_ref, "values": values, "byValue": true }),
                                owners,
                            )
                            .await
                        {
                            Ok(done) => self.note_url(&done),
                            Err(msg) => return map_error("fill_form", &msg),
                        }
                    }
                    Some("check") => {
                        let wanted = field["checked"].as_bool().unwrap_or(false);
                        let outcome = self.run_check(target_ref, wanted, owners).await;
                        if outcome["type"] == "failure" {
                            return outcome;
                        }
                    }
                    _ => return unavailable("This fill_form field type", "Use text, select or check."),
                }
            }
            return success(self.tab());
        }
        if kind == "scroll" {
            let x = action["deltaX"].as_f64().unwrap_or(0.0);
            let y = action["deltaY"].as_f64().unwrap_or(0.0);
            if !x.is_finite() || !y.is_finite() {
                return failure("operation_failed", "scroll delta must be finite.");
            }
            if x == 0.0 && y == 0.0 {
                return success(self.tab());
            }
        }
        if kind == "console" {
            if let Err(msg) = self.pull_diagnostics(owners).await {
                return map_error("console", &msg);
            }
            let level = action["level"].as_str();
            let limit = action["limit"].as_u64().map(|n| n as usize);
            let mut value = self.diagnostics.console(level, limit);
            value["tab"] = self.tab();
            return success(value);
        }
        if kind == "network.list" {
            if let Err(msg) = self.pull_diagnostics(owners).await {
                return map_error("network.list", &msg);
            }
            let url_contains = action["urlContains"].as_str();
            let resource = action["resourceType"].as_str();
            let limit = action["limit"].as_u64().map(|n| n as usize);
            let mut value = self.diagnostics.list(url_contains, resource, limit);
            value["tab"] = self.tab();
            return success(value);
        }
        if kind == "network.get" {
            if let Err(msg) = self.pull_diagnostics(owners).await {
                return map_error("network.get", &msg);
            }
            let Some(req_id) = action["id"].as_str().filter(|s| !s.is_empty()) else {
                return failure("operation_failed", "network.get requires id.");
            };
            let include_body = action["includeBody"].as_bool().unwrap_or(false);
            let include_response_body = action["includeResponseBody"].as_bool().unwrap_or(include_body);
            let max_body_chars = action["maxBodyChars"].as_u64().map(|n| n as usize);
            let (mut value, plan, max_chars) =
                match self.diagnostics.prepare_get(req_id, include_body, include_response_body, max_body_chars) {
                    Ok(prepared) => prepared,
                    Err(msg) => return failure("operation_failed", &msg),
                };
            let response_body = match plan {
                ResponseBodyPlan::Ready(body) => body,
                ResponseBodyPlan::Fetch { native_id, session_id } => {
                    let mut cmd = json!({ "action": "response-body", "request": native_id });
                    if let Some(session) = session_id {
                        cmd["session"] = json!(session);
                    }
                    match self.dispatch(cmd, owners).await {
                        Ok(raw) => Diagnostics::format_fetched_body(Some(&raw), max_chars),
                        Err(msg) if is_page_moved(&msg) => return map_error("network.get", &msg),
                        Err(_) => Diagnostics::format_fetched_body(None, max_chars),
                    }
                }
            };
            value["responseBody"] = response_body;
            value["tab"] = self.tab();
            return success(value);
        }

        // Only the hold channel can carry a full upload; older previews cannot receive it.
        if kind == "files.upload" && !self.supports_file_upload() {
            return unsupported(kind);
        }
        let command = match command(kind, action, &input["files"]) {
            Ok(command) => command,
            Err(err) => return err,
        };
        let prev_tab_id = self.id.clone();
        let response = self.dispatch(command, owners).await;
        let mut done = match response {
            Ok(value) => value,
            Err(message) if kind == "click" && message.contains("native file picker") => {
                return failure(
                    "operation_failed",
                    &format!(
                        "The native file picker is not available in the CodeNomad browser. {}",
                        self.file_attachment_hint(action)
                    ),
                );
            }
            Err(message) => return map_error(kind, &message),
        };
        if matches!(kind, "tabs.open" | "navigate" | "back" | "forward" | "reload") {
            self.target = None;
            self.refresh(owners).await;
            if self.target.is_none()
                || done["registration"].as_str() != self.registration.as_deref()
                || done["target"].as_str().is_some_and(|target| Some(target) != self.target.as_deref())
            {
                return failure("document_changed", "The preview that loaded is no longer available.");
            }
            if kind == "tabs.open" {
                self.id = tab_id();
            }
        } else if matches!(kind, "click" | "press" | "files.upload") && done["pageChanged"] == true {
            // Input that moved the page on (followed link, submitted form) succeeded (#1762).
            self.refresh(owners).await;
            if self.target.is_none() || self.id != prev_tab_id {
                return failure("operation_failed", "This tab is no longer available. Call browser.tabs.list({}).");
            }
            return success(self.tab());
        }
        if let Some(url) = done["url"].as_str()
            && (!matches!(kind, "tabs.open" | "navigate" | "back" | "forward" | "reload")
                || self.details["url"].is_null())
        {
            self.details["url"] = json!(url);
        }
        match kind {
            "evaluate" => {
                let Some(value) = done.get_mut("value").map(Value::take) else {
                    return failure("operation_failed", "The preview returned no JavaScript value.");
                };
                if value.to_string().len() > MAX_EVALUATION_BYTES {
                    return failure(
                        "operation_failed",
                        "The JavaScript result exceeds 100 KiB. Return a smaller value.",
                    );
                }
                success(json!({ "tab": self.tab(), "value": value }))
            }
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
                if bytes > MAX_FILE_BYTES || done["image"]["mime"] != "image/png" {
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

fn clean_ref(raw: &str) -> &str {
    raw.trim_start_matches('@')
}

fn fields(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "tabs.list" | "tabs.focus" | "back" | "forward" | "reload" | "screenshot" => &[],
        "tabs.open" | "navigate" => &["url"],
        "snapshot" => &["ref", "maxChars", "maxLines"],
        "find" => &["text", "maxChars", "maxLines"],
        "evaluate" => &["script", "expression", "code", "ref", "frameID"],
        "click" | "hover" => &["ref"],
        "files.upload" => &["ref", "paths"],
        "drag" => &["from", "to"],
        "fill" => &["ref", "text"],
        "fill_form" => &["fields"],
        "select" => &["ref", "values"],
        "check" => &["ref", "checked"],
        "press" => &["key"],
        "scroll" => &["deltaX", "deltaY"],
        "wait" => &["condition", "text", "url", "timeoutMs"],
        "console" => &["level", "limit"],
        "network.list" => &["urlContains", "resourceType", "limit"],
        "network.get" => &["id", "includeBody", "includeResponseBody", "maxBodyChars"],
        _ => return None,
    })
}

fn default_option(key: &str, value: &Value) -> bool {
    match key {
        "focus" => *value == true,
        "ignoreCache" | "interactive" | "boxes" | "fullPage" => *value == false,
        "format" => *value == "png",
        "button" => *value == "left",
        "count" => value.as_u64() == Some(1),
        "modifiers" => value.as_array().is_some_and(Vec::is_empty),
        _ => false,
    }
}

fn command(kind: &str, action: &Value, files: &Value) -> Result<Value, Value> {
    let req_ref = |field: &str, msg: &str| {
        action[field].as_str().map(clean_ref).filter(|r| !r.is_empty()).ok_or_else(|| failure("operation_failed", msg))
    };
    Ok(match kind {
        "tabs.open" | "navigate" => {
            let bad_url = || unavailable(&format!("browser.{kind} without an allowed URL"), URL_GUIDANCE);
            let url = action["url"].as_str().ok_or_else(bad_url)?;
            let parsed = reqwest::Url::parse(url).map_err(|_| bad_url())?;
            if !matches!(parsed.scheme(), "http" | "https")
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(bad_url());
            }
            json!({"action": if kind == "tabs.open" { "open" } else { kind }, "url": url})
        }
        "snapshot" | "find" => {
            let mut command = json!({"action": "snapshot"});
            if let Some(reference) = action["ref"].as_str() {
                command["ref"] = json!(clean_ref(reference));
            }
            if kind == "find" {
                let text = action["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| failure("operation_failed", "find requires text."))?;
                command["query"] = json!(text);
            }
            command["budget"] = json!(action["maxChars"].as_u64().filter(|&n| n > 0).unwrap_or(20_000).min(100_000));
            command
        }
        "back" | "forward" | "reload" | "screenshot" => json!({"action": kind}),
        "evaluate" => evaluate_command(action)?,
        "click" => json!({ "action": "click", "ref": req_ref("ref", "click requires ref.")?, "noFilePicker": true }),
        "files.upload" => {
            let reference = req_ref("ref", "files.upload requires a file input ref.")?;
            // OpenCode authorizes lexical and resolved paths, then reads regular files into
            // Command.files. Never open action.paths here: OpenCode may use a different filesystem.
            json!({"action": "upload", "ref": reference, "files": upload_files(&action["paths"], files)?})
        }
        "hover" => json!({ "action": "hover", "ref": req_ref("ref", "hover requires ref.")? }),
        "drag" => json!({
            "action": "drag",
            "ref": req_ref("from", "drag requires from and to.")?,
            "to": req_ref("to", "drag requires from and to.")?,
        }),
        "fill" => json!({
            "action": "type",
            "ref": req_ref("ref", "fill requires ref and text.")?,
            "text": action["text"].as_str().ok_or_else(|| failure("operation_failed", "fill requires ref and text."))?,
            "clear": true,
        }),
        "select" => {
            let reference = req_ref("ref", "select requires ref and values.")?;
            let values: Vec<String> = action["values"]
                .as_array()
                .ok_or_else(|| failure("operation_failed", "select requires ref and values."))?
                .iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                .collect();
            json!({
                "action": "select",
                "ref": reference,
                "values": values,
                "byValue": true,
            })
        }
        "press" => json!({
            "action": "press",
            "key": action["key"]
                .as_str()
                .filter(|k| !k.is_empty())
                .ok_or_else(|| failure("operation_failed", "press requires key."))?,
        }),
        "scroll" => json!({
            "action": "scroll",
            "delta": {
                "x": action["deltaX"].as_f64().unwrap_or(0.0),
                "y": action["deltaY"].as_f64().unwrap_or(0.0),
            }
        }),
        _ => return Err(unsupported(kind)),
    })
}

fn upload_files(paths: &Value, files: &Value) -> Result<Vec<Value>, Value> {
    let invalid = || failure("operation_failed", "OpenCode did not provide the requested upload files.");
    let paths = paths
        .as_array()
        .filter(|paths| (1..=8).contains(&paths.len()) && paths.iter().all(Value::is_string))
        .ok_or_else(invalid)?;
    let files = files.as_array().filter(|files| files.len() == paths.len()).ok_or_else(invalid)?;
    let mut remaining = MAX_FILE_BYTES;
    files
        .iter()
        .map(|file| {
            let name = file["name"].as_str().filter(|s| !s.is_empty() && s.len() <= 2_048).ok_or_else(invalid)?;
            let data = file["data"].as_str().ok_or_else(invalid)?;
            let too_large = || failure("operation_failed", "The selected upload files exceed 5 MiB in total.");
            if data.len() > remaining.div_ceil(3) * 4 {
                return Err(too_large());
            }
            let bytes = STANDARD.decode(data).map_err(|_| invalid())?.len();
            remaining = remaining.checked_sub(bytes).ok_or_else(too_large)?;
            Ok(json!({"name": name, "data": data}))
        })
        .collect()
}

fn evaluate_command(action: &Value) -> Result<Value, Value> {
    let mut script = None;
    for field in ["script", "expression", "code"] {
        if action[field].is_null() {
            continue;
        }
        let source = action[field]
            .as_str()
            .ok_or_else(|| failure("operation_failed", "evaluate requires a JavaScript string."))?;
        if script.is_some_and(|previous| previous != source) {
            return Err(failure(
                "operation_failed",
                "Conflicting script, expression or code. Pass one script to evaluate.",
            ));
        }
        script = Some(source);
    }
    let script = script.ok_or_else(|| failure("operation_failed", "evaluate requires script."))?;
    if script.encode_utf16().count() > MAX_SCRIPT_UNITS {
        return Err(failure("operation_failed", "The JavaScript script exceeds 100,000 UTF-16 code units."));
    }
    if !action["frameID"].is_null() {
        return Err(unavailable(
            "browser.evaluate with frameID",
            "In a direct Windows Rune (WebView2) preview, omit frameID to evaluate in the main page or on a ref. Use snapshot or find to inspect the page.",
        ));
    }
    let mut command = json!({ "action": "evaluate", "script": script });
    if !action["ref"].is_null() {
        let reference =
            action["ref"].as_str().ok_or_else(|| failure("operation_failed", "evaluate requires a valid ref."))?;
        let reference = reference.strip_prefix('@').unwrap_or(reference);
        let valid = reference.strip_prefix('e').is_some_and(|digits| {
            !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u64>().is_ok()
        });
        if !valid {
            return Err(failure(
                "operation_failed",
                "evaluate requires a valid ref. Use an element ref from a snapshot.",
            ));
        }
        command["ref"] = json!(reference);
    }
    Ok(command)
}

fn is_page_moved(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("changed")
        || lower.contains("navigation")
        || lower.contains("replaced")
        || lower.contains("stale")
        || lower.contains("no longer current")
}

fn map_error(kind: &str, message: &str) -> Value {
    if kind == "evaluate" && message.starts_with("Page JavaScript") {
        return failure("operation_failed", message);
    }
    if message.contains("Unknown or stale ref") {
        return failure("stale_ref", &format!("{message}. Take a new snapshot."));
    }
    if message.contains("not implemented")
        || message.contains("not supported")
        || message.contains("unavailable in WebKit")
        || message.contains("diagnostics are unavailable")
        || message.contains("does not support diagnostics")
    {
        return unsupported(kind);
    }
    if is_page_moved(message) {
        return failure("document_changed", message);
    }
    failure("operation_failed", message)
}

/// Reads a checkbox/radio control's checked attribute after `[target_ref]`, ignoring quoted text.
pub(super) fn check_state(line: &str, target_ref: &str) -> Option<&'static str> {
    let mut bare = String::with_capacity(line.len());
    let mut chars = line.chars();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == '"' {
                in_quotes = false;
                bare.push('"');
            }
        } else if ch == '"' {
            in_quotes = true;
            bare.push('"');
        } else {
            bare.push(ch);
        }
    }
    let marker = format!("[{target_ref}]");
    let at = bare.find(&marker)?;
    let attrs = &bare[at + marker.len()..];
    for token in attrs.split_whitespace() {
        match token {
            "checked=mixed" => return Some("checked=mixed"),
            "checked" => return Some("checked"),
            "unchecked" => return Some("unchecked"),
            _ => {}
        }
    }
    None
}

/// Refuses clipboard and context-menu keyboard shortcuts from agents (OpenCode's `agentKeyRefusal`).
pub(super) fn key_refusal(chord: &str) -> Option<&'static str> {
    let parts: Vec<&str> = if chord == "+" { vec!["+"] } else { chord.split('+').map(str::trim).collect() };
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let main = parts.last()?.to_ascii_lowercase();
    let mut ctrl_or_meta = false;
    let mut ctrl = false;
    let mut shift = false;
    for part in &parts[..parts.len() - 1] {
        match part.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "mod" => {
                ctrl = true;
                ctrl_or_meta = true;
            }
            "meta" | "cmd" | "command" => {
                ctrl_or_meta = true;
            }
            "shift" => {
                shift = true;
            }
            _ => {}
        }
    }
    let refused = (ctrl_or_meta && matches!(main.as_str(), "c" | "v" | "x"))
        || (main == "insert" && (shift || ctrl))
        || (shift && matches!(main.as_str(), "delete" | "del" | "f10"))
        || main == "contextmenu";
    refused.then_some(
        "Using clipboard or context-menu shortcuts is not available in the CodeNomad browser. Use fill or fill_form to enter text and snapshot to read page text.",
    )
}

/// OpenCode's URL wait pattern: globs (`*`) match the whole URL; plain text matches anywhere.
pub(super) fn matches_url(url: &str, pattern: &str) -> bool {
    if !pattern.contains('*') {
        return url.contains(pattern);
    }
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            parts.push(&pattern[start..i]);
            while i < bytes.len() && bytes[i] == b'*' {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&pattern[start..]);
    let first = parts.first().copied().unwrap_or("");
    let last = parts.last().copied().unwrap_or("");
    if !url.starts_with(first) || !url.ends_with(last) {
        return false;
    }
    let mut offset = first.len();
    for part in &parts[1..parts.len().saturating_sub(1)] {
        let Some(found) = url[offset..].find(part) else {
            return false;
        };
        offset += found + part.len();
    }
    offset + last.len() <= url.len()
}

fn unsupported(action: &str) -> Value {
    let hint = match action {
        "target inspection" => return unavailable(action, "Use snapshot or find to inspect the session's preview."),
        "evaluate" => {
            "Use snapshot or find to inspect the page. Evaluation requires a direct Windows Rune (WebView2) preview."
        }
        "files.upload" => "File upload requires Windows Rune (WebView2); use the file input ref.",
        "press" => "Native keyboard input requires Windows Rune (WebView2). Use snapshot or find to inspect the page.",
        "screenshot" => "PNG screenshots require Windows Rune (WebView2). Use snapshot or find to inspect the page.",
        "fill" | "fill_form" => "Native text entry requires Windows Rune (WebView2).",
        "tabs.close" => "Use the preview's own close control.",
        _ => {
            "Use tabs.list/open/focus, navigate, back, forward, reload, snapshot, find, screenshot, click, hover, drag, \
             fill, fill_form, select, check, press, scroll, wait, console or network (where supported)."
        }
    };
    unavailable(&format!("browser.{action}"), hint)
}

fn unavailable(action: &str, hint: &str) -> Value {
    failure("unsupported", &format!("{action} is not available in the CodeNomad browser. {hint}"))
}

fn success(value: Value) -> Value {
    json!({"type": "success", "result": {"value": value, "files": []}})
}

pub(super) fn failure(code: &str, message: &str) -> Value {
    json!({"type": "failure", "code": code, "message": message.chars().take(2_000).collect::<String>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_forwards_only_authorized_bytes_and_bounds_the_batch() {
        let action = json!({"ref":"@e4","paths":["../CV.pdf"]});
        let files = json!([{"id":"file_1","name":"CV.pdf","mime":"application/pdf","data":"YWJj"}]);
        assert_eq!(
            command("files.upload", &action, &files).unwrap(),
            json!({"action":"upload","ref":"e4","files":[{"name":"CV.pdf","data":"YWJj"}]})
        );
        assert!(command("files.upload", &action, &json!([])).is_err());
        assert!(command("files.upload", &action, &json!([{"name":"CV.pdf","data":"bad!"}])).is_err());
        let action = json!({"ref":"e4","paths":["one","two"]});
        let mut files = json!([
            {"name":"one","data":STANDARD.encode(vec![0; MAX_FILE_BYTES - 1])},
            {"name":"two","data":"YQ=="}
        ]);
        assert!(command("files.upload", &action, &files).is_ok());
        files[1]["data"] = json!("YWI=");
        assert!(command("files.upload", &action, &files).unwrap_err()["message"].as_str().unwrap().contains("5 MiB"));
        assert_eq!(map_error("files.upload", "File uploads are not supported on this platform")["code"], "unsupported");
    }

    #[test]
    fn evaluate_maps_the_native_action_and_aliases() {
        for field in ["script", "expression", "code"] {
            let mut action = json!({"type":"evaluate","tabID":"tab_test","ref":"@e4"});
            action[field] = json!("(element) => element.id");
            assert!(fields("evaluate").unwrap().contains(&field));
            assert_eq!(
                command("evaluate", &action, &Value::Null).unwrap(),
                json!({"action":"evaluate","script":"(element) => element.id","ref":"e4"})
            );
        }
        assert_eq!(
            command("evaluate", &json!({"script":"return 1"}), &Value::Null).unwrap(),
            json!({"action":"evaluate","script":"return 1"})
        );
        for action in [
            json!({}),
            json!({"script":1}),
            json!({"script":"x","code":"y"}),
            json!({"script":"x","ref":"@@e4"}),
            json!({"script":"x","ref":false}),
            json!({"script":"😀".repeat(50_001)}),
        ] {
            assert_eq!(command("evaluate", &action, &Value::Null).unwrap_err()["code"], "operation_failed");
        }
        assert!(command("evaluate", &json!({"script":"😀".repeat(50_000)}), &Value::Null).is_ok());
        let frame = command("evaluate", &json!({"script":"x","frameID":"frame-1"}), &Value::Null).unwrap_err();
        assert_eq!(frame["code"], "unsupported");
        let message = frame["message"].as_str().unwrap();
        assert!(message.contains("frameID is not available in the CodeNomad browser"));
        assert!(message.contains("omit frameID") && message.contains("Use snapshot or find"));
    }

    #[test]
    fn evaluate_formats_platform_and_proxy_refusals_but_preserves_exceptions() {
        for refusal in [
            "JavaScript evaluation is not supported on this platform",
            "This browser action is not supported on this platform",
            "JavaScript evaluation is not supported in proxied previews",
        ] {
            let result = map_error("evaluate", refusal);
            assert_eq!(result["code"], "unsupported");
            let message = result["message"].as_str().unwrap();
            assert!(message.contains("not available in the CodeNomad browser"));
            assert!(message.contains("snapshot or find") && message.contains("direct Windows Rune (WebView2)"));
        }
        let exception = "Page JavaScript threw an exception. Error: not supported after a navigation";
        assert_eq!(map_error("evaluate", exception), failure("operation_failed", exception));
    }
}
