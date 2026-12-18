use super::run;
use crate::{backend::Backend, bounded};
use std::{sync::Arc, time::Duration};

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
