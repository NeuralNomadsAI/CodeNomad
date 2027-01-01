//! The `codenomad` tools that OpenCode's models get from this server.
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
    let mut served = Vec::new();
    let mut links = Links::publishing(server(Vec::new()), app.link_listed.clone());
    loop {
        let (tools, missions, shared) = wanted(&app).await;
        app.link_shared.store(shared, Ordering::Relaxed);
        if tools != served {
            links.replace(server(tools.clone()));
            served = tools;
        }
        app.link_served.store(!served.is_empty(), Ordering::Relaxed);
        if served.is_empty() {
            if app.missions.get().is_none() {
                app.link_callers.lock().unwrap().clear();
            }
        } else if let Some(endpoint) = app.native.endpoint() {
            // What is noted is linked first: a send waits for its folder, not for the conversations read below.
            links.add(&app, &tool_link::lately(&app).iter().collect(), &stop);
            // A linked folder stays loaded in OpenCode: without Missions, only those at work lately are held.
            let look = async {
                let mut places = tool_link::recent(&app, &endpoint, &stop).await;
                if missions {
                    places.extend(tool_link::places(&app, &endpoint, &stop).await);
                }
                places
            };
            tokio::pin!(look);
            let mut places = loop {
                tokio::select! {
                    biased;
                    _ = app.link_wake.notified() => links.add(&app, &tool_link::lately(&app).iter().collect(), &stop),
                    places = &mut look => break places,
                }
            };
            // Noted while the others were read.
            places.extend(tool_link::lately(&app));
            links.keep(&app, &places.iter().collect(), &stop);
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            _ = app.link_wake.notified() => {}
            _ = tokio::time::sleep(TICK) => {}
        }
    }
}

/// The tools the settings have this server give, whether Missions link their folders too, and whether another server
/// runs.
pub(crate) async fn wanted(app: &Shared) -> (Vec<Value>, bool, bool) {
    let app = app.clone();
    // Settings and the bridge registry are files.
    let read = tokio::task::spawn_blocking(move || {
        let mut tools = vec![
            crate::direct::tool_definition(),
            crate::sessions::search_tool_definition(),
            crate::help::tool_definition(),
        ];
        if crate::memory::enabled(&app).unwrap_or(false) {
            tools.push(crate::memory::tool_definition());
        }
        // While a preview can be driven.
        if crate::automation::preview_available(&app) {
            tools.push(crate::native_browser::tool_definition());
            tools.extend(crate::automation::tool_definitions());
        }
        let missions = app.missions.get().is_some() && crate::mission_files::switched_on(&app);
        (tools, missions, !crate::automation::alone())
    });
    read.await.unwrap_or_default()
}

pub(crate) fn server(tools: Vec<Value>) -> Server {
    Server {
        name: "codenomad",
        tools: Value::Array(tools),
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
    let input = &params["arguments"];
    // Answered with their own content, image included.
    if let Some(name @ ("inspect" | "act" | "screenshot")) = params["name"].as_str() {
        return match crate::automation::tool_call(&app, session, name, input, &cancel).await {
            Ok(content) => json!({ "content": content }),
            Err(message) => tool_link::refusal(&message),
        };
    }
    let done = match params["name"].as_str() {
        Some("memory") => crate::memory::tool_call(&app, session, input, cancel).await,
        Some("direct") => {
            let reaches = crate::automation::reaches(&app, session);
            crate::direct::tool_call(&app, session, input, cancel, reaches).await
        }
        Some("session_search") => {
            let folder = params["_meta"][tool_link::FOLDER].as_str().unwrap_or_default();
            crate::sessions::search_tool_call(&app, session, folder, input, cancel).await
        }
        Some("help") => crate::help::tool_call(input),
        Some("preview") => crate::native_browser::tool_call(&app, session, input, cancel).await,
        _ => return tool_link::refusal("Unknown tool"),
    };
    match done {
        // The space keeps JSON a text for a script: OpenCode parses one that starts with `{`.
        // A search and the help answer prose.
        Ok(result) => {
            let pad = if matches!(params["name"].as_str(), Some("session_search" | "help")) { "" } else { " " };
            json!({ "content": [{ "type": "text", "text": format!("{pad}{result}") }] })
        }
        Err(message) => tool_link::refusal(&message),
    }
}
