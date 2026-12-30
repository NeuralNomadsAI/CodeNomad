use super::super::{ReadingLane, demand};
use super::run;
use crate::{
    backend::Backend,
    bounded,
    content::{Part, TextEvent, TextProvenance},
    history,
    transport::{Command, Event},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

async fn read_request(stream: &mut BufReader<TcpStream>) -> Option<(String, String)> {
    let mut first = String::new();
    if stream.read_line(&mut first).await.unwrap() == 0 {
        return None;
    }
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        assert!(stream.read_line(&mut line).await.unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_len = value.trim().parse().unwrap_or(0);
        }
    }
    let body = if content_len > 0 {
        let mut raw = vec![0u8; content_len];
        stream.read_exact(&mut raw).await.unwrap();
        String::from_utf8(raw).unwrap()
    } else {
        String::new()
    };
    Some((first, body))
}

async fn write_http(stream: &mut BufReader<TcpStream>, status: u16, reason: &str, body: &str) {
    let _ = stream
        .get_mut()
        .write_all(
            format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await;
    let _ = stream.get_mut().flush().await;
}

async fn write_json(stream: &mut BufReader<TcpStream>, body: &str) {
    write_http(stream, 200, "OK", body).await;
}

async fn send_sse(stream: &mut BufReader<TcpStream>, frame: &Value) {
    stream
        .get_mut()
        .write_all(format!("data: {frame}\n\n").as_bytes())
        .await
        .unwrap();
    stream.get_mut().flush().await.unwrap();
}

async fn send_native(stream: &mut BufReader<TcpStream>, event: Value) {
    send_sse(
        stream,
        &json!({
            "type": "instance.event",
            "instanceId": "workspace",
            "event": event,
        }),
    )
    .await;
}

async fn accept_non_inbox(listener: &TcpListener) -> (BufReader<TcpStream>, String, String) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(socket);
        let Some((req, body)) = read_request(&mut stream).await else {
            continue;
        };
        if req.contains("/inbox") {
            write_json(&mut stream, r#"{"data":[]}"#).await;
            continue;
        }
        return (stream, req, body);
    }
}

async fn accept_window_request(listener: &TcpListener) -> (BufReader<TcpStream>, String, String) {
    loop {
        let (mut stream, req, body) = accept_non_inbox(listener).await;
        if req.contains("/message?") {
            write_json(&mut stream, r#"{"data":[]}"#).await;
            continue;
        }
        if req.contains("session-history/window") {
            return (stream, req, body);
        }
        if req.starts_with("GET /workspaces/workspace/instance/api/session/session") {
            write_json(&mut stream, r#"{"id":"session","time":{}}"#).await;
            continue;
        }
        panic!("unexpected request while awaiting window: {req}");
    }
}

async fn answer_window_and_status(
    listener: &TcpListener,
    window_sock: &mut BufReader<TcpStream>,
    window_body: &str,
    status_body: &str,
) {
    write_json(window_sock, window_body).await;
    loop {
        let (mut sock, req, _) = accept_non_inbox(listener).await;
        if req.starts_with("GET /workspaces/workspace/instance/api/session/session")
            && !req.contains("/message?")
        {
            write_json(&mut sock, status_body).await;
            return;
        }
        if req.contains("/message?") {
            write_json(&mut sock, r#"{"data":[]}"#).await;
            continue;
        }
        panic!("unexpected request after window answer: {req}");
    }
}

async fn next_content_event(snapshots: &crate::Receiver<(u64, u64, Event)>) -> (u64, Event) {
    loop {
        let (generation, _, event) = snapshots.recv().await.unwrap();
        if !matches!(event, Event::Inbox { .. }) {
            return (generation, event);
        }
    }
}

async fn next_content_event_serving(
    listener: &TcpListener,
    snapshots: &crate::Receiver<(u64, u64, Event)>,
) -> (u64, Event) {
    loop {
        match futures_lite::future::or(async { Ok(snapshots.recv().await.unwrap()) }, async {
            Err(listener.accept().await.unwrap().0)
        })
        .await
        {
            Ok((generation, _, event)) if !matches!(event, Event::Inbox { .. }) => {
                return (generation, event);
            }
            Ok(_) => {}
            Err(socket) => {
                let mut stream = BufReader::new(socket);
                let Some((req, _)) = read_request(&mut stream).await else {
                    continue;
                };
                if req.contains("/inbox") || req.contains("/message?") {
                    write_json(&mut stream, r#"{"data":[]}"#).await;
                } else {
                    panic!("unexpected request while awaiting snapshot: {req}");
                }
            }
        }
    }
}

struct Harness {
    listener: TcpListener,
    sse: BufReader<TcpStream>,
    events: crate::Receiver<Event>,
    snapshots: crate::Receiver<(u64, u64, Event)>,
    commands: crate::Sender<Command>,
    demand_tx: demand::Demand,
    shell_seq: u64,
    task: tokio::task::JoinHandle<history::Result<()>>,
}

impl Harness {
    async fn start(initial_window: &str, initial_status: &str) -> (Self, u64) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut backend =
            Backend::unauthenticated(&format!("http://{}", listener.local_addr().unwrap()))
                .unwrap();
        backend.workspace = "workspace".into();
        backend.session = "session".into();
        let (out, events) = bounded(64);
        let (commands, input) = bounded(8);
        let (demand_tx, observer) = demand::open();
        let (content, snapshots) = bounded(64);
        let generation = demand_tx.publish(Some(demand::Target::Latest));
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
        let mut sse = BufReader::new(socket);
        read_request(&mut sse).await.unwrap();
        sse.get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        send_sse(
            &mut sse,
            &json!({
                "type": "instance.eventStatus",
                "instanceId": "workspace",
                "status": "connected"
            }),
        )
        .await;
        while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
        let (mut window_sock, _, _) = accept_window_request(&listener).await;
        answer_window_and_status(&listener, &mut window_sock, initial_window, initial_status).await;
        loop {
            match next_content_event_serving(&listener, &snapshots).await {
                (g, Event::ReaderSync { .. }) if g == generation => break,
                _ => {}
            }
        }
        (
            Self {
                listener,
                sse,
                events,
                snapshots,
                commands,
                demand_tx,
                shell_seq: 0,
                task,
            },
            generation,
        )
    }

    async fn trigger_background_sync(&mut self) -> (BufReader<TcpStream>, String, String) {
        self.shell_seq += 1;
        let seq = self.shell_seq;
        send_native(
            &mut self.sse,
            json!({
                "id": format!("evt_shell_{seq}"),
                "type": "session.shell.started",
                "data": { "sessionID": "session", "shellID": format!("sh_{seq}") }
            }),
        )
        .await;
        accept_window_request(&self.listener).await
    }

    async fn finish(self) {
        drop(self.demand_tx);
        let _ = self.commands.send(Command::Close).await;
        let _ = self.task.await;
        drop(self.sse);
    }
}

async fn assert_socket_aborted(sock: &mut BufReader<TcpStream>, label: &str) {
    let mut probe = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(2), sock.read(&mut probe))
        .await
        .expect(label)
        .unwrap();
    assert_eq!(read, 0, "{label}: expected EOF on cancelled socket");
}

#[test]
fn background_sync_delivers_live_deltas_immediately_without_loss_or_duplication() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1},"content":[{"type":"text","text":"Base"}]}]}"#;
            let (mut h, generation) = Harness::start(initial, r#"{"id":"session","time":{"busy":1}}"#).await;

            // (a) Live step + text.started + delta arrive BEFORE HTTP replies, and missing new row is preserved.
            let (mut win1, _, body1) = h.trigger_background_sync().await;
            assert!(body1.contains("\"around\"") && body1.contains("\"u1\""), "got {body1}");
            send_native(&mut h.sse, json!({
                "id": "e1", "type": "session.step.started",
                "data": { "sessionID": "session", "assistantMessageID": "m2" }
            })).await;
            send_native(&mut h.sse, json!({
                "id": "e1_start", "type": "session.text.started",
                "data": { "sessionID": "session", "assistantMessageID": "m2", "ordinal": 0 }
            })).await;
            send_native(&mut h.sse, json!({
                "id": "e2", "type": "session.text.delta",
                "data": { "sessionID": "session", "assistantMessageID": "m2", "ordinal": 0, "delta": "Hello" }
            })).await;
            let mut saw_m2 = false;
            let mut saw_hello = false;
            tokio::time::timeout(Duration::from_millis(600), async {
                while !(saw_m2 && saw_hello) {
                    match next_content_event(&h.snapshots).await.1 {
                        Event::Message(row) if row.id == "m2" => saw_m2 = true,
                        Event::Text(id, TextEvent::Delta { text, .. }) if id == "m2" && text == "Hello" => saw_hello = true,
                        _ => {}
                    }
                }
            }).await.expect("live deltas must deliver while HTTP sync is still held open");
            while let Ok(ev) = h.events.try_recv() {
                if matches!(ev, Event::ObservedRunning { running: false, .. }) {
                    panic!("stale background sync must not emit ObservedRunning(false) before reply");
                }
            }
            let stale_page = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1},"content":[{"type":"text","text":"B"}]}]}"#;
            answer_window_and_status(&h.listener, &mut win1, stale_page, r#"{"id":"session","time":{"busy":1,"idle":2}}"#).await;
            let page1 = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            // Stale HTTP response must not emit ObservedRunning(false) after newer step.started.
            while let Ok(ev) = h.events.try_recv() {
                assert!(
                    !matches!(ev, Event::ObservedRunning { running: false, .. }),
                    "stale ObservedRunning(false) must be suppressed after live step.started"
                );
            }
            assert_eq!(page1.rows.len(), 3, "newly appended m2 must be preserved");
            assert_eq!(page1.rows[1].body, "Base", "live m1 text must not regress");
            assert_eq!(page1.rows[2].id, "m2");
            assert_eq!(page1.rows[2].body, "Hello");

            // (b) Subsequent delta flows once, and HTTP ahead of a still-queued delta suppresses dup.
            send_native(&mut h.sse, json!({
                "id": "e3", "type": "session.text.delta",
                "data": { "sessionID": "session", "assistantMessageID": "m2", "ordinal": 0, "delta": "!" }
            })).await;
            loop {
                if matches!(next_content_event(&h.snapshots).await.1,
                    Event::Text(id, TextEvent::Delta { text, .. }) if id == "m2" && text == "!")
                {
                    break;
                }
            }
            let (mut win2, _, _) = h.trigger_background_sync().await;
            send_native(&mut h.sse, json!({
                "id": "e4", "type": "session.text.delta",
                "data": { "sessionID": "session", "assistantMessageID": "m2", "ordinal": 0, "delta": " world" }
            })).await;
            tokio::time::timeout(Duration::from_millis(600), async {
                loop {
                    if matches!(next_content_event(&h.snapshots).await.1,
                        Event::Text(id, TextEvent::Delta { text, .. }) if id == "m2" && text == " world")
                    {
                        break;
                    }
                }
            }).await.expect("delta during second held HTTP sync must deliver immediately");
            let ahead_page = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1},"content":[{"type":"text","text":"Base"}]},{"id":"m2","type":"assistant","time":{"created":2},"content":[{"type":"text","text":"Hello! world plus"}]}]}"#;
            answer_window_and_status(&h.listener, &mut win2, ahead_page, r#"{"id":"session","time":{"busy":2}}"#).await;
            let page2 = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert_eq!(page2.rows[2].body, "Hello! world plus");
            send_native(&mut h.sse, json!({
                "id": "e5", "type": "session.text.delta",
                "data": { "sessionID": "session", "assistantMessageID": "m2", "ordinal": 0, "delta": " plus" }
            })).await;
            send_native(&mut h.sse, json!({
                "id": "e6", "type": "session.text.delta",
                "data": { "sessionID": "session", "assistantMessageID": "m2", "ordinal": 0, "delta": "?" }
            })).await;
            match next_content_event(&h.snapshots).await.1 {
                Event::Text(id, TextEvent::Delta { text, .. }) => {
                    assert_eq!(id, "m2");
                    assert_eq!(text, "?", "overlapping ' plus' must not duplicate");
                }
                other => panic!("expected '?', got {other:?}"),
            }
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn background_sync_preserves_text_ended_received_during_http_read() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"a1","type":"assistant","time":{"created":1},"content":[{"type":"text","text":"Hel"}]}]}"#;
            let (mut h, generation) = Harness::start(initial, r#"{"id":"session","time":{"busy":1}}"#).await;
            let (mut win, _, _) = h.trigger_background_sync().await;
            send_native(&mut h.sse, json!({
                "id": "e_end", "type": "session.text.ended",
                "data": { "sessionID": "session", "assistantMessageID": "a1", "ordinal": 0, "text": "Hello complete" }
            })).await;
            tokio::time::timeout(Duration::from_millis(600), async {
                loop {
                    if matches!(next_content_event(&h.snapshots).await.1,
                        Event::Text(id, TextEvent::End { text, .. }) if id == "a1" && text == "Hello complete")
                    {
                        break;
                    }
                }
            }).await.expect("text.ended must deliver before HTTP sync responds");
            answer_window_and_status(&h.listener, &mut win, initial, r#"{"id":"session","time":{"busy":1}}"#).await;
            let page = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert_eq!(page.rows[1].body, "Hello complete");
            assert!(matches!(
                &page.rows[1].parts[0],
                Part::Text(t) if t.provenance == TextProvenance::Closed && t.text == "Hello complete"
            ));
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn background_sync_preserves_tool_end_received_during_http_read() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"a1","type":"assistant","time":{"created":1},"content":[{"type":"tool","id":"call_1","name":"bash","state":{"status":"running"}}]}]}"#;
            let (mut h, generation) = Harness::start(initial, r#"{"id":"session","time":{"busy":1}}"#).await;
            let (mut win1, _, _) = h.trigger_background_sync().await;
            send_native(&mut h.sse, json!({
                "id": "e_tool", "type": "session.tool.success", "created": 2,
                "data": { "sessionID": "session", "assistantMessageID": "a1", "id": "call_1", "name": "bash", "content": [{ "type": "text", "text": "done" }] }
            })).await;
            tokio::time::timeout(Duration::from_millis(600), async {
                loop {
                    if matches!(next_content_event(&h.snapshots).await.1,
                        Event::Tool(id, tool) if id == "a1" && tool.id == "call_1" && tool.status == "completed")
                    {
                        break;
                    }
                }
            }).await.expect("tool.success must deliver before HTTP sync responds");
            answer_window_and_status(&h.listener, &mut win1, initial, r#"{"id":"session","time":{"busy":1}}"#).await;
            let page1 = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert!(matches!(
                &page1.rows[1].parts[0],
                Part::Tool(t) if t.id == "call_1" && t.status == "completed" && t.output == "done"
            ));
            // Follow-up settlement read settles owed_tools cleanly.
            let settled = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"a1","type":"assistant","time":{"created":1,"completed":2},"content":[{"type":"tool","id":"call_1","name":"bash","state":{"status":"completed","content":[{"type":"text","text":"done"}]}}]}]}"#;
            let (mut win2, _, _) = accept_window_request(&h.listener).await;
            answer_window_and_status(&h.listener, &mut win2, settled, r#"{"id":"session","time":{"busy":1,"idle":2}}"#).await;
            let page2 = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert!(matches!(&page2.rows[1].parts[0], Part::Tool(t) if t.status == "completed"));
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn background_sync_retries_transient_error_and_parks_on_persistent_failure() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"}]}"#;
            let (mut h, generation) = Harness::start(initial, r#"{"id":"session","time":{}}"#).await;
            let (mut fail_sock, _, _) = h.trigger_background_sync().await;
            write_http(&mut fail_sock, 503, "Service Unavailable", "{}").await;
            let (mut retry_sock, _, _) = accept_window_request(&h.listener).await;
            answer_window_and_status(&h.listener, &mut retry_sock, initial, r#"{"id":"session","time":{}}"#).await;
            loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { .. }) if g == generation => break,
                    _ => {}
                }
            }
            let (mut bad_sock, _, _) = h.trigger_background_sync().await;
            write_json(
                &mut bad_sock,
                r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":"bogus"}"#,
            )
            .await;
            loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::Failed(false)) if g == generation => break,
                    _ => {}
                }
            }
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn background_sync_cancels_on_disconnect_and_resyncs_on_reconnect() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"}]}"#;
            let (mut h, generation) = Harness::start(initial, r#"{"id":"session","time":{}}"#).await;
            let (mut held, _, _) = h.trigger_background_sync().await;
            send_sse(
                &mut h.sse,
                &json!({ "type": "instance.eventStatus", "instanceId": "workspace", "status": "disconnected" }),
            )
            .await;
            assert_socket_aborted(&mut held, "disconnect must cancel in-flight background sync").await;
            while !matches!(h.events.recv().await.unwrap(), Event::ConnectionLost) {}
            send_sse(
                &mut h.sse,
                &json!({ "type": "instance.eventStatus", "instanceId": "workspace", "status": "connected" }),
            )
            .await;
            let (mut resync, _, _) = accept_window_request(&h.listener).await;
            let refreshed = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"u2","type":"user","text":"after"}]}"#;
            answer_window_and_status(&h.listener, &mut resync, refreshed, r#"{"id":"session","time":{}}"#).await;
            let page = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert_eq!(page.rows.len(), 2);
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn background_sync_cancels_on_conversation_switch() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"}]}"#;
            let (mut h, gen1) = Harness::start(initial, r#"{"id":"session","time":{}}"#).await;
            let (mut held, _, _) = h.trigger_background_sync().await;
            h.demand_tx.publish(None);
            let gen2 = h.demand_tx.publish(Some(demand::Target::Latest));
            assert_socket_aborted(&mut held, "conversation switch must cancel in-flight background sync").await;
            let (mut next_win, _, body) = accept_window_request(&h.listener).await;
            assert!(body.contains("\"latest\""), "got {body}");
            answer_window_and_status(&h.listener, &mut next_win, initial, r#"{"id":"session","time":{}}"#).await;
            loop {
                let (g, ev) = next_content_event_serving(&h.listener, &h.snapshots).await;
                assert_ne!(g, gen1, "stale gen1 event must not publish after switch");
                if g == gen2 && matches!(ev, Event::ReaderSync { .. }) {
                    break;
                }
            }
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn background_sync_cancels_on_jump_to_latest() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"}]}"#;
            let (mut h, _gen1) = Harness::start(initial, r#"{"id":"session","time":{}}"#).await;
            let (mut held, _, _) = h.trigger_background_sync().await;
            let gen2 = h.demand_tx.publish(Some(demand::Target::JumpLatest));
            assert_socket_aborted(&mut held, "JumpLatest must cancel in-flight background sync").await;
            let (mut jump_win, _, body) = accept_window_request(&h.listener).await;
            assert!(body.contains("\"latest\""), "got {body}");
            answer_window_and_status(&h.listener, &mut jump_win, initial, r#"{"id":"session","time":{}}"#).await;
            loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderNavigation { preview: false, .. }) if g == gen2 => break,
                    _ => {}
                }
            }
            let (mut held2, _, _) = h.trigger_background_sync().await;
            h.commands.send(Command::Latest).await.unwrap();
            assert_socket_aborted(&mut held2, "Command::Latest must cancel in-flight background sync").await;
            let (mut latest_win, _, body2) = accept_window_request(&h.listener).await;
            assert!(body2.contains("\"latest\""), "got {body2}");
            answer_window_and_status(&h.listener, &mut latest_win, initial, r#"{"id":"session","time":{}}"#).await;
            loop {
                if matches!(next_content_event_serving(&h.listener, &h.snapshots).await, (g, Event::ReaderSync { .. }) if g == gen2) {
                    break;
                }
            }
            h.finish().await;
        }).await.unwrap();
    });
}

#[test]
fn preserve_live_appended_rows_orders_skips_duplicates_and_ignores_historical_pages() {
    use super::super::reader::preserve_live_appended_rows;
    let row = |id: &str| {
        Arc::new(history::decode_message(&json!({"id": id, "type": "user", "text": id})).unwrap())
    };
    let resident = vec![row("m1"), row("m2"), row("m3"), row("m4")];
    let mut page = history::Page {
        rows: vec![row("m1"), row("m3")],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    preserve_live_appended_rows(
        &resident,
        &mut page,
        &["m2".into(), "m3".into(), "m4".into()],
    );
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["m1", "m2", "m3", "m4"]);

    let mut historical = history::Page {
        rows: vec![row("m1")],
        older: None,
        newer: Some(json!({"kind":"after","messageID":"m1"})),
        running: false,
        user_file_references: false,
    };
    preserve_live_appended_rows(&resident, &mut historical, &["m2".into()]);
    assert_eq!(historical.rows.len(), 1);
}

#[test]
fn select_input_bounds_rx_burst_to_eight_before_ready_sync_reply() {
    use super::super::{
        Input,
        reader::SyncReply,
        transport::{MAX_RX_BURST_BEFORE_INBOX, Selected, select_input},
    };
    run(async {
        let (rx_tx, rx) = bounded(32);
        let (_inbox_tx, inbox_rx) = bounded(4);
        let (sync_tx, sync_rx) = bounded(4);
        for i in 0..16u64 {
            rx_tx.send(Input::Hint(1, i + 1, 0)).await.unwrap();
        }
        sync_tx
            .send(SyncReply {
                epoch: 1,
                generation: 0,
                seq: 0,
                stamp: 0,
                revision: 0,
                execution_revision: 0,
                result: None,
            })
            .await
            .unwrap();
        let mut rx_burst = 0u8;
        let mut count = 0u8;
        loop {
            match select_input(&rx, &inbox_rx, &sync_rx, &mut rx_burst, None, 0, true, None).await {
                Selected::Sync(_) => break,
                Selected::Input(input) => assert!(input.is_some()),
                Selected::Inbox(_) => panic!("unexpected inbox reply"),
            }
            count += 1;
            assert!(count <= MAX_RX_BURST_BEFORE_INBOX);
        }
        assert_eq!(count, MAX_RX_BURST_BEFORE_INBOX);
        assert_eq!(rx_burst, 0);
    });
}

#[test]
fn background_sync_cancels_on_concurrent_prompt_without_clearing_busy() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"}]}"#;
            let (mut h, generation) = Harness::start(initial, r#"{"id":"session","time":{}}"#).await;
            while h.events.try_recv().is_ok() {}
            let (mut held, _, _) = h.trigger_background_sync().await;
            h.commands
                .send(Command::Prompt(crate::prompt::Prompt {
                    id: Some("msg_prompt_1".into()),
                    text: "go".into(),
                    ..Default::default()
                }))
                .await
                .unwrap();
            let (mut prompt_sock, req, _) = accept_non_inbox(&h.listener).await;
            assert!(
                req.starts_with("POST /workspaces/workspace/instance/api/session/session/prompt"),
                "got {req}"
            );
            write_json(
                &mut prompt_sock,
                r#"{"id":"msg_prompt_1","sessionID":"session"}"#,
            )
            .await;
            assert_socket_aborted(
                &mut held,
                "concurrent prompt must cancel in-flight background sync",
            )
            .await;
            loop {
                match h.events.recv().await.unwrap() {
                    Event::PromptAcknowledged {
                        attempted,
                        outcome: crate::transport::PromptOutcome::Confirmed(id),
                    } => {
                        assert_eq!(attempted, "msg_prompt_1");
                        assert_eq!(id, "msg_prompt_1");
                        break;
                    }
                    Event::ObservedRunning { running: false, .. } => {
                        panic!("pre-prompt background sync must not emit ObservedRunning(false)")
                    }
                    _ => {}
                }
            }
            while let Ok((_, ev)) = h.snapshots.try_recv().map(|(g, _, e)| (g, e)) {
                assert!(
                    !matches!(ev, Event::ReaderSync { .. }),
                    "pre-prompt background sync must not emit ReaderSync"
                );
            }
            let (mut after_win, _, _) = accept_window_request(&h.listener).await;
            let updated = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"msg_prompt_1","type":"user","text":"go"}]}"#;
            answer_window_and_status(
                &h.listener,
                &mut after_win,
                updated,
                r#"{"id":"session","time":{"busy":2}}"#,
            )
            .await;
            let page = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert_eq!(page.rows.len(), 2);
            h.finish().await;
        })
        .await
        .unwrap();
    });
}

#[test]
fn oldest_page_on_single_page_reschedules_cancelled_sync_with_owed_text() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1},"content":[{"type":"text","text":"Base"}]}]}"#;
            let (mut h, generation) =
                Harness::start(initial, r#"{"id":"session","time":{"busy":1,"idle":2}}"#).await;
            send_native(
                &mut h.sse,
                json!({
                    "id": "e_gap_oldest",
                    "type": "session.text.delta",
                    "data": { "sessionID": "session", "assistantMessageID": "m1", "ordinal": 1, "delta": "missing" }
                }),
            )
            .await;
            let (mut held, _, _) = tokio::time::timeout(
                Duration::from_secs(2),
                accept_window_request(&h.listener),
            )
            .await
            .expect("owed text delta must start a background sync");
            let (_cancel_tx, cancel_rx) = bounded(1);
            h.commands
                .send(Command::Page(
                    crate::transport::HistoryEdge::Oldest,
                    cancel_rx,
                ))
                .await
                .unwrap();
            assert_socket_aborted(
                &mut held,
                "Oldest page must cancel the in-flight background sync",
            )
            .await;
            let (mut oldest_sock, _, oldest_body) = accept_window_request(&h.listener).await;
            assert!(oldest_body.contains("\"oldest\""), "got {oldest_body}");
            write_json(&mut oldest_sock, initial).await;
            loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::PageOffered { admit, .. }) if g == generation => {
                        assert!(admit.accept(), "Oldest page offer must be accepted");
                        break;
                    }
                    _ => {}
                }
            }
            let (mut retry_sock, _, _) = tokio::time::timeout(
                Duration::from_secs(2),
                accept_window_request(&h.listener),
            )
            .await
            .expect("cancelled sync must be rescheduled after single-page Oldest load");
            let repaired = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1,"completed":2},"content":[{"type":"text","text":"Base"},{"type":"text","text":"RepairedOldest"}]}]}"#;
            answer_window_and_status(
                &h.listener,
                &mut retry_sock,
                repaired,
                r#"{"id":"session","time":{"busy":1,"idle":2}}"#,
            )
            .await;
            let page = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert!(
                page.rows[1].body.contains("RepairedOldest"),
                "expected repaired text, got {}",
                page.rows[1].body
            );
            h.finish().await;
        })
        .await
        .unwrap();
    });
}

#[test]
fn empty_before_page_reschedules_cancelled_streaming_sync_with_owed_text() {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let initial = r#"{"status":"window","latest":true,"older":{"kind":"before","messageID":"u1"},"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1},"content":[{"type":"text","text":"Base"}]}]}"#;
            let (mut h, generation) =
                Harness::start(initial, r#"{"id":"session","time":{"busy":1,"idle":2}}"#).await;
            let (mut win1, _, _) = h.trigger_background_sync().await;
            send_native(
                &mut h.sse,
                json!({
                    "id": "e_live_1",
                    "type": "session.text.delta",
                    "data": { "sessionID": "session", "assistantMessageID": "m1", "ordinal": 0, "delta": " live" }
                }),
            )
            .await;
            loop {
                if matches!(
                    next_content_event_serving(&h.listener, &h.snapshots).await,
                    (g, Event::Text(ref id, TextEvent::Delta { ref text, .. }))
                        if g == generation && id == "m1" && text == " live"
                ) {
                    break;
                }
            }
            answer_window_and_status(
                &h.listener,
                &mut win1,
                initial,
                r#"{"id":"session","time":{"busy":1}}"#,
            )
            .await;
            loop {
                if matches!(
                    next_content_event_serving(&h.listener, &h.snapshots).await,
                    (g, Event::ReaderSync { .. }) if g == generation
                ) {
                    break;
                }
            }
            // Queue owed text repair while streaming_reconcile is true, then a FIFO live delta.
            send_native(
                &mut h.sse,
                json!({
                    "id": "e_gap_before",
                    "type": "session.text.delta",
                    "data": { "sessionID": "session", "assistantMessageID": "m1", "ordinal": 1, "delta": "missing" }
                }),
            )
            .await;
            send_native(
                &mut h.sse,
                json!({
                    "id": "e_marker_before",
                    "type": "session.text.delta",
                    "data": { "sessionID": "session", "assistantMessageID": "m1", "ordinal": 0, "delta": "!" }
                }),
            )
            .await;
            loop {
                if matches!(
                    next_content_event_serving(&h.listener, &h.snapshots).await,
                    (g, Event::Text(ref id, TextEvent::Delta { ref text, .. }))
                        if g == generation && id == "m1" && text == "!"
                ) {
                    break;
                }
            }
            let (mut win2, _, _) = tokio::time::timeout(
                Duration::from_secs(3),
                accept_window_request(&h.listener),
            )
            .await
            .expect("streaming reconcile with owed text must start a background sync");
            h.commands.send(Command::Older).await.unwrap();
            assert_socket_aborted(
                &mut win2,
                "Before page must cancel the in-flight streaming reconcile",
            )
            .await;
            let (mut before_sock, _, before_body) = accept_window_request(&h.listener).await;
            assert!(before_body.contains("\"before\""), "got {before_body}");
            write_json(
                &mut before_sock,
                r#"{"status":"window","latest":false,"older":null,"newer":null,"messages":[]}"#,
            )
            .await;
            loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::Older(older_page)) if g == generation => {
                        assert!(older_page.rows.is_empty());
                        assert!(older_page.older.is_none());
                        break;
                    }
                    _ => {}
                }
            }
            let (mut retry_sock, _, _) = tokio::time::timeout(
                Duration::from_secs(3),
                accept_window_request(&h.listener),
            )
            .await
            .expect("cancelled streaming reconcile must be rescheduled after empty Before page");
            let repaired = r#"{"status":"window","latest":true,"older":null,"newer":null,"messages":[{"id":"u1","type":"user","text":"hi"},{"id":"m1","type":"assistant","time":{"created":1,"completed":2},"content":[{"type":"text","text":"Base"},{"type":"text","text":"RepairedBefore"}]}]}"#;
            answer_window_and_status(
                &h.listener,
                &mut retry_sock,
                repaired,
                r#"{"id":"session","time":{"busy":1,"idle":2}}"#,
            )
            .await;
            let page = loop {
                match next_content_event_serving(&h.listener, &h.snapshots).await {
                    (g, Event::ReaderSync { page, .. }) if g == generation => break page,
                    _ => {}
                }
            };
            assert!(
                page.rows[1].body.contains("RepairedBefore"),
                "expected repaired text, got {}",
                page.rows[1].body
            );
            h.finish().await;
        })
        .await
        .unwrap();
    });
}
