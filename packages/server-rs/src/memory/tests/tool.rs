//! The `memory` tool as OpenCode reaches it, over `client-mcp`.
use super::super::lock;
use super::super::store::{Namespace, Store};
use super::{memory_app, open_memory_project, temp, wait_for_memory_lock_candidate};
use crate::tool_link::{self, Links, Server};
use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    fs,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use tokio_util::sync::CancellationToken;

type Socket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

/// OpenCode with `ses_memory` in the project, `ses_elsewhere` elsewhere, and the tool sockets opened to it.
async fn opencode(project: &Path, elsewhere: &Path) -> (SocketAddr, mpsc::Receiver<Socket>) {
    let (sockets, opened) = mpsc::channel(4);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (project, elsewhere) = (project.to_path_buf(), elsewhere.to_path_buf());
    let router = Router::new().fallback(move |mut request: Request| {
        let (sockets, project, elsewhere) = (sockets.clone(), project.clone(), elsewhere.clone());
        async move {
            if request.uri().path() == "/api/experimental/client-mcp" {
                let accept = derive_accept_key(request.headers()["sec-websocket-key"].as_bytes());
                let upgrade = hyper::upgrade::on(&mut request);
                tokio::spawn(async move {
                    let stream = TokioIo::new(upgrade.await.unwrap());
                    let _ = sockets.send(WebSocketStream::from_raw_socket(stream, Role::Server, None).await).await;
                });
                let headers =
                    [("connection", "Upgrade"), ("upgrade", "websocket"), ("sec-websocket-accept", accept.as_str())];
                return (StatusCode::SWITCHING_PROTOCOLS, headers).into_response();
            }
            let (id, directory) = match request.uri().path() {
                "/api/session/ses_memory" => ("ses_memory", project),
                "/api/session/ses_elsewhere" => ("ses_elsewhere", elsewhere),
                _ => return StatusCode::NOT_FOUND.into_response(),
            };
            Json(json!({ "data": { "id": id, "location": { "directory": directory } } })).into_response()
        }
    });
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (address, opened)
}

async fn tell(socket: &mut Socket, mut message: Value) {
    message["jsonrpc"] = json!("2.0");
    socket.send(Message::text(message.to_string())).await.unwrap();
}

async fn hear(socket: &mut Socket) -> Value {
    let message = tokio::time::timeout(Duration::from_secs(20), socket.next()).await.expect("a reply");
    serde_json::from_str(message.unwrap().unwrap().to_text().unwrap()).unwrap()
}

fn call(id: u64, session: &str, arguments: Value) -> Value {
    let meta = json!({ "ai.opencode/sessionID": session });
    json!({ "id": id, "method": "tools/call", "params": { "name": "memory", "arguments": arguments, "_meta": meta } })
}

fn save(title: &str) -> Value {
    json!({ "action": "save", "scope": "global", "title": title, "type": "fact", "text": "Text." })
}

#[tokio::test]
async fn the_tool_acts_only_for_the_named_conversation_and_a_cancelled_write_is_not_done() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("native-tool");
    let project = base.join("project");
    fs::create_dir(&project).unwrap();
    // Beside the folder the server serves: inside it, a folder of no open project would be accepted.
    let elsewhere = temp("native-tool-elsewhere");
    let (address, mut sockets) = opencode(&project, &elsewhere).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    open_memory_project(&app, project.clone());
    let stop = CancellationToken::new();
    let mut links = Links::new(crate::agent_tools::server(vec![crate::memory::tool_definition()]));
    let directory = project.to_str().unwrap().to_owned();
    links.keep(&app, &[&directory].into(), &stop);
    let mut socket = sockets.recv().await.unwrap();
    let refused = |reply: &Value| reply["result"]["isError"] == true;

    // Named by no one, by something that is not an ID, or from a folder the server does not serve.
    let unnamed = json!({ "id": 1, "method": "tools/call",
        "params": { "name": "memory", "arguments": save("Foreign") } });
    let others = [call(2, "../ses_memory", save("Foreign")), call(3, "ses_elsewhere", save("Foreign"))];
    for request in [unnamed].into_iter().chain(others) {
        tell(&mut socket, request).await;
        let reply = hear(&mut socket).await;
        assert!(refused(&reply), "{reply}");
    }
    tell(&mut socket, call(4, "ses_memory", save("Kept"))).await;
    let saved = hear(&mut socket).await;
    assert!(!refused(&saved), "{saved}");

    // A write waiting for the repository does not hold other calls back, and is cancelled there.
    let held = lock::acquire(&base.join("memory"), None).await.unwrap();
    tell(&mut socket, call(5, "ses_memory", save("Cancelled"))).await;
    wait_for_memory_lock_candidate(&base).await;
    tell(&mut socket, call(6, "ses_elsewhere", save("Foreign"))).await;
    assert_eq!(hear(&mut socket).await["id"], 6);
    tell(&mut socket, json!({ "method": "notifications/cancelled", "params": { "requestId": 5 } })).await;
    tell(&mut socket, json!({ "id": 7, "method": "ping" })).await;
    assert_eq!(hear(&mut socket).await["id"], 7);
    held.release().await.unwrap();
    tell(&mut socket, call(8, "ses_memory", json!({ "action": "list", "scope": "global" }))).await;
    let listed = hear(&mut socket).await;
    assert_eq!(listed["id"], 8, "a cancelled call gets no answer: {listed}");

    let off = json!({ "memoryEnabled": false });
    assert!(app.settings.patch(crate::settings::Kind::Config, "server", &off).is_ok());
    tell(&mut socket, call(9, "ses_memory", save("Late"))).await;
    let reply = hear(&mut socket).await;
    assert!(refused(&reply), "{reply}");

    let entries = Store::new(&base).list(&Namespace::Global, None).await.unwrap();
    assert_eq!(entries.iter().map(|entry| entry.title.as_str()).collect::<Vec<_>>(), ["Kept"]);
    drop(links);

    // Alone, memory lets go of a folder half an hour after its last work. Missions keep it.
    let at_work = json!({ "data": { "sessionID": "ses_memory" } });
    tool_link::seen(&app, "session.execution.started", &at_work);
    assert!(app.link_callers.lock().unwrap().is_empty(), "nothing is noted while nothing looks");
    app.link_served.store(true, Ordering::Relaxed);
    tool_link::seen(&app, "session.execution.started", &at_work);
    let endpoint = app.native.endpoint().unwrap();
    assert_eq!(tool_link::recent(&app, &endpoint, &stop).await, [directory.clone()].into());
    tokio::time::pause();
    tokio::time::advance(tool_link::RECENT).await;
    assert!(tool_link::recent(&app, &endpoint, &stop).await.is_empty());
    assert!(tool_link::places(&app, &endpoint, &stop).await.contains(&directory));
}

/// The plugin's path to the same write: nothing is journaled once its request is dropped.
#[tokio::test]
async fn an_abandoned_bridge_write_is_not_done() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("native-tool-bridge");
    let project = base.join("project");
    fs::create_dir(&project).unwrap();
    let (address, _sockets) = opencode(&project, &base).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    open_memory_project(&app, project);
    let held = lock::acquire(&base.join("memory"), None).await.unwrap();
    let command = json!({ "action": "save", "scope": "global",
        "content": { "title": "Abandoned", "type": "fact", "text": "Text." } });
    tokio::select! {
        _ = crate::memory::bridge(&app, "memory-input", "ses_memory", Some(command)) => panic!("the lock is held"),
        _ = wait_for_memory_lock_candidate(&base) => {}
    }
    let left = async {
        let waiting = |entry: fs::DirEntry| entry.file_name().to_string_lossy().starts_with("memory.lock.");
        while fs::read_dir(&base).unwrap().flatten().any(waiting) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), left).await.expect("the write leaves the queue");
    held.release().await.unwrap();
    assert!(Store::new(&base).list(&Namespace::Global, None).await.unwrap().is_empty());
}

/// A lost socket: Missions must not count on its tools, the next one comes at once, and calls keep their order.
#[tokio::test]
async fn a_lost_link_comes_back_while_a_call_runs_and_the_next_call_waits_for_it() {
    let base = temp("native-tool-order");
    let (address, mut sockets) = opencode(&base, &base).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    let (steps, release) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Notify::new()));
    let (log, gate) = (steps.clone(), release.clone());
    let server = Server {
        name: "missions",
        tools: json!([]),
        at_once: 1,
        cancellable: false,
        call: Box::new(move |_, params, _| {
            let (log, gate) = (log.clone(), gate.clone());
            Box::pin(async move {
                let first = params["first"] == true;
                log.lock().unwrap().push((first, "start"));
                if first {
                    gate.notified().await;
                }
                log.lock().unwrap().push((first, "end"));
                json!({})
            })
        }),
    };
    let stop = CancellationToken::new();
    let mut links = Links::new(server);
    let directory = base.to_str().unwrap().to_owned();
    links.keep(&app, &[&directory].into(), &stop);
    let request = |id: u64, first: bool| json!({ "id": id, "method": "tools/call", "params": { "first": first } });
    let mut socket = sockets.recv().await.unwrap();
    tell(&mut socket, json!({ "id": 0, "method": "tools/list" })).await;
    hear(&mut socket).await;
    tell(&mut socket, request(1, true)).await;
    while steps.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Its OpenCode is replaced, then the next socket is lost: the call goes on through both.
    app.native.replace_test_endpoint(address);
    drop(sockets.recv().await.unwrap());

    let again = tokio::time::timeout(Duration::from_secs(20), sockets.recv()).await;
    let mut socket = again.expect("a new socket while the call runs").unwrap();
    assert!(!links.ready(&directory), "the new socket has not listed the tools");
    tell(&mut socket, request(2, false)).await;
    tell(&mut socket, json!({ "id": 3, "method": "ping" })).await;
    assert_eq!(hear(&mut socket).await["id"], 3);
    assert_eq!(steps.lock().unwrap().len(), 1);
    release.notify_one();
    assert_eq!(hear(&mut socket).await["id"], 2);
    assert_eq!(*steps.lock().unwrap(), [(true, "start"), (true, "end"), (false, "start"), (false, "end")]);
    stop.cancel();
}

/// A send waits while its folder is being linked, and only then.
#[tokio::test]
async fn a_send_waits_for_the_tools_of_its_folder_only_while_they_are_being_linked() {
    let base = temp("native-tool-send");
    let (address, mut sockets) = opencode(&base, &base).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    app.link_served.store(true, Ordering::Relaxed);
    let mut links = Links::publishing(crate::agent_tools::server(Vec::new()), app.link_listed.clone());
    open_memory_project(&app, base.clone());
    let directory = base.to_str().unwrap().to_owned();
    let send = |directory: String| {
        let app = app.clone();
        let until = tokio::time::Instant::now() + Duration::from_secs(60);
        tokio::spawn(async move { tool_link::before_send(&app, &directory, until).await })
    };
    let soon = |sent| tokio::time::timeout(Duration::from_secs(20), sent);

    let first = send(directory.clone());
    app.link_wake.notified().await;
    assert!(!first.is_finished(), "nothing is linked yet");
    let stop = CancellationToken::new();
    links.keep(&app, &[&directory].into(), &stop);
    let mut socket = sockets.recv().await.unwrap();
    tell(&mut socket, json!({ "id": 0, "method": "tools/list" })).await;
    hear(&mut socket).await;
    soon(first).await.expect("the tools are listed").unwrap();
    soon(send(directory.clone())).await.expect("a linked folder").unwrap();

    // Neither a folder that is gone nor an OpenCode that cannot be linked holds a send.
    soon(send(base.join("gone").to_str().unwrap().to_owned())).await.expect("a folder that is gone").unwrap();
    app.native.replace_test_endpoint("127.0.0.1:1".parse().unwrap());
    fs::create_dir(base.join("other")).unwrap();
    let other = base.join("other").to_str().unwrap().to_owned();
    links.keep(&app, &[&other].into(), &stop);
    soon(send(other)).await.expect("a folder that cannot be linked").unwrap();
    stop.cancel();
}

#[test]
fn a_window_opened_while_the_folders_are_read_keeps_its_folder() {
    // One blocking thread, held: the disk read of the look waits for it.
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(1).build().unwrap();
    runtime.block_on(async {
        let base = temp("native-tool-window");
        let app = memory_app(&base, crate::opencode::Native::test_connection("127.0.0.1:1".parse().unwrap()));
        let endpoint = app.native.endpoint().unwrap();
        let directory = base.to_str().unwrap().to_owned();
        let at_work = |window| tool_link::Place { window, worked: tokio::time::Instant::now() };
        app.link_places.lock().unwrap().insert(directory.clone(), at_work(None));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let busy = tokio::task::spawn_blocking(move || held.recv());
        let stop = CancellationToken::new();
        let mut look = Box::pin(tool_link::recent(&app, &endpoint, &stop));
        assert!(futures_util::poll!(look.as_mut()).is_pending());
        open_memory_project(&app, base.clone());
        let window = app.inner.lock().unwrap().workspaces[0].id;
        app.link_places.lock().unwrap().insert(directory.clone(), at_work(Some(window)));
        drop(release);
        let _ = busy.await;
        look.await;
        assert_eq!(app.link_places.lock().unwrap()[&directory].window, Some(window));
    });
}

/// With another server on the same OpenCode, this one links the folders of its open projects only.
#[tokio::test]
async fn with_another_server_only_the_open_projects_are_linked() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("native-tool-shared");
    let (project, outside) = (base.join("project"), base.join("outside"));
    fs::create_dir(&project).unwrap();
    // Served, being inside the server's folder, but not an open project.
    fs::create_dir(&outside).unwrap();
    let (address, _sockets) = opencode(&project, &outside).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    app.link_served.store(true, Ordering::Relaxed);
    open_memory_project(&app, project.clone());
    let endpoint = app.native.endpoint().unwrap();
    let stop = CancellationToken::new();
    let directory = project.to_str().unwrap().to_owned();

    for session in ["ses_memory", "ses_elsewhere"] {
        tool_link::seen(&app, "session.execution.started", &json!({ "data": { "sessionID": session } }));
    }
    assert_eq!(tool_link::recent(&app, &endpoint, &stop).await.len(), 2, "alone, any served folder");
    app.link_shared.store(true, Ordering::Relaxed);
    assert_eq!(tool_link::lately(&app), [directory.clone()].into());
    let until = tokio::time::Instant::now() + Duration::from_secs(60);
    let send = tool_link::before_send(&app, outside.to_str().unwrap(), until);
    tokio::time::timeout(Duration::from_secs(20), send).await.expect("no link to wait for");

    assert!(tool_link::writes_for(&app, &directory).await);
    assert!(!tool_link::writes_for(&app, outside.to_str().unwrap()).await, "not an open project");

    // A window closes, as at a restart of the application: the folder at work stays linked, unless shared.
    app.inner.lock().unwrap().workspaces.clear();
    assert!(tool_link::recent(&app, &endpoint, &stop).await.is_empty(), "shared: open projects only");
    app.link_shared.store(false, Ordering::Relaxed);
    assert!(tool_link::lately(&app).contains(&directory));
    stop.cancel();
}
