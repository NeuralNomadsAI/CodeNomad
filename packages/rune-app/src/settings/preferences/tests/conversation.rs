use super::*;
use crate::transport::{Command, Event, run_backend};
use codenomad_client::{Receiver, Sender, transport::WorkspaceEvent};
use std::sync::Arc;

mod auth_and_cookies;
mod direct_recovery;
mod observer;
mod pagination;
mod transport_and_retry;

async fn start(
    listener: &TcpListener,
    mut backend: Backend,
) -> (Request, Sender<Command>, Receiver<Event>) {
    backend.workspace = "project".into();
    backend.session = "session".into();
    let expected_identity = backend.client.tracks_server_attestation().then(|| {
        backend
            .client
            .server_identity()
            .unwrap_or("fixture-profile")
            .to_owned()
    });
    let (out, events) = bounded(16);
    let (commands, input) = bounded(4);
    platform::spawn(async move {
        run_backend(backend, out, input, Arc::new(|| {}))
            .await
            .unwrap();
    });
    if let Some(id) = expected_identity {
        let meta = request(listener).await;
        assert_eq!(meta.first, "GET /api/meta HTTP/1.1");
        meta.reply(200, json!({"apiContract":1,"serverId":id}))
            .await;
    }
    let mut sse = request(listener).await;
    assert!(sse.first.starts_with("GET /api/events?"));
    sse.socket
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
        .await
        .unwrap();
    let page = request(listener).await;
    assert_eq!(
        page.body,
        json!({"sessionID":"session","target":{"kind":"latest"}})
    );
    page.reply(200, window(&["recent"], true)).await;
    let status = request(listener).await;
    assert_eq!(
        status.first,
        "GET /workspaces/project/instance/api/session/session HTTP/1.1"
    );
    status.reply(200, json!({"data":{}})).await;
    until(&events, |event| matches!(event, Event::Sync(_))).await;
    let inbox = request_raw(listener).await;
    assert_eq!(
        inbox.first,
        "GET /workspaces/project/instance/api/session/session/inbox HTTP/1.1"
    );
    inbox.reply(200, json!({"data":[]})).await;
    until(&events, |event| matches!(event, Event::Inbox { .. })).await;
    (sse, commands, events)
}

fn window(ids: &[&str], older: bool) -> Value {
    json!({
        "status":"window",
        "messages":ids.iter().map(|id| json!({"id":id,"type":"user","text":id})).collect::<Vec<_>>(),
        "older":older.then(|| json!({"kind":"before","messageID":"recent"})),
        "newer":null,"latest":true,
    })
}

async fn until(events: &Receiver<Event>, accept: impl Fn(&Event) -> bool) -> Event {
    timeout(Duration::from_secs(30), async {
        loop {
            let event = events.recv().await.unwrap();
            if accept(&event) {
                return event;
            }
        }
    })
    .await
    .unwrap()
}
