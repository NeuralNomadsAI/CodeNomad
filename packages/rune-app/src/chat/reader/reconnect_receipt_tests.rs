use super::Reader;
use crate::{
    Phase, init, poll_chat,
    transport::{Command, Event},
};
use codenomad_client::{Sender, bounded};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

fn window_json(ids: &[&str]) -> Value {
    json!({
        "status": "window",
        "messages": ids
            .iter()
            .map(|id| json!({"id": id, "type": "user", "text": id}))
            .collect::<Vec<_>>(),
        "older": null,
        "newer": null,
        "latest": true,
    })
}

struct HttpRequest {
    socket: TcpStream,
    first: String,
    body: Value,
}

impl HttpRequest {
    async fn accept(listener: &TcpListener) -> Self {
        let (socket, _) = timeout(Duration::from_secs(30), listener.accept())
            .await
            .expect("timed out waiting for HTTP connection")
            .unwrap();
        read_from_socket(socket).await
    }

    async fn reply_json(mut self, status: u16, extra_headers: &str, body: Value) {
        let payload = body.to_string();
        let reason = match status {
            200 => "OK",
            502 => "Bad Gateway",
            _ => "ERROR",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        self.socket.write_all(response.as_bytes()).await.unwrap();
        let _ = self.socket.shutdown().await;
    }
}

async fn read_from_socket(mut socket: TcpStream) -> HttpRequest {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = timeout(Duration::from_secs(30), socket.read(&mut buf))
            .await
            .expect("timed out reading HTTP headers")
            .unwrap();
        assert!(n > 0, "unexpected EOF while reading HTTP headers");
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
    let first = head.lines().next().unwrap_or_default().to_owned();
    let content_len = head
        .lines()
        .find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while raw.len() - header_end < content_len {
        let n = timeout(Duration::from_secs(30), socket.read(&mut buf))
            .await
            .expect("timed out reading HTTP body")
            .unwrap();
        assert!(n > 0, "unexpected EOF while reading HTTP body");
        raw.extend_from_slice(&buf[..n]);
    }
    let body_bytes = &raw[header_end..header_end + content_len];
    let body = if body_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body_bytes).unwrap_or(Value::Null)
    };
    HttpRequest {
        socket,
        first,
        body,
    }
}

struct ReconnectFixture {
    listener: TcpListener,
    sse: HttpRequest,
    held_refresh: HttpRequest,
    state: crate::State,
    commands: Sender<Command>,
    transport: tokio::task::JoinHandle<()>,
}

async fn setup_held_reconnect_refresh() -> ReconnectFixture {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut backend = crate::backend::Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "workspace".into();
    backend.session = "session".into();

    let (reader, lane) = Reader::open();
    let (out, incoming) = bounded(32);
    let (commands, input) = bounded(8);
    let transport_backend = backend.clone();
    let transport = tokio::spawn(async move {
        codenomad_client::transport::run_backend_reading(
            transport_backend,
            out,
            input,
            Arc::new(|| {}),
            lane,
        )
        .await
        .unwrap();
    });

    let connected = timeout(Duration::from_secs(30), incoming.recv())
        .await
        .expect("timed out waiting for Connected")
        .unwrap();
    assert!(matches!(connected, Event::Connected(_)));

    let mut state = init();
    state.show_chat();
    state.reader = Some(reader);
    state.incoming = Some(incoming);
    state.commands = Some(commands.clone());
    state
        .transcript_display
        .messages
        .seed_backend(backend.clone());
    state.composer.picker.bind(backend);
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
    agent.online = true;
    agent.known = true;
    state.agent = Some(agent);

    let mut sse = HttpRequest::accept(&listener).await;
    assert!(sse.first.starts_with("GET /api/events?"));
    sse.socket
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while state.phase != Phase::Ready || state.messages.is_empty() {
        poll_chat(&mut state, 16);
        if let Ok(Ok((socket, _))) = timeout(Duration::from_millis(20), listener.accept()).await {
            let req = read_from_socket(socket).await;
            if req
                .first
                .starts_with("POST /api/workspaces/workspace/session-history/window ")
            {
                req.reply_json(200, "", window_json(&["cached"])).await;
            } else if req.first == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
            {
                req.reply_json(200, "", json!({"data": {}})).await;
            } else if req
                .first
                .starts_with("GET /workspaces/workspace/instance/api/session/session/inbox ")
            {
                req.reply_json(200, "", json!({"data": []})).await;
            } else {
                req.reply_json(200, "", json!({})).await;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out reaching initial Ready state"
        );
    }

    sse.socket
        .write_all(
            b"data: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"disconnected\"}\n\n",
        )
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !state.phase.reconnecting() {
        poll_chat(&mut state, 16);
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for Reconnecting"
        );
    }

    sse.socket
        .write_all(
            b"data: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"connected\"}\n\n",
        )
        .await
        .unwrap();

    let mut held_refresh: Option<HttpRequest> = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while held_refresh.is_none() || state.phase != Phase::Ready || state.stream_offline {
        poll_chat(&mut state, 16);
        if let Ok(Ok((socket, _))) = timeout(Duration::from_millis(20), listener.accept()).await {
            let req = read_from_socket(socket).await;
            if req
                .first
                .starts_with("POST /api/workspaces/workspace/session-history/window ")
                && held_refresh.is_none()
            {
                held_refresh = Some(req);
            } else if req.first == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
            {
                req.reply_json(200, "", json!({"data": {}})).await;
            } else if req
                .first
                .starts_with("GET /workspaces/workspace/instance/api/session/session/inbox ")
            {
                req.reply_json(200, "", json!({"data": []})).await;
            } else {
                req.reply_json(200, "", json!({})).await;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for held reconnect refresh"
        );
    }
    assert!(state.reader.as_ref().unwrap().reconnect_sync_pending());

    ReconnectFixture {
        listener,
        sse,
        held_refresh: held_refresh.unwrap(),
        state,
        commands,
        transport,
    }
}

#[test]
fn pre_dispatch_refusal_during_held_reconnect_refresh_restores_draft_without_lock() {
    crate::platform::block_on(async {
        let mut fx = setup_held_reconnect_refresh().await;

        fx.state.draft = rune::edit::TextEdit::new("Retryable draft");
        assert!(crate::composer::can_send(&fx.state));
        crate::composer::send(&mut fx.state, &mut rune::Tx::default(), false);
        assert!(fx.state.draft.text.is_empty());
        let sent_id = fx
            .state
            .composer
            .pending_prompt_id()
            .expect("pending prompt id after send")
            .to_owned();

        fx.held_refresh
            .reply_json(200, "", window_json(&["cached"]))
            .await;

        let mut prompt_posts = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while fx.state.composer.pending_prompt_id().is_some()
            || !fx.state.composer.send_error
            || prompt_posts.is_empty()
        {
            poll_chat(&mut fx.state, 16);
            if let Ok(Ok((socket, _))) =
                timeout(Duration::from_millis(20), fx.listener.accept()).await
            {
                let req = read_from_socket(socket).await;
                if req.first
                    == "POST /workspaces/workspace/instance/api/session/session/prompt HTTP/1.1"
                {
                    prompt_posts.push(req.body.clone());
                    req.reply_json(
                        502,
                        "x-codenomad-before-dispatch: 1\r\n",
                        json!({"error": "upstream unavailable before dispatch"}),
                    )
                    .await;
                } else if req
                    .first
                    .starts_with("POST /api/workspaces/workspace/session-history/window ")
                {
                    req.reply_json(200, "", window_json(&["cached"])).await;
                } else if req.first
                    == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                {
                    req.reply_json(200, "", json!({"data": {}})).await;
                } else if req
                    .first
                    .starts_with("GET /workspaces/workspace/instance/api/session/session/inbox ")
                {
                    req.reply_json(200, "", json!({"data": []})).await;
                } else {
                    req.reply_json(200, "", json!({})).await;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for pre-dispatch refusal settlement"
            );
        }

        assert_eq!(prompt_posts.len(), 1);
        assert_eq!(prompt_posts[0]["id"], sent_id);
        assert_eq!(fx.state.draft.text, "Retryable draft");
        assert!(fx.state.composer.send_error);
        assert!(fx.state.composer.unconfirmed_id().is_none());
        assert!(!fx.state.messages.iter().any(|row| row.id == sent_id));
        assert!(crate::composer::can_send(&fx.state));

        let _ = fx.commands.send(Command::Close).await;
        drop(fx.sse);
        timeout(Duration::from_secs(30), fx.transport)
            .await
            .expect("timed out stopping transport")
            .unwrap();
    });
}

#[test]
fn dropped_prompt_response_after_acceptance_locks_until_authoritative_reread_and_never_duplicates()
{
    crate::platform::block_on(async {
        let mut fx = setup_held_reconnect_refresh().await;

        fx.state.draft = rune::edit::TextEdit::new("Accepted before drop");
        assert!(crate::composer::can_send(&fx.state));
        crate::composer::send(&mut fx.state, &mut rune::Tx::default(), false);
        let sent_id = fx
            .state
            .composer
            .pending_prompt_id()
            .expect("pending prompt id after send")
            .to_owned();

        fx.held_refresh
            .reply_json(200, "", window_json(&["cached"]))
            .await;

        let mut prompt_posts = Vec::new();
        let mut held_reread: Option<HttpRequest> = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while fx.state.composer.unconfirmed_id() != Some(sent_id.as_str()) || held_reread.is_none()
        {
            poll_chat(&mut fx.state, 16);
            if let Ok(Ok((socket, _))) =
                timeout(Duration::from_millis(20), fx.listener.accept()).await
            {
                let req = read_from_socket(socket).await;
                if req.first
                    == "POST /workspaces/workspace/instance/api/session/session/prompt HTTP/1.1"
                {
                    prompt_posts.push(req.body.clone());
                    // Server accepted the prompt, then TCP dropped before writing any response.
                    drop(req);
                } else if req
                    .first
                    .starts_with("POST /api/workspaces/workspace/session-history/window ")
                {
                    if prompt_posts.is_empty() {
                        req.reply_json(200, "", window_json(&["cached"])).await;
                    } else if held_reread.is_none() {
                        held_reread = Some(req);
                    } else {
                        req.reply_json(200, "", window_json(&["cached", &sent_id]))
                            .await;
                    }
                } else if req.first
                    == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                {
                    req.reply_json(200, "", json!({"data": {}})).await;
                } else if req
                    .first
                    .starts_with("GET /workspaces/workspace/instance/api/session/session/inbox ")
                {
                    req.reply_json(200, "", json!({"data": []})).await;
                } else {
                    req.reply_json(200, "", json!({})).await;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for unconfirmed lock and authoritative reread (unconfirmed={:?}, reread={})",
                fx.state.composer.unconfirmed_id(),
                held_reread.is_some()
            );
        }

        // Uncertain response restores the draft, arms the replay hold, and blocks duplicate sends.
        assert_eq!(fx.state.draft.text, "Accepted before drop");
        assert!(!crate::composer::can_send(&fx.state));
        crate::composer::send(&mut fx.state, &mut rune::Tx::default(), false);

        // Release the authoritative reread proving the server accepted sent_id.
        held_reread
            .take()
            .unwrap()
            .reply_json(200, "", window_json(&["cached", &sent_id]))
            .await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while fx.state.composer.unconfirmed_id().is_some()
            || !fx.state.messages.iter().any(|row| row.id == sent_id)
        {
            poll_chat(&mut fx.state, 16);
            if let Ok(Ok((socket, _))) =
                timeout(Duration::from_millis(20), fx.listener.accept()).await
            {
                let req = read_from_socket(socket).await;
                if req.first
                    == "POST /workspaces/workspace/instance/api/session/session/prompt HTTP/1.1"
                {
                    prompt_posts.push(req.body.clone());
                    req.reply_json(200, "", json!({"id": sent_id})).await;
                } else if req
                    .first
                    .starts_with("POST /api/workspaces/workspace/session-history/window ")
                {
                    req.reply_json(200, "", window_json(&["cached", &sent_id]))
                        .await;
                } else if req.first
                    == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                {
                    req.reply_json(200, "", json!({"data": {}})).await;
                } else if req
                    .first
                    .starts_with("GET /workspaces/workspace/instance/api/session/session/inbox ")
                {
                    req.reply_json(200, "", json!({"data": []})).await;
                } else {
                    req.reply_json(200, "", json!({})).await;
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out reconciling unconfirmed prompt from authoritative reread"
            );
        }

        let _ = fx.commands.send(Command::Close).await;
        drop(fx.sse);
        timeout(Duration::from_secs(30), fx.transport)
            .await
            .expect("timed out stopping transport")
            .unwrap();

        assert_eq!(
            prompt_posts.len(),
            1,
            "accepted prompt whose TCP response dropped must never be sent twice"
        );
        assert_eq!(prompt_posts[0]["id"], sent_id);
        assert!(fx.state.composer.unconfirmed_id().is_none());
        assert!(fx.state.draft.text.is_empty());
        assert!(fx.state.messages.iter().any(|row| row.id == sent_id));
    });
}
