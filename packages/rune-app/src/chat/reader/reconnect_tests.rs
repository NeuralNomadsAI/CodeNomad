use super::*;
use crate::{
    Phase,
    chat::reading::{can_jump_user, jump_user},
    init, poll_chat,
    transport::{Command, Event, HistoryEdge},
};
use serde_json::json;

fn user_row(id: &str) -> crate::history::Row {
    crate::history::decode_message(&json!({
        "id": id,
        "type": "user",
        "text": id,
    }))
    .unwrap()
    .into()
}

fn window(id: &str) -> crate::history::Page {
    crate::history::Page {
        rows: vec![user_row(id)],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    }
}

fn expect_refreshed_window(state: &mut crate::State, lane: &ReadingLane, id: &str) {
    let page = window(id);
    lane.events
        .try_send((
            lane.demand.current().generation,
            0,
            Event::ReaderSync { page, version: 2 },
        ))
        .unwrap();
    poll_chat(state, 8);
    assert_eq!(state.messages[0].id, id);
}

#[test]
fn a_proof_whose_page_was_never_installed_vouches_for_no_other() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9").unwrap();
    let mut state = init();
    state.show_chat();
    let (mut reader, lane) = Reader::open();
    let scope = crate::chat::session_cache::Scope {
        server: "server".into(),
        root: "/root".into(),
        session: "session".into(),
        placement: "bound".into(),
    };
    reader.snapshot_scope = Some(Box::new((scope, backend.history_fence())));
    state.reader = Some(reader);
    let generation = lane.demand.current().generation;
    let page = |id| Event::ReaderSync {
        page: window(id),
        version: 1,
    };
    let send = |connection, event| {
        lane.events
            .try_send((generation, connection, event))
            .unwrap()
    };
    let proven =
        |stamp: &str, id| Event::Proven(backend.history_fence(), stamp.into(), Box::new(page(id)));
    let placement = |state: &crate::State| {
        let (scope, _) = state
            .reader
            .as_ref()
            .unwrap()
            .snapshot_scope
            .as_deref()
            .unwrap();
        scope.placement.clone()
    };
    // Its connection is gone: dropped.
    send(1, proven("lost", "dropped"));
    send(0, page("other"));
    poll_chat(&mut state, 8);
    assert_eq!(state.messages[0].id, "other");
    assert_eq!(placement(&state), "bound", "adopted for another page");
    send(0, proven("read-again", "installed"));
    poll_chat(&mut state, 8);
    assert_eq!(state.messages[0].id, "installed");
    assert_eq!(placement(&state), "read-again");
}

#[test]
fn audit_chat_cold_activity_alone_cannot_admit_a_follow_up() {
    let mut state = init();
    state.show_chat();
    state.phase = Phase::Loading;
    let (mut reader, lane) = Reader::open();
    reader.cold_start();
    state.reader = Some(reader);
    let (commands, _input) = bounded(1);
    state.commands = Some(commands);
    state.draft = rune::edit::TextEdit::new("Follow-up");
    let (out, incoming) = bounded(2);
    state.incoming = Some(incoming);
    out.try_send(Event::AgentHint(true)).unwrap();
    out.try_send(Event::ObservedRunning {
        running: true,
        version: 1,
    })
    .unwrap();
    poll_chat(&mut state, 8);
    assert!(!crate::composer::can_send(&state));

    let mut page = window("prompt");
    page.running = true;
    lane.events
        .try_send((0, 0, Event::ReaderSync { page, version: 1 }))
        .unwrap();
    poll_chat(&mut state, 8);
    assert!(crate::composer::can_send(&state));
}

#[test]
fn audit_chat_first_page_settles_a_turn_when_it_detaches_from_the_tail() {
    let mut state = init();
    state.show_chat();
    let (mut reader, _lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Streaming;
    state.can_older = true;
    state.messages = vec![user_row("recent")];
    let (commands, _input) = bounded(1);
    state.commands = Some(commands);
    let (out, incoming) = bounded(1);
    state.incoming = Some(incoming);
    out.try_send(Event::ObservedRunning {
        running: false,
        version: 2,
    })
    .unwrap();
    poll_chat(&mut state, 8);
    assert!(state.reader.as_ref().unwrap().is_settling());
    assert!(oldest(&mut state, &mut rune::Tx::default()));
    let mut page = window("first");
    page.newer = Some(json!({"kind":"after","messageID":"first"}));
    install_page(&mut state, page, Some(HistoryEdge::Oldest));
    assert!(state.history_detached);
    assert!(state.phase == Phase::Ready);
    assert!(!state.reader.as_ref().unwrap().is_settling());
}

#[test]
fn audit_chat_revert_overtaking_a_queued_sync_keeps_removed_rows_out() {
    let mut state = init();
    state.show_chat();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    let (out, incoming) = bounded(1);
    state.incoming = Some(incoming);
    let page = window("before-revert");
    lane.events
        .try_send((0, 0, Event::ReaderSync { page, version: 1 }))
        .unwrap();
    out.try_send(Event::RevertChanged).unwrap();
    poll_chat(&mut state, 8);
    assert!(state.messages.is_empty());

    expect_refreshed_window(&mut state, &lane, "after-revert");
}

fn set_read(s: &mut crate::State, mode: &str) {
    crate::settings::fixture_transcript(
        s,
        json!({"toolCallExpansionDefaults":{"preset":"custom","tools":{"read":mode}}}),
    );
    crate::settings::sync_window_filter(s);
}

#[test]
fn audit_chat_filter_change_during_loading_rejects_the_stripped_window() {
    let mut state = init();
    state.show_chat();
    state.phase = Phase::Loading;
    let (reader, lane) = Reader::open();
    state.reader = Some(reader);
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    state.transcript_display.messages.seed_backend(backend);
    set_read(&mut state, "hidden");
    let previous = crate::settings::window_filter_header(&state);
    let page = window("prompt");
    set_read(&mut state, "expanded");
    assert_ne!(previous, crate::settings::window_filter_header(&state));
    refresh_for_filter_change(&mut state);
    lane.events
        .try_send((0, 0, Event::ReaderSync { page, version: 1 }))
        .unwrap();
    poll_chat(&mut state, 8);
    assert!(!state.reader.as_ref().unwrap().has_visible_window());

    expect_refreshed_window(&mut state, &lane, "expanded");
}

#[test]
fn audit_chat_filter_change_during_reconnecting_rejects_the_stripped_window() {
    let mut state = init();
    state.show_chat();
    let (reader, lane) = Reader::open();
    state.reader = Some(reader);
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    state.transcript_display.messages.seed_backend(backend);
    set_read(&mut state, "hidden");
    expect_refreshed_window(&mut state, &lane, "initial");

    let (out, incoming) = bounded(1);
    state.incoming = Some(incoming);
    out.try_send(Event::HistoryInvalidated).unwrap();
    poll_chat(&mut state, 8);
    assert!(state.phase == Phase::Reconnecting);
    let generation = lane.demand.current().generation;

    set_read(&mut state, "expanded");
    refresh_for_filter_change(&mut state);
    let page = window("stripped");
    lane.events
        .try_send((generation, 0, Event::ReaderSync { page, version: 2 }))
        .unwrap();
    poll_chat(&mut state, 8);
    assert!(state.messages.is_empty());
    assert!(state.phase == Phase::Reconnecting);
    expect_refreshed_window(&mut state, &lane, "expanded");
}

#[test]
fn reconnect_refresh_gates_user_navigation_and_scroll_to_first() {
    let mut state = init();
    state.show_chat();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.can_older = true;
    state.messages = vec![user_row("older"), user_row("cached")];

    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "workspace".into();
    backend.session = "session".into();
    state.composer.picker.bind(backend);
    let (commands, input) = bounded(1);
    state.commands = Some(commands);
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
    agent.online = true;
    agent.known = true;
    state.agent = Some(agent);

    assert!(can_jump_user(&state, true));
    assert!(jump_user(&mut state, true, &mut rune::Tx::default()));
    assert!(jump_user(&mut state, true, &mut rune::Tx::default()));
    assert!(can_jump_user(&state, false));
    assert!(!crate::timeline::first_disabled(&state));

    out.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase.reconnecting());

    out.try_send(Event::UpstreamReady).unwrap();
    out.try_send(Event::AgentHint(true)).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Ready);
    assert!(!state.stream_offline);
    assert!(state.reader.as_ref().unwrap().reconnect_sync_pending());

    // Previous/Next User Message waits for the reconnect refresh even for resident rows.
    assert!(!can_jump_user(&state, true));
    assert!(!can_jump_user(&state, false));
    assert!(!jump_user(&mut state, true, &mut rune::Tx::default()));
    assert!(!jump_user(&mut state, false, &mut rune::Tx::default()));

    // Scroll to first message waits while older history exists off-window.
    assert!(crate::timeline::first_disabled(&state));
    assert!(!oldest(&mut state, &mut rune::Tx::default()));
    assert!(input.is_empty());

    // When all messages are already loaded (can_older == false), local scroll-to-top stays enabled.
    state.can_older = false;
    assert!(!crate::timeline::first_disabled(&state));
    assert!(oldest(&mut state, &mut rune::Tx::default()));
    assert!(input.is_empty());
    state.can_older = true;

    lane.events
        .try_send((
            0,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![user_row("older"), user_row("cached"), user_row("newer")],
                    older: Some(json!({"kind": "before", "messageID": "older"})),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(!state.reader.as_ref().unwrap().reconnect_sync_pending());
    assert!(can_jump_user(&state, true));
    assert!(!crate::timeline::first_disabled(&state));
    assert!(oldest(&mut state, &mut rune::Tx::default()));
    assert!(matches!(
        input.try_recv().unwrap(),
        Command::Page(HistoryEdge::Oldest, _)
    ));
}

#[cfg(not(target_arch = "wasm32"))]
mod held_refresh {
    use super::*;
    use serde_json::Value;
    use std::{sync::Arc, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        time::timeout,
    };

    fn window_json(ids: &[&str], older: bool) -> Value {
        json!({
            "status": "window",
            "messages": ids
                .iter()
                .map(|id| json!({"id": id, "type": "user", "text": id}))
                .collect::<Vec<_>>(),
            "older": older.then(|| json!({"kind": "before", "messageID": ids[0]})),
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

        async fn reply_json(mut self, status: u16, body: Value) {
            let payload = body.to_string();
            let reason = match status {
                200 => "OK",
                _ => "ERROR",
            };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            self.socket.write_all(response.as_bytes()).await.unwrap();
            let _ = self.socket.shutdown().await;
        }
    }

    #[test]
    fn sending_a_draft_while_reconnect_refresh_is_held_open_arrives_once() {
        crate::platform::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let mut backend =
                crate::backend::Backend::unauthenticated(&format!("http://{addr}")).unwrap();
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

            // Consume the initial Event::Connected before binding state so unrelated panels stay quiet.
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
            let mut agent =
                crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
            agent.online = true;
            agent.known = true;
            state.agent = Some(agent);

            // 1. Accept SSE and complete the initial window load.
            let mut sse = HttpRequest::accept(&listener).await;
            assert!(sse.first.starts_with("GET /api/events?"));
            sse.socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();

            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            while state.phase != Phase::Ready || state.messages.is_empty() {
                poll_chat(&mut state, 16);
                if let Ok(Ok((socket, _))) =
                    timeout(Duration::from_millis(20), listener.accept()).await
                {
                    let req = read_from_socket(socket).await;
                    if req
                        .first
                        .starts_with("POST /api/workspaces/workspace/session-history/window ")
                    {
                        req.reply_json(200, window_json(&["cached"], false)).await;
                    } else if req.first
                        == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                    {
                        req.reply_json(200, json!({"data": {}})).await;
                    } else if req.first.starts_with(
                        "GET /workspaces/workspace/instance/api/session/session/inbox ",
                    ) {
                        req.reply_json(200, json!({"data": []})).await;
                    } else {
                        req.reply_json(200, json!({})).await;
                    }
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out reaching initial Ready state (ready={}, rows={})",
                    state.phase == Phase::Ready,
                    state.messages.len()
                );
            }
            assert!(!state.reader.as_ref().unwrap().reconnect_sync_pending());

            // 2. Disconnect upstream events and observe Reconnecting.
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

            // 3. Reconnect upstream events and HOLD the reconnect refresh window request open.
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
                if let Ok(Ok((socket, _))) =
                    timeout(Duration::from_millis(20), listener.accept()).await
                {
                    let req = read_from_socket(socket).await;
                    if req
                        .first
                        .starts_with("POST /api/workspaces/workspace/session-history/window ")
                        && held_refresh.is_none()
                    {
                        held_refresh = Some(req);
                    } else if req.first
                        == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                    {
                        req.reply_json(200, json!({"data": {}})).await;
                    } else if req.first.starts_with(
                        "GET /workspaces/workspace/instance/api/session/session/inbox ",
                    ) {
                        req.reply_json(200, json!({"data": []})).await;
                    } else {
                        req.reply_json(200, json!({})).await;
                    }
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for held reconnect refresh and Ready state (held={}, ready={}, offline={})",
                    held_refresh.is_some(),
                    state.phase == Phase::Ready,
                    state.stream_offline
                );
            }
            assert!(state.reader.as_ref().unwrap().reconnect_sync_pending());

            // 4. Send a draft while the reconnect refresh HTTP read is still held open.
            state.draft = rune::edit::TextEdit::new("Follow-up during refresh");
            assert!(crate::composer::can_send(&state));
            crate::composer::send(&mut state, &mut rune::Tx::default(), false);
            assert!(state.draft.text.is_empty());
            let sent_id = state
                .composer
                .pending_prompt_id()
                .expect("pending prompt id after send")
                .to_owned();
            assert!(!crate::composer::can_send(&state));

            // 5. Release the held reconnect refresh and record every prompt POST.
            held_refresh
                .take()
                .unwrap()
                .reply_json(200, window_json(&["cached"], false))
                .await;

            let mut prompt_posts = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            while state.reader.as_ref().unwrap().reconnect_sync_pending()
                || state.composer.pending_prompt_id().is_some()
                || prompt_posts.is_empty()
            {
                poll_chat(&mut state, 16);
                if let Ok(Ok((socket, _))) =
                    timeout(Duration::from_millis(20), listener.accept()).await
                {
                    let req = read_from_socket(socket).await;
                    if req.first
                        == "POST /workspaces/workspace/instance/api/session/session/prompt HTTP/1.1"
                    {
                        prompt_posts.push(req.body.clone());
                        req.reply_json(200, json!({"id": sent_id})).await;
                    } else if req
                        .first
                        .starts_with("POST /api/workspaces/workspace/session-history/window ")
                    {
                        req.reply_json(200, window_json(&["cached", &sent_id], false))
                            .await;
                    } else if req.first
                        == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                    {
                        req.reply_json(200, json!({"data": {}})).await;
                    } else if req.first.starts_with(
                        "GET /workspaces/workspace/instance/api/session/session/inbox ",
                    ) {
                        req.reply_json(200, json!({"data": []})).await;
                    } else {
                        req.reply_json(200, json!({})).await;
                    }
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "timed out waiting for reconnect refresh and prompt confirmation (pending_sync={}, sending={}, posts={})",
                    state.reader.as_ref().unwrap().reconnect_sync_pending(),
                    state.composer.pending_prompt_id().is_some(),
                    prompt_posts.len()
                );
            }

            // Drain any trailing requests briefly to ensure no duplicate prompt POST is sent.
            let quiet_until = tokio::time::Instant::now() + Duration::from_millis(150);
            while tokio::time::Instant::now() < quiet_until {
                poll_chat(&mut state, 16);
                if let Ok(Ok((socket, _))) =
                    timeout(Duration::from_millis(20), listener.accept()).await
                {
                    let req = read_from_socket(socket).await;
                    if req.first
                        == "POST /workspaces/workspace/instance/api/session/session/prompt HTTP/1.1"
                    {
                        prompt_posts.push(req.body.clone());
                        req.reply_json(200, json!({"id": sent_id})).await;
                    } else if req.first
                        == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                    {
                        req.reply_json(200, json!({"data": {}})).await;
                    } else if req.first.starts_with(
                        "GET /workspaces/workspace/instance/api/session/session/inbox ",
                    ) {
                        req.reply_json(200, json!({"data": []})).await;
                    } else {
                        req.reply_json(200, json!({})).await;
                    }
                }
            }

            let _ = commands.send(Command::Close).await;
            drop(sse);
            timeout(Duration::from_secs(30), transport)
                .await
                .expect("timed out stopping transport")
                .unwrap();

            assert_eq!(
                prompt_posts.len(),
                1,
                "draft sent during held reconnect refresh must arrive exactly once"
            );
            assert_eq!(prompt_posts[0]["id"], sent_id);
            assert_eq!(prompt_posts[0]["text"], "Follow-up during refresh");
            assert!(!state.composer.send_error);
            assert!(state.composer.pending_prompt_id().is_none());
        });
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
}
