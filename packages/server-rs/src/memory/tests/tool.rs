//! The `memory` tool as OpenCode reaches it, over `client-mcp`.
use super::super::lock;
use super::super::store::{Namespace, Store};
use super::{memory_app, open_memory_project, temp, wait_for_memory_lock_candidate};
use crate::tool_link::{Links, Server};
use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse};
use futures_util::{SinkExt, StreamExt};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    fs,
    net::SocketAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, handshake::derive_accept_key, protocol::Role},
};
use tokio_util::sync::CancellationToken;

type Socket = WebSocketStream<TokioIo<hyper::upgrade::Upgraded>>;

/// OpenCode with `ses_memory` in the project, `ses_elsewhere` outside, and the tool sockets opened to it.
async fn opencode(project: &Path) -> (SocketAddr, mpsc::Receiver<Socket>) {
    let (sockets, opened) = mpsc::channel(4);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let project = project.to_path_buf();
    let router = Router::new().fallback(move |mut request: Request| {
        let (sockets, project) = (sockets.clone(), project.clone());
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
                "/api/session/ses_elsewhere" => ("ses_elsewhere", project.with_file_name("elsewhere")),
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
    let project = dunce::canonicalize(&base).unwrap().join("project");
    fs::create_dir(&project).unwrap();
    fs::create_dir(project.with_file_name("elsewhere")).unwrap();
    let (address, mut sockets) = opencode(&project).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    open_memory_project(&app, project.clone());
    let stop = CancellationToken::new();
    let mut links = Links::new(crate::agent_tools::server());
    let directory = project.to_str().unwrap().to_owned();
    links.keep(&app, &[&directory].into(), &stop);
    let mut socket = sockets.recv().await.unwrap();
    let refused = |reply: &Value| reply["result"]["isError"] == true;

    // Named by no one, by something that is not an ID, or from a folder that is not an open project.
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
    stop.cancel();
}

/// Missions count on it: a change reads what the previous one wrote.
#[tokio::test]
async fn a_link_that_takes_one_call_at_a_time_runs_them_in_the_order_received() {
    let base = temp("native-tool-order");
    let (address, mut sockets) = opencode(&base).await;
    let app = memory_app(&base, crate::opencode::Native::test_connection(address));
    let steps = Arc::new(Mutex::new(Vec::new()));
    let log = steps.clone();
    let server = Server {
        name: "missions",
        tools: || json!([]),
        at_once: 1,
        cancellable: false,
        call: Box::new(move |_, params, _| {
            let log = log.clone();
            Box::pin(async move {
                let first = params["first"] == true;
                log.lock().unwrap().push((first, "start"));
                tokio::time::sleep(Duration::from_millis(if first { 100 } else { 0 })).await;
                log.lock().unwrap().push((first, "end"));
                json!({})
            })
        }),
    };
    let stop = CancellationToken::new();
    let mut links = Links::new(server);
    let directory = base.to_str().unwrap().to_owned();
    links.keep(&app, &[&directory].into(), &stop);
    let mut socket = sockets.recv().await.unwrap();
    for (id, first) in [(1, true), (2, false)] {
        tell(&mut socket, json!({ "id": id, "method": "tools/call", "params": { "first": first } })).await;
    }
    assert_eq!(hear(&mut socket).await["id"], 1);
    assert_eq!(hear(&mut socket).await["id"], 2);
    assert_eq!(*steps.lock().unwrap(), [(true, "start"), (true, "end"), (false, "start"), (false, "end")]);
    stop.cancel();
}
