//! Script evaluation and text wait queries on a native browser preview page.

use std::time::{Duration, Instant};

use codenomad_desktop_webview::{MAX_SCRIPT_UNITS, PageArg, PageOp};
use serde_json::{Value, json};

use super::{PageRunner, gone, req_ref, session::Session};

impl<R: PageRunner> Session<'_, R> {
    pub(super) async fn evaluate(
        &mut self,
        command: &Value,
        deadline: Instant,
    ) -> Result<Value, String> {
        if !self.is_cdp {
            return Err("JavaScript evaluation is not supported on this platform".into());
        }
        if !command["frameID"].is_null() {
            return Err("frameID is not supported in this preview; omit it".into());
        }
        let script = command["script"]
            .as_str()
            .ok_or("evaluate requires script")?;
        if !codenomad_client::within_utf16_units(script, MAX_SCRIPT_UNITS) {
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

    pub(super) async fn wait(
        &mut self,
        command: &Value,
        expires: Instant,
    ) -> Result<Value, String> {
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
