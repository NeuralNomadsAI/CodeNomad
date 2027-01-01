//! Multi-step semantic page engine for Rune's native browser previews.
//!
//! Runs on a background async task and sends atomic closed `PageOp` steps to the UI thread
//! without blocking the message loop. Only the session preview's evaluate action runs agent
//! JavaScript, and the host chooses every protocol method.

mod input;
mod pointer;
mod query;
mod session;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::time::Instant;

use codenomad_desktop_webview::PageOp;
use serde_json::{Value, json};

use session::Session;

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
    let bytes = message.as_bytes();
    [
        b"changed".as_slice(),
        b"stale",
        b"no longer current",
        b"navigation",
    ]
    .into_iter()
    .any(|needle| {
        bytes
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
    })
}

fn gone(reference: &str) -> String {
    format!("{reference} is no longer in the page; inspect again")
}

fn unconfirmed_target(reference: &str) -> String {
    format!("Cannot confirm the pointer target for {reference}; inspect again")
}

pub(super) fn is_mutation(function: &str) -> Option<&'static str> {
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
            "insert-refused" => format!("The page refused text input in {reference}"),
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
    let mut session = Session::new(runner, begin);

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
