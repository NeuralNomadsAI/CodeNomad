use super::run;
use crate::{backend::Backend, bounded};
use std::{sync::Arc, time::Duration};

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
