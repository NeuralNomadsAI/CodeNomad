//! Multi-step semantic page engine for Rune's native browser previews.
//!
//! Runs on a background async task and sends atomic closed `PageOp` steps to the UI thread
//! without blocking the message loop. Only the session preview's evaluate action runs agent
//! JavaScript, and the host chooses every protocol method.
use std::future::Future;
use std::time::{Duration, Instant};

use codenomad_desktop_webview::{
    KeyboardEvent, MAX_SCRIPT_UNITS, PageArg, PageOp, PointerEvent, WheelEvent,
};
use serde_json::{Value, json};

use super::native_browser_keys::key_chord;

const VALUE_LIMIT: usize = 200;

pub(super) struct PageBegin {
    pub(super) url: String,
    pub(super) is_cdp: bool,
}

pub(super) trait PageRunner {
    fn begin(&mut self) -> impl Future<Output = Result<PageBegin, String>>;
    fn resolve_ref(&mut self, reference: &str) -> impl Future<Output = Result<u64, String>>;
    fn check(&mut self) -> impl Future<Output = Result<String, String>>;
    fn op(&mut self, op: PageOp) -> impl Future<Output = Result<Value, String>>;
    fn set_files(&mut self, node: u64, files: Value)
    -> impl Future<Output = Result<Value, String>>;
    fn snapshot(&mut self, command: Value) -> impl Future<Output = Result<Value, String>>;
    fn diagnostics(&mut self, after: u64) -> impl Future<Output = Result<Value, String>>;
    fn end(&mut self) -> impl Future<Output = ()>;
}

pub(super) fn is_page_action(action: &str) -> bool {
    matches!(
        action,
        "snapshot"
            | "screenshot"
            | "evaluate"
            | "click"
            | "upload"
            | "hover"
            | "drag"
            | "type"
            | "select"
            | "checked"
            | "scroll"
            | "press"
            | "wait"
            | "diagnostics"
            | "response-body"
    )
}

fn page_moved(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("changed")
        || lower.contains("stale")
        || lower.contains("no longer current")
        || lower.contains("navigation")
}

fn gone(reference: &str) -> String {
    format!("{reference} is no longer in the page; inspect again")
}

fn unconfirmed_target(reference: &str) -> String {
    format!("Cannot confirm the pointer target for {reference}; inspect again")
}

fn is_mutation(function: &str) -> Option<&'static str> {
    Some(match function {
        "programmatic-click" => "click",
        "option-click" => "option selection",
        "select" | "select-values" => "selection",
        "set-value" => "field update",
        "delete-selection" => "text deletion",
        "focus" => "focus change",
        "prepare" => "field preparation",
        _ => return None,
    })
}

fn page_error(reference: &str, description: &str) -> String {
    let first = description.lines().next().unwrap_or("");
    if let Some(rest) = first.split("codenomad:").nth(1) {
        let (code, detail) = match rest.split_once(':') {
            Some((c, d)) => (c, d),
            None => (rest, ""),
        };
        let detail_clipped: String = detail.chars().take(VALUE_LIMIT).collect();
        let quoted = json!(detail_clipped).to_string();
        return match code {
            "gone" => gone(reference),
            "not-select" => format!(
                "{reference} is not a native select; click it to open its menu, then click the option"
            ),
            "is-select" => format!(
                "Clicking the native select {reference} is not available in the CodeNomad browser. Use select with the exact HTML option values."
            ),
            "no-option" => {
                format!("No option {quoted} in {reference}; inspect it to see its options")
            }
            "options-changed" => {
                format!("The options of {reference} changed during focus; inspect again")
            }
            "option-disabled" => format!("Option {quoted} of {reference} is disabled"),
            "single" => format!("{reference} takes exactly one value"),
            "disabled" => format!("{reference} is disabled"),
            "readonly" => format!("{reference} is read-only"),
            "delete-refused" => format!("The page refused to delete the selection in {reference}"),
            "not-editable" => format!("{reference} is not a text field"),
            "not-text" => format!("{reference} is not a text field; use click"),
            "unfocusable" => format!(
                "{reference} cannot take focus (hidden, disabled or behind a dialog); reveal it, then inspect again"
            ),
            "invalid-value" => format!("{quoted} is not a valid value for {reference}"),
            "action-root" => "Page changed during action; inspect again".into(),
            "action-tab" => "The active tab changed during the action; inspect again".into(),
            "has-box" => format!("{reference} now has a box; inspect before clicking"),
            _ => format!(
                "The page rejected the action on {reference}: {}",
                first.chars().take(VALUE_LIMIT).collect::<String>()
            ),
        };
    }
    format!(
        "The page rejected the action on {reference}: {}",
        first.chars().take(VALUE_LIMIT).collect::<String>()
    )
}

fn is_modifier_key(key: &str) -> bool {
    matches!(key, "Alt" | "Control" | "Meta" | "Shift")
}

#[derive(Clone)]
enum HeldInput {
    Pointer {
        button: &'static str,
        x: f64,
        y: f64,
    },
    Key(KeyboardEvent),
}

struct Session<'a, R: PageRunner> {
    runner: &'a mut R,
    url: String,
    is_cdp: bool,
    input_delivered: bool,
    intercepting_files: bool,
    held: Vec<HeldInput>,
    last_pointer: Option<(f64, f64)>,
}

impl<R: PageRunner> Session<'_, R> {
    async fn upload(&mut self, command: &Value) -> Result<Value, String> {
        if !self.is_cdp {
            return Err("File uploads are not supported on this platform".into());
        }
        let reference = req_ref(command, "ref")?;
        let files = command["files"]
            .as_array()
            .filter(|files| (1..=8).contains(&files.len()))
            .ok_or("Upload requires one to eight files")?;
        let node = self.runner.resolve_ref(reference).await?;
        let input = self.runner.op(PageOp::DescribeFileInput { node }).await?;
        if input["fileInput"] != true {
            return Err(format!(
                "{reference} is not a file input. Take a new snapshot and use the file input ref."
            ));
        }
        if input["directory"] == true {
            return Err(format!(
                "{reference} requires a folder. Use a file input that accepts files."
            ));
        }
        if input["disabled"] == true {
            return Err(format!("{reference} is disabled."));
        }
        if files.len() > 1 && input["multiple"] != true {
            return Err(format!("{reference} only accepts one file."));
        }
        let sent = self.runner.set_files(node, command["files"].clone()).await;
        // A form can submit or navigate on `change` before CDP acknowledges the files.
        if sent.as_ref().is_err_and(|err| page_moved(err)) {
            return Err(format!(
                "The page changed during the upload to {reference}; the files may already be set or submitted. Take a new snapshot before uploading again."
            ));
        }
        sent?;
        self.input_delivered = true;
        self.checkpoint().await?;
        Ok(json!({ "url": self.url }))
    }

    async fn checkpoint(&mut self) -> Result<(), String> {
        self.url = self.runner.check().await?;
        Ok(())
    }

    async fn resolve_element(&mut self, reference: &str, node: u64) -> Result<String, String> {
        let res = self.runner.op(PageOp::Resolve { node }).await;
        let value = match res {
            Ok(v) => v,
            Err(err) if err.contains("not supported") || err.contains("changed") => {
                return Err(err);
            }
            Err(_) => return Err(gone(reference)),
        };
        self.checkpoint().await?;
        value["handle"]
            .as_str()
            .filter(|h| !h.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| gone(reference))
    }

    async fn call_on(
        &mut self,
        reference: &str,
        handle: &str,
        function: &'static str,
        args: Vec<PageArg>,
        by_value: bool,
    ) -> Result<Value, String> {
        let mutation = is_mutation(function);
        let result = self
            .runner
            .op(PageOp::Call {
                function,
                handle: Some(handle.to_owned()),
                args,
            })
            .await?;
        if let Some(exc) = result["exception"].as_str() {
            return Err(page_error(reference, exc));
        }
        let may_have_run =
            mutation.is_some() && (function != "option-click" || !result["value"].is_null());
        if let Err(err) = self.checkpoint().await {
            if function == "programmatic-click" && page_moved(&err) {
                self.input_delivered = true;
            }
            if may_have_run && function != "programmatic-click" {
                let kind = mutation.unwrap();
                return Err(format!(
                    "The {kind} was sent, but its result could not be confirmed; inspect before retrying."
                ));
            }
            return Err(err);
        }
        if !by_value {
            let Some(h) = result["handle"].as_str().filter(|h| !h.is_empty()) else {
                return Err(gone(reference));
            };
            return Ok(Value::String(h.to_owned()));
        }
        if matches!(function, "receives" | "receives-wheel") && result.get("value").is_none() {
            return Err(unconfirmed_target(reference));
        }
        Ok(result["value"].clone())
    }

    async fn aim(
        &mut self,
        reference: &str,
        node: u64,
        scroll: bool,
        wheel: bool,
    ) -> Result<Aim, String> {
        if scroll {
            if let Err(err) = self.runner.op(PageOp::ScrollIntoView { node }).await
                && (err.contains("not supported") || err.contains("changed"))
            {
                return Err(err);
            }
            self.checkpoint().await?;
        }
        let geom = self.runner.op(PageOp::Geometry { node }).await?;
        self.checkpoint().await?;
        let viewport = self.runner.op(PageOp::Viewport).await?;
        let quads = geom["quads"]
            .as_array()
            .ok_or_else(|| unconfirmed_target(reference))?;
        if quads.is_empty() {
            return Ok(Aim::NoBox);
        }
        let Some(quad) = quads.iter().find_map(|q| {
            let nums: Vec<f64> = q
                .as_array()?
                .iter()
                .map(Value::as_f64)
                .collect::<Option<_>>()?;
            (nums.len() == 8 && quad_area(&nums).is_finite() && quad_area(&nums) >= 1.0)
                .then_some(nums)
        }) else {
            return Ok(Aim::Unusable);
        };
        let vw = viewport["width"].as_f64().unwrap_or(0.0);
        let vh = viewport["height"].as_f64().unwrap_or(0.0);
        let min_x = quad[0].min(quad[2]).min(quad[4]).min(quad[6]).max(0.0);
        let max_x = quad[0].max(quad[2]).max(quad[4]).max(quad[6]).min(vw);
        let min_y = quad[1].min(quad[3]).min(quad[5]).min(quad[7]).max(0.0);
        let max_y = quad[1].max(quad[3]).max(quad[5]).max(quad[7]).min(vh);
        if max_x - min_x < 1.0 || max_y - min_y < 1.0 {
            return Ok(Aim::Unusable);
        }
        let point = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
        self.assert_receives(reference, node, point, wheel).await?;
        Ok(Aim::Point(point))
    }

    async fn assert_receives(
        &mut self,
        reference: &str,
        node: u64,
        point: (f64, f64),
        wheel: bool,
    ) -> Result<(), String> {
        let hit = self
            .runner
            .op(PageOp::HitTest {
                x: point.0.floor() as i64,
                y: point.1.floor() as i64,
            })
            .await?;
        self.checkpoint().await?;
        let hit_node = hit["node"]
            .as_u64()
            .filter(|&id| id != 0)
            .ok_or_else(|| unconfirmed_target(reference))?;
        if hit_node == node {
            return Ok(());
        }
        let target = self.resolve_element(reference, node).await?;
        let other = self.resolve_element(reference, hit_node).await?;
        let covered = self
            .call_on(
                reference,
                &target,
                if wheel { "receives-wheel" } else { "receives" },
                vec![PageArg::Handle(other)],
                true,
            )
            .await?;
        match covered {
            Value::Null => Ok(()),
            Value::String(blocker) => Err(format!(
                "{reference} is covered by {blocker}; close or move it first, then inspect again"
            )),
            _ => Err(unconfirmed_target(reference)),
        }
    }

    async fn enable_file_chooser_guard(&mut self) -> Result<(), String> {
        if self.is_cdp && !self.intercepting_files {
            self.runner
                .op(PageOp::SetFileChooserIntercept { enabled: true })
                .await?;
            self.intercepting_files = true;
        }
        Ok(())
    }

    async fn move_pointer(&mut self, (x, y): (f64, f64)) -> Result<(), String> {
        self.dispatch_pointer(PointerEvent {
            kind: "mouseMoved",
            x,
            y,
            button: None,
            buttons: None,
            click_count: None,
            modifiers: 0,
        })
        .await
    }

    async fn dispatch_pointer(&mut self, event: PointerEvent) -> Result<(), String> {
        let kind = event.kind;
        let x = event.x;
        let y = event.y;
        let button = event.button;
        self.runner.op(PageOp::Pointer(event)).await?;
        self.last_pointer = Some((x, y));
        match (kind, button) {
            ("mousePressed", Some(btn)) => {
                self.held
                    .retain(|h| !matches!(h, HeldInput::Pointer { button, .. } if *button == btn));
                self.held.push(HeldInput::Pointer { button: btn, x, y });
                self.input_delivered = true;
            }
            ("mouseReleased", Some(btn)) => {
                self.held
                    .retain(|h| !matches!(h, HeldInput::Pointer { button, .. } if *button == btn));
            }
            _ => {}
        }
        Ok(())
    }

    async fn dispatch_key(&mut self, event: KeyboardEvent) -> Result<(), String> {
        let down = matches!(event.kind, "keyDown" | "rawKeyDown");
        let up = event.kind == "keyUp";
        let is_main_down = down && !is_modifier_key(&event.key);
        let release = down.then(|| KeyboardEvent {
            kind: "keyUp",
            key: event.key.clone(),
            code: event.code.clone(),
            windows_virtual_key_code: event.windows_virtual_key_code,
            modifiers: 0,
            text: None,
            location: event.location,
        });
        let code = event.code.clone();
        self.runner.op(PageOp::Keyboard(event)).await?;
        if let Some(release_ev) = release {
            self.held
                .retain(|h| !matches!(h, HeldInput::Key(k) if k.code == code));
            self.held.push(HeldInput::Key(release_ev));
            if is_main_down {
                self.input_delivered = true;
            }
        } else if up {
            self.held
                .retain(|h| !matches!(h, HeldInput::Key(k) if k.code == code));
        }
        Ok(())
    }

    async fn cleanup(&mut self, page_changed: bool) {
        if !page_changed && !self.held.is_empty() {
            let held = std::mem::take(&mut self.held);
            for input in held.into_iter().rev() {
                let op = match input {
                    HeldInput::Pointer { button, x, y } => {
                        let (rx, ry) = self.last_pointer.unwrap_or((x, y));
                        PageOp::Pointer(PointerEvent {
                            kind: "mouseReleased",
                            x: rx,
                            y: ry,
                            button: Some(button),
                            buttons: Some(0),
                            click_count: Some(1),
                            modifiers: 0,
                        })
                    }
                    HeldInput::Key(ev) => PageOp::Keyboard(ev),
                };
                if let Err(err) = self.runner.op(op).await
                    && page_moved(&err)
                {
                    break;
                }
            }
        } else {
            self.held.clear();
        }
        let _ = self.runner.op(PageOp::ReleaseHandles).await;
        if self.intercepting_files {
            let _ = self
                .runner
                .op(PageOp::SetFileChooserIntercept { enabled: false })
                .await;
            self.intercepting_files = false;
        }
    }

    async fn click(&mut self, command: &Value) -> Result<Value, String> {
        let reference = req_ref(command, "ref")?;
        let node = self.runner.resolve_ref(reference).await?;
        let button = match command["button"].as_str().unwrap_or("left") {
            "right" => "right",
            _ => "left",
        };
        let buttons = if button == "right" { 2 } else { 1 };
        let no_file_picker = command["noFilePicker"] == true;
        self.enable_file_chooser_guard().await?;
        let element = self.resolve_element(reference, node).await?;
        if no_file_picker
            && self
                .call_on(reference, &element, "file-input", Vec::new(), true)
                .await?
                == true
        {
            return Err(format!(
                "{reference} opens a native file picker, which agent actions cannot use"
            ));
        }
        let selected = self
            .call_on(reference, &element, "option-click", Vec::new(), true)
            .await?;
        if selected.is_array() {
            return Ok(json!({ "url": self.url, "selected": selected }));
        }
        match self.aim(reference, node, true, false).await? {
            Aim::NoBox => {
                if button != "left" {
                    return Err(format!("{reference} has no visible box to {button}-click"));
                }
                self.call_on(reference, &element, "programmatic-click", Vec::new(), true)
                    .await?;
            }
            Aim::Point((x, y)) => {
                self.move_pointer((x, y)).await?;
                self.assert_receives(reference, node, (x, y), false).await?;
                self.dispatch_pointer(PointerEvent {
                    kind: "mousePressed",
                    x,
                    y,
                    button: Some(button),
                    buttons: Some(buttons),
                    click_count: Some(1),
                    modifiers: 0,
                })
                .await?;
                self.dispatch_pointer(PointerEvent {
                    kind: "mouseReleased",
                    x,
                    y,
                    button: Some(button),
                    buttons: Some(0),
                    click_count: Some(1),
                    modifiers: 0,
                })
                .await?;
                self.checkpoint().await?;
            }
            Aim::Unusable => {
                return Err(format!("{reference} has no visible box to click"));
            }
        }
        Ok(json!({ "url": self.url }))
    }

    async fn hover_target(&mut self, command: &Value) -> Result<Value, String> {
        let reference = req_ref(command, "ref")?;
        let node = self.runner.resolve_ref(reference).await?;
        self.enable_file_chooser_guard().await?;
        let Aim::Point(point) = self.aim(reference, node, true, false).await? else {
            return Err(format!("{reference} has no visible box to hover"));
        };
        self.move_pointer(point).await?;
        self.checkpoint().await?;
        Ok(json!({ "url": self.url }))
    }

    async fn drag(&mut self, command: &Value) -> Result<Value, String> {
        let from_ref = req_ref(command, "ref")?;
        let to_ref = req_ref(command, "to")?;
        let from_node = self.runner.resolve_ref(from_ref).await?;
        let to_node = self.runner.resolve_ref(to_ref).await?;
        self.enable_file_chooser_guard().await?;
        let Aim::Point(from) = self.aim(from_ref, from_node, false, false).await? else {
            return Err(format!("{from_ref} has no visible box to drag from"));
        };
        let Aim::Point(to) = self.aim(to_ref, to_node, false, false).await? else {
            return Err(format!("{to_ref} has no visible box to drag to"));
        };
        self.move_pointer(from).await?;
        self.assert_receives(from_ref, from_node, from, false)
            .await?;
        self.dispatch_pointer(PointerEvent {
            kind: "mousePressed",
            x: from.0,
            y: from.1,
            button: Some("left"),
            buttons: Some(1),
            click_count: Some(1),
            modifiers: 0,
        })
        .await?;
        const STEPS: usize = 10;
        for step in 1..=STEPS {
            let t = step as f64 / STEPS as f64;
            let x = from.0 + (to.0 - from.0) * t;
            let y = from.1 + (to.1 - from.1) * t;
            self.dispatch_pointer(PointerEvent {
                kind: "mouseMoved",
                x,
                y,
                button: Some("left"),
                buttons: Some(1),
                click_count: None,
                modifiers: 0,
            })
            .await?;
        }
        self.dispatch_pointer(PointerEvent {
            kind: "mouseReleased",
            x: to.0,
            y: to.1,
            button: Some("left"),
            buttons: Some(0),
            click_count: Some(1),
            modifiers: 0,
        })
        .await?;
        self.checkpoint().await?;
        Ok(json!({ "url": self.url }))
    }

    async fn type_text(&mut self, command: &Value) -> Result<Value, String> {
        let reference = req_ref(command, "ref")?;
        let text = command["text"]
            .as_str()
            .ok_or("type requires ref and text")?;
        let clear = command["clear"].as_bool().unwrap_or(true);
        let node = self.runner.resolve_ref(reference).await?;
        self.enable_file_chooser_guard().await?;
        let element = self.resolve_element(reference, node).await?;
        if let Err(err) = self.runner.op(PageOp::ScrollIntoView { node }).await
            && (err.contains("not supported") || err.contains("changed"))
        {
            return Err(err);
        }
        self.checkpoint().await?;
        let field = self
            .call_on(reference, &element, "field", Vec::new(), false)
            .await?;
        let field_handle = field.as_str().ok_or_else(|| gone(reference))?;
        let mode = self
            .call_on(
                reference,
                field_handle,
                "prepare",
                vec![PageArg::Bool(clear)],
                true,
            )
            .await?;
        let mode_str = mode.as_str().unwrap_or("insert");
        let sent = if mode_str == "value" || mode_str == "append" {
            self.call_on(
                reference,
                field_handle,
                "set-value",
                vec![
                    PageArg::String(text.to_owned()),
                    PageArg::Bool(mode_str == "append"),
                ],
                true,
            )
            .await?;
            true
        } else if !text.is_empty() {
            self.runner
                .op(PageOp::InsertText {
                    text: text.to_owned(),
                })
                .await?;
            self.checkpoint().await?;
            true
        } else if clear {
            self.call_on(
                reference,
                field_handle,
                "delete-selection",
                Vec::new(),
                true,
            )
            .await?;
            true
        } else {
            false
        };
        match self
            .call_on(reference, field_handle, "read-value", Vec::new(), true)
            .await
        {
            Ok(Value::String(value)) => Ok(json!({ "url": self.url, "value": value })),
            Ok(_) if !sent => Err("Invalid field value".into()),
            Err(err) if !sent => Err(err),
            _ => Err(
                "Text input was sent, but the field value could not be read; inspect before retrying."
                    .into(),
            ),
        }
    }

    async fn select(&mut self, command: &Value) -> Result<Value, String> {
        let reference = req_ref(command, "ref")?;
        let values: Vec<String> = command["values"]
            .as_array()
            .ok_or("select requires ref and values")?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let by_value = command["byValue"] == true;
        let node = self.runner.resolve_ref(reference).await?;
        self.enable_file_chooser_guard().await?;
        let element = self.resolve_element(reference, node).await?;
        let selected = self
            .call_on(
                reference,
                &element,
                if by_value { "select-values" } else { "select" },
                vec![PageArg::Strings(values)],
                true,
            )
            .await?;
        Ok(json!({ "url": self.url, "selected": selected }))
    }

    async fn checked(&mut self, command: &Value) -> Result<Value, String> {
        let reference = req_ref(command, "ref")?;
        let node = self.runner.resolve_ref(reference).await?;
        let element = self.resolve_element(reference, node).await?;
        let value = self
            .call_on(reference, &element, "checked-state", Vec::new(), true)
            .await?;
        let checked = value.as_bool();
        Ok(json!({ "url": self.url, "checked": checked }))
    }

    async fn evaluate(&mut self, command: &Value, deadline: Instant) -> Result<Value, String> {
        if !self.is_cdp {
            return Err("JavaScript evaluation is not supported on this platform".into());
        }
        if !command["frameID"].is_null() {
            return Err("frameID is not supported in this preview; omit it".into());
        }
        let script = command["script"]
            .as_str()
            .ok_or("evaluate requires script")?;
        if script.encode_utf16().count() > MAX_SCRIPT_UNITS {
            return Err("The JavaScript script exceeds 100,000 UTF-16 code units".into());
        }
        let handle = if command["ref"].is_null() {
            None
        } else {
            let reference = req_ref(command, "ref")?;
            let node = self.runner.resolve_ref(reference).await?;
            Some(self.resolve_element(reference, node).await.map_err(|err| {
                if err == gone(reference) {
                    "Unknown or stale ref in this preview".into()
                } else {
                    err
                }
            })?)
        };
        let mut result = self
            .runner
            .op(PageOp::Evaluate {
                script: script.to_owned(),
                handle,
                deadline,
            })
            .await?;
        self.checkpoint().await?;
        if let Some(error) = result["error"].as_str() {
            return Err(error.to_owned());
        }
        let value = result
            .get_mut("value")
            .map(Value::take)
            .ok_or("The preview returned no JavaScript value")?;
        Ok(json!({ "url": self.url, "value": value }))
    }

    async fn scroll(&mut self, command: &Value) -> Result<Value, String> {
        let (dx, dy) = if let Some(delta) = command.get("delta").and_then(Value::as_object) {
            (
                delta.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                delta.get("y").and_then(Value::as_f64).unwrap_or(0.0),
            )
        } else {
            let amount = command["amount"].as_f64().unwrap_or(600.0);
            match command["direction"].as_str() {
                Some("up") => (0.0, -amount),
                Some("down") => (0.0, amount),
                Some("left") => (-amount, 0.0),
                Some("right") => (amount, 0.0),
                _ => return Err("scroll requires delta or direction".into()),
            }
        };
        if !dx.is_finite() || !dy.is_finite() {
            return Err("scroll delta must be finite".into());
        }
        let point = if let Some(reference) = command["ref"].as_str().filter(|r| !r.is_empty()) {
            let node = self.runner.resolve_ref(reference).await?;
            let Aim::Point(point) = self.aim(reference, node, true, true).await? else {
                return Err(format!("{reference} has no visible box to scroll"));
            };
            self.move_pointer(point).await?;
            self.assert_receives(reference, node, point, true).await?;
            point
        } else {
            let viewport = self.runner.op(PageOp::Viewport).await?;
            let point = (
                viewport["width"].as_f64().unwrap_or(0.0) / 2.0,
                viewport["height"].as_f64().unwrap_or(0.0) / 2.0,
            );
            self.move_pointer(point).await?;
            point
        };
        self.runner
            .op(PageOp::Wheel(WheelEvent {
                x: point.0,
                y: point.1,
                delta_x: dx,
                delta_y: dy,
                modifiers: 0,
            }))
            .await?;
        self.checkpoint().await?;
        Ok(json!({ "url": self.url }))
    }

    async fn press_key(&mut self, command: &Value) -> Result<Value, String> {
        let chord = command["key"]
            .as_str()
            .filter(|k| !k.is_empty())
            .ok_or("press requires key")?;
        let events = key_chord(chord)?;
        self.enable_file_chooser_guard().await?;
        if let Some(reference) = command["ref"].as_str().filter(|r| !r.is_empty()) {
            let node = self.runner.resolve_ref(reference).await?;
            let element = self.resolve_element(reference, node).await?;
            self.call_on(reference, &element, "focus", Vec::new(), true)
                .await?;
        }
        for event in events {
            self.dispatch_key(event).await?;
        }
        self.checkpoint().await?;
        let active = self
            .runner
            .op(PageOp::Call {
                function: "active-element",
                handle: None,
                args: Vec::new(),
            })
            .await;
        let focused = match active {
            Ok(val) if val["handle"].is_string() => {
                let handle = val["handle"].as_str().unwrap();
                match self
                    .call_on("the focused element", handle, "describe", Vec::new(), true)
                    .await
                {
                    Ok(v) => v.as_str().map(str::to_owned),
                    Err(err) if page_moved(&err) => return Err(err),
                    Err(_) => None,
                }
            }
            Err(err) if page_moved(&err) => return Err(err),
            _ => None,
        };
        let mut out = json!({ "url": self.url });
        if let Some(focused) = focused {
            out["focused"] = json!(focused);
        }
        Ok(out)
    }

    async fn wait(&mut self, command: &Value, expires: Instant) -> Result<Value, String> {
        let text = command["text"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or("wait requires text")?;
        let gone = command["gone"] == true;
        let literal = command["literal"] == true;
        let timeout_ms = command["timeout"].as_u64().unwrap_or(5_000).min(15_000);
        let started = Instant::now();
        loop {
            let root = self
                .runner
                .op(PageOp::Call {
                    function: "document-root",
                    handle: None,
                    args: Vec::new(),
                })
                .await?;
            self.checkpoint().await?;
            let found = if let Some(handle) = root["handle"].as_str() {
                self.call_on(
                    "the page",
                    handle,
                    if literal {
                        "body-text-includes"
                    } else {
                        "contains"
                    },
                    vec![PageArg::String(text.to_owned())],
                    true,
                )
                .await?
                    == true
            } else {
                false
            };
            let waited_ms = started.elapsed().as_millis() as u64;
            if found != gone {
                return Ok(json!({ "url": self.url, "found": found, "waitedMs": waited_ms }));
            }
            if waited_ms >= timeout_ms || Instant::now() >= expires {
                return Err(if gone {
                    format!("{text:?} is still shown after {timeout_ms} ms")
                } else {
                    format!("{text:?} did not appear within {timeout_ms} ms")
                });
            }
            let remaining = timeout_ms.saturating_sub(waited_ms).min(200);
            let until_expiry = expires
                .saturating_duration_since(Instant::now())
                .as_millis() as u64;
            let sleep_ms = remaining.min(until_expiry);
            if sleep_ms > 0 {
                crate::platform::sleep(Duration::from_millis(sleep_ms)).await;
            }
        }
    }
}

enum Aim {
    Point((f64, f64)),
    NoBox,
    Unusable,
}

fn quad_area(quad: &[f64]) -> f64 {
    let mut sum = 0.0;
    for i in 0..4 {
        let next = (i + 1) % 4;
        sum += quad[i * 2] * quad[next * 2 + 1] - quad[next * 2] * quad[i * 2 + 1];
    }
    sum.abs() / 2.0
}

fn req_ref<'a>(command: &'a Value, field: &str) -> Result<&'a str, String> {
    command[field]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing required {field}"))
}

pub(super) async fn execute<R: PageRunner>(
    runner: &mut R,
    command: &Value,
    expires: Instant,
) -> Result<Value, String> {
    let action = command["action"]
        .as_str()
        .ok_or("Invalid browser command")?;
    let begin = runner.begin().await?;
    let mut session = Session {
        runner,
        url: begin.url,
        is_cdp: begin.is_cdp,
        input_delivered: false,
        intercepting_files: false,
        held: Vec::new(),
        last_pointer: None,
    };

    let result = match action {
        "snapshot" => session.runner.snapshot(command.clone()).await,
        "screenshot" => session
            .runner
            .op(PageOp::Screenshot)
            .await
            .map(|raw| json!({ "image": raw["image"], "url": session.url })),
        "diagnostics" => {
            let after = command["after"].as_u64().unwrap_or(0);
            session.runner.diagnostics(after).await
        }
        "response-body" => {
            let request = command["request"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("response-body requires request")?
                .to_owned();
            let frame_session = command["session"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            session
                .runner
                .op(PageOp::ResponseBody {
                    request,
                    session: frame_session,
                })
                .await
        }
        "click" => session.click(command).await,
        "upload" => session.upload(command).await,
        "hover" => session.hover_target(command).await,
        "drag" => session.drag(command).await,
        "type" => session.type_text(command).await,
        "select" => session.select(command).await,
        "checked" => session.checked(command).await,
        "evaluate" => session.evaluate(command, expires).await,
        "scroll" => session.scroll(command).await,
        "press" => session.press_key(command).await,
        "wait" => session.wait(command, expires).await,
        _ => Err("This browser action is not implemented by the Rune preview host".into()),
    };

    let page_changed = result.as_ref().is_err_and(|err| page_moved(err));
    let delivered = session.input_delivered;
    let url = session.url.clone();
    session.cleanup(page_changed).await;
    session.runner.end().await;

    match result {
        Ok(value) => Ok(value),
        // Input that moved the page on (followed link, submitted form) succeeded.
        Err(err)
            if matches!(action, "click" | "press" | "upload") && delivered && page_moved(&err) =>
        {
            Ok(json!({ "url": url, "pageChanged": true }))
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, VecDeque};

    #[derive(Clone, Copy, Debug)]
    enum ClickScene {
        Clear,
        Child,
        Covered,
        CoveredOnHover,
        HitTestFailed,
        NoHit,
        MissingVerdict,
        BlockerGone,
    }

    impl ClickScene {
        fn reply(self, op: &PageOp, hovered: bool) -> Result<Value, String> {
            Ok(match op {
                PageOp::Resolve { node: 20 } if matches!(self, Self::BlockerGone) => {
                    return Err("No node with given id".into());
                }
                PageOp::Resolve { node } => json!({"handle": format!("h{node}")}),
                PageOp::Call {
                    function: "file-input",
                    ..
                } => json!({"value": false}),
                PageOp::Call {
                    function: "receives",
                    ..
                } => match self {
                    Self::Child => json!({"value": null}),
                    Self::MissingVerdict => json!({}),
                    _ => json!({"value": "button B"}),
                },
                PageOp::Call { .. } => json!({"value": null}),
                PageOp::Geometry { .. } => json!({"quads": [[10, 10, 30, 10, 30, 30, 10, 30]]}),
                PageOp::Viewport => json!({"width": 100, "height": 100}),
                PageOp::HitTest { .. } => match self {
                    Self::HitTestFailed => return Err("Browser preview operation failed".into()),
                    Self::NoHit => json!({}),
                    Self::Clear => json!({"node": 10}),
                    Self::CoveredOnHover if !hovered => json!({"node": 10}),
                    _ => json!({"node": 20}),
                },
                _ => json!({}),
            })
        }
    }

    struct MockRunner {
        is_cdp: bool,
        click_scene: Option<ClickScene>,
        url: String,
        refs: HashMap<String, u64>,
        ops: Vec<PageOp>,
        responses: VecDeque<Result<Value, String>>,
        upload: Option<(u64, Value)>,
        check_errors: VecDeque<Result<String, String>>,
        ended: bool,
    }

    impl MockRunner {
        fn new(is_cdp: bool) -> Self {
            Self {
                is_cdp,
                click_scene: None,
                url: "https://example.test/".into(),
                refs: HashMap::from([("e1".into(), 10), ("e2".into(), 20)]),
                ops: Vec::new(),
                responses: VecDeque::new(),
                upload: None,
                check_errors: VecDeque::new(),
                ended: false,
            }
        }

        fn push_ok(&mut self, value: Value) {
            self.responses.push_back(Ok(value));
        }

        fn push_err(&mut self, msg: &str) {
            self.responses.push_back(Err(msg.into()));
        }
    }

    impl PageRunner for MockRunner {
        async fn begin(&mut self) -> Result<PageBegin, String> {
            Ok(PageBegin {
                url: self.url.clone(),
                is_cdp: self.is_cdp,
            })
        }

        async fn resolve_ref(&mut self, reference: &str) -> Result<u64, String> {
            self.refs
                .get(reference.trim_start_matches('@'))
                .copied()
                .ok_or_else(|| "Unknown or stale ref in this preview".into())
        }

        async fn check(&mut self) -> Result<String, String> {
            self.check_errors
                .pop_front()
                .unwrap_or_else(|| Ok(self.url.clone()))
        }

        async fn op(&mut self, op: PageOp) -> Result<Value, String> {
            self.ops.push(op);
            if let Some(scene) = self.click_scene {
                let hovered = self
                    .ops
                    .iter()
                    .any(|op| matches!(op, PageOp::Pointer(event) if event.kind == "mouseMoved"));
                return scene.reply(self.ops.last().unwrap(), hovered);
            }
            self.responses.pop_front().unwrap_or_else(|| Ok(json!({})))
        }

        async fn set_files(&mut self, node: u64, files: Value) -> Result<Value, String> {
            self.upload = Some((node, files));
            Ok(json!({}))
        }

        async fn snapshot(&mut self, _command: Value) -> Result<Value, String> {
            Ok(json!({ "snapshot": "- button \"Go\" [e1]", "collapsed": false, "url": self.url }))
        }

        async fn diagnostics(&mut self, after: u64) -> Result<Value, String> {
            Ok(
                json!({ "epoch": "1:1", "events": [], "next": after, "lost": {"messages":0,"requests":0}, "lostRequests": [], "more": false, "contexts": [] }),
            )
        }

        async fn end(&mut self) {
            self.ended = true;
        }
    }

    #[test]
    fn upload_targets_the_snapshotted_file_input_and_refuses_other_controls() {
        crate::platform::block_on(async {
            let files = json!([{"name":"CV.pdf","data":"YWJj"},{"name":"note.txt","data":""}]);
            let command = json!({"action":"upload","ref":"e1","files":files});
            let expires = Instant::now() + Duration::from_secs(5);
            let mut mock = MockRunner::new(true);
            mock.push_ok(json!({"fileInput":true,"multiple":true}));
            execute(&mut mock, &command, expires).await.unwrap();
            assert!(matches!(
                mock.ops.first(),
                Some(PageOp::DescribeFileInput { node: 10 })
            ));
            assert_eq!(mock.upload, Some((10, files)));

            for (supported, input, reason) in [
                (true, json!({"fileInput":false}), "not a file input"),
                (true, json!({"fileInput":true}), "only accepts one file"),
                (
                    true,
                    json!({"fileInput":true,"directory":true}),
                    "requires a folder",
                ),
                (
                    true,
                    json!({"fileInput":true,"disabled":true}),
                    "is disabled",
                ),
                (false, json!({}), "not supported"),
            ] {
                let mut mock = MockRunner::new(supported);
                mock.push_ok(input);
                assert!(
                    execute(&mut mock, &command, expires)
                        .await
                        .unwrap_err()
                        .contains(reason)
                );
                assert!(mock.upload.is_none());
            }
        });
    }

    #[test]
    fn evaluate_uses_a_live_element_and_releases_it_without_delivering_input() {
        crate::platform::block_on(async {
            let mut mock = MockRunner::new(true);
            let expires = Instant::now() + Duration::from_secs(2);
            let command = json!({"action":"evaluate","ref":"e1","script":"e => e.id"});
            mock.push_ok(json!({ "handle": "h1" }));
            mock.push_ok(json!({ "value": null }));
            let output = execute(&mut mock, &command, expires).await.unwrap();
            assert_eq!(output, json!({ "url": mock.url, "value": null }));
            assert_eq!(
                mock.ops,
                [
                    PageOp::Resolve { node: 10 },
                    PageOp::Evaluate {
                        script: "e => e.id".into(),
                        handle: Some("h1".into()),
                        deadline: expires,
                    },
                    PageOp::ReleaseHandles,
                ]
            );
            assert!(mock.ended);

            let mut stale = MockRunner::new(true);
            stale.refs.clear();
            assert_eq!(
                execute(&mut stale, &command, expires).await.unwrap_err(),
                "Unknown or stale ref in this preview"
            );
            assert_eq!(stale.ops, [PageOp::ReleaseHandles]);
        });
    }

    #[test]
    fn evaluate_discards_a_result_if_the_document_changes_and_refuses_webkit() {
        crate::platform::block_on(async {
            let command = json!({"action":"evaluate","script":"await document.title"});
            let expires = Instant::now() + Duration::from_secs(2);
            let mut changed = MockRunner::new(true);
            changed.push_ok(json!({ "value": "A" }));
            changed.check_errors.push_back(Err("Page changed".into()));
            assert_eq!(
                execute(&mut changed, &command, expires).await.unwrap_err(),
                "Page changed"
            );
            assert!(matches!(
                changed.ops.as_slice(),
                [
                    PageOp::Evaluate { handle: None, .. },
                    PageOp::ReleaseHandles
                ]
            ));

            let mut webkit = MockRunner::new(false);
            assert!(
                execute(&mut webkit, &command, expires)
                    .await
                    .unwrap_err()
                    .contains("not supported")
            );
            assert_eq!(webkit.ops, [PageOp::ReleaseHandles]);
        });
    }

    #[test]
    fn clicking_native_select_points_to_exact_option_values() {
        let error = page_error("e1", "Error: codenomad:is-select");
        assert!(error.contains("not available in the CodeNomad browser"));
        assert!(error.contains("select with the exact HTML option values"));
    }

    #[test]
    fn click_refuses_file_input_and_restores_file_chooser_guard() {
        crate::platform::block_on(async {
            let mut mock = MockRunner::new(true);
            mock.push_ok(json!({})); // SetFileChooserIntercept(true)
            mock.push_ok(json!({ "handle": "h1" })); // Resolve(10)
            mock.push_ok(json!({ "value": true })); // file-input -> true
            let err = execute(
                &mut mock,
                &json!({ "action": "click", "ref": "e1", "noFilePicker": true }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
            assert!(err.contains("native file picker"));
            assert!(mock.ended);
            assert!(matches!(
                mock.ops.last(),
                Some(PageOp::SetFileChooserIntercept { enabled: false })
            ));
        });
    }

    #[test]
    fn click_that_follows_a_link_after_press_reports_page_changed() {
        crate::platform::block_on(async {
            let mut mock = MockRunner::new(true);
            mock.push_ok(json!({})); // SetFileChooserIntercept(true)
            mock.push_ok(json!({ "handle": "h1" })); // Resolve(10)
            mock.push_ok(json!({ "value": false })); // file-input
            mock.push_ok(json!({ "value": null })); // option-click
            mock.push_ok(json!({})); // ScrollIntoView
            mock.push_ok(json!({ "quads": [[10.0, 10.0, 90.0, 10.0, 90.0, 50.0, 10.0, 50.0]] })); // Geometry
            mock.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
            mock.push_ok(json!({ "node": 10 })); // HitTest matches target
            mock.push_ok(json!({})); // mouseMoved
            mock.push_ok(json!({ "node": 10 })); // still the target after hover
            mock.push_ok(json!({})); // mousePressed -> input_delivered = true
            mock.push_err("Browser preview target changed"); // mouseReleased sees navigation
            let result = execute(
                &mut mock,
                &json!({ "action": "click", "ref": "e1", "noFilePicker": true }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
            assert_eq!(result["pageChanged"], true);
            assert!(mock.ended);
            assert!(matches!(
                mock.ops.last(),
                Some(PageOp::SetFileChooserIntercept { enabled: false })
            ));
        });
    }

    #[test]
    fn click_only_presses_a_confirmed_target() {
        crate::platform::block_on(async {
            for (scene, allowed) in [
                (ClickScene::Clear, true),
                (ClickScene::Child, true),
                (ClickScene::Covered, false),
                (ClickScene::CoveredOnHover, false),
                (ClickScene::HitTestFailed, false),
                (ClickScene::NoHit, false),
                (ClickScene::MissingVerdict, false),
                (ClickScene::BlockerGone, false),
            ] {
                let mut mock = MockRunner::new(true);
                mock.click_scene = Some(scene);
                let result = execute(
                    &mut mock,
                    &json!({"action":"click","ref":"e1","noFilePicker":true}),
                    Instant::now() + Duration::from_secs(5),
                )
                .await;
                let presses = mock
                    .ops
                    .iter()
                    .filter(|op| match op {
                        PageOp::Pointer(event) => event.kind == "mousePressed",
                        PageOp::Call { function, .. } => *function == "programmatic-click",
                        _ => false,
                    })
                    .count();
                assert_eq!(presses, usize::from(allowed), "{scene:?}");
                assert_eq!(result.is_ok(), allowed, "{scene:?}: {result:?}");
                assert!(mock.ended);
            }
        });
    }

    #[test]
    fn click_refuses_covered_element_and_stale_ref() {
        crate::platform::block_on(async {
            let mut stale = MockRunner::new(true);
            let err = execute(
                &mut stale,
                &json!({ "action": "click", "ref": "e999" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
            assert!(err.contains("Unknown or stale ref"));

            let mut covered = MockRunner::new(true);
            covered.push_ok(json!({})); // SetFileChooserIntercept(true)
            covered.push_ok(json!({ "handle": "h1" })); // Resolve(10)
            covered.push_ok(json!({ "value": null })); // option-click
            covered.push_ok(json!({})); // ScrollIntoView
            covered.push_ok(json!({ "quads": [[10.0, 10.0, 90.0, 10.0, 90.0, 50.0, 10.0, 50.0]] })); // Geometry
            covered.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
            covered.push_ok(json!({ "node": 99 })); // HitTest hits blocker
            covered.push_ok(json!({ "handle": "h1" })); // Resolve(10)
            covered.push_ok(json!({ "handle": "h99" })); // Resolve(99)
            covered.push_ok(json!({ "value": "div \"Modal\"" })); // receives -> blocker
            let err = execute(
                &mut covered,
                &json!({ "action": "click", "ref": "e1" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
            assert!(err.contains("covered by div \"Modal\""));
        });
    }

    #[test]
    fn type_and_select_and_press_work_through_closed_ops() {
        crate::platform::block_on(async {
            let mut mock = MockRunner::new(true);
            mock.push_ok(json!({})); // SetFileChooserIntercept(true)
            mock.push_ok(json!({ "handle": "h1" })); // Resolve(10)
            mock.push_ok(json!({})); // ScrollIntoView
            mock.push_ok(json!({ "handle": "f1" })); // field
            mock.push_ok(json!({ "value": "insert" })); // prepare(true)
            mock.push_ok(json!({})); // InsertText
            mock.push_ok(json!({ "value": "hello" })); // read-value
            let typed = execute(
                &mut mock,
                &json!({ "action": "type", "ref": "e1", "text": "hello", "clear": true }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
            assert_eq!(typed["value"], "hello");

            let mut press_mock = MockRunner::new(true);
            press_mock.push_ok(json!({})); // SetFileChooserIntercept(true)
            press_mock.push_ok(json!({})); // keyDown Enter -> input_delivered = true
            press_mock.push_err("Browser preview target changed"); // keyUp after submit
            let pressed = execute(
                &mut press_mock,
                &json!({ "action": "press", "key": "Enter" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
            assert_eq!(pressed["pageChanged"], true);
        });
    }

    #[test]
    fn drag_failure_releases_held_pointer_and_modifier_only_press_does_not_claim_delivery() {
        crate::platform::block_on(async {
            // Mid-drag same-document failure releases the held left mouse button in cleanup.
            let mut drag_mock = MockRunner::new(true);
            drag_mock.push_ok(json!({})); // SetFileChooserIntercept(true)
            drag_mock.push_ok(json!({ "quads": [[0.0, 0.0, 20.0, 0.0, 20.0, 20.0, 0.0, 20.0]] })); // Geometry(e1)
            drag_mock.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
            drag_mock.push_ok(json!({ "node": 10 })); // HitTest(e1)
            drag_mock
                .push_ok(json!({ "quads": [[100.0, 0.0, 120.0, 0.0, 120.0, 20.0, 100.0, 20.0]] })); // Geometry(e2)
            drag_mock.push_ok(json!({ "width": 800.0, "height": 600.0 })); // Viewport
            drag_mock.push_ok(json!({ "node": 20 })); // HitTest(e2)
            drag_mock.push_ok(json!({})); // mouseMoved(from)
            drag_mock.push_ok(json!({ "node": 10 })); // still over the drag source
            drag_mock.push_ok(json!({})); // mousePressed(left)
            drag_mock.push_ok(json!({})); // step 1 mouseMoved
            drag_mock.push_err("Browser preview operation failed"); // step 2 fails
            let err = execute(
                &mut drag_mock,
                &json!({ "action": "drag", "ref": "e1", "to": "e2" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
            assert!(err.contains("operation failed"));
            assert!(drag_mock.ops.iter().any(|op| matches!(
                op,
                PageOp::Pointer(PointerEvent {
                    kind: "mouseReleased",
                    button: Some("left"),
                    buttons: Some(0),
                    ..
                })
            )));

            // Modifier-down followed by same-document failure on main key releases modifiers in reverse order.
            let mut mod_fail = MockRunner::new(true);
            mod_fail.push_ok(json!({})); // SetFileChooserIntercept(true)
            mod_fail.push_ok(json!({})); // Shift rawKeyDown
            mod_fail.push_ok(json!({})); // Control rawKeyDown
            mod_fail.push_err("Browser preview operation failed"); // K rawKeyDown fails
            let err = execute(
                &mut mod_fail,
                &json!({ "action": "press", "key": "Shift+Control+K" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
            assert!(err.contains("operation failed"));
            let releases: Vec<&str> = mod_fail
                .ops
                .iter()
                .filter_map(|op| match op {
                    PageOp::Keyboard(KeyboardEvent {
                        kind: "keyUp", key, ..
                    }) => Some(key.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(releases, vec!["Control", "Shift"]);

            // Modifier-down followed by navigation before main key must NOT report pageChanged: true.
            let mut mod_nav = MockRunner::new(true);
            mod_nav.push_ok(json!({})); // SetFileChooserIntercept(true)
            mod_nav.push_ok(json!({})); // Shift rawKeyDown
            mod_nav.push_err("Browser preview target changed"); // Enter keyDown sees navigation
            let err = execute(
                &mut mod_nav,
                &json!({ "action": "press", "key": "Shift+Enter" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap_err();
            assert!(err.contains("changed"));

            // Navigation observed during post-press describe propagates pageChanged: true.
            let mut desc_nav = MockRunner::new(true);
            desc_nav.push_ok(json!({})); // SetFileChooserIntercept(true)
            desc_nav.push_ok(json!({})); // Enter keyDown -> input_delivered = true
            desc_nav.push_ok(json!({})); // Enter keyUp
            desc_nav.push_ok(json!({ "handle": "h_focus" })); // active-element
            desc_nav.push_err("Browser preview target changed"); // describe sees navigation
            let moved = execute(
                &mut desc_nav,
                &json!({ "action": "press", "key": "Enter" }),
                Instant::now() + Duration::from_secs(5),
            )
            .await
            .unwrap();
            assert_eq!(moved["pageChanged"], true);
        });
    }
}
