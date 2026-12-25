//! Rows on screen outlive the authority of the preview which painted them.
use super::super::*;
use crate::{init, poll_chat, transport::Event};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn row(id: &str) -> crate::history::Row {
    let message = serde_json::json!({"id": id, "type": "user", "text": id});
    std::sync::Arc::new(crate::history::decode_message(&message).unwrap())
}

#[test]
fn a_preview_outlives_a_renewed_connection_until_the_window_replaces_it() {
    crate::platform::block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let (cut, cut_rx) = codenomad_client::bounded::<()>(1);
        let server = tokio::spawn(async move {
            let cut_rx = std::sync::Arc::new(cut_rx);
            while let Ok((mut socket, _)) = listener.accept().await {
                let cut_rx = cut_rx.clone();
                tokio::spawn(async move {
                    let mut request = [0; 4096];
                    let n = socket.read(&mut request).await.unwrap_or(0);
                    if String::from_utf8_lossy(&request[..n]).starts_with("GET /api/events") {
                        let head = concat!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            "data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws\",\"status\":\"connected\"}\n\n",
                        );
                        let _ = socket.write_all(head.as_bytes()).await;
                        let _ = cut_rx.recv().await;
                        return;
                    }
                    let body = r#"{"data":{"id":"ses"}}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        let mut backend = crate::backend::Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws".into();
        backend.session = "ses".into();
        let (out, _events) = codenomad_client::bounded(64);
        let (_commands, input) = codenomad_client::bounded(4);
        let stream = tokio::spawn(crate::transport::run_backend(
            backend.clone(),
            out,
            input,
            std::sync::Arc::new(|| {}),
        ));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let boundary = loop {
            let fence = backend.history_fence();
            if fence.prefetched_window_fence().is_current() {
                break fence;
            }
            assert!(tokio::time::Instant::now() < deadline, "no live stream");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };

        let mut state = init();
        state.show_chat();
        state.transcript_display.messages.bind(backend);
        let (reader, lane) = Reader::open();
        state.reader = Some(reader);
        let generation = lane.demand.current().generation;
        lane.events
            .try_send((
                generation,
                0,
                Event::InitialWindowPreview {
                    rows: vec![row("shown")],
                    can_older: false,
                    boundary: boundary.clone(),
                },
            ))
            .unwrap();
        poll_chat(&mut state, 8);
        assert_eq!(state.messages.len(), 1);

        cut.send(()).await.unwrap();
        while boundary.is_current() {
            assert!(tokio::time::Instant::now() < deadline, "connection kept");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        poll_chat(&mut state, 8);
        assert_eq!(state.messages[0].id, "shown");
        let reader = state.reader.as_ref().unwrap();
        assert!(reader.provisional() && reader.blocks_send() && !reader.provisional_expired());
        assert!(!crate::chat::message_actions::has_authoritative_history(
            &state
        ));

        let page = crate::history::Page {
            rows: vec![row("window")],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        };
        lane.events
            .try_send((generation, 0, Event::ReaderSync { page, version: 1 }))
            .unwrap();
        poll_chat(&mut state, 8);
        assert_eq!(state.messages[0].id, "window");
        assert!(!state.reader.as_ref().unwrap().provisional());
        stream.abort();
        server.abort();
    });
}
