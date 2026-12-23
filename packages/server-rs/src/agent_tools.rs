//! The `codenomad` tools that OpenCode's models get from this server, under the names the plugin gives them. While
//! both are there, OpenCode keeps one of them, and either reaches the same service.
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Shared, opencode_wire,
    tool_link::{self, Links, Server},
};

const TICK: Duration = Duration::from_secs(3);
/// Calls of one folder that run together.
const AT_ONCE: usize = 4;

pub async fn run(app: Shared, stop: CancellationToken) {
    let mut links = Links::new(server());
    loop {
        // With another server running, only the plugin finds which one owns a conversation.
        if !(crate::memory::enabled(&app).unwrap_or(false) && crate::automation::alone()) {
            links.live.clear();
        } else if let Some(endpoint) = app.native.endpoint() {
            let places = tool_link::places(&app, &endpoint, &stop).await;
            links.keep(&app, &places.iter().collect(), &stop);
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(TICK) => {}
        }
    }
}

pub(crate) fn server() -> Server {
    Server {
        name: "codenomad",
        tools: || json!([crate::memory::tool_definition()]),
        at_once: AT_ONCE,
        cancellable: true,
        call: Box::new(|app, params, cancel| Box::pin(call(app, params, cancel))),
    }
}

async fn call(app: Shared, params: Value, cancel: CancellationToken) -> Value {
    let session = tool_link::caller(&params).filter(|id| opencode_wire::valid_id(id) && id.len() <= 200);
    let Some(session) = session else {
        return tool_link::refusal("OpenCode did not say which conversation calls");
    };
    if params["name"] != "memory" {
        return tool_link::refusal("Unknown tool");
    }
    match crate::memory::tool_call(&app, session, &params["arguments"], cancel).await {
        // The space keeps it a text for a script, as from the plugin: OpenCode parses one that starts with `{`.
        Ok(result) => json!({ "content": [{ "type": "text", "text": format!(" {result}") }] }),
        Err(message) => tool_link::refusal(&message),
    }
}
