//! Isolated loopback fixtures exercise the async transport through real HTTP bytes.
use crate::{
    backend::{Backend, read_json},
    bounded,
    recovery::Input,
    stream,
};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, atomic::Ordering::SeqCst, mpsc},
    thread,
    time::Duration,
};

struct Server {
    address: String,
    stop: Option<mpsc::Sender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Server {
    fn start(body: Vec<u8>, streaming: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                if stopped.try_recv().is_ok() || std::time::Instant::now() >= deadline {
                    return;
                }
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(error) => panic!("fixture accept failed: {error}"),
                }
            };
            // Accepted sockets inherit nonblocking mode on Windows. The fixture
            // reads complete HTTP headers on this owned worker before replying.
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && request.len() < 16384 {
                if socket.read(&mut byte).unwrap_or(0) == 0 {
                    return;
                }
                request.push(byte[0]);
            }
            let length = String::from_utf8_lossy(&request)
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or_default();
            assert!(length <= 16384, "fixture request body exceeds its bound");
            if socket.read_exact(&mut vec![0; length]).is_err() {
                return;
            }
            let header = if streaming {
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
                    .to_owned()
            } else {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
            };
            if socket.write_all(header.as_bytes()).is_err() {
                return;
            }
            // Byte-sized writes force UTF-8 and SSE framing across transport boundaries.
            if streaming {
                for part in body.chunks(3) {
                    if socket.write_all(part).is_err() {
                        return;
                    }
                }
                let _ = socket.flush();
                let _ = stopped.recv_timeout(Duration::from_secs(5));
            } else {
                let _ = socket.write_all(&body);
            }
        });
        Self {
            address,
            stop: Some(stop),
            worker: Some(worker),
        }
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.worker.take().unwrap().join().unwrap();
    }
}
fn run(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test)
}
async fn next(receiver: &crate::Receiver<Input>) -> Input {
    tokio::time::timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("transport deadline")
        .unwrap()
}
fn event(workspace: &str, session: &str) -> String {
    format!(
        "data: {}\r\n\r\n",
        json!({"instanceId":workspace,"type":"instance.event","event":{
        "type":"session.text.delta","data":{"sessionID":session,"assistantMessageID":"reply", "delta":"été 🦀"}}})
    )
}
#[test]
fn async_http_decodes_json_and_rejects_an_oversized_streamed_body() {
    run(async {
        let server = Server::start(br#"{"ok":true}"#.to_vec(), false);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let response = backend
            .client
            .get(format!("{}/fixture", server.address))
            .send()
            .await
            .unwrap();
        assert_eq!(read_json(response).await.unwrap(), json!({"ok":true}));
        let oversized = Server::start(vec![b' '; 2 * 1024 * 1024 + 1], false);
        let response = backend
            .client
            .get(format!("{}/fixture", oversized.address))
            .send()
            .await
            .unwrap();
        assert!(
            read_json(response)
                .await
                .unwrap_err()
                .to_string()
                .contains("oversized")
        );
    });
}

#[test]
fn history_window_reads_large_valid_pages_without_relaxing_its_ceiling() {
    run(async {
        const ROWS: usize = 50;
        const WINDOW: usize = 24 * 1024 * 1024;
        let payload = |size: usize, last_extra: usize| {
            let messages: Vec<_> = (0..ROWS)
                .map(|i| {
                    json!({
                        "id": format!("msg_{i}"),
                        "type": "assistant",
                        "agent": "build",
                        "model": {"providerID": "fixture", "id": "fixture"},
                        "time": {"created": 1, "completed": 2},
                        "content": [{"type": "tool", "name": "read", "id": "tool", "state": {
                            "status": "completed",
                            "input": {"filePath": "fixture.txt"},
                            "metadata": {},
                            "content": [{"type": "text", "text": "x".repeat(size +
                                if i == ROWS - 1 { last_extra } else { 0 })}]
                        }}]
                    })
                })
                .collect();
            serde_json::to_vec(&json!({
                "status": "window", "messages": messages, "older": null, "newer": null,
                "resume": {"kind": "latest"}, "latest": true,
            }))
            .unwrap()
        };
        async fn read(payload: Vec<u8>) -> crate::history::Result<crate::history::Page> {
            let server = Server::start(payload, false);
            let mut backend = Backend::connect(&server.address, "").await.unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            backend.page(json!({"kind": "latest"})).await
        }
        async fn assert_page(payload: Vec<u8>, tail_bytes: usize) {
            let page = read(payload).await.unwrap();
            assert_eq!(page.rows.len(), ROWS);
            let [crate::content::Part::Tool(tool)] = page.rows.last().unwrap().parts.as_slice()
            else {
                panic!("expected the read tool from the page")
            };
            assert_eq!(tool.output.len(), tail_bytes);
            assert!(tool.output.bytes().all(|byte| byte == b'x'));
        }
        let usual = 45 * 1024;
        let regression = payload(usual, 0);
        assert!(regression.len() > 2 * 1024 * 1024);
        let remaining = WINDOW - regression.len();
        assert_page(regression, usual).await;

        let size = usual + remaining / ROWS;
        let tail = remaining % ROWS;
        let at_limit = payload(size, tail);
        assert_eq!(at_limit.len(), WINDOW);
        assert_page(at_limit, size + tail).await;

        let over_limit = payload(size, tail + 1);
        assert_eq!(over_limit.len(), WINDOW + 1);
        assert_eq!(
            read(over_limit).await.unwrap_err().to_string(),
            "oversized response"
        );
    });
}

#[test]
fn async_sse_scopes_epochs_and_cancellation_invalidates_the_snapshot_fence() {
    run(async {
        let server = Server::start(
            (event("foreign", "session")
                + &event("workspace", "foreign")
                + &event("workspace", "session"))
                .into_bytes(),
            true,
        );
        let mut backend = Backend::connect(&server.address, "").await.unwrap();
        backend.workspace = "workspace".into();
        backend.session = "session".into();
        let (out, input) = bounded(8);
        let state = Arc::new(stream::State::default());
        stream::start(backend, 7, out, state.clone());
        assert!(matches!(next(&input).await, Input::Opened(7)));
        let version = match next(&input).await {
            Input::Native(7, version, _, native) => {
                assert_eq!(native["data"]["delta"], "été 🦀");
                version
            }
            _ => panic!("expected only the scoped native event"),
        };
        assert!(state.valid(version));
        assert!(
            input.try_recv().is_err(),
            "foreign events must not publish or advance the fence"
        );
        state.cancel();
        assert!(matches!(next(&input).await, Input::Closed(7)));
        assert!(!state.valid(version));
        assert!(!state.alive.load(SeqCst));
    });
}
#[test]
fn dropping_the_sse_receiver_releases_an_idle_connection() {
    run(async {
        let server = Server::start(Vec::new(), true);
        let backend = Backend::connect(&server.address, "").await.unwrap();
        let (out, input) = bounded(1);
        let state = Arc::new(stream::State::default());
        stream::start(backend, 11, out, state.clone());
        assert!(matches!(next(&input).await, Input::Opened(11)));
        drop(input);
        tokio::time::timeout(Duration::from_secs(2), async {
            while state.alive.load(SeqCst) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("idle transport must stop when its consumer disappears");
        assert!(!state.valid(0));
    });
}

#[test]
fn a_queued_prompt_has_one_http_attempt_with_the_reader_and_upstream_events_down() {
    prompt_during_stream_gap(true);
}

#[test]
fn a_prompt_has_one_http_attempt_after_an_established_stream_closes() {
    prompt_during_stream_gap(false);
}

fn prompt_during_stream_gap(with_reading: bool) {
    use crate::{
        recovery::{ReadingLane, demand},
        transport::{Command, Event},
    };
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async move {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(8);
            let (commands, input) = bounded(1);
            let (demand, observer) = demand::open();
            let (content, _snapshots) = bounded(1);
            demand.publish(None);
            let task = if with_reading {
                tokio::spawn(crate::transport::run_backend_reading(
                    backend,
                    out,
                    input,
                    Arc::new(|| {}),
                    ReadingLane {
                        demand: observer,
                        events: content,
                        connection: Default::default(),
                        on_session_deleted: None,
                        revoked: Default::default(),
                    },
                ))
            } else {
                tokio::spawn(crate::transport::run_backend(
                    backend,
                    out,
                    input,
                    Arc::new(|| {}),
                ))
            };
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" { break; }
                headers.push(line);
            }
            assert!(headers[0].starts_with("GET /api/events?"));
            stream.get_mut().write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await.unwrap();
            if with_reading {
                stream.get_mut().write_all(b"data: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"disconnected\"}\n\n")
                    .await.unwrap();
                while !matches!(events.recv().await.unwrap(), Event::ConnectionLost) {}
            } else {
                while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
                drop(stream);
                while !matches!(events.recv().await.unwrap(), Event::ConnectionLost) {}
            }

            let id = "msg_00000000000000000000000000000001";
            commands.send(Command::Prompt(crate::prompt::Prompt {
                id: Some(id.into()),
                text: "queued prompt".into(),
                delivery: with_reading.then_some(crate::prompt::Delivery::Queue),
                ..Default::default()
            })).await.unwrap();
            let mut reconnected_sse = None;
            let mut prompt = loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(socket);
                let mut header = String::new();
                assert!(reader.read_line(&mut header).await.unwrap() > 0);
                if !with_reading && header.starts_with("GET /api/events?") && reconnected_sse.is_none() {
                    loop {
                        let mut line = String::new();
                        assert!(reader.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" { break; }
                    }
                    reconnected_sse = Some(reader);
                    continue;
                }
                assert!(header.starts_with("POST /workspaces/workspace/instance/api/session/session/prompt "));
                break reader;
            };
            loop {
                let mut header = String::new();
                assert!(prompt.read_line(&mut header).await.unwrap() > 0);
                if header == "\r\n" { break; }
            }
            let expected = if with_reading {
                format!(r#"{{"id":"{id}","text":"queued prompt","delivery":"queue"}}"#)
            } else {
                format!(r#"{{"id":"{id}","text":"queued prompt"}}"#)
            };
            let mut body = vec![0; expected.len()];
            prompt.read_exact(&mut body).await.unwrap();
            assert_eq!(body, expected.as_bytes());
            let ack = format!(r#"{{"id":"{id}"}}"#);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ack}",
                ack.len()
            );
            prompt.get_mut().write_all(response.as_bytes()).await.unwrap();
            assert!(matches!(events.recv().await.unwrap(), Event::PromptAcknowledged {
                attempted, outcome: crate::transport::PromptOutcome::Confirmed(confirmed)
            } if attempted == id && confirmed == id));
            if !with_reading {
                // Re-establish SSE after the prompt (or complete the one already accepted) and verify no Reconnecting regression or replay.
                let mut reconnected = match reconnected_sse {
                    Some(stream) => stream,
                    None => {
                        let (socket, _) = listener.accept().await.unwrap();
                        let mut reader = BufReader::new(socket);
                        let mut first = String::new();
                        assert!(reader.read_line(&mut first).await.unwrap() > 0);
                        assert!(first.starts_with("GET /api/events?"));
                        loop {
                            let mut line = String::new();
                            assert!(reader.read_line(&mut line).await.unwrap() > 0);
                            if line == "\r\n" { break; }
                        }
                        reader
                    }
                };
                reconnected.get_mut().write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"connected\"}\n\n"
                ).await.unwrap();
                let replayed = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let replayed_flag = replayed.clone();
                let (stop_tx, stop_rx) = bounded::<()>(1);
                let sync_server = tokio::spawn(async move {
                    loop {
                        let accept = futures_lite::future::race(
                            async { Some(listener.accept().await) },
                            async {
                                let _ = stop_rx.recv().await;
                                None
                            },
                        )
                        .await;
                        let Some(Ok((socket, _))) = accept else {
                            break;
                        };
                        let mut req = BufReader::new(socket);
                        let mut req_line = String::new();
                        if req.read_line(&mut req_line).await.unwrap_or(0) == 0 {
                            continue;
                        }
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            if req.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                                break;
                            }
                            if let Some(rest) = line.strip_prefix("content-length:").or_else(|| line.strip_prefix("Content-Length:")) {
                                content_length = rest.trim().parse().unwrap_or(0);
                            }
                        }
                        if content_length > 0 {
                            let mut discard = vec![0; content_length];
                            let _ = req.read_exact(&mut discard).await;
                        }
                        if req_line.contains("/prompt") || req_line.contains("/command") {
                            replayed_flag.store(true, SeqCst);
                            break;
                        }
                        let body = if req_line.contains("/session-history/window") {
                            r#"{"status":"window","messages":[],"older":null,"newer":null,"latest":true}"#
                        } else if req_line.contains("/api/session/session") {
                            r#"{"data":{"id":"session","time":{}}}"#
                        } else {
                            r#"{"data":{}}"#
                        };
                        let ok = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = req.get_mut().write_all(ok.as_bytes()).await;
                    }
                });
                loop {
                    match events.recv().await.unwrap() {
                        Event::Reconnecting | Event::Failed => {
                            panic!("reopening SSE after a stream gap must not emit Reconnecting or Failed");
                        }
                        Event::Sync(_) => break,
                        _ => {}
                    }
                }
                drop(reconnected);
                commands.send(Command::Close).await.unwrap();
                task.await.unwrap().unwrap();
                stop_tx.close();
                sync_server.await.unwrap();
                assert!(!replayed.load(SeqCst), "reconnecting SSE must not replay the prompt");
                return;
            }
            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
            assert!(tokio::time::timeout(Duration::from_millis(30), listener.accept()).await.is_err());
        })
        .await
        .expect("single owned POST must not depend on transcript or SSE availability");
    });
}

#[test]
fn publishing_to_a_dropped_display_channel_returns_without_waking_it() {
    run(async {
        let (out, input) = bounded(1);
        drop(input);
        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = woke.clone();
        let wake: crate::Wake = Arc::new(move || {
            flag.store(true, SeqCst);
        });
        assert!(!crate::transport::publish(&out, &wake, crate::transport::Event::Done).await);
        assert!(!woke.load(SeqCst));
    });
}

#[test]
fn sse_session_deleted_notifies_hook_at_ingress_even_after_conversation_receiver_drops() {
    use crate::recovery::{ReadingLane, demand};
    use crate::transport::Event;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;
    run(async {
        tokio::time::timeout(Duration::from_secs(3), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "project-1".into();
            backend.session = "ses-del-1".into();
            // Send a blocking `codenomad.client.ping` (pong never answered) followed immediately by
            // `session.deleted`, then drop BOTH `events` and `commands` (manual close cancelling the
            // routing queue). The frame-ingress observer must still fire before the cancellable queue.
            let (out, events) = bounded(16);
            let (commands, input) = bounded(1);
            let (demand, observer) = demand::open();
            let (content, _snapshots) = bounded(1);
            demand.publish(None);
            let (deleted_tx, deleted_rx) = bounded::<()>(1);
            let task = tokio::spawn(crate::transport::run_backend_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                ReadingLane {
                    demand: observer,
                    events: content,
                    connection: Default::default(),
                    on_session_deleted: Some(Arc::new(move || {
                        let _ = deleted_tx.try_send(());
                    })),
                    revoked: Default::default(),
                },
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
data: {\"type\":\"server.connected\"}\n\n",
                )
                .await
                .unwrap();
            while let Ok(event) = events.recv().await {
                if matches!(event, Event::AgentHint(true)) {
                    break;
                }
            }
            // Deliver ping + two filler frames + session.deleted in ONE chunk so ping stalls
            // routing, filler-1 fills the 1-slot channel, filler-2 parks on `frames.send().await`,
            // and session.deleted still fires before cancellation drops the routing queue.
            stream
                .get_mut()
                .write_all(
                    b"event: codenomad.client.ping\ndata: {}\n\n\
data: {\"type\":\"noop\",\"seq\":1}\n\n\
data: {\"type\":\"noop\",\"seq\":2}\n\n\
data: {\"type\":\"instance.event\",\"instanceId\":\"project-1\",\"event\":{\"type\":\"session.deleted\",\"data\":{\"sessionID\":\"ses-del-1\"}}}\n\n",
                )
                .await
                .unwrap();
            // Accept the pong TCP connection and leave it stalled while manually closing both
            // `commands` and `events`.
            let _stalled_pong = listener.accept().await.unwrap();
            drop(commands);
            drop(events);
            deleted_rx
                .recv()
                .await
                .expect("SSE frame-ingress hook must fire even when queued behind ping and cancelled by close");
            let _ = task.await;
        })
        .await
        .expect("SSE session.deleted ingress hook test timed out");
    });
}

#[test]
fn oversized_prompt_is_refused_before_dispatch() {
    run(async {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.workspace = "workspace".into();
        backend.session = "session".into();
        let oversized = backend
            .prompt(&crate::prompt::Prompt {
                id: Some("msg_00000000000000000000000000000003".into()),
                text: "x".repeat(crate::prompt::MAX_BODY_BYTES + 1),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(oversized.is::<crate::prompt::EncodeError>());
        assert!(oversized.to_string().contains("request body"));
        let (out, _events) = bounded(4);
        let wire = Arc::new(crate::stream::State::default());
        let wake: crate::Wake = Arc::new(|| {});
        let outcome = crate::recovery::receipts::prompt(
            &backend,
            &out,
            &wake,
            &wire,
            true,
            "msg_00000000000000000000000000000003",
            &crate::prompt::Prompt {
                id: Some("msg_00000000000000000000000000000003".into()),
                text: "x".repeat(crate::prompt::MAX_BODY_BYTES + 1),
                ..Default::default()
            },
        )
        .await;
        assert!(matches!(
            outcome,
            crate::recovery::receipts::PromptReceipt::Outcome(
                crate::transport::PromptOutcome::Rejected
            )
        ));
    });
}

#[test]
fn queued_prompt_facing_sse_401_is_rejected_without_http_post() {
    use crate::transport::{Command, Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(1);
            let (commands, input) = bounded(4);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            // Establish the SSE stream first so ever_opened == true (not rejected by pre-open guard).
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
            // Park transport on a full display channel, then trigger SSE /pong 401 while Prompt is queued.
            stream
                .get_mut()
                .write_all(
                    b"data: {\"type\":\"workspace.worktreesChanged\",\"workspaceId\":\"workspace\"}\n\n\
                      data: {\"type\":\"workspace.worktreesChanged\",\"workspaceId\":\"workspace\"}\n\n\
                      event: codenomad.client.ping\ndata: {}\n\n",
                )
                .await
                .unwrap();
            let (pong_socket, _) = listener.accept().await.unwrap();
            let mut pong = BufReader::new(pong_socket);
            let mut first_line = String::new();
            assert!(pong.read_line(&mut first_line).await.unwrap() > 0);
            assert!(first_line.starts_with("POST /api/client-connections/pong "));
            loop {
                let mut line = String::new();
                assert!(pong.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            let id = "msg_00000000000000000000000000000004";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "blocked by 401".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            pong.get_mut()
                .write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            drop(pong);
            // Wait deterministically for the SSE task to observe the 401, set auth_expired,
            // enqueue Input::AuthenticationRequired and close its SSE socket before unblocking transport.
            let mut eof = [0u8; 1];
            assert_eq!(
                tokio::io::AsyncReadExt::read(&mut stream, &mut eof)
                    .await
                    .unwrap(),
                0
            );
            let mut saw_rejected = false;
            let mut saw_auth = false;
            while let Ok(event) = events.recv().await {
                match event {
                    Event::PromptAcknowledged {
                        attempted,
                        outcome: PromptOutcome::Rejected,
                    } if attempted == id => saw_rejected = true,
                    Event::PromptAcknowledged { .. } => {
                        panic!("prompt facing 401 SSE must not become Confirmed or Unconfirmed")
                    }
                    Event::AuthenticationRequired(_) => {
                        saw_auth = true;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(
                saw_rejected,
                "queued prompt must receive a Rejected receipt"
            );
            assert!(saw_auth, "SSE 401 must publish AuthenticationRequired");
            drop(stream);
            task.await.unwrap().unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(30), listener.accept())
                    .await
                    .is_err(),
                "no HTTP POST may be sent when SSE returns 401"
            );
        })
        .await
        .expect("401 SSE must settle queued prompt without hanging");
    });
}

#[test]
fn direct_stream_gap_escalates_to_reconnecting_when_reconnect_fails() {
    use crate::transport::{Command, Event};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(8);
            let (commands, input) = bounded(1);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
            drop(stream);
            drop(listener);
            loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost => break,
                    Event::Reconnecting | Event::Failed => {
                        panic!("first disconnect from an established stream must not emit Reconnecting before reconnect fails")
                    }
                    _ => {}
                }
            }
            while !matches!(events.recv().await.unwrap(), Event::Reconnecting) {}
            commands.send(Command::Close).await.unwrap();
            task.await.unwrap().unwrap();
        })
        .await
        .expect("failed reconnect after stream gap must escalate to Reconnecting");
    });
}

#[test]
fn prompt_pre_send_502_session_environment_failed_is_rejected_not_unconfirmed() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let server = tokio::spawn(async move {
                for (before_dispatch, body) in [
                    (true, r#"{"error":"session_environment_failed"}"#),
                    (false, r#"{"error":"opencode_unavailable_before_send"}"#),
                    (false, r#"{"error":"upstream_gateway_timeout"}"#),
                ] {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut content_length = 0usize;
                    loop {
                        let mut line = String::new();
                        assert!(req.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line
                            .strip_prefix("content-length:")
                            .or_else(|| line.strip_prefix("Content-Length:"))
                        {
                            content_length = rest.trim().parse().unwrap_or(0);
                        }
                    }
                    if content_length > 0 {
                        let mut discard = vec![0; content_length];
                        req.read_exact(&mut discard).await.unwrap();
                    }
                    let marker = if before_dispatch {
                        "x-codenomad-before-dispatch: 1\r\n"
                    } else {
                        ""
                    };
                    let reply = format!(
                        "HTTP/1.1 502 Bad Gateway\r\n{marker}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    req.get_mut().write_all(reply.as_bytes()).await.unwrap();
                }
            });
            let first = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000005".into()),
                    text: "env failed".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                first.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Rejected)
            );
            let unmarked_spoof = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000006".into()),
                    text: "unmarked 502 with pre-dispatch body".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                unmarked_spoof.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Unconfirmed)
            );
            let third = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000007".into()),
                    text: "ambiguous 502".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                third.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Unconfirmed)
            );
            server.await.unwrap();
        })
        .await
        .expect("502 error classification must complete");
    });
}

#[test]
fn session_moved_rejects_queued_prompt_without_http_post() {
    use crate::transport::{Command, Event, PromptOutcome, WorkspaceEvent};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            // Bound out to 1 so a buffered event pauses the transport while session.moved and a prompt queue behind it.
            let (out, events) = bounded(1);
            let (commands, input) = bounded(4);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            // Drain startup events (Connected, AgentHint(true), 2x Preferences) so the SSE loop is idle.
            let (mut saw_connected, mut saw_agent_hint, mut prefs) = (false, false, 0usize);
            while !(saw_connected && saw_agent_hint && prefs >= 2) {
                match events.recv().await.unwrap() {
                    Event::Connected(_) => saw_connected = true,
                    Event::AgentHint(true) => saw_agent_hint = true,
                    Event::Preferences(_) => prefs += 1,
                    Event::PromptAcknowledged { .. } => {
                        panic!("unexpected PromptAcknowledged before prompt was queued")
                    }
                    _ => {}
                }
            }
            // Two memory.changed frames fill bounded(1) `out` and block run_backend before it reads session.moved,
            // guaranteeing commands stays open until we enqueue Prompt after /pong confirms placement_closed.
            stream
                .get_mut()
                .write_all(
                    b"data: {\"type\":\"memory.changed\"}\n\ndata: {\"type\":\"memory.changed\"}\n\ndata: {\"instanceId\":\"workspace\",\"type\":\"instance.event\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"session\"}}}\n\nevent: codenomad.client.ping\ndata: {}\n\n",
                )
                .await
                .unwrap();
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut req = BufReader::new(socket);
                let mut first_line = String::new();
                assert!(req.read_line(&mut first_line).await.unwrap() > 0);
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    assert!(req.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(rest) = line
                        .strip_prefix("content-length:")
                        .or_else(|| line.strip_prefix("Content-Length:"))
                    {
                        content_len = rest.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut discard = vec![0; content_len];
                    tokio::io::AsyncReadExt::read_exact(&mut req, &mut discard)
                        .await
                        .unwrap();
                }
                assert!(
                    !first_line.contains("/prompt"),
                    "unexpected prompt before /pong barrier: {first_line}"
                );
                if first_line.starts_with("POST /api/client-connections/pong ") {
                    req.get_mut()
                        .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                        .await
                        .unwrap();
                    break;
                }
                req.get_mut()
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            }
            let id = "msg_00000000000000000000000000000007";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "after move".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let mut saw_moved = false;
            let mut saw_rejected = false;
            while let Ok(event) = events.recv().await {
                match event {
                    Event::PromptAcknowledged {
                        attempted,
                        outcome: PromptOutcome::Rejected,
                    } if attempted == id => saw_rejected = true,
                    Event::PromptAcknowledged { .. } => {
                        panic!("prompt racing with session.moved must be Rejected, never Confirmed or Unconfirmed")
                    }
                    Event::Workspace(WorkspaceEvent::SessionMoved { session_id, .. })
                        if session_id == "session" =>
                    {
                        saw_moved = true;
                    }
                    _ => {}
                }
                if saw_rejected && saw_moved {
                    break;
                }
            }
            assert!(saw_rejected, "queued prompt must receive an explicit Rejected receipt");
            assert!(saw_moved, "session.moved event must be published");
            assert!(task.await.unwrap().is_err());
            assert!(
                tokio::time::timeout(Duration::from_millis(30), listener.accept())
                    .await
                    .is_err(),
                "no HTTP POST may be sent after session.moved"
            );
        })
        .await
        .expect("session.moved must reject queued prompts without hanging");
    });
}

#[test]
fn upstream_event_outage_in_direct_mode_emits_connection_lost_and_allows_prompt() {
    use crate::transport::{Command, Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(8);
            let (commands, input) = bounded(2);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"disconnected\"}\n\n",
                )
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::ConnectionLost) {}
            let id = "msg_00000000000000000000000000000008";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "upstream sse down".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let (socket, _) = listener.accept().await.unwrap();
            let mut prompt = BufReader::new(socket);
            let mut first = String::new();
            prompt.read_line(&mut first).await.unwrap();
            assert!(first.starts_with("POST /workspaces/workspace/instance/api/session/session/prompt "));
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                assert!(prompt.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(rest) = line
                    .strip_prefix("content-length:")
                    .or_else(|| line.strip_prefix("Content-Length:"))
                {
                    len = rest.trim().parse().unwrap_or(0);
                }
            }
            let mut discard = vec![0; len];
            prompt.read_exact(&mut discard).await.unwrap();
            let ack = format!(r#"{{"id":"{id}"}}"#);
            prompt
                .get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{ack}",
                        ack.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            assert!(matches!(
                events.recv().await.unwrap(),
                Event::PromptAcknowledged {
                    attempted,
                    outcome: PromptOutcome::Confirmed(confirmed),
                } if attempted == id && confirmed == id
            ));
            drop(commands);
            drop(stream);
            task.await.unwrap().unwrap();
        })
        .await
        .expect("upstream SSE drop must stay in ConnectionLost and permit direct HTTP send");
    });
}

#[test]
fn session_deleted_rejects_queued_prompt_without_http_post() {
    use crate::transport::{Command, Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(1);
            let (commands, input) = bounded(4);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            let (mut saw_connected, mut saw_agent_hint, mut prefs) = (false, false, 0usize);
            while !(saw_connected && saw_agent_hint && prefs >= 2) {
                match events.recv().await.unwrap() {
                    Event::Connected(_) => saw_connected = true,
                    Event::AgentHint(true) => saw_agent_hint = true,
                    Event::Preferences(_) => prefs += 1,
                    Event::PromptAcknowledged { .. } => {
                        panic!("unexpected PromptAcknowledged before prompt was queued")
                    }
                    _ => {}
                }
            }
            stream
                .get_mut()
                .write_all(
                    b"data: {\"type\":\"memory.changed\"}\n\ndata: {\"type\":\"memory.changed\"}\n\ndata: {\"instanceId\":\"workspace\",\"type\":\"instance.event\",\"event\":{\"type\":\"session.deleted\",\"data\":{\"sessionID\":\"session\"}}}\n\nevent: codenomad.client.ping\ndata: {}\n\n",
                )
                .await
                .unwrap();
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut req = BufReader::new(socket);
                let mut first_line = String::new();
                assert!(req.read_line(&mut first_line).await.unwrap() > 0);
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    assert!(req.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(rest) = line
                        .strip_prefix("content-length:")
                        .or_else(|| line.strip_prefix("Content-Length:"))
                    {
                        content_len = rest.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut discard = vec![0; content_len];
                    tokio::io::AsyncReadExt::read_exact(&mut req, &mut discard)
                        .await
                        .unwrap();
                }
                assert!(
                    !first_line.contains("/prompt"),
                    "unexpected prompt before /pong barrier: {first_line}"
                );
                if first_line.starts_with("POST /api/client-connections/pong ") {
                    req.get_mut()
                        .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                        .await
                        .unwrap();
                    break;
                }
                req.get_mut()
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            }
            let id = "msg_00000000000000000000000000000009";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "after delete".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let mut saw_deleted = false;
            let mut saw_rejected = false;
            while let Ok(event) = events.recv().await {
                match event {
                    Event::PromptAcknowledged {
                        attempted,
                        outcome: PromptOutcome::Rejected,
                    } if attempted == id => saw_rejected = true,
                    Event::PromptAcknowledged { .. } => {
                        panic!("prompt racing with session.deleted must be Rejected")
                    }
                    Event::SessionDeleted => saw_deleted = true,
                    _ => {}
                }
                if saw_rejected && saw_deleted {
                    break;
                }
            }
            assert!(
                saw_rejected,
                "queued prompt must receive an explicit Rejected receipt"
            );
            assert!(saw_deleted, "session.deleted must publish SessionDeleted");
            assert!(task.await.unwrap().is_err());
            assert!(
                tokio::time::timeout(Duration::from_millis(30), listener.accept())
                    .await
                    .is_err(),
                "no HTTP POST may be sent after session.deleted"
            );
        })
        .await
        .expect("session.deleted must reject queued prompts without HTTP POST");
    });
}

#[test]
fn prompt_501_prototype_is_rejected_and_native_401_is_unconfirmed() {
    use crate::transport::{Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let server = tokio::spawn(async move {
                let responses = [
                    (
                        "501 Not Implemented",
                        true,
                        r#"{"error":"Route not implemented in this prototype"}"#,
                    ),
                    ("401 Unauthorized", false, r#"{"error":"unauthorized"}"#),
                    ("200 OK", false, r#"{"authenticated":false}"#),
                ];
                for (status, before_dispatch, body) in responses {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut len = 0usize;
                    loop {
                        let mut line = String::new();
                        assert!(req.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line
                            .strip_prefix("content-length:")
                            .or_else(|| line.strip_prefix("Content-Length:"))
                        {
                            len = rest.trim().parse().unwrap_or(0);
                        }
                    }
                    if len > 0 {
                        let mut discard = vec![0; len];
                        req.read_exact(&mut discard).await.unwrap();
                    }
                    let marker = if before_dispatch {
                        "x-codenomad-before-dispatch: 1\r\n"
                    } else {
                        ""
                    };
                    req.get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 {status}\r\n{marker}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });
            let first = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000010".into()),
                    text: "prototype 501".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                first.downcast_ref::<crate::prompt::PromptError>(),
                Some(&crate::prompt::PromptError::Rejected)
            );
            let (out, events) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let wire = crate::stream::State::default();
            let id = "msg_00000000000000000000000000000011";
            let settled = crate::recovery::receipts::prompt(
                &backend,
                &out,
                &wake,
                &wire,
                true,
                id,
                &crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "detached 401".into(),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(
                settled,
                crate::recovery::receipts::PromptReceipt::AuthenticationRequired {
                    confirmed: true
                }
            ));
            assert!(matches!(
                events.recv().await.unwrap(),
                Event::PromptAcknowledged {
                    attempted,
                    outcome: PromptOutcome::Unconfirmed,
                } if attempted == id
            ));
            server.await.unwrap();
        })
        .await
        .expect("501 prototype rejection and 401 unconfirmed settlement must complete");
    });
}

#[test]
fn unsynced_reconnect_headers_do_not_reset_attempts_and_escalate_to_reconnecting() {
    use crate::transport::Event;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(16);
            let (commands, input) = bounded(2);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            // Initial stream opens and closes immediately -> stream_gap (ConnectionLost only).
            let (socket, _) = listener.accept().await.unwrap();
            let mut s1 = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(s1.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            s1.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
            drop(s1);
            while !matches!(events.recv().await.unwrap(), Event::ConnectionLost) {}

            // Reconnect accepts SSE 200 headers but drops before any sync -> must escalate to Reconnecting.
            let (socket, _) = listener.accept().await.unwrap();
            let mut s2 = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(s2.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            s2.get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
            drop(s2);
            while !matches!(events.recv().await.unwrap(), Event::Reconnecting) {}
            drop(commands);
            task.await.unwrap().unwrap();
        })
        .await
        .expect("unsynced reconnect drop must escalate to Reconnecting");
    });
}

#[test]
fn repeated_upstream_disconnect_keeps_http_send_authority_without_reconnecting() {
    use crate::transport::{Command, Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(16);
            let (commands, input) = bounded(2);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"disconnected\"}\n\n",
                )
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::ConnectionLost) {}
            stream
                .get_mut()
                .write_all(
                    b"data: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"disconnected\"}\n\n",
                )
                .await
                .unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost => break,
                    Event::Reconnecting | Event::Failed => {
                        panic!("repeated upstream SSE disconnect must not revoke HTTP send authority");
                    }
                    _ => {}
                }
            }
            let id = "msg_00000000000000000000000000000011";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "still sendable".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let (post_socket, _) = listener.accept().await.unwrap();
            let mut post = BufReader::new(post_socket);
            let mut line = String::new();
            assert!(post.read_line(&mut line).await.unwrap() > 0);
            assert!(line.starts_with("POST /workspaces/workspace/instance/api/session/session/prompt "));
            let body = format!(r#"{{"data":{{"id":"{id}","sessionID":"session"}}}}"#);
            post.get_mut()
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::PromptAcknowledged {
                        attempted,
                        outcome: PromptOutcome::Confirmed(confirmed),
                    } if attempted == id && confirmed == id => break,
                    Event::Reconnecting | Event::Failed => {
                        panic!("repeated upstream SSE disconnect must not emit Reconnecting or Failed");
                    }
                    _ => {}
                }
            }
            drop(stream);
            drop(commands);
            task.await.unwrap().unwrap();
        })
        .await
        .expect("repeated upstream disconnects must preserve HTTP send authority");
    });
}

#[test]
fn revoked_reading_lane_rejects_queued_prompt_without_http_post() {
    use crate::recovery::{ReadingLane, demand};
    use crate::transport::{Command, Event, PromptOutcome};
    use std::sync::atomic::Ordering::SeqCst;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(8);
            let (commands, input) = bounded(1);
            let (demand, observer) = demand::open();
            let (content, _snapshots) = bounded(1);
            demand.publish(None);
            let revoked = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let task = tokio::spawn(crate::transport::run_backend_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                ReadingLane {
                    demand: observer,
                    events: content,
                    connection: Default::default(),
                    on_session_deleted: None,
                    revoked: revoked.clone(),
                },
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
            revoked.store(true, SeqCst);
            let id = "msg_00000000000000000000000000000010";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "after pairing loss".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            commands.close();
            let mut saw_rejected = false;
            while let Ok(event) = events.recv().await {
                if let Event::PromptAcknowledged { attempted, outcome } = event
                    && attempted == id
                {
                    assert!(
                        matches!(outcome, PromptOutcome::Rejected),
                        "revoked reading lane must reject queued prompt without POST"
                    );
                    saw_rejected = true;
                    break;
                }
            }
            assert!(saw_rejected);
            drop(stream);
            task.await.unwrap().unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(30), listener.accept())
                    .await
                    .is_err(),
                "no HTTP POST may be sent once ReadingLane is revoked"
            );
        })
        .await
        .expect("revoked reading lane must deliver Rejected without HTTP POST");
    });
}

#[test]
fn workspace_stopped_rejects_queued_prompt_without_http_post() {
    use crate::transport::{Command, Event, PromptOutcome, WorkspaceEvent};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(1);
            let (commands, input) = bounded(2);
            let task = tokio::spawn(crate::transport::run_backend(
                backend,
                out,
                input,
                Arc::new(|| {}),
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            // Park transport on a full display channel, enqueue workspace.stopped ahead of
            // Command::Prompt, and confirm SSE ingested workspace.stopped via a /pong barrier.
            stream
                .get_mut()
                .write_all(
                    b"data: {\"type\":\"workspace.worktreesChanged\",\"workspaceId\":\"workspace\"}\n\n\
                      data: {\"type\":\"workspace.worktreesChanged\",\"workspaceId\":\"workspace\"}\n\n\
                      data: {\"type\":\"workspace.stopped\",\"workspaceId\":\"workspace\"}\n\n\
                      event: codenomad.client.ping\ndata: {}\n\n",
                )
                .await
                .unwrap();
            loop {
                let (req_socket, _) = listener.accept().await.unwrap();
                let mut req = BufReader::new(req_socket);
                let mut first_line = String::new();
                assert!(req.read_line(&mut first_line).await.unwrap() > 0);
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    assert!(req.read_line(&mut line).await.unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(rest) = line
                        .strip_prefix("content-length:")
                        .or_else(|| line.strip_prefix("Content-Length:"))
                    {
                        content_len = rest.trim().parse().unwrap_or(0);
                    }
                }
                if content_len > 0 {
                    let mut discard = vec![0; content_len];
                    tokio::io::AsyncReadExt::read_exact(&mut req, &mut discard)
                        .await
                        .unwrap();
                }
                assert!(
                    !first_line.contains("/prompt"),
                    "unexpected prompt before /pong barrier: {first_line}"
                );
                if first_line.starts_with("POST /api/client-connections/pong ") {
                    req.get_mut()
                        .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                        .await
                        .unwrap();
                    break;
                }
                req.get_mut()
                    .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            }
            let id = "msg_00000000000000000000000000000012";
            commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(id.into()),
                    text: "after workspace stop".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let mut saw_stopped = false;
            let mut saw_rejected = false;
            while let Ok(event) = events.recv().await {
                match event {
                    Event::Workspace(WorkspaceEvent::Stopped { workspace_id, .. })
                        if workspace_id == "workspace" =>
                    {
                        saw_stopped = true;
                    }
                    Event::PromptAcknowledged { attempted, outcome } if attempted == id => {
                        assert!(
                            matches!(outcome, PromptOutcome::Rejected),
                            "workspace.stopped must reject queued prompt without POST"
                        );
                        saw_rejected = true;
                    }
                    _ => {}
                }
            }
            assert!(saw_stopped);
            assert!(
                saw_rejected,
                "a prompt queued behind workspace.stopped must receive an explicit Rejected receipt"
            );
            drop(stream);
            task.await.unwrap().unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(30), listener.accept())
                    .await
                    .is_err(),
                "no HTTP POST may be sent once workspace.stopped arrives"
            );
        })
        .await
        .expect("workspace.stopped must reject queued prompts without HTTP POST");
    });
}

#[test]
fn pre_dispatch_401_rejects_prompt_while_detached_401_stays_unconfirmed() {
    use crate::transport::{Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                for (index, headers) in [
                    "x-codenomad-before-dispatch: 1\r\n",
                    "",
                ]
                .into_iter()
                .enumerate()
                {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut line = String::new();
                    assert!(req.read_line(&mut line).await.unwrap() > 0);
                    assert!(line.starts_with("POST /workspaces/workspace/instance/api/session/session/prompt "));
                    let body = r#"{"error":"Unauthorized"}"#;
                    req.get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 401 Unauthorized\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();

                    let (status_socket, _) = listener.accept().await.unwrap();
                    let mut status_req = BufReader::new(status_socket);
                    let mut status_line = String::new();
                    assert!(status_req.read_line(&mut status_line).await.unwrap() > 0);
                    assert!(
                        status_line.starts_with("GET /api/auth/status "),
                        "attempt {index}: {status_line}"
                    );
                    let status_body = r#"{"authenticated":false}"#;
                    status_req
                        .get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{status_body}",
                                status_body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let wake: crate::Wake = Arc::new(|| {});

            for (id, expected) in [
                ("msg_00000000000000000000000000000021", PromptOutcome::Rejected),
                ("msg_00000000000000000000000000000022", PromptOutcome::Unconfirmed),
            ] {
                let (out, events) = bounded(4);
                let wire = crate::stream::State::default();
                let settled = crate::recovery::receipts::prompt(
                    &backend,
                    &out,
                    &wake,
                    &wire,
                    true,
                    id,
                    &crate::prompt::Prompt {
                        id: Some(id.into()),
                        text: "401 receipt test".into(),
                        ..Default::default()
                    },
                )
                .await;
                assert!(matches!(
                    settled,
                    crate::recovery::receipts::PromptReceipt::AuthenticationRequired {
                        confirmed: true
                    }
                ));
                assert!(matches!(
                    events.recv().await.unwrap(),
                    Event::PromptAcknowledged { attempted, outcome }
                        if attempted == id && std::mem::discriminant(&outcome) == std::mem::discriminant(&expected)
                ));
            }
            server.await.unwrap();
        })
        .await
        .expect("pre-dispatch vs detached 401 settlement must complete");
    });
}

#[test]
fn unmarked_401_with_live_auth_stays_unconfirmed_and_marked_401_with_failed_status_rejects() {
    use crate::transport::{Event, PromptOutcome};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                // Case 1: unmarked 401 + /api/auth/status => authenticated: true -> Outcome(Unconfirmed)
                let (socket, _) = listener.accept().await.unwrap();
                let mut req = BufReader::new(socket);
                let mut line = String::new();
                assert!(req.read_line(&mut line).await.unwrap() > 0);
                let body = r#"{"error":"Unauthorized"}"#;
                req.get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let (status_socket, _) = listener.accept().await.unwrap();
                let mut status_req = BufReader::new(status_socket);
                let mut status_line = String::new();
                assert!(status_req.read_line(&mut status_line).await.unwrap() > 0);
                let status_body = r#"{"authenticated":true}"#;
                status_req
                    .get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{status_body}",
                            status_body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();

                // Case 2: marked before-dispatch 401 + /api/auth/status fails (500) -> AuthenticationRequired{confirmed:false} + Rejected
                let (socket2, _) = listener.accept().await.unwrap();
                let mut req2 = BufReader::new(socket2);
                let mut line2 = String::new();
                assert!(req2.read_line(&mut line2).await.unwrap() > 0);
                req2.get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 401 Unauthorized\r\nx-codenomad-before-dispatch: 1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                let (status_socket2, _) = listener.accept().await.unwrap();
                let mut status_req2 = BufReader::new(status_socket2);
                let mut status_line2 = String::new();
                assert!(status_req2.read_line(&mut status_line2).await.unwrap() > 0);
                let err_body = r#"{"error":"boom"}"#;
                status_req2
                    .get_mut()
                    .write_all(
                        format!(
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{err_body}",
                            err_body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let wake: crate::Wake = Arc::new(|| {});

            let (out1, _events1) = bounded(4);
            let wire1 = crate::stream::State::default();
            let id1 = "msg_00000000000000000000000000000023";
            let settled1 = crate::recovery::receipts::prompt(
                &backend,
                &out1,
                &wake,
                &wire1,
                true,
                id1,
                &crate::prompt::Prompt {
                    id: Some(id1.into()),
                    text: "unmarked 401 live auth".into(),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(
                settled1,
                crate::recovery::receipts::PromptReceipt::Outcome(PromptOutcome::Unconfirmed)
            ));

            let (out2, events2) = bounded(4);
            let wire2 = crate::stream::State::default();
            let id2 = "msg_00000000000000000000000000000024";
            let settled2 = crate::recovery::receipts::prompt(
                &backend,
                &out2,
                &wake,
                &wire2,
                true,
                id2,
                &crate::prompt::Prompt {
                    id: Some(id2.into()),
                    text: "marked 401 failed status".into(),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(
                settled2,
                crate::recovery::receipts::PromptReceipt::AuthenticationRequired { confirmed: false }
            ));
            assert!(matches!(
                events2.recv().await.unwrap(),
                Event::PromptAcknowledged {
                    attempted,
                    outcome: PromptOutcome::Rejected
                } if attempted == id2
            ));

            server.await.unwrap();
        })
        .await
        .expect("401 edge cases must complete");
    });
}

#[test]
fn unmarked_native_4xx_501_503_are_unconfirmed_while_marked_pre_dispatch_are_rejected() {
    use crate::prompt::PromptError;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
                    .await
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let cases = [
                ("400 Bad Request", true, r#"{"error":"Invalid session ID"}"#, PromptError::Rejected),
                ("400 Bad Request", false, r#"{"error":"Invalid session ID"}"#, PromptError::Unconfirmed),
                ("404 Not Found", true, r#"{"error":"Session not found"}"#, PromptError::Rejected),
                ("404 Not Found", false, r#"{"error":"Session not found"}"#, PromptError::Unconfirmed),
                ("409 Conflict", true, r#"{"error":"Session move is in progress"}"#, PromptError::Rejected),
                ("409 Conflict", false, r#"{"error":"Session move is in progress"}"#, PromptError::Unconfirmed),
                (
                    "501 Not Implemented",
                    true,
                    r#"{"error":"Route not implemented in this prototype"}"#,
                    PromptError::Rejected,
                ),
                (
                    "501 Not Implemented",
                    false,
                    r#"{"error":"Route not implemented in this prototype"}"#,
                    PromptError::Unconfirmed,
                ),
                (
                    "503 Service Unavailable",
                    true,
                    r#"{"error":"Conversation permissions unavailable"}"#,
                    PromptError::Rejected,
                ),
                (
                    "503 Service Unavailable",
                    false,
                    r#"{"error":"Conversation permissions unavailable"}"#,
                    PromptError::Unconfirmed,
                ),
                (
                    "502 Bad Gateway",
                    true,
                    r#"{"error":"Workspace instance proxy failed"}"#,
                    PromptError::Rejected,
                ),
            ];
            let server_cases: Vec<_> = cases.iter().map(|(s, m, b, _)| (*s, *m, *b)).collect();
            let server = tokio::spawn(async move {
                for (status, before_dispatch, body) in server_cases {
                    let (socket, _) = listener.accept().await.unwrap();
                    let mut req = BufReader::new(socket);
                    let mut len = 0usize;
                    loop {
                        let mut line = String::new();
                        assert!(req.read_line(&mut line).await.unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line
                            .strip_prefix("content-length:")
                            .or_else(|| line.strip_prefix("Content-Length:"))
                        {
                            len = rest.trim().parse().unwrap_or(0);
                        }
                    }
                    if len > 0 {
                        let mut discard = vec![0; len];
                        req.read_exact(&mut discard).await.unwrap();
                    }
                    let marker = if before_dispatch {
                        "x-codenomad-before-dispatch: 1\r\n"
                    } else {
                        ""
                    };
                    req.get_mut()
                        .write_all(
                            format!(
                                "HTTP/1.1 {status}\r\n{marker}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await
                        .unwrap();
                }
            });
            for (index, (status, before_dispatch, _, expected)) in cases.iter().enumerate() {
                let err = backend
                    .prompt(&crate::prompt::Prompt {
                        id: Some(format!("msg_0000000000000000000000000000003{index}")),
                        text: format!("{status} marked={before_dispatch}"),
                        ..Default::default()
                    })
                    .await
                    .unwrap_err();
                assert_eq!(
                    err.downcast_ref::<PromptError>(),
                    Some(expected),
                    "unexpected classification for {status} (before_dispatch={before_dispatch})"
                );
            }
            server.await.unwrap();
        })
        .await
        .expect("pre-dispatch vs unmarked native error classification must complete");
    });
}

#[test]
fn revoked_server_attestation_rejects_queued_prompt_without_http_post() {
    use crate::prompt::PromptError;
    use crate::transport::{Command, Event, PromptOutcome};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let mut backend = Backend::connect(&base, "").await.unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let posts = Arc::new(AtomicUsize::new(0));
            let server_posts = posts.clone();
            let serve_replacement = Arc::new(AtomicBool::new(false));
            let server_replacement = serve_replacement.clone();
            let (drop_stream_tx, drop_stream_rx) = bounded::<()>(2);
            let (stop_tx, stop_rx) = bounded::<()>(1);
            let server = tokio::spawn(async move {
                let mut streams = Vec::new();
                loop {
                    enum Action {
                        Stop,
                        DropStreams,
                        Accept(Option<tokio::net::TcpStream>),
                    }
                    let action = futures_lite::future::race(
                        async {
                            let _ = stop_rx.recv().await;
                            Action::Stop
                        },
                        futures_lite::future::race(
                            async {
                                let _ = drop_stream_rx.recv().await;
                                Action::DropStreams
                            },
                            async { Action::Accept(listener.accept().await.ok().map(|(s, _)| s)) },
                        ),
                    )
                    .await;
                    let socket = match action {
                        Action::Stop => break,
                        Action::DropStreams => {
                            streams.clear();
                            continue;
                        }
                        Action::Accept(Some(socket)) => socket,
                        Action::Accept(None) => break,
                    };
                    let mut req = BufReader::new(socket);
                    let mut head = String::new();
                    if req.read_line(&mut head).await.unwrap_or(0) == 0 {
                        continue;
                    }
                    if head.starts_with("POST ") {
                        server_posts.fetch_add(1, Ordering::SeqCst);
                    }
                    loop {
                        let mut line = String::new();
                        if req.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                    }
                    if head.contains("/api/meta") {
                        let server_id = if server_replacement.load(Ordering::SeqCst) {
                            "server-replacement"
                        } else {
                            "server-original"
                        };
                        let meta = format!(
                            r#"{{"apiContract":1,"serverId":"{server_id}","capabilities":[]}}"#
                        );
                        let _ = req
                            .get_mut()
                            .write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{meta}",
                                    meta.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    } else if head.contains("/api/events") {
                        let _ = req
                            .get_mut()
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: ok\n\n",
                            )
                            .await;
                        // Keep the SSE socket open until explicitly dropped or test ends.
                        streams.push(req);
                    } else if head.contains("/api/history/window") {
                        let body = r#"{"status":"window","messages":[],"older":null,"newer":null,"latest":true}"#;
                        let _ = req
                            .get_mut()
                            .write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    } else {
                        let body = r#"{"data":{}}"#;
                        let _ = req
                            .get_mut()
                            .write_all(
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                    }
                }
            });
            assert_eq!(backend.attest_server().await.unwrap(), "server-original");
            let (out, events) = bounded(16);
            let (cmd_tx, cmd_rx) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let run_backend = backend.clone();
            let transport = tokio::spawn(async move {
                let _ = crate::recovery::run_with_reading(run_backend, out, cmd_rx, wake, None)
                    .await;
            });
            // Wait explicitly for AgentHint(true) proving the SSE stream is established.
            loop {
                match events.recv().await.unwrap() {
                    Event::AgentHint(true) => break,
                    _ => continue,
                }
            }
            // Dropping the SSE stream without changing server identity must NOT set server_identity_mismatch.
            drop_stream_tx.send(()).await.unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost => break,
                    _ => continue,
                }
            }
            assert!(!backend.client.server_identity_mismatch());
            // Wait for the stream to re-establish against the same server identity before simulating replacement.
            loop {
                match events.recv().await.unwrap() {
                    Event::AgentHint(true) => break,
                    _ => continue,
                }
            }
            assert!(!backend.client.server_identity_mismatch());
            // Now switch /api/meta to a replacement server and drop the SSE stream so automatic
            // reconnect re-attests through stream.rs -> Backend::attest_server().
            serve_replacement.store(true, Ordering::SeqCst);
            drop_stream_tx.send(()).await.unwrap();
            loop {
                if backend.client.server_identity_mismatch() {
                    break;
                }
                match events.recv().await {
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
            assert!(backend.client.server_identity_mismatch());
            let attempt = "msg_00000000000000000000000000000099".to_owned();
            cmd_tx
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some(attempt.clone()),
                    text: "must never post to replacement server".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let mut saw_rejected = false;
            while let Ok(event) = events.recv().await {
                if let Event::PromptAcknowledged { attempted, outcome } = event {
                    assert_eq!(attempted, attempt);
                    assert!(
                        matches!(outcome, PromptOutcome::Rejected),
                        "revoked server attestation must reject without HTTP POST"
                    );
                    saw_rejected = true;
                    break;
                }
            }
            assert!(saw_rejected);
            // Direct Backend::prompt and Backend::prompt_command calls must also fail closed without HTTP POST.
            let direct_prompt = backend
                .prompt(&crate::prompt::Prompt {
                    id: Some("msg_00000000000000000000000000000098".into()),
                    text: "direct prompt must fail closed".into(),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(
                direct_prompt.downcast_ref::<PromptError>(),
                Some(&PromptError::Rejected)
            );
            let direct_cmd = backend.prompt_command("compact", "now").await.unwrap_err();
            assert_eq!(direct_cmd, PromptError::Rejected);
            let direct_shell = backend
                .prompt_shell("msg_00000000000000000000000000000099", "echo blocked")
                .await
                .unwrap_err();
            assert_eq!(direct_shell, crate::prompt_shell::ShellError::Rejected);
            assert_eq!(
                posts.load(Ordering::SeqCst),
                0,
                "active listener must observe zero POSTs after identity mismatch"
            );
            let _ = stop_tx.try_send(());
            drop(cmd_tx);
            let _ = transport.await;
            let _ = server.await;
        })
        .await
        .expect("revoked attestation send refusal must complete");
    });
}

#[test]
fn parked_reader_observes_upstream_recovery_and_scoped_shell_receipts() {
    use crate::{
        backend::Backend,
        bounded,
        recovery::{ReadingLane, demand},
        transport::{Command, Event},
    };
    use std::{sync::Arc, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(16);
            let (commands, input) = bounded(1);
            let (demand, observer) = demand::open();
            let (content, _snapshots) = bounded(4);
            demand.publish(None);
            let task = tokio::spawn(crate::transport::run_backend_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                ReadingLane {
                    demand: observer,
                    events: content,
                    connection: Default::default(),
                    on_session_deleted: None,
                    revoked: Default::default(),
                },
            ));
            let (socket, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(socket);
            loop {
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
            }
            stream
                .get_mut()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await
                .unwrap();
            // Opening the host SSE must emit AgentHint(true) without UpstreamReady.
            loop {
                match events.recv().await.unwrap() {
                    Event::UpstreamReady => {
                        panic!("host SSE open must not emit UpstreamReady before upstream status")
                    }
                    Event::AgentHint(true) => break,
                    _ => continue,
                }
            }
            // Upstream disconnect emits ConnectionLost; upstream reconnect emits UpstreamReady then AgentHint(true).
            stream
                .get_mut()
                .write_all(
                    b"data: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"disconnected\"}\n\n",
                )
                .await
                .unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::UpstreamReady => {
                        panic!("upstream disconnect must not emit UpstreamReady")
                    }
                    Event::ConnectionLost => break,
                    _ => continue,
                }
            }
            stream
                .get_mut()
                .write_all(
                    b"data: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"connected\"}\n\n",
                )
                .await
                .unwrap();
            let mut saw_upstream_ready = false;
            loop {
                match events.recv().await.unwrap() {
                    Event::UpstreamReady => saw_upstream_ready = true,
                    Event::AgentHint(true) if saw_upstream_ready => break,
                    _ => continue,
                }
            }
            assert!(saw_upstream_ready);
            commands.send(Command::Shell {
                attempt: "msg_owned".into(), command: "echo example".into(), instructions: None,
            }).await.unwrap();
            let (shell, _) = listener.accept().await.unwrap();
            let mut shell = BufReader::new(shell);
            let mut request = String::new();
            shell.read_line(&mut request).await.unwrap();
            assert!(request.contains("/session/session/shell"));
            let hint = |session| {
                let event = json!({
                    "instanceId": "workspace", "type": "instance.event",
                    "event": {
                        "type": "session.shell.started",
                        "data": {"sessionID": session, "shell": {"id": "sh_not_the_attempt"}}
                    }
                });
                format!("data: {event}\n\n")
            };
            stream.get_mut().write_all(hint("foreign").as_bytes()).await.unwrap();
            commands.send(Command::Close).await.unwrap();
            commands.closed().await;
            for body in [
                json!({"status":"anchor_missing", "messages":[]}),
                json!({
                    "status":"window", "messages":[{"id":"msg_owned", "type":"shell", "status":"running"}],
                    "running":false, "latest":true
                }),
            ] {
                let (history, _) = listener.accept().await.unwrap();
                let mut history = BufReader::new(history);
                let mut request = String::new();
                history.read_line(&mut request).await.unwrap();
                assert!(request.contains("/session-history/window"));
                loop {
                    let mut header = String::new();
                    assert!(history.read_line(&mut header).await.unwrap() > 0);
                    if header == "\r\n" {
                        break;
                    }
                }
                let missing = body["status"] == "anchor_missing";
                let body = body.to_string();
                history.get_mut().write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ).as_bytes()).await.unwrap();
                if missing {
                    stream.get_mut().write_all(hint("session").as_bytes()).await.unwrap();
                }
            }
            loop {
                match events.recv().await.unwrap() {
                    Event::ShellObserved { id } => {
                        assert_eq!(id, "msg_owned");
                        break;
                    }
                    Event::PromptAcknowledged { .. } => panic!("shell POST must still be pending"),
                    _ => {}
                }
            }
            assert!(_snapshots.is_empty());
            shell.get_mut().write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n").await.unwrap();
            drop(commands);
            drop(stream);
            let _ = task.await;
        })
        .await
        .expect("host open vs upstream ready test must complete");
    });
}

#[test]
fn live_text_over_256k_stays_bounded_partial_without_disconnecting_sse() {
    use crate::{
        backend::Backend,
        bounded,
        content::{self, Part, TextProvenance},
        transport::{Command, Event},
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let sse_connections = Arc::new(AtomicUsize::new(0));
            let sse_count = sse_connections.clone();
            let settled = Arc::new(AtomicBool::new(false));
            let settled_flag = settled.clone();
            let oversized_end = Arc::new(format!("{}é🦀tail", "b".repeat(256 * 1024 - 3)));
            let server_end = oversized_end.clone();
            let (sse_tx, sse_rx) = bounded(2);
            let server = tokio::spawn(async move {
                while let Ok((accepted, _)) = listener.accept().await {
                    let sse_count = sse_count.clone();
                    let sse_tx = sse_tx.clone();
                    let settled_flag = settled_flag.clone();
                    let server_end = server_end.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(accepted);
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0
                                || line == "\r\n"
                            {
                                break;
                            }
                        }
                        let mut socket = reader.into_inner();
                        if request_line.contains("/api/events") {
                            sse_count.fetch_add(1, Ordering::SeqCst);
                            if socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await
                                .is_ok()
                            {
                                let _ = sse_tx.send(socket).await;
                            }
                        } else if request_line.contains("/session-history/window") {
                            let body = if settled_flag.load(Ordering::SeqCst) {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": false,
                                    "older": null,
                                    "newer": null,
                                    "messages": [
                                        {
                                            "id": "reply_1",
                                            "type": "assistant",
                                            "time": {"created": 1, "completed": 2},
                                            "content": [{"type": "text", "text": server_end.as_str()}]
                                        },
                                        {
                                            "id": "reply_2",
                                            "type": "assistant",
                                            "time": {"created": 3, "completed": 4},
                                            "content": [{"type": "text", "text": "still alive"}]
                                        }
                                    ]
                                })
                                .to_string()
                            } else {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": [{
                                        "id": "reply_1",
                                        "type": "assistant",
                                        "time": {"created": 1},
                                        "content": []
                                    }]
                                })
                                .to_string()
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        } else {
                            let body = json!({}).to_string();
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        }
                    });
                }
            });

            let mut backend =
                Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (cmd_tx, cmd_rx) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(async move {
                crate::recovery::run_with_reading(backend, out, cmd_rx, wake, None).await
            });

            let mut sse = sse_rx.recv().await.unwrap();
            // Wait for initial history load containing reply_1.
            let mut messages: Vec<crate::Message> = loop {
                match events.recv().await.unwrap() {
                    Event::Sync(page) => {
                        break page.rows.iter().map(|r| (**r).clone()).collect();
                    }
                    Event::ConnectionLost => panic!("unexpected ConnectionLost before streaming"),
                    _ => continue,
                }
            };
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].id, "reply_1");

            let sse_frame = |kind: &str, data: serde_json::Value| -> Vec<u8> {
                format!(
                    "data: {}\n\n",
                    json!({
                        "instanceId": "workspace",
                        "type": "instance.event",
                        "event": { "type": kind, "data": data }
                    })
                )
                .into_bytes()
            };

            let prefix_a = "a".repeat(256 * 1024 - 2);
            let emoji_overflow = "🦀".repeat(512);
            for frame in [
                sse_frame(
                    "session.text.started",
                    json!({"sessionID": "session", "assistantMessageID": "reply_1", "ordinal": 0}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_1", "ordinal": 0, "delta": prefix_a}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_1", "ordinal": 0, "delta": emoji_overflow}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_1", "ordinal": 0, "delta": "!"}),
                ),
                sse_frame(
                    "session.text.ended",
                    json!({"sessionID": "session", "assistantMessageID": "reply_1", "ordinal": 0, "text": oversized_end.as_str()}),
                ),
                sse_frame(
                    "session.step.started",
                    json!({"sessionID": "session", "assistantMessageID": "reply_2"}),
                ),
                sse_frame(
                    "session.text.started",
                    json!({"sessionID": "session", "assistantMessageID": "reply_2", "ordinal": 0}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_2", "ordinal": 0, "delta": "still alive"}),
                ),
            ] {
                sse.write_all(&frame).await.unwrap();
            }
            sse.flush().await.unwrap();

            loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost => {
                        panic!("oversized live text must not disconnect the SSE transport")
                    }
                    Event::Message(msg) => {
                        if !messages.iter().any(|m| m.id == msg.id) {
                            messages.push(msg);
                        }
                    }
                    Event::Text(id, ev) => {
                        if let Some(m) = messages.iter_mut().find(|m| m.id == id) {
                            content::apply_text(m, &ev).unwrap();
                        }
                        if messages
                            .iter()
                            .any(|m| m.id == "reply_2" && m.body == "still alive")
                        {
                            break;
                        }
                    }
                    _ => continue,
                }
            }

            assert_eq!(
                sse_connections.load(Ordering::SeqCst),
                1,
                "SSE stream must remain on the same connection without reconnect"
            );
            let reply_1 = messages.iter().find(|m| m.id == "reply_1").unwrap();
            assert_eq!(reply_1.body.len(), 256 * 1024 - 1);
            assert!(reply_1.body.ends_with('é'));
            assert!(
                matches!(&reply_1.parts[0], Part::Text(t) if t.provenance == TextProvenance::Partial)
            );

            // End the turn and serve the completed >256 KiB history page: owed settles cleanly.
            settled.store(true, Ordering::SeqCst);
            sse.write_all(&sse_frame(
                "session.execution.succeeded",
                json!({"sessionID": "session", "created": 4}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();

            let settled_rows = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed => {
                        panic!("settling oversized live text must not disconnect or fail transport")
                    }
                    Event::Sync(page) if !page.running && page.rows.len() == 2 => break page.rows,
                    _ => continue,
                }
            };
            let settled_reply_1 = settled_rows.iter().find(|m| m.id == "reply_1").unwrap();
            assert_eq!(settled_reply_1.body, *oversized_end);
            assert!(
                matches!(&settled_reply_1.parts[0], Part::Text(t) if t.provenance == TextProvenance::Closed)
            );
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);

            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("oversized live text SSE test must complete");
    });
}

#[test]
fn live_text_and_reasoning_crossing_resident_limit_resync_without_killing_transport() {
    use crate::{
        backend::Backend,
        content::{Part, ReasoningEvent, TextEvent, TextFit, TextProvenance},
        transport::{Command, Event},
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let sse_connections = Arc::new(AtomicUsize::new(0));
            let latest_reads = Arc::new(AtomicUsize::new(0));
            let settled = Arc::new(AtomicBool::new(false));
            let sse_count = sse_connections.clone();
            let latest_count = latest_reads.clone();
            let settled_flag = settled.clone();
            // 4 completed rows × ~2.09 MiB resident bytes each (~8.36 MiB, ~24 KiB shy of 8 MiB MAX_BYTES).
            let filler = Arc::new("x".repeat(1_045_000));
            let filler_srv = filler.clone();
            let (sse_tx, sse_rx) = bounded(2);
            let server = tokio::spawn(async move {
                while let Ok((accepted, _)) = listener.accept().await {
                    let sse_count = sse_count.clone();
                    let latest_count = latest_count.clone();
                    let settled_flag = settled_flag.clone();
                    let sse_tx = sse_tx.clone();
                    let filler_srv = filler_srv.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(accepted);
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0
                                || line == "\r\n"
                            {
                                break;
                            }
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut req_body = vec![0u8; content_length];
                        if content_length > 0 {
                            let _ = reader.read_exact(&mut req_body).await;
                        }
                        let req_json: serde_json::Value =
                            serde_json::from_slice(&req_body).unwrap_or_default();
                        let mut socket = reader.into_inner();
                        if request_line.contains("/api/events") {
                            sse_count.fetch_add(1, Ordering::SeqCst);
                            if socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await
                                .is_ok()
                            {
                                let _ = sse_tx.send(socket).await;
                            }
                        } else if request_line.contains("/session-history/window") {
                            // Only shed filler rows when the client asks for `latest` (proving
                            // `reader.first` was cleared rather than re-requesting `pad_1`).
                            let is_latest = req_json["target"]["kind"] == "latest";
                            let n = if is_latest {
                                latest_count.fetch_add(1, Ordering::SeqCst)
                            } else {
                                0
                            };
                            let body = if settled_flag.load(Ordering::SeqCst) {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": false,
                                    "older": {"kind": "before", "messageID": "reply_live"},
                                    "newer": null,
                                    "messages": [
                                        {"id": "reply_live", "type": "assistant", "time": {"created": 9, "completed": 10}, "content": [{"type": "text", "text": "authoritative full reply"}]}
                                    ]
                                })
                                .to_string()
                            } else if !is_latest || n == 0 {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": [
                                        {"id": "pad_1", "type": "assistant", "time": {"created": 1, "completed": 2}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "pad_2", "type": "assistant", "time": {"created": 3, "completed": 4}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "pad_3", "type": "assistant", "time": {"created": 5, "completed": 6}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "pad_4", "type": "assistant", "time": {"created": 7, "completed": 8}, "content": [{"type": "text", "text": filler_srv.as_str()}]},
                                        {"id": "reply_live", "type": "assistant", "time": {"created": 9}, "content": []}
                                    ]
                                })
                                .to_string()
                            } else {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": {"kind": "before", "messageID": "reply_live"},
                                    "newer": null,
                                    "messages": [
                                        {"id": "reply_live", "type": "assistant", "time": {"created": 9}, "content": [{"type": "text", "text": "trimmed resync"}]}
                                    ]
                                })
                                .to_string()
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        } else {
                            let body = json!({}).to_string();
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (cmd_tx, cmd_rx) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(async move {
                crate::recovery::run_with_reading(backend, out, cmd_rx, wake, None).await
            });

            let mut sse = sse_rx.recv().await.unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::Sync(page) if page.rows.len() == 5 => break,
                    Event::ConnectionLost | Event::Failed => {
                        panic!("initial load must not fail or disconnect")
                    }
                    _ => continue,
                }
            }

            let sse_frame = |kind: &str, data: serde_json::Value| -> Vec<u8> {
                format!(
                    "data: {}\n\n",
                    json!({
                        "instanceId": "workspace",
                        "type": "instance.event",
                        "event": { "type": kind, "data": data }
                    })
                )
                .into_bytes()
            };

            // Send an initial prefix, an overflowing 32 KiB delta that crosses MAX_BYTES, and then
            // a smaller delta: the smaller delta must be dropped (never emitted across the gap),
            // and the transport must clear `reader.first` to resync a trimmed `latest` window.
            let overflow = "y".repeat(32 * 1024);
            for frame in [
                sse_frame(
                    "session.text.started",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0, "delta": "ok-prefix"}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0, "delta": overflow}),
                ),
                sse_frame(
                    "session.text.delta",
                    json!({"sessionID": "session", "assistantMessageID": "reply_live", "ordinal": 0, "delta": "SMALL_AFTER_GAP"}),
                ),
            ] {
                sse.write_all(&frame).await.unwrap();
            }
            sse.flush().await.unwrap();

            let synced = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed => {
                        panic!(
                            "text delta crossing MAX_BYTES must resync instead of killing transport"
                        )
                    }
                    Event::Text(_, TextEvent::Delta { text, .. })
                        if text == "SMALL_AFTER_GAP" =>
                    {
                        panic!("smaller delta after rolled-back gap must be dropped, not emitted")
                    }
                    Event::Sync(page) if page.rows.len() == 1 && page.rows[0].id == "reply_live" => {
                        break page.rows;
                    }
                    _ => continue,
                }
            };
            assert_eq!(synced[0].body, "trimmed resync");
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);

            // End the turn and verify owed settlement replaces the fragment with authoritative text.
            settled.store(true, Ordering::SeqCst);
            sse.write_all(&sse_frame(
                "session.execution.succeeded",
                json!({"sessionID": "session", "created": 10}),
            ))
            .await
            .unwrap();
            sse.flush().await.unwrap();

            let settled_rows = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed => {
                        panic!("settlement must not disconnect transport")
                    }
                    Event::Sync(page) if !page.running => break page.rows,
                    _ => continue,
                }
            };
            assert_eq!(settled_rows[0].body, "authoritative full reply");
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);

            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("resident limit resync test must complete");
    });

    // Direct unit checks for gapped rollback invariants on Text Start/Delta/End and Reasoning Start/Delta/End.
    let near_limit = || -> Vec<crate::history::Row> {
        let big = "r".repeat(1_045_000);
        let mut rows: Vec<crate::history::Row> = (0..4)
            .map(|i| {
                Arc::new(
                    crate::history::decode_message(&json!({
                        "id": format!("pad_{i}"),
                        "type": "assistant",
                        "time": {"created": i, "completed": i + 1},
                        "content": [{"type": "text", "text": big.as_str()}]
                    }))
                    .unwrap(),
                )
            })
            .collect();
        rows.push(Arc::new(
            crate::history::decode_message(&json!({
                "id": "live",
                "type": "assistant",
                "time": {"created": 10},
                "content": []
            }))
            .unwrap(),
        ));
        rows
    };

    // 1. Text Delta rollback marks fragment bounded so a later smaller delta drops, and End rollback stays bounded.
    let mut rows = near_limit();
    let last = rows.len() - 1;
    assert_eq!(
        crate::content::apply_text_checked(&mut rows, last, &TextEvent::Start { ordinal: Some(0) })
            .unwrap(),
        (TextFit::Applied, true)
    );
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: Some(0),
                text: "pre-".into(),
            },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    let (_, ok) = crate::content::apply_text_checked(
        &mut rows,
        last,
        &TextEvent::Delta {
            ordinal: Some(0),
            text: "y".repeat(32 * 1024),
        },
    )
    .unwrap();
    assert!(!ok, "overflowing text delta must roll back");
    assert_eq!(rows[last].body, "pre-");
    assert!(matches!(
        &rows[last].parts[0],
        Part::Text(t) if t.bounded && t.provenance == TextProvenance::Partial
    ));
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: Some(0),
                text: "tiny".into(),
            },
        )
        .unwrap(),
        (TextFit::Drop, true),
        "smaller delta after rollback must be dropped, never appended across the gap"
    );
    let (_, end_ok) = crate::content::apply_text_checked(
        &mut rows,
        last,
        &TextEvent::End {
            ordinal: Some(0),
            text: "z".repeat(32 * 1024),
        },
    )
    .unwrap();
    assert!(
        !end_ok,
        "overflowing text End must roll back and stay bounded"
    );
    assert_eq!(rows[last].body, "pre-");
    assert!(crate::history::check(&rows).is_ok());

    // 2. Text Start{ordinal:None} rollback marks preceding fragment bounded so ordinal-None deltas drop.
    let mut rows = near_limit();
    let last = rows.len() - 1;
    assert_eq!(
        crate::content::apply_text_checked(&mut rows, last, &TextEvent::Start { ordinal: None })
            .unwrap(),
        (TextFit::Applied, true)
    );
    let current_bytes: usize = rows
        .iter()
        .map(|r| crate::history::row_resident_bytes(r))
        .sum();
    let slack = crate::history::MAX_BYTES.saturating_sub(current_bytes);
    let fill = (slack.saturating_sub(8)) / 2;
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: None,
                text: "a".repeat(fill),
            },
        )
        .unwrap(),
        (TextFit::Applied, true)
    );
    let (_, start_ok) =
        crate::content::apply_text_checked(&mut rows, last, &TextEvent::Start { ordinal: None })
            .unwrap();
    assert!(!start_ok, "Start crossing MAX_BYTES must roll back");
    assert_eq!(rows[last].parts.len(), 1);
    assert_eq!(
        crate::content::apply_text_checked(
            &mut rows,
            last,
            &TextEvent::Delta {
                ordinal: None,
                text: "x".into(),
            },
        )
        .unwrap(),
        (TextFit::Drop, true),
        "ordinal-None delta after Start rollback must not append onto the previous fragment"
    );

    // 3. Reasoning Start crossing MAX_BYTES rolls back cleanly instead of failing history::check.
    let mut rows = near_limit();
    let current_bytes: usize = rows
        .iter()
        .map(|r| crate::history::row_resident_bytes(r))
        .sum();
    let slack = crate::history::MAX_BYTES.saturating_sub(current_bytes);
    if slack > 16 {
        let pad_len = (slack - 8) / 2;
        Arc::make_mut(rows.last_mut().unwrap()).body = "p".repeat(pad_len * 2);
    }
    assert!(crate::history::check(&rows).is_ok());
    let (fit, ok) = crate::content::apply_reasoning_checked(
        &mut rows,
        "live",
        &ReasoningEvent::Start { ordinal: 0, at: 11 },
    );
    assert_eq!(fit, TextFit::Applied);
    assert!(!ok, "reasoning start crossing MAX_BYTES must roll back");
    assert!(rows.last().unwrap().parts.is_empty());
    assert!(crate::history::check(&rows).is_ok());

    // 4. Reasoning Delta rollback marks the part bounded so a subsequent smaller delta returns
    //    (TextFit::Drop, true) and transport emits no Event::Reasoning across the gap; a fitting
    //    End clears bounded and closes cleanly.
    let mut rows = near_limit();
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::Start { ordinal: 0, at: 11 },
        ),
        (TextFit::Applied, true)
    );
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::Delta {
                ordinal: 0,
                text: "pre-thought".into(),
            },
        ),
        (TextFit::Applied, true)
    );
    // Push resident bytes just over MAX_BYTES to force the next reasoning Delta to fail check()
    // and roll back, then restore slack before sending a smaller follow-up Delta.
    let saved_body = rows.last().unwrap().body.clone();
    Arc::make_mut(rows.last_mut().unwrap()).body = "b".repeat(64 * 1024);
    let (fit, ok) = crate::content::apply_reasoning_checked(
        &mut rows,
        "live",
        &ReasoningEvent::Delta {
            ordinal: 0,
            text: "LARGE_GAP_THOUGHT".into(),
        },
    );
    assert_eq!(fit, TextFit::Applied);
    assert!(!ok, "overflowing reasoning delta must roll back");
    Arc::make_mut(rows.last_mut().unwrap()).body = saved_body;
    assert!(crate::history::check(&rows).is_ok());
    assert!(matches!(
        &rows.last().unwrap().parts[0],
        Part::Reasoning(r)
            if r.text == "pre-thought"
                && r.bounded
                && r.provenance == TextProvenance::Partial
                && r.units > r.retained_units
    ));
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::Delta {
                ordinal: 0,
                text: "SMALL_AFTER_GAP".into(),
            },
        ),
        (TextFit::Drop, true),
        "smaller reasoning delta after rollback must be dropped so transport does not emit it to UI"
    );
    assert!(matches!(
        &rows.last().unwrap().parts[0],
        Part::Reasoning(r) if r.text == "pre-thought" && r.bounded
    ));
    assert_eq!(
        crate::content::apply_reasoning_checked(
            &mut rows,
            "live",
            &ReasoningEvent::End {
                ordinal: 0,
                at: 12,
                text: "pre-thought + full".into(),
            },
        ),
        (TextFit::Applied, true),
        "fitting End must clear bounded and close the reasoning fragment"
    );
    assert!(matches!(
        &rows.last().unwrap().parts[0],
        Part::Reasoning(r)
            if r.text == "pre-thought + full"
                && !r.bounded
                && r.provenance == TextProvenance::Closed
    ));

    // 5. End-to-end SSE: after reasoning Start rolls back at MAX_BYTES, a trailing reasoning delta
    //    emits no Event::Reasoning while resync settles cleanly on the same SSE connection.
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let sse_connections = Arc::new(AtomicUsize::new(0));
            let latest_reads = Arc::new(AtomicUsize::new(0));
            let sse_count = sse_connections.clone();
            let latest_count = latest_reads.clone();
            let pad = Arc::new("r".repeat(1_048_000));
            let part_sz = std::mem::size_of::<Part>();
            let live_pad_len =
                (crate::history::MAX_BYTES - 4 * 2 * pad.len() - 5 * part_sz - 16) / 2;
            let live_pad = Arc::new("x".repeat(live_pad_len));
            let pad_srv = pad.clone();
            let live_pad_srv = live_pad.clone();
            let (sse_tx, sse_rx) = bounded(2);
            let server = tokio::spawn(async move {
                while let Ok((accepted, _)) = listener.accept().await {
                    let sse_count = sse_count.clone();
                    let latest_count = latest_count.clone();
                    let sse_tx = sse_tx.clone();
                    let pad_srv = pad_srv.clone();
                    let live_pad_srv = live_pad_srv.clone();
                    tokio::spawn(async move {
                        let mut reader = BufReader::new(accepted);
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        let mut content_length = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).await.unwrap_or(0) == 0
                                || line == "\r\n"
                            {
                                break;
                            }
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_length = v.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut req_body = vec![0u8; content_length];
                        if content_length > 0 {
                            let _ = reader.read_exact(&mut req_body).await;
                        }
                        let req_json: serde_json::Value =
                            serde_json::from_slice(&req_body).unwrap_or_default();
                        let mut socket = reader.into_inner();
                        if request_line.contains("/api/events") {
                            sse_count.fetch_add(1, Ordering::SeqCst);
                            if socket
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await
                                .is_ok()
                            {
                                let _ = sse_tx.send(socket).await;
                            }
                        } else if request_line.contains("/session-history/window") {
                            let is_latest = req_json["target"]["kind"] == "latest";
                            let n = if is_latest {
                                latest_count.fetch_add(1, Ordering::SeqCst)
                            } else {
                                0
                            };
                            let body = if !is_latest || n == 0 {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": true,
                                    "older": null,
                                    "newer": null,
                                    "messages": [
                                        {"id": "p1", "type": "assistant", "time": {"created": 1, "completed": 2}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "p2", "type": "assistant", "time": {"created": 3, "completed": 4}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "p3", "type": "assistant", "time": {"created": 5, "completed": 6}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "p4", "type": "assistant", "time": {"created": 7, "completed": 8}, "content": [{"type": "text", "text": pad_srv.as_str()}]},
                                        {"id": "live_r", "type": "assistant", "time": {"created": 9}, "content": [{"type": "text", "text": live_pad_srv.as_str()}]}
                                    ]
                                })
                                .to_string()
                            } else {
                                json!({
                                    "status": "window",
                                    "latest": true,
                                    "running": false,
                                    "older": {"kind": "before", "messageID": "live_r"},
                                    "newer": null,
                                    "messages": [
                                        {"id": "live_r", "type": "assistant", "time": {"created": 9, "completed": 10}, "content": [
                                            {"type": "reasoning", "text": "settled reasoning", "time": {"created": 9, "completed": 10}}
                                        ]}
                                    ]
                                })
                                .to_string()
                            };
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        } else {
                            let body = json!({}).to_string();
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = socket.write_all(response.as_bytes()).await;
                        }
                    });
                }
            });

            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(64);
            let (cmd_tx, cmd_rx) = bounded(4);
            let wake: crate::Wake = Arc::new(|| {});
            let task = tokio::spawn(async move {
                crate::recovery::run_with_reading(backend, out, cmd_rx, wake, None).await
            });
            let mut sse = sse_rx.recv().await.unwrap();
            loop {
                match events.recv().await.unwrap() {
                    Event::Sync(page) if page.rows.len() == 5 => break,
                    Event::ConnectionLost | Event::Failed => panic!("initial load failed"),
                    _ => continue,
                }
            }
            let sse_frame = |kind: &str, data: serde_json::Value| -> Vec<u8> {
                format!(
                    "data: {}\n\n",
                    json!({
                        "instanceId": "workspace",
                        "type": "instance.event",
                        "event": { "type": kind, "created": 9, "data": data }
                    })
                )
                .into_bytes()
            };
            for frame in [
                sse_frame(
                    "session.reasoning.started",
                    json!({"sessionID": "session", "assistantMessageID": "live_r", "ordinal": 0}),
                ),
                sse_frame(
                    "session.reasoning.delta",
                    json!({"sessionID": "session", "assistantMessageID": "live_r", "ordinal": 0, "delta": "SMALL_REASONING_AFTER_GAP"}),
                ),
            ] {
                sse.write_all(&frame).await.unwrap();
            }
            sse.flush().await.unwrap();
            let synced = loop {
                match events.recv().await.unwrap() {
                    Event::ConnectionLost | Event::Failed => {
                        panic!("reasoning rollback must not kill transport")
                    }
                    Event::Reasoning(_, _) => {
                        panic!("rolled-back reasoning and trailing delta must not emit Event::Reasoning")
                    }
                    Event::Sync(page) if page.rows.len() == 1 && page.rows[0].id == "live_r" => {
                        break page.rows;
                    }
                    _ => continue,
                }
            };
            assert!(matches!(
                &synced[0].parts[0],
                Part::Reasoning(r) if r.text == "settled reasoning" && !r.bounded
            ));
            assert_eq!(sse_connections.load(Ordering::SeqCst), 1);
            cmd_tx.send(Command::Close).await.unwrap();
            drop(sse);
            task.await.unwrap().unwrap();
            server.abort();
            let _ = server.await;
        })
        .await
        .expect("SSE reasoning resident limit test must complete");
    });
}

#[test]
fn mixed_part_limit_repairs_text_and_keeps_streaming_on_the_same_connection() {
    use crate::{
        content::TextEvent,
        transport::{Command, Event},
    };
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    async fn request(listener: &tokio::net::TcpListener) -> (String, tokio::net::TcpStream) {
        let mut reader = BufReader::new(listener.accept().await.unwrap().0);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut headers).await.unwrap() > 0);
        }
        let len = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, v)| v.trim().parse::<usize>().unwrap());
        reader.read_exact(&mut vec![0; len]).await.unwrap();
        (headers.lines().next().unwrap().into(), reader.into_inner())
    }

    run(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut backend = Backend::unauthenticated(&format!("http://{address}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(16);
            let (commands, input) = bounded(1);
            let task = tokio::spawn(crate::transport::run_backend(
                backend, out, input, Arc::new(|| {}),
            ));

            let (route, mut sse) = request(&listener).await;
            assert!(route.starts_with("GET /api/events?"));
            sse.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                .await.unwrap();
            let server = tokio::spawn(async move {
                let mut parts = vec![[
                    json!({"type":"reasoning","text":"r","time":{"created":1,"completed":2}}),
                    json!({"type":"text","text":"t","native":{}}),
                ]; 500].into_flattened();
                loop {
                    let (route, mut socket) = request(&listener).await;
                    let body = if route.contains("/session-history/window") {
                        let page = json!({"status":"window","latest":true,"messages":[{
                            "id":"mixed","type":"assistant","time":{"created":1},"content":parts
                        }]});
                        if parts.len() == 1000 {
                            parts.push(json!({"type":"text","text":"restored","native":{}}));
                        }
                        page
                    } else if route.contains("/inbox") {
                        json!([])
                    } else {
                        assert!(route.starts_with("GET /workspaces/workspace/instance/api/session/session "));
                        json!({"id":"session","time":{"busy":1}})
                    }.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                }
            });

            let frame = |kind: &str, id: &str, ordinal: usize| {
                let data = json!({"sessionID":"session","assistantMessageID":id,"ordinal":ordinal});
                let value = json!({"type":"instance.event","instanceId":"workspace","event":{"type":kind,"data":data}});
                format!("data: {value}\n\n")
            };
            let mut started = false;
            while let Ok(received) = events.recv().await {
                match received {
                    Event::Sync(page) if !started => {
                        assert_eq!(page.rows[0].parts.len(), 1000);
                        // Ordinals count only text, while the live part budget counts both kinds.
                        started = true;
                        let start = frame("session.text.started", "mixed", 500);
                        sse.write_all(start.as_bytes()).await.unwrap();
                    }
                    Event::Sync(page) => {
                        assert!(page.rows[0].body.ends_with("\nrestored"));
                        let next = frame("session.step.started", "reply", 0)
                            + &frame("session.text.started", "reply", 0)
                            + &event("workspace", "session");
                        sse.write_all(next.as_bytes()).await.unwrap();
                    }
                    Event::Text(id, TextEvent::Delta { text, .. }) if id == "reply" => {
                        assert_eq!(text, "été 🦀");
                        commands.send(Command::Close).await.unwrap();
                        task.await.unwrap().unwrap();
                        server.abort();
                        return;
                    }
                    Event::Failed | Event::ConnectionLost | Event::Reconnecting => panic!("lost transport"),
                    _ => {}
                }
            }
            panic!("transport ended early: {:?}", task.await);
        })
        .await
        .expect("mixed part limit must not stall streaming");
    });
}
