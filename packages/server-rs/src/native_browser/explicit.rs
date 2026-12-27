//! `codenomad.preview`: the tabs that can show a conversation's preview, and opening it on a chosen one. A target
//! names an application window and one of its project tabs; its pages are those of the browser tools.
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::{
    Candidate,
    attachment::{self, Explicit},
};
use crate::Shared;

const WINDOW: Duration = Duration::from_secs(2);
const ATTACH_WAIT: Duration = Duration::from_secs(10);
const GONE: &str =
    "The chosen preview target is gone; nothing was opened elsewhere. Call preview again with action targets.";
const REFUSED: &str =
    "That tab cannot take this conversation (its page floats elsewhere, or 16 conversations are held). Nothing opened.";

pub(crate) fn definition() -> Value {
    json!({
        "name": "preview",
        "description": "Choose where the web preview shows. browser.tabs.open goes to the tab of the user's last message: \
            use this only to show a page elsewhere, such as on the computer running CodeNomad while they write from a \
            phone or tablet. targets lists the tabs that can show it; open shows it on one, as browser.tabs.open does \
            (without url, the page there stays as it is), and returns the tabID to pass to tools.browser.*.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["targets", "open"]},
                "target": {"type": "string", "description": "open: a target from targets"},
                "url": {"type": "string", "description": "open: HTTP(S) address to show"},
            },
            "required": ["action"],
            "additionalProperties": false,
        },
    })
}

pub(crate) async fn call(
    app: &Shared,
    session: &str,
    input: &Value,
    cancel: CancellationToken,
) -> Result<String, String> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("Cancelled".into()),
        done = run(app, session, input) => done.map(|value| value.to_string()),
    }
}

async fn run(app: &Shared, session: &str, input: &Value) -> Result<Value, String> {
    let target = match input["action"].as_str() {
        Some("targets") => None,
        Some("open") => Some(input["target"].as_str().ok_or("open requires a target from action targets")?),
        _ => return Err("action is targets or open".into()),
    };
    let owners = owners(app, session).await?;
    let params = json!({"sessionID": session, "workspaces": owners});
    let windows = app.automation_pins.ask_windows("preview.targets", params, WINDOW).await;
    match target {
        Some(target) => open(app, session, &owners, &windows, target, input["url"].as_str()).await,
        None => {
            let held = app.native_browser.windows(session, &owners);
            // Only a held tab can have a page.
            let pages =
                if held.is_empty() { Value::Null } else { on_pages(app, session, None).await.unwrap_or_default() };
            Ok(json!({"targets": rows(&windows, &held, &pages)}))
        }
    }
}

/// This server's workspaces that own the conversation, as its attachment verifies them.
async fn owners(app: &Shared, session: &str) -> Result<Vec<String>, String> {
    let source = app.native_browser.source.borrow().clone().filter(|source| !source.ended.is_cancelled());
    let source = source.ok_or("OpenCode is not connected yet; retry")?;
    let directory = attachment::directory(app, &source, session).await;
    let directory = directory.ok_or("The conversation's folder could not be read; retry")?;
    let workspaces: Vec<_> = app.inner.lock().unwrap().workspaces.iter().map(|w| w.id.to_string()).collect();
    Ok(attachment::verified(app, &workspaces, &directory).await)
}

/// Only compared, never split. An older application names no tab.
fn identifier(window: &str, tab: Option<&str>, workspace: &str) -> String {
    match tab {
        Some(tab) => format!("{window}/{tab}/{workspace}"),
        None => format!("{window}/{workspace}"),
    }
}

/// The target a view serves. An application that names no window is told apart by its view.
pub(super) fn served(view: &Candidate) -> String {
    let window = view.desktop.window_instance.clone().unwrap_or_else(|| view.id.to_string());
    identifier(&window, view.desktop.tab.as_deref(), &view.workspace)
}

/// The listed tab named `target`: its window's run and instance, its key and its workspace.
pub(super) fn listed<'a>(windows: &'a [Value], target: &str) -> Option<(&'a Value, &'a str, &'a str, &'a str)> {
    windows.iter().find_map(|answer| {
        let window = answer["windowInstance"].as_str()?;
        answer["tabs"].as_array()?.iter().find_map(|row| {
            let (tab, workspace) = (row["tab"].as_str()?, row["workspace"].as_str()?);
            let named = identifier(window, Some(tab), workspace) == target;
            named.then_some((&answer["runId"], window, tab, workspace))
        })
    })
}

/// One row for each tab the windows list or a view holds, the latest view's page first.
pub(super) fn rows(windows: &[Value], held: &[Candidate], pages: &Value) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    for answer in windows {
        let Some(window) = answer["windowInstance"].as_str() else { continue };
        // The server names the computer of a window that is not on its own PC.
        let remote = answer["computer"].as_str();
        for tab in answer["tabs"].as_array().into_iter().flatten() {
            let Some(workspace) = tab["workspace"].as_str() else { continue };
            rows.push(json!({
                "target": identifier(window, tab["tab"].as_str(), workspace),
                "computer": remote.or(answer["host"].as_str()),
                "local": remote.is_none(),
                "hasPreview": tab["hasPreview"] == true,
                "active": tab["active"] == true,
                "focused": answer["focused"] == true,
            }));
        }
    }
    for view in held {
        let target = served(view);
        let found = rows.iter().position(|row| row["target"] == target);
        let at = found.unwrap_or_else(|| {
            let computer = &view.desktop.computer;
            rows.push(json!({"target": target, "computer": computer, "local": view.local, "hasPreview": false}));
            rows.len() - 1
        });
        let row = &mut rows[at];
        if view.window.has_preview() {
            row["hasPreview"] = json!(true);
        }
        let shown = pages.as_array().into_iter().flatten().find(|page| page[0] == json!(view.id));
        if let Some(shown) = shown
            && row.get("page").is_none()
        {
            row["page"] = shown[1].clone();
            row["capabilities"] = shown[2].clone();
            row["hasPreview"] = json!(true);
        }
    }
    rows
}

async fn open(
    app: &Shared,
    session: &str,
    owners: &[String],
    windows: &[Value],
    target: &str,
    url: Option<&str>,
) -> Result<Value, String> {
    let find = || app.native_browser.windows(session, owners).into_iter().find(|view| served(view) == target);
    // The window takes a view of the conversation for that tab, whatever the tab shows.
    if let Some((run, window, tab, workspace)) = listed(windows, target) {
        let params = json!({
            "runId": run, "windowInstance": window, "sessionID": session, "tab": tab, "workspace": workspace,
        });
        let taken = app.automation_pins.ask_window("preview.hold", params, WINDOW).await;
        if taken.is_ok_and(|answer| answer["held"] == false) && find().is_none() {
            return Err(REFUSED.into());
        }
    }
    let view = app.native_browser.leased(find).await.ok_or(GONE)?;
    let mut action = json!({"type": "tabs.open", "focus": false});
    if let Some(url) = url.filter(|url| !url.is_empty()) {
        action["url"] = json!(url);
    }
    let page = on_pages(app, session, Some((view.id, action)))
        .await
        .map_err(|error| if find().is_none() { GONE.into() } else { error })?;
    let mut opened = json!({"target": target, "tabID": page["id"], "url": page["url"], "title": page["title"]});
    if let Some(error) = page["loadError"].as_str() {
        opened["loadError"] = json!(error);
    }
    Ok(opened)
}

/// Asks the task that owns the conversation's pages, once it is attached to OpenCode.
async fn on_pages(app: &Shared, session: &str, open: Option<(Uuid, Value)>) -> Result<Value, String> {
    let attached = async {
        loop {
            let entry = app.native_browser.connections.lock().unwrap().values().find(|c| c.serves(session)).cloned();
            if let Some(entry) = entry {
                break entry;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let entry = tokio::time::timeout(ATTACH_WAIT, attached)
        .await
        .map_err(|_| "The browser is not attached to this conversation yet; retry")?;
    let (reply, answer) = oneshot::channel();
    if !entry.explicit(Explicit { open, reply }) {
        return Err("The browser is busy; retry".into());
    }
    answer.await.map_err(|_| "The browser attachment changed; retry")?
}
