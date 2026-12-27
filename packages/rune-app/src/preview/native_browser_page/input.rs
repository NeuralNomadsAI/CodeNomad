//! Form control, file upload, and keyboard actions on a native browser preview page.

use codenomad_desktop_webview::{PageArg, PageOp};
use serde_json::{Value, json};

use super::super::native_browser_keys::key_chord;
use super::{PageRunner, gone, page_moved, req_ref, session::Session};

impl<R: PageRunner> Session<'_, R> {
    pub(super) async fn upload(&mut self, command: &Value) -> Result<Value, String> {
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

    pub(super) async fn type_text(&mut self, command: &Value) -> Result<Value, String> {
        const UNCONFIRMED: &str =
            "Text input was sent, but the field value could not be read; inspect before retrying.";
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
            let result = self
                .runner
                .op(PageOp::InsertText {
                    handle: field_handle.to_owned(),
                    text: text.to_owned(),
                })
                .await?;
            if let Some(exc) = result["exception"].as_str() {
                return Err(super::page_error(reference, exc));
            }
            self.checkpoint().await.map_err(|_| UNCONFIRMED)?;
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
            _ => Err(UNCONFIRMED.into()),
        }
    }

    pub(super) async fn select(&mut self, command: &Value) -> Result<Value, String> {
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

    pub(super) async fn checked(&mut self, command: &Value) -> Result<Value, String> {
        let reference = req_ref(command, "ref")?;
        let node = self.runner.resolve_ref(reference).await?;
        let element = self.resolve_element(reference, node).await?;
        let value = self
            .call_on(reference, &element, "checked-state", Vec::new(), true)
            .await?;
        let checked = value.as_bool();
        Ok(json!({ "url": self.url, "checked": checked }))
    }

    pub(super) async fn press_key(&mut self, command: &Value) -> Result<Value, String> {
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
}
