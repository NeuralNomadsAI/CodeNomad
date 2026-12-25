use std::time::{Duration, Instant};

use serde_json::{Value, json};
use uuid::Uuid;

use super::super::diagnostics::{Diagnostics, ResponseBodyPlan};
use super::command::{clean_ref, command, default_option, fields};
use super::protocol::{is_page_moved, map_error, success, unavailable, unsupported};
use super::{MAX_FILE_BYTES, Tab, URL_GUIDANCE, check_state, failure, key_refusal, matches_url, tab_id};

const MAX_WAIT_MS: u64 = 30_000;
const PAGE_WAIT_MS: u64 = 15_000;
const LOAD_POLL: Duration = Duration::from_millis(100);
const MAX_EVALUATION_BYTES: usize = 100 * 1024;
const PRESS_GUIDANCE: &str = "Use press for keys; use fill or fill_form to enter text.";

impl<'a> Tab<'a> {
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

    pub(in crate::native_browser) async fn run(&mut self, input: &Value, owners: &[String]) -> Value {
        // Read once: a message sent while this command runs moves the next one only.
        self.noted = self.holds.last_tabs.get(self.session);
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
        if kind == "tabs.open" {
            let focus = match action.get("focus") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(focus)) => *focus,
                Some(_) => return failure("operation_failed", "focus must be a boolean."),
            };
            // A child window only of a page in the view that opens; elsewhere this is a first opening there.
            if self.target.is_some() && self.details["popupCapable"] == true && self.open_window == Some(self.window) {
                let mut open = match command(kind, action, &Value::Null) {
                    Ok(command) => command,
                    Err(err) => return err,
                };
                open["action"] = json!("popup");
                open["focus"] = json!(focus);
                let result = match self.dispatch(open, owners).await {
                    Ok(done) => done,
                    Err(message) => return map_error(kind, &message),
                };
                self.refresh(owners).await;
                let Some(popup) = self.popups.iter().find(|p| {
                    result["registration"].as_str() == p.registration.as_deref()
                        && result["target"].as_str() == p.target.as_deref()
                }) else {
                    return failure(
                        "document_changed",
                        "The child browser window is no longer available. Call browser.tabs.list({}).",
                    );
                };
                if focus {
                    self.focused = Some(popup.id.clone());
                }
                return success(popup.tab());
            }
            let outcome = self.run_target(kind, input, owners).await;
            if outcome["type"] == "success" {
                self.focused = None;
            }
            return outcome;
        }
        if let Some(raw_tab_id) = action.get("tabID").filter(|v| !v.is_null()) {
            let Some(tab_id) = raw_tab_id.as_str() else {
                return failure(
                    "operation_failed",
                    "No matching tab is available. Call browser.tabs.list({}) or browser.tabs.open({ url }).",
                );
            };
            if let Some(index) = self.popups.iter().position(|p| p.id == tab_id) {
                if matches!(kind, "tabs.focus" | "tabs.close") {
                    let op = if kind == "tabs.close" { "close-popup" } else { "focus-popup" };
                    if let Err(message) = self.popups[index].dispatch(json!({"action": op}), owners).await {
                        return map_error(kind, &message);
                    }
                    if kind == "tabs.focus" {
                        let id = self.popups[index].id.clone();
                        let tab = self.popups[index].tab();
                        self.focused = Some(id);
                        return success(tab);
                    }
                    let closed = self.popups.remove(index).id;
                    if self.focused.as_deref() == Some(closed.as_str()) {
                        self.focused = None;
                    }
                    return success(self.state());
                }
                let outcome = self.popups[index].run_target(kind, input, owners).await;
                if self.popups[index].target.is_none() {
                    let closed = self.popups.remove(index).id;
                    if self.focused.as_deref() == Some(closed.as_str()) {
                        self.focused = None;
                    }
                }
                return outcome;
            }
            if self.target.is_none() || tab_id != self.id {
                return failure(
                    "operation_failed",
                    "No matching tab is available. Call browser.tabs.list({}) or browser.tabs.open({ url }).",
                );
            }
        }
        if kind == "tabs.close" {
            return unsupported(kind);
        }
        let outcome = self.run_target(kind, input, owners).await;
        if kind == "tabs.focus" && outcome["type"] == "success" {
            self.focused = None;
        }
        outcome
    }

    async fn run_target(&mut self, kind: &str, input: &Value, owners: &[String]) -> Value {
        let action = &input["action"];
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
                self.diagnostics.forget();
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
