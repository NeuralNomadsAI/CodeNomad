use super::confirms_prompt;
use crate::{backend::Backend, transport::Event};
use codenomad_client::history::Page;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn page_with(id: &str, role: &str) -> Page {
    let row = if role == "shell" {
        crate::history::decode_message(&json!({
            "id": id,
            "type": "shell",
            "command": "echo ok"
        }))
    } else {
        crate::history::decode_message(&json!({
            "id": id,
            "type": role,
            "text": "hello"
        }))
    }
    .unwrap()
    .into();
    Page {
        rows: vec![row],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    }
}

#[test]
fn confirms_prompt_handles_guarded_reader_sync_and_authoritative_reader_navigation() {
    crate::platform::block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let (drop_tx, drop_rx) = codenomad_client::bounded::<()>(1);
        let server = tokio::spawn(async move {
            let drop_rx = std::sync::Arc::new(tokio::sync::Mutex::new(Some(drop_rx)));
            while let Ok((mut stream, _)) = listener.accept().await {
                let drop_rx = drop_rx.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first = req.lines().next().unwrap_or_default();
                    if first.starts_with("GET /api/events") {
                        let _ = stream
                            .write_all(
                                concat!(
                                    "HTTP/1.1 200 OK\r\n",
                                    "Content-Type: text/event-stream\r\n",
                                    "Cache-Control: no-cache\r\n\r\n",
                                    "data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws-1\",\"status\":\"connected\"}\n\n",
                                    "data: {\"type\":\"instance.event\",\"instanceId\":\"ws-1\",\"event\":{\"type\":\"server.connected\"}}\n\n",
                                )
                                .as_bytes(),
                            )
                            .await;
                        let _ = stream.flush().await;
                        if let Some(rx) = drop_rx.lock().await.take() {
                            let _ = rx.recv().await;
                        }
                        drop(stream);
                    } else if first.starts_with("GET /api/meta") {
                        let body = r#"{"apiContract":1,"serverId":"test"}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    } else {
                        let body = r#"{"data":{"id":"ses-1"}}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                });
            }
        });

        let mut backend = Backend::unauthenticated(&base).unwrap();
        backend.workspace = "ws-1".into();
        backend.session = "ses-1".into();
        let (out, _events) = codenomad_client::bounded(64);
        let (_commands, input) = codenomad_client::bounded(4);
        let run = tokio::spawn(crate::transport::run_backend(
            backend.clone(),
            out,
            input,
            std::sync::Arc::new(|| {}),
        ));

        // Wait until the live SSE hub attaches a watcher so WindowFence::is_current() is true.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        let (current, window) = loop {
            let current = backend.history_fence();
            let window = current.prefetched_window_fence();
            if current.is_current() && window.is_current() {
                break (current, window);
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "live SSE stream did not arm WindowFence in time"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        };

        assert!(confirms_prompt(
            &Event::GuardedReaderSync {
                page: page_with("msg_1", "user"),
                version: 1,
                fence: window.clone(),
            },
            "msg_1",
            "user",
        ));
        assert!(confirms_prompt(
            &Event::GuardedReaderSync {
                page: page_with("sh_1", "shell"),
                version: 1,
                fence: window.clone(),
            },
            "sh_1",
            "shell",
        ));
        assert!(confirms_prompt(
            &Event::ReaderNavigation {
                page: page_with("msg_2", "user"),
                version: 2,
                fence: current.clone(),
                preview: false,
            },
            "msg_2",
            "user",
        ));
        // Preview navigation must not confirm a prompt.
        assert!(!confirms_prompt(
            &Event::ReaderNavigation {
                page: page_with("msg_2", "user"),
                version: 2,
                fence: current.clone(),
                preview: true,
            },
            "msg_2",
            "user",
        ));

        // Dropping the SSE stream invalidates both fences; stale sync/navigation must not confirm.
        let _ = drop_tx.send(()).await;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
        while current.is_current() || window.is_current() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "stream drop did not invalidate history and window fences"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!confirms_prompt(
            &Event::GuardedReaderSync {
                page: page_with("msg_1", "user"),
                version: 1,
                fence: window,
            },
            "msg_1",
            "user",
        ));
        assert!(!confirms_prompt(
            &Event::ReaderNavigation {
                page: page_with("msg_2", "user"),
                version: 2,
                fence: current,
                preview: false,
            },
            "msg_2",
            "user",
        ));
        run.abort();
        server.abort();
    });
}

#[test]
fn budget_exhausted_poll_schedules_immediate_wake_to_drain_remaining_tail() {
    use codenomad_client::content::TextEvent;
    use rune::{Env, Runtime};

    let mut s = crate::init();
    s.show_chat();
    s.phase = crate::Phase::Streaming;
    let row: crate::history::Row = crate::history::decode_message(&json!({
        "id": "m_tail",
        "type": "assistant",
        "time": { "created": 1 },
        "content": [{ "type": "text", "text": "" }]
    }))
    .unwrap()
    .into();
    s.messages = vec![row];
    let (tx_in, rx_in) = codenomad_client::bounded(128);
    s.incoming = Some(rx_in);

    // Queue 70 text deltas so the first 64-event window poll hits its budget.
    for i in 0..70 {
        tx_in
            .try_send(Event::Text(
                "m_tail".into(),
                TextEvent::Delta {
                    ordinal: Some(0),
                    text: format!("[{i}]"),
                },
            ))
            .unwrap();
    }

    // Direct poll_chat_for_window reports has_more == true on budget exhaustion.
    let mut s_direct = crate::init();
    s_direct.show_chat();
    s_direct.phase = crate::Phase::Streaming;
    s_direct.messages = s.messages.clone();
    let (tx_direct, rx_direct) = codenomad_client::bounded(128);
    s_direct.incoming = Some(rx_direct);
    for i in 0..70 {
        tx_direct
            .try_send(Event::Text(
                "m_tail".into(),
                TextEvent::Delta {
                    ordinal: Some(0),
                    text: format!("[{i}]"),
                },
            ))
            .unwrap();
    }
    let first = super::poll_chat_for_window(&mut s_direct, 64, false, 1.0);
    assert!(
        first.has_more,
        "hitting the 64-event budget must set has_more"
    );
    let second = super::poll_chat_for_window(&mut s_direct, 64, false, 1.5);
    assert!(
        !second.has_more,
        "draining the remaining 6 events must clear has_more"
    );
    assert!(s_direct.messages[0].body.contains("[69]"));

    // End-to-end via crate::poll: budget exhaustion schedules an immediate wake on Tx so
    // the remaining 6 tail deltas are not stranded until the next user interaction.
    let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(false, 1.0));
    rt.poll = Some(crate::poll);
    rt.frame(1.0);
    assert!(
        !rt.state.messages[0].body.contains("[69]"),
        "first 64-event poll stops before event 69"
    );
    assert!(
        rt.wake_deadline().is_some(),
        "budget-exhausted poll must schedule an immediate wake via tx.wake_after(Duration::ZERO)"
    );
    rt.frame(0.02);
    assert!(
        rt.state.messages[0].body.contains("[69]"),
        "follow-up poll drains the remaining tail events"
    );
}
