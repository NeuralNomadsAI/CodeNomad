//! Pointer and wheel actions on a native browser preview page.

use codenomad_desktop_webview::{PageOp, PointerEvent, WheelEvent};
use serde_json::{Value, json};

use super::{
    PageRunner, req_ref,
    session::{Aim, Session},
};

impl<R: PageRunner> Session<'_, R> {
    pub(super) async fn click(&mut self, command: &Value) -> Result<Value, String> {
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
        // WebView2 intercepts the chooser and answers with its input; other engines would open it.
        if no_file_picker
            && !self.is_cdp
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

    pub(super) async fn hover_target(&mut self, command: &Value) -> Result<Value, String> {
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

    pub(super) async fn drag(&mut self, command: &Value) -> Result<Value, String> {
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

    pub(super) async fn scroll(&mut self, command: &Value) -> Result<Value, String> {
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
}
