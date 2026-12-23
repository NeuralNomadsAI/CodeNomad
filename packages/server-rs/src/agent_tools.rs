//! The `codenomad` tools that OpenCode's models get from this server, under the names the plugin gives them. While
//! both are there, OpenCode keeps one of them, and either reaches the same service.
use std::{sync::atomic::Ordering, time::Duration};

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
        let (wanted, missions) = wanted(&app).await;
        app.link_memory.store(wanted, Ordering::Relaxed);
        if !wanted {
            links.live.clear();
            if app.missions.get().is_none() {
                app.link_callers.lock().unwrap().clear();
            }
        } else if let Some(endpoint) = app.native.endpoint() {
            // A linked folder stays loaded in OpenCode: memory alone holds only those at work lately.
            let mut places = tool_link::recent(&app, &endpoint, &stop).await;
            if missions {
                places.extend(tool_link::places(&app, &endpoint, &stop).await);
            }
            links.keep(&app, &places.iter().collect(), &stop);
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(TICK) => {}
        }
    }
}

/// Whether memory is to be linked, and whether Missions link their folders too.
async fn wanted(app: &Shared) -> (bool, bool) {
    let app = app.clone();
    // Settings and the bridge registry are files.
    let read = tokio::task::spawn_blocking(move || {
        // With another server running, only the plugin finds which one owns a conversation.
        let memory = crate::memory::enabled(&app).unwrap_or(false) && crate::automation::alone();
        (memory, memory && app.missions.get().is_some() && crate::mission_files::switched_on(&app))
    });
    read.await.unwrap_or_default()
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
