//! Low-level page session state, element targeting, input dispatch, and cleanup.

use codenomad_desktop_webview::{KeyboardEvent, PageArg, PageOp, PointerEvent};
use serde_json::Value;

use super::{PageBegin, PageRunner, gone, is_mutation, page_error, page_moved, unconfirmed_target};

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

pub(super) enum Aim {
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

pub(super) struct Session<'a, R: PageRunner> {
    pub(super) runner: &'a mut R,
    pub(super) url: String,
    pub(super) is_cdp: bool,
    pub(super) input_delivered: bool,
    intercepting_files: bool,
    held: Vec<HeldInput>,
    last_pointer: Option<(f64, f64)>,
}

impl<'a, R: PageRunner> Session<'a, R> {
    pub(super) fn new(runner: &'a mut R, begin: PageBegin) -> Self {
        Self {
            runner,
            url: begin.url,
            is_cdp: begin.is_cdp,
            input_delivered: false,
            intercepting_files: false,
            held: Vec::new(),
            last_pointer: None,
        }
    }

    pub(super) async fn checkpoint(&mut self) -> Result<(), String> {
        self.url = self.runner.check().await?;
        Ok(())
    }

    pub(super) async fn resolve_element(
        &mut self,
        reference: &str,
        node: u64,
    ) -> Result<String, String> {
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

    pub(super) async fn call_on(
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

    pub(super) async fn aim(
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

    pub(super) async fn assert_receives(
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

    pub(super) async fn enable_file_chooser_guard(&mut self) -> Result<(), String> {
        if self.is_cdp && !self.intercepting_files {
            self.runner
                .op(PageOp::SetFileChooserIntercept { enabled: true })
                .await?;
            self.intercepting_files = true;
        }
        Ok(())
    }

    /// What to tell the agent when the guarded action asked the page's user for a file.
    pub(super) async fn file_chooser(&mut self) -> Option<String> {
        if !self.intercepting_files {
            return None;
        }
        // The action already ran: a failed read leaves its result as it is.
        let chooser = self.runner.op(PageOp::TakeFileChooser).await.ok()?;
        let reference = chooser["ref"].as_str()?;
        let count = if chooser["multiple"] == true {
            "multiple files"
        } else {
            "one file"
        };
        Some(format!(
            "The action opened a file chooser for file input {reference} ({count}). Do not click again; call files.upload with ref \"{reference}\"."
        ))
    }

    pub(super) async fn move_pointer(&mut self, (x, y): (f64, f64)) -> Result<(), String> {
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

    pub(super) async fn dispatch_pointer(&mut self, event: PointerEvent) -> Result<(), String> {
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

    pub(super) async fn dispatch_key(&mut self, event: KeyboardEvent) -> Result<(), String> {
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

    pub(super) async fn cleanup(&mut self, page_changed: bool) {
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
}
