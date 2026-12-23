//! The tools this server gives to OpenCode's models without a plugin. For each folder it opens a WebSocket to
//! `client-mcp` and answers MCP requests over it: OpenCode gives the tools to the conversations of that folder and
//! names the calling one. The tools disappear when the socket closes, so a lost link reconnects.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use axum::http::StatusCode as Status;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    sync::{OwnedSemaphorePermit, Semaphore, watch},
    time::Instant,
};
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

pub(crate) mod claim;

const PATH: &str = "/api/experimental/client-mcp";
/// The server name of the agents' tools, whose links are noted (`claim`).
pub(crate) const AGENT_TOOLS: &str = "codenomad";
const CONNECT: Duration = Duration::from_secs(10);
const CLOSE: Duration = Duration::from_millis(250);
const READ: Duration = Duration::from_secs(5);
const RETRY: std::ops::RangeInclusive<Duration> = Duration::from_millis(500)..=Duration::from_secs(10);
const MAX_BYTES: usize = 1024 * 1024;
/// Calls of one link waiting for their turn; one more is refused.
const WAITING: usize = 64;
/// How long a folder stays recent after work was seen in it.
pub(crate) const RECENT: Duration = Duration::from_secs(30 * 60);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Call = Box<dyn Fn(Shared, Value, CancellationToken) -> BoxFuture<'static, Value> + Send + Sync>;

/// One MCP server: the namespace of its tools, how they are listed and answered.
pub(crate) struct Server {
    pub(crate) name: &'static str,
    pub(crate) tools: Value,
    /// Calls of one link that run together. With 1 they run in the order received.
    pub(crate) at_once: usize,
    /// Whether a cancellation from OpenCode reaches the call. A cancelled call gets no answer.
    pub(crate) cancellable: bool,
    /// Answers the `params` of one `tools/call` with its MCP result.
    pub(crate) call: Call,
}

/// The key of a call's `_meta` under which its link says which folder it came to: OpenCode does not.
pub(crate) const FOLDER: &str = "codenomad/folder";

/// The conversation OpenCode says is calling. The arguments of the model cannot set it.
pub(crate) fn caller(params: &Value) -> Option<&str> {
    params["_meta"]["ai.opencode/sessionID"].as_str()
}

/// The MCP result of a call that failed.
pub(crate) fn refusal(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

/// How the folders of some links stand: `true` once OpenCode listed their tools, `false` while they cannot be linked.
/// A folder being linked, or not linked, is absent.
pub(crate) type Listed = watch::Sender<HashMap<String, bool>>;

pub(crate) struct Links {
    server: Arc<Server>,
    pub(crate) live: HashMap<String, DropGuard>,
    listed: Arc<Listed>,
}

impl Links {
    pub(crate) fn new(server: Server) -> Self {
        Self::publishing(server, Default::default())
    }

    /// Links whose folders `before_send` waits for.
    pub(crate) fn publishing(server: Server, listed: Arc<Listed>) -> Self {
        Self { server: Arc::new(server), live: HashMap::new(), listed }
    }

    /// Links exactly these directories, until `stop`.
    pub(crate) fn keep(&mut self, app: &Shared, directories: &HashSet<&String>, stop: &CancellationToken) {
        self.live.retain(|directory, _| {
            let kept = directories.contains(directory);
            if !kept && self.server.name == AGENT_TOOLS {
                claim::release(app, directory);
            }
            kept
        });
        // After those links are stopped: a stopped one writes no more.
        self.listed.send_modify(|folders| folders.retain(|directory, _| self.live.contains_key(directory)));
        self.add(app, directories, stop);
    }

    /// Links these directories too.
    pub(crate) fn add(&mut self, app: &Shared, directories: &HashSet<&String>, stop: &CancellationToken) {
        for directory in directories {
            if self.live.contains_key(*directory) {
                continue;
            }
            let stop = stop.child_token();
            let folder = Folder { directory: (*directory).clone(), listed: self.listed.clone(), stop: stop.clone() };
            tokio::spawn(serve(app.clone(), self.server.clone(), folder));
            self.live.insert((*directory).clone(), stop.drop_guard());
        }
    }

    /// Stops every link.
    pub(crate) fn clear(&mut self) {
        self.live.clear();
        self.listed.send_modify(HashMap::clear);
    }

    /// A link lists its tools once: another list takes new links.
    pub(crate) fn replace(&mut self, server: Server) {
        self.clear();
        self.server = Arc::new(server);
    }

    /// OpenCode has listed the tools: a turn sent now finds them.
    pub(crate) fn ready(&self, directory: &str) -> bool {
        self.listed.borrow().get(directory) == Some(&true)
    }
}

/// The folder of one link, and where it says how it stands.
struct Folder {
    directory: String,
    listed: Arc<Listed>,
    stop: CancellationToken,
}

impl Folder {
    /// A stopped link writes nothing: the next one of its folder may have written already.
    fn set(&self, tools: Option<bool>) {
        self.listed.send_modify(|folders| match tools {
            _ if self.stop.is_cancelled() => {}
            Some(listed) => {
                folders.insert(self.directory.clone(), listed);
            }
            None => {
                folders.remove(&self.directory);
            }
        });
    }
}

/// Before a send that starts a turn: links its folder and waits until `until` for OpenCode to list the tools. Nothing
/// waits for a linked folder, for one that cannot be linked, or when no tool is served. The send goes out either way.
pub(crate) async fn before_send(app: &App, directory: &str, until: Instant) {
    if !app.link_served.load(Ordering::Relaxed) {
        return;
    }
    // Without OpenCode, nothing is linked.
    let Some(endpoint) = app.native.endpoint() else { return };
    let linked = async {
        let Some(place) = place(app, directory).await else { return };
        // With another server running, only the open projects are linked.
        if place.window.is_none() && app.link_shared.load(Ordering::Relaxed) {
            return;
        }
        // Noted here: the send does not wait for the other conversations at work to be read.
        app.link_places.lock().unwrap().insert(directory.to_owned(), place);
        let mut folders = app.link_listed.subscribe();
        if folders.borrow().contains_key(directory) {
            return;
        }
        app.link_wake.notify_one();
        tokio::select! {
            _ = app.native.wait_retired(&endpoint) => {}
            _ = folders.wait_for(|folders| folders.contains_key(directory)) => {}
        }
    };
    let _ = tokio::time::timeout_at(until, linked).await;
}

/// A client opens a conversation of `directory`: its folder is linked ahead of the next send, as after work there.
pub(crate) fn shown(app: &Shared, directory: &str) {
    if app.link_served.load(Ordering::Relaxed) {
        let (app, directory) = (app.clone(), directory.to_owned());
        tokio::spawn(async move {
            if let Some(place) = place(&app, &directory).await {
                app.link_places.lock().unwrap().insert(directory, place);
                app.link_wake.notify_one();
            }
        });
    }
}

/// With another server running, whether the texts of the conversations of `directory` are this server's to write: a
/// folder of an open project, which OpenCode was not given to another server since.
pub(crate) async fn writes_for(app: &App, directory: &str) -> bool {
    let target = ownership::resolve_session_target(app, directory).await;
    target.is_some_and(|(window, _)| window.is_some()) && !claim::held_elsewhere(app, directory)
}

/// `directory` with a conversation at work now. `None` when it is gone or this server does not serve it.
async fn place(app: &App, directory: &str) -> Option<Place> {
    if !tokio::fs::try_exists(directory).await.unwrap_or(false) {
        return None;
    }
    let known = app.link_places.lock().unwrap().get(directory).and_then(|place| place.window);
    let window = match known {
        Some(window) => Some(window),
        None => ownership::resolve_session_target(app, directory).await?.0.map(|window| window.id),
    };
    Some(Place { window, worked: Instant::now() })
}

/// The next request can come from a conversation at work. The event does not say where it is.
pub(crate) fn seen(app: &App, kind: &str, event: &Value) {
    // Kept only while Missions or the tools look. Steps and ends keep a long turn recent.
    if (app.missions.get().is_some() || app.link_served.load(Ordering::Relaxed))
        && matches!(
            kind,
            "session.created"
                | "session.step.started"
                | "session.execution.started"
                | "session.execution.succeeded"
                | "session.execution.failed"
                | "session.execution.interrupted"
        )
        && let Some(session) = event["data"]["sessionID"].as_str()
    {
        app.link_callers.lock().unwrap().insert(session.to_owned());
    }
}

/// A folder where a conversation worked: the window of its project if one is open, and when. Without one, it is
/// forgotten `RECENT` after its last work.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    window: Option<uuid::Uuid>,
    worked: Instant,
}

/// The folders Missions link: those of the open projects, and those of them where a conversation worked since the
/// server started.
pub(crate) async fn places(app: &App, endpoint: &Endpoint, stop: &CancellationToken) -> HashSet<String> {
    let windows = look(app, endpoint, stop).await;
    let known = app.link_places.lock().unwrap();
    let inside = known.iter().filter(|(_, place)| place.window.is_some()).map(|(folder, _)| folder.clone());
    inside.chain(windows.into_values().flatten()).collect()
}

/// The folders where a conversation worked lately, in an open project or not.
pub(crate) async fn recent(app: &App, endpoint: &Endpoint, stop: &CancellationToken) -> HashSet<String> {
    look(app, endpoint, stop).await;
    lately(app)
}

/// [`recent`] without looking again. With another server running, only the open projects: each serves its own.
pub(crate) fn lately(app: &App) -> HashSet<String> {
    let shared = app.link_shared.load(Ordering::Relaxed);
    let known = app.link_places.lock().unwrap();
    let lately =
        known.iter().filter(|(_, place)| place.worked.elapsed() < RECENT && (!shared || place.window.is_some()));
    lately.map(|(folder, _)| folder.clone()).collect()
}

/// Finds where the conversations seen since the last look are and forgets the folders that went. Gives the open
/// windows. `link_places` is not held while OpenCode is read.
async fn look(app: &App, endpoint: &Endpoint, stop: &CancellationToken) -> HashMap<uuid::Uuid, Option<String>> {
    let callers = std::mem::take(&mut *app.link_callers.lock().unwrap());
    for session in callers {
        let record = tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            record = crate::opencode::session_record_with_timeout_at(app, endpoint, &session, READ) => record,
        };
        let folder = match record {
            Ok(record) => record["location"]["directory"].as_str().map(str::to_owned),
            // Deleted, or not a conversation.
            Err((Status::NOT_FOUND | Status::BAD_REQUEST, _)) => continue,
            Err(_) => None,
        };
        let Some(folder) = folder else {
            app.link_callers.lock().unwrap().insert(session);
            continue;
        };
        let Some(place) = place(app, &folder).await else { continue };
        app.link_places.lock().unwrap().insert(folder, place);
    }
    let windows: HashMap<uuid::Uuid, Option<String>> = {
        let inner = app.inner.lock().unwrap();
        let root = |window: &crate::Workspace| window.location["directory"].as_str().map(str::to_owned);
        inner.workspaces.iter().map(|window| (window.id, root(window))).collect()
    };
    // The disk is read with `link_places` free: a slow one must hold neither Missions nor memory.
    let known = app.link_places.lock().unwrap().clone();
    let mut gone = HashMap::new();
    for (folder, place) in known {
        let wanted = match place.window {
            Some(window) => windows.contains_key(&window),
            None => place.worked.elapsed() < RECENT,
        };
        if !(wanted && tokio::fs::try_exists(&folder).await.unwrap_or(false)) {
            gone.insert(folder, place.worked);
        }
    }
    // An entry refreshed meanwhile stays.
    app.link_places.lock().unwrap().retain(|folder, place| gone.get(folder) != Some(&place.worked));
    windows
}

async fn serve(app: Shared, server: Arc<Server>, folder: Folder) {
    let (directory, stop) = (&folder.directory, &folder.stop);
    let mut delay = *RETRY.start();
    let mut last = String::new();
    let slots = Arc::new(Semaphore::new(server.at_once));
    loop {
        // Linking a directory loads it in OpenCode, which would hold a worktree that is being deleted.
        let checkout = fence::checkout_root(&app.scope, std::path::Path::new(directory));
        if fence::is_deleting_root(&fence::identity(&checkout)) {
            folder.set(Some(false));
        } else if let Some(endpoint) = app.native.endpoint() {
            let connected = tokio::select! {
                biased;
                _ = stop.cancelled() => return,
                socket = connect(&endpoint, directory, server.name) => socket,
            };
            let ended = match connected {
                Ok(socket) => {
                    let linked = Instant::now();
                    let ended = answer(&app, &server, &endpoint, socket, &folder, &slots).await;
                    // A link closed soon after it opened is retried more and more slowly, its reason logged once, and
                    // sends stop waiting for it.
                    if linked.elapsed() > *RETRY.end() {
                        folder.set(None);
                        delay = *RETRY.start();
                        last.clear();
                    } else {
                        folder.set(Some(false));
                    }
                    ended
                }
                Err(err) => {
                    folder.set(Some(false));
                    Err(err)
                }
            };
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

/// The number of a started call, its MCP id, its cancellation and its result.
type Done = (u64, Value, CancellationToken, Value);
type Received = Option<Result<Message, tokio_tungstenite::tungstenite::Error>>;

/// The `tools/call` requests of one socket.
#[derive(Default)]
struct Calls {
    waiting: VecDeque<(Value, Value)>,
    running: FuturesUnordered<BoxFuture<'static, Done>>,
    /// By number: a client can give two calls one id.
    cancels: Vec<(u64, Value, CancellationToken)>,
    started: u64,
}

impl Calls {
    /// Starts the next waiting call, which keeps `slot` until it ends.
    fn start(&mut self, app: &Shared, server: &Server, slot: OwnedSemaphorePermit) {
        let Some((id, params)) = self.waiting.pop_front() else { return };
        self.started += 1;
        let (number, cancel) = (self.started, CancellationToken::new());
        self.cancels.push((number, id.clone(), cancel.clone()));
        let call = (server.call)(app.clone(), params, cancel.clone());
        self.running.push(Box::pin(async move {
            let result = call.await;
            drop(slot);
            (number, id, cancel, result)
        }));
    }

    fn cancel(&mut self, gone: &Value) {
        self.waiting.retain(|(id, _)| id != gone);
        self.cancels.iter().filter(|(_, id, _)| id == gone).for_each(|(_, _, cancel)| cancel.cancel());
    }

    /// Answers a finished call, unless it was cancelled.
    async fn reply(&mut self, socket: &mut Socket, (number, id, cancel, result): Done) -> Result<(), String> {
        self.cancels.retain(|(other, _, _)| *other != number);
        if cancel.is_cancelled() {
            return Ok(());
        }
        send(socket, &id, json!({ "result": result })).await
    }

    /// For a link closed on purpose: says what never ran, and answers what did.
    async fn close(mut self, mut socket: Socket) {
        let not_run = json!({ "result": refusal("Not run: CodeNomad closed its tools") });
        let waiting = std::mem::take(&mut self.waiting);
        // One deadline for all: a server that stopped reading must not hold them.
        let _ = tokio::time::timeout(CLOSE, async {
            for (id, _) in waiting {
                if send(&mut socket, &id, not_run.clone()).await.is_err() {
                    break;
                }
            }
        })
        .await;
        while let Some(done) = self.running.next().await {
            let _ = self.reply(&mut socket, done).await;
        }
        let _ = tokio::time::timeout(CLOSE, socket.close(None)).await;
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

/// Answers until the socket closes or its OpenCode is replaced. Whatever ends it, the calls it started finish.
async fn answer(
    app: &Shared,
    server: &Server,
    endpoint: &Arc<Endpoint>,
    mut socket: Socket,
    folder: &Folder,
    slots: &Arc<Semaphore>,
) -> Result<(), String> {
    let mut calls = Calls::default();
    let retired = app.native.wait_retired(endpoint);
    tokio::pin!(retired);
    let ended = loop {
        let message = tokio::select! {
            biased;
            _ = folder.stop.cancelled() => break Ok(()),
            // The next connection goes to the OpenCode that replaced it.
            _ = &mut retired => break Ok(()),
            Some(done) = calls.running.next() => {
                if let Err(err) = calls.reply(&mut socket, done).await {
                    break Err(err);
                }
                continue;
            }
            // The calls a lost socket left running keep their slots: the next ones wait for them.
            Ok(slot) = slots.clone().acquire_owned(), if !calls.waiting.is_empty() => {
                calls.start(app, server, slot);
                continue;
            }
            message = socket.next() => message,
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
        let reply = match method.as_str() {
            "tools/call" if calls.waiting.len() < WAITING => {
                let mut params = request["params"].take();
                if let Some(meta) = params.get_mut("_meta").and_then(Value::as_object_mut) {
                    meta.insert(FOLDER.to_owned(), json!(folder.directory));
                }
                calls.waiting.push_back((id, params));
                continue;
            }
            // The socket is always read: a cancellation, a ping or a close must be seen.
            "tools/call" => json!({ "result": refusal("Not run: too many calls are waiting") }),
            _ => respond(server, &method, &request["params"]),
        };
        // Noted before the answer, which gives OpenCode what it needs to hand the folder to this link.
        if method == "tools/list" && server.name == AGENT_TOOLS {
            claim::take(app, &folder.directory);
        }
        if let Err(err) = send(&mut socket, &id, reply).await {
            break Err(err);
        }
        if method == "tools/list" {
            folder.set(Some(true));
        }
    };
    if folder.stop.is_cancelled() {
        calls.close(socket).await;
        return Ok(());
    }
    // What started still finishes, without delaying the next connection.
    tokio::spawn(calls.running.collect::<Vec<_>>());
    ended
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
        "tools/list" => json!({ "result": { "tools": server.tools } }),
        _ => json!({ "error": { "code": -32601, "message": format!("Method not found: {method}") } }),
    }
}
