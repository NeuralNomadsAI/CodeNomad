use super::run;
use crate::{backend::Backend, bounded};
use serde_json::json;
use std::{
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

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
                        Event::Reconnecting | Event::Failed(_) => {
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
                    Event::Reconnecting | Event::Failed(_) => {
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
                    Event::Reconnecting | Event::Failed(_) => {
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
                    Event::Reconnecting | Event::Failed(_) => {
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
