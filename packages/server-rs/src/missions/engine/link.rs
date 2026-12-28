//! The Mission tools of a coordinator, on the shared tool link (`tool_link.rs`), in each directory where a Mission
//! runs or could be asked for.
use codenomad_missions::{Action, act_with_defaults};
use serde_json::{Value, json};

use super::{Record, manage};
use crate::{
    Shared,
    tool_link::{self, Links, Server},
};

/// Distinct from the `mission` tools of the plugin: both can be present in one directory.
pub(super) const NAME: &str = "missions";

/// What OpenCode asks permission for. Each tool by its name: subagents inherit these, and a pattern would also open
/// tools of the user. The instruction entries of a conversation send its agent to `help`.
pub(super) fn actions() -> Vec<String> {
    let tools = manage::all_tools();
    let names = tools.as_array().into_iter().flatten().filter_map(|tool| tool["name"].as_str());
    names.map(|name| format!("{NAME}_{name}")).chain(["codenomad_help".to_owned()]).collect()
}

pub(super) fn links(store: Record) -> Links {
    Links::new(Server {
        name: NAME,
        tools: manage::all_tools(),
        // In the order received: an agent's next change reads what its previous one wrote.
        at_once: 1,
        cancellable: false,
        call: Box::new(move |app, params, _| {
            let store = store.clone();
            Box::pin(async move { answer(&app, &store, &params).await })
        }),
    })
}

async fn answer(app: &Shared, store: &Record, params: &Value) -> Value {
    match call(app, store, params).await {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "structuredContent": value,
        }),
        Err(err) => tool_link::refusal(&err),
    }
}

async fn call(app: &Shared, store: &Record, params: &Value) -> Result<Value, String> {
    if !super::switched_on(app) {
        return Err("Missions are switched off".to_owned());
    }
    let session =
        tool_link::caller(params).ok_or_else(|| "OpenCode did not say which conversation calls".to_owned())?.to_owned();
    let arguments = if params["arguments"].is_null() { json!({}) } else { params["arguments"].clone() };
    let tool = params["name"].as_str().unwrap_or_default();
    if let Some(answer) = manage::call(app, store, &session, tool, &arguments).await {
        return answer;
    }
    let action: Action =
        serde_json::from_value(json!({ "tool": params["name"], "arguments": arguments })).map_err(|e| e.to_string())?;
    let defaults = super::sync_profile::read_defaults(app);
    let store = store.clone();
    tokio::task::spawn_blocking(move || {
        act_with_defaults(&mut store.lock().unwrap(), &session, action, &defaults, super::now())
    })
    .await
    .map_err(|_| "the Missions record failed".to_owned())?
    .map_err(|err| err.to_string())
}
