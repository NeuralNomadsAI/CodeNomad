//! The tools this server gives to OpenCode's models without a plugin. For each folder it opens a WebSocket to
//! `client-mcp` and answers MCP requests over it: OpenCode gives the tools to the conversations of that folder and
//! names the calling one. The tools disappear when the socket closes, so a lost link reconnects.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::http::StatusCode as Status;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, http::header, protocol::WebSocketConfig},
};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::{
    App, Shared,
    host::log_file,
    opencode_wire::Endpoint,
    worktrees::{fence, ownership},
};

const PATH: &str = "/api/experimental/client-mcp";
const CONNECT: Duration = Duration::from_secs(10);
const CLOSE: Duration = Duration::from_millis(250);
const READ: Duration = Duration::from_secs(5);
const RETRY: std::ops::RangeInclusive<Duration> = Duration::from_millis(500)..=Duration::from_secs(10);
const MAX_BYTES: usize = 1024 * 1024;
/// Calls of one link waiting for their turn; beyond, the socket is left unread.
const WAITING: usize = 64;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Call = Box<dyn Fn(Shared, Value, CancellationToken) -> BoxFuture<'static, Value> + Send + Sync>;

/// One MCP server: the namespace of its tools, how they are listed and answered.
pub(crate) struct Server {
    pub(crate) name: &'static str,
    pub(crate) tools: fn() -> Value,
    /// Calls of one link that run together. With 1 they run in the order received.
    pub(crate) at_once: usize,
    /// Whether a cancellation from OpenCode reaches the call. A cancelled call gets no answer.
    pub(crate) cancellable: bool,
    /// Answers the `params` of one `tools/call` with its MCP result.
    pub(crate) call: Call,
}

/// The conversation OpenCode says is calling. The arguments of the model cannot set it.
pub(crate) fn caller(params: &Value) -> Option<&str> {
    params["_meta"]["ai.opencode/sessionID"].as_str()
}

/// The MCP result of a call that failed.
pub(crate) fn refusal(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

pub(crate) struct Links {
    server: Arc<Server>,
    pub(crate) live: HashMap<String, Link>,
}

pub(crate) struct Link {
    ready: Arc<AtomicBool>,
    _stop: DropGuard,
}

impl Links {
    pub(crate) fn new(server: Server) -> Self {
        Self { server: Arc::new(server), live: HashMap::new() }
    }

    /// Links exactly these directories, until `stop`.
    pub(crate) fn keep(&mut self, app: &Shared, directories: &HashSet<&String>, stop: &CancellationToken) {
        self.live.retain(|directory, _| directories.contains(directory));
        for directory in directories {
            if self.live.contains_key(*directory) {
                continue;
            }
            let (ready, stop) = (Arc::new(AtomicBool::new(false)), stop.child_token());
            let link = Link { ready: ready.clone(), _stop: stop.clone().drop_guard() };
            tokio::spawn(serve(app.clone(), self.server.clone(), (*directory).clone(), ready, stop));
            self.live.insert((*directory).clone(), link);
        }
    }

    /// OpenCode has listed the tools: a turn sent now finds them.
    pub(crate) fn ready(&self, directory: &str) -> bool {
        self.live.get(directory).is_some_and(|link| link.ready.load(Ordering::Acquire))
    }
}

/// The next request can come from a conversation at work. The event does not say where it is.
pub(crate) fn seen(app: &App, kind: &str, event: &Value) {
    if matches!(kind, "session.created" | "session.execution.started")
        && let Some(session) = event["data"]["sessionID"].as_str()
    {
        app.link_callers.lock().unwrap().insert(session.to_owned());
    }
}

/// The folders to link: those of the open projects, and those of them where a conversation worked since the server
/// started.
pub(crate) async fn places(app: &App, endpoint: &Endpoint, stop: &CancellationToken) -> HashSet<String> {
    // Held throughout: whoever looks second sees what the first one found.
    let mut known = app.link_places.lock().await;
    let windows: HashMap<uuid::Uuid, Option<String>> = {
        let inner = app.inner.lock().unwrap();
        let place = |window: &crate::Workspace| window.location["directory"].as_str().map(str::to_owned);
        inner.workspaces.iter().map(|window| (window.id, place(window))).collect()
    };
    for (place, window) in std::mem::take(&mut *known) {
        if windows.contains_key(&window) && tokio::fs::try_exists(&place).await.unwrap_or(false) {
            known.insert(place, window);
        }
    }
    let callers = std::mem::take(&mut *app.link_callers.lock().unwrap());
    for session in callers {
        let record = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            record = crate::opencode::session_record_with_timeout_at(app, endpoint, &session, READ) => record,
        };
        let place = match record {
            Ok(record) => record["location"]["directory"].as_str().map(str::to_owned),
            // Deleted, or not a conversation.
            Err((Status::NOT_FOUND | Status::BAD_REQUEST, _)) => continue,
            Err(_) => None,
        };
        let Some(place) = place else {
            app.link_callers.lock().unwrap().insert(session);
            continue;
        };
        if !known.contains_key(&place)
            && let Some((window, _)) = ownership::resolve_session_ownership(app, &place).await
        {
            known.insert(place, window.id);
        }
    }
    known.keys().cloned().chain(windows.into_values().flatten()).collect()
}

async fn serve(app: Shared, server: Arc<Server>, directory: String, ready: Arc<AtomicBool>, stop: CancellationToken) {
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
                socket = connect(&endpoint, &directory, server.name) => socket,
            };
            let ended = match connected {
                Ok(socket) => tokio::select! {
                    ended = answer(&app, &server, socket, &ready, &stop) => ended,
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
                log_file::warn(server.name, &format!("The {} tools are waiting for OpenCode: {err}", server.name));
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

async fn connect(endpoint: &Endpoint, directory: &str, name: &str) -> Result<Socket, String> {
    let mut url = endpoint.url.join(PATH).expect("static native path");
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme).map_err(|()| "its address is not HTTP".to_owned())?;
    url.query_pairs_mut().append_pair("location[directory]", directory).append_pair("name", name);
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

type Done = (Value, CancellationToken, Value);
type Received = Option<Result<Message, tokio_tungstenite::tungstenite::Error>>;

/// The `tools/call` requests of one socket.
#[derive(Default)]
struct Calls {
    waiting: VecDeque<(Value, Value)>,
    running: FuturesUnordered<BoxFuture<'static, Done>>,
    cancels: Vec<(Value, CancellationToken)>,
}

impl Calls {
    fn start(&mut self, app: &Shared, server: &Server) {
        while self.running.len() < server.at_once
            && let Some((id, params)) = self.waiting.pop_front()
        {
            let cancel = CancellationToken::new();
            self.cancels.push((id.clone(), cancel.clone()));
            let call = (server.call)(app.clone(), params, cancel.clone());
            self.running.push(Box::pin(async move { (id, cancel, call.await) }));
        }
    }

    fn cancel(&mut self, gone: &Value) {
        self.waiting.retain(|(id, _)| id != gone);
        self.cancels.iter().filter(|(id, _)| id == gone).for_each(|(_, cancel)| cancel.cancel());
    }

    /// Answers a finished call, unless it was cancelled.
    async fn reply(&mut self, socket: &mut Socket, (id, cancel, result): Done) -> Result<(), String> {
        self.cancels.retain(|(other, _)| *other != id);
        if cancel.is_cancelled() {
            return Ok(());
        }
        send(socket, &id, json!({ "result": result })).await
    }

    /// What started always finishes. A link closed on purpose also answers it, and says what never ran.
    async fn finish(mut self, mut socket: Socket, closing: bool) {
        if closing {
            for (id, _) in std::mem::take(&mut self.waiting) {
                let not_run = refusal("Not run: CodeNomad closed its tools");
                let _ = send(&mut socket, &id, json!({ "result": not_run })).await;
            }
        }
        while let Some(done) = self.running.next().await {
            if closing {
                let _ = self.reply(&mut socket, done).await;
            }
        }
        if closing {
            let _ = tokio::time::timeout(CLOSE, socket.close(None)).await;
        }
    }
}

/// The text of a message, none for a control frame, or how the socket ended.
fn read(message: Received) -> Result<Option<String>, Result<(), String>> {
    match message {
        Some(Ok(Message::Text(text))) => Ok(Some(text.as_str().to_owned())),
        Some(Ok(Message::Close(frame))) => Err(match frame {
            Some(frame) if !frame.reason.is_empty() => Err(frame.reason.to_string()),
            _ => Ok(()),
        }),
        Some(Ok(_)) => Ok(None),
        Some(Err(err)) => Err(Err(err.to_string())),
        None => Err(Ok(())),
    }
}

/// Answers until the socket closes.
async fn answer(
    app: &Shared,
    server: &Server,
    mut socket: Socket,
    ready: &AtomicBool,
    stop: &CancellationToken,
) -> Result<(), String> {
    let mut calls = Calls::default();
    let ended = loop {
        calls.start(app, server);
        let message = tokio::select! {
            biased;
            _ = stop.cancelled() => break Ok(()),
            Some(done) = calls.running.next() => {
                if let Err(err) = calls.reply(&mut socket, done).await {
                    break Err(err);
                }
                continue;
            }
            message = socket.next(), if calls.waiting.len() < WAITING => message,
        };
        let text = match read(message) {
            Ok(Some(text)) => text,
            Ok(None) => continue,
            Err(ended) => break ended,
        };
        let Ok(mut request) = serde_json::from_str::<Value>(&text) else { continue };
        // Responses need no reply.
        let Some(method) = request["method"].as_str().map(str::to_owned) else { continue };
        let id = request["id"].take();
        if !(id.is_string() || id.is_number()) {
            if server.cancellable && method == "notifications/cancelled" {
                calls.cancel(&request["params"]["requestId"]);
            }
            continue;
        }
        if method == "tools/call" {
            calls.waiting.push_back((id, request["params"].take()));
            continue;
        }
        if let Err(err) = send(&mut socket, &id, respond(server, &method, &request["params"])).await {
            break Err(err);
        }
        if method == "tools/list" {
            ready.store(true, Ordering::Release);
        }
    };
    let closing = stop.is_cancelled();
    calls.finish(socket, closing).await;
    if closing { Ok(()) } else { ended }
}

async fn send(socket: &mut Socket, id: &Value, mut reply: Value) -> Result<(), String> {
    reply["jsonrpc"] = json!("2.0");
    reply["id"] = id.clone();
    let sent = tokio::time::timeout(CONNECT, socket.send(Message::text(reply.to_string()))).await;
    sent.map_err(|_| "it stopped reading".to_owned())?.map_err(|err| err.to_string())
}

fn respond(server: &Server, method: &str, params: &Value) -> Value {
    match method {
        "initialize" => json!({ "result": {
            // OpenCode only offers versions it supports.
            "protocolVersion": params["protocolVersion"],
            "capabilities": { "tools": {} },
            "serverInfo": { "name": server.name, "version": env!("CARGO_PKG_VERSION") },
        } }),
        "ping" => json!({ "result": {} }),
        "tools/list" => json!({ "result": { "tools": (server.tools)() } }),
        _ => json!({ "error": { "code": -32601, "message": format!("Method not found: {method}") } }),
    }
}
