//! The Mission tools of a coordinator. The server opens a WebSocket to OpenCode for each directory where a Mission runs
//! and answers MCP requests over it; OpenCode gives the tools to the conversations of that directory and names the
//! calling one. The tools disappear when the socket closes, so a lost link reconnects.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use base64::Engine as _;
use codenomad_missions::{Action, act};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, http::header, protocol::WebSocketConfig},
};
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{Record, manage};
use crate::{Shared, host::log_file, opencode_wire::Endpoint, worktrees::fence};

/// Distinct from the `mission` tools of the plugin: both can be present in one directory.
pub(super) const NAME: &str = "missions";

/// What OpenCode asks permission for. Each tool by its name: subagents inherit these, and a pattern would also open
/// tools of the user.
pub(super) fn actions() -> Vec<String> {
    let tools = manage::all_tools();
    let names = tools.as_array().into_iter().flatten().filter_map(|tool| tool["name"].as_str());
    names.map(|name| format!("{NAME}_{name}")).collect()
}
const PATH: &str = "/api/experimental/client-mcp";
const CONNECT: Duration = Duration::from_secs(10);
const CLOSE: Duration = Duration::from_millis(250);
const RETRY: std::ops::RangeInclusive<Duration> = Duration::from_millis(500)..=Duration::from_secs(10);
const MAX_BYTES: usize = 1024 * 1024;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

pub(super) struct Links {
    store: Record,
    pub(super) live: HashMap<String, Link>,
}

pub(super) struct Link {
    ready: Arc<AtomicBool>,
    _stop: DropGuard,
}

impl Links {
    pub(super) fn new(store: Record) -> Self {
        Self { store, live: HashMap::new() }
    }

    /// Links exactly these directories, until `stop`.
    pub(super) fn keep(&mut self, app: &Shared, directories: &HashSet<&String>, stop: &CancellationToken) {
        self.live.retain(|directory, _| directories.contains(directory));
        for directory in directories {
            if self.live.contains_key(*directory) {
                continue;
            }
            let (ready, stop) = (Arc::new(AtomicBool::new(false)), stop.child_token());
            let link = Link { ready: ready.clone(), _stop: stop.clone().drop_guard() };
            tokio::spawn(serve(app.clone(), (*directory).clone(), self.store.clone(), ready, stop));
            self.live.insert((*directory).clone(), link);
        }
    }

    /// OpenCode has listed the tools: a turn sent now finds them.
    pub(super) fn ready(&self, directory: &str) -> bool {
        self.live.get(directory).is_some_and(|link| link.ready.load(Ordering::Acquire))
    }
}

async fn serve(
    app: Shared,
    directory: String,
    store: Record,
    ready: Arc<AtomicBool>,
    stop: CancellationToken,
) {
    let mut delay = *RETRY.start();
    let mut last = String::new();
    loop {
        // Linking a directory loads it in OpenCode, which would hold a worktree that is being deleted.
        let checkout = fence::checkout_root(&app.scope, std::path::Path::new(&directory));
        if let Some(endpoint) = app.native.endpoint()
            && !fence::is_deleting_root(&fence::identity(&checkout))
        {
            let connected = tokio::select! {
                biased;
                _ = stop.cancelled() => return,
                socket = connect(&endpoint, &directory) => socket,
            };
            let ended = match connected {
                Ok(socket) => tokio::select! {
                    ended = answer(&app, socket, &store, &ready, &stop) => ended,
                    // The next connection goes to the OpenCode that replaced it.
                    _ = app.native.wait_retired(&endpoint) => Ok(()),
                },
                Err(err) => Err(err),
            };
            if ready.swap(false, Ordering::AcqRel) {
                delay = *RETRY.start();
                last.clear();
            }
            if let Err(err) = ended
                && err != last
            {
                log_file::warn("missions", &format!("Mission tools are waiting for OpenCode: {err}"));
                last = err;
            }
        }
        tokio::select! {
            biased;
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(delay) => {}
        }
        delay = (delay * 2).min(*RETRY.end());
    }
}

async fn connect(endpoint: &Endpoint, directory: &str) -> Result<Socket, String> {
    let mut url = endpoint.url.join(PATH).expect("static native path");
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).map_err(|()| "its address is not HTTP".to_owned())?;
    url.query_pairs_mut().append_pair("location[directory]", directory).append_pair("name", NAME);
    let mut request = url.as_str().into_client_request().map_err(|err| err.to_string())?;
    let login = base64::engine::general_purpose::STANDARD.encode(format!("opencode:{}", endpoint.password));
    let login = format!("Basic {login}").parse().map_err(|_| "its password is not valid".to_owned())?;
    request.headers_mut().insert(header::AUTHORIZATION, login);
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_BYTES);
    config.max_frame_size = Some(MAX_BYTES);
    match tokio::time::timeout(CONNECT, connect_async_with_config(request, Some(config), true)).await {
        Ok(Ok((socket, _))) => Ok(socket),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("it did not answer".to_owned()),
    }
}

/// Answers until the socket closes. A call that was received is always answered, even when `stop` comes meanwhile.
async fn answer(
    app: &Shared,
    mut socket: Socket,
    store: &Record,
    ready: &AtomicBool,
    stop: &CancellationToken,
) -> Result<(), String> {
    loop {
        let message = tokio::select! {
            biased;
            _ = stop.cancelled() => {
                let _ = tokio::time::timeout(CLOSE, socket.close(None)).await;
                return Ok(());
            }
            message = socket.next() => message,
        };
        let text = match message {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Close(frame))) => {
                return match frame {
                    Some(frame) if !frame.reason.is_empty() => Err(frame.reason.to_string()),
                    _ => Ok(()),
                };
            }
            Some(Ok(_)) => continue,
            Some(Err(err)) => return Err(err.to_string()),
            None => return Ok(()),
        };
        let Ok(request) = serde_json::from_str::<Value>(&text) else { continue };
        // Notifications and responses need no reply.
        let (id, Some(method)) = (&request["id"], request["method"].as_str()) else { continue };
        if !(id.is_string() || id.is_number()) {
            continue;
        }
        let mut reply = respond(app, store, method, &request["params"]).await;
        reply["jsonrpc"] = json!("2.0");
        reply["id"] = id.clone();
        let sent = tokio::time::timeout(CONNECT, socket.send(Message::text(reply.to_string()))).await;
        sent.map_err(|_| "it stopped reading".to_owned())?.map_err(|err| err.to_string())?;
        if method == "tools/list" {
            ready.store(true, Ordering::Release);
        }
    }
}

async fn respond(app: &Shared, store: &Record, method: &str, params: &Value) -> Value {
    match method {
        "initialize" => json!({ "result": {
            // OpenCode only offers versions it supports.
            "protocolVersion": params["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": NAME, "version": env!("CARGO_PKG_VERSION") },
        } }),
        "ping" => json!({ "result": {} }),
        "tools/list" => json!({ "result": { "tools": manage::all_tools() } }),
        "tools/call" => match call(app, store, params).await {
            Ok(value) => json!({ "result": {
                "content": [{ "type": "text", "text": value.to_string() }],
                "structuredContent": value,
            } }),
            Err(err) => json!({ "result": { "content": [{ "type": "text", "text": err }], "isError": true } }),
        },
        _ => json!({ "error": { "code": -32601, "message": format!("Method not found: {method}") } }),
    }
}

async fn call(app: &Shared, store: &Record, params: &Value) -> Result<Value, String> {
    if !super::switched_on(app) {
        return Err("Missions are switched off".to_owned());
    }
    let session = params["_meta"]["ai.opencode/sessionID"]
        .as_str()
        .ok_or_else(|| "OpenCode did not say which conversation calls".to_owned())?
        .to_owned();
    let arguments = if params["arguments"].is_null() { json!({}) } else { params["arguments"].clone() };
    let tool = params["name"].as_str().unwrap_or_default();
    if let Some(answer) = manage::call(app, store, &session, tool, &arguments).await {
        return answer;
    }
    let action: Action =
        serde_json::from_value(json!({ "tool": params["name"], "arguments": arguments })).map_err(|e| e.to_string())?;
    let store = store.clone();
    tokio::task::spawn_blocking(move || act(&mut store.lock().unwrap(), &session, action, super::now()))
        .await
        .map_err(|_| "the Missions record failed".to_owned())?
        .map_err(|err| err.to_string())
}
