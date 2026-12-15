use super::{ReadingLane, demand, receipts, run, run_with_reading};
use crate::{
    backend::Backend,
    bounded,
    transport::{Command, Event, PromptOutcome},
};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};

fn run_async(test: impl std::future::Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(test);
}

async fn read_request(socket: &mut TcpStream) -> Option<(String, Value)> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    let header_end = loop {
        let n = timeout(Duration::from_secs(5), socket.read(&mut buf))
            .await
            .expect("timed out reading HTTP headers")
            .unwrap();
        if n == 0 {
            return None;
        }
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
        let n = timeout(Duration::from_secs(5), socket.read(&mut buf))
            .await
            .expect("timed out reading HTTP body")
            .unwrap();
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let body =
        serde_json::from_slice(&raw[header_end..header_end + content_len]).unwrap_or(Value::Null);
    Some((first, body))
}

async fn write_response(socket: &mut TcpStream, status: &str, extra_headers: &str, body: &str) {
    let raw = format!(
        "HTTP/1.1 {status}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(raw.as_bytes()).await.unwrap();
    let _ = socket.shutdown().await;
}

#[test]
fn shell_401_propagates_auth_status_confirmation_and_live_auth() {
    run_async(async {
        timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server =
                tokio::spawn(async move {
                    // Case 1: pre-dispatch 401 + /api/auth/status 500 -> AuthExpired { Rejected, confirmed: false }
                    let (mut s1, _) = listener.accept().await.unwrap();
                    let (line1, _) = read_request(&mut s1).await.unwrap();
                    assert!(line1.starts_with(
                        "POST /workspaces/workspace/instance/api/session/session/shell "
                    ));
                    write_response(
                        &mut s1,
                        "401 Unauthorized",
                        "x-codenomad-before-dispatch: 1\r\n",
                        r#"{"error":"Unauthorized"}"#,
                    )
                    .await;
                    let (mut a1, _) = listener.accept().await.unwrap();
                    let (aline1, _) = read_request(&mut a1).await.unwrap();
                    assert!(aline1.starts_with("GET /api/auth/status "));
                    write_response(
                        &mut a1,
                        "500 Internal Server Error",
                        "",
                        r#"{"error":"boom"}"#,
                    )
                    .await;

                    // Case 2: unmarked 401 + /api/auth/status 500 -> AuthExpired { Unconfirmed, confirmed: false }
                    let (mut s2, _) = listener.accept().await.unwrap();
                    let (line2, _) = read_request(&mut s2).await.unwrap();
                    assert!(line2.starts_with(
                        "POST /workspaces/workspace/instance/api/session/session/shell "
                    ));
                    write_response(
                        &mut s2,
                        "401 Unauthorized",
                        "",
                        r#"{"error":"Unauthorized"}"#,
                    )
                    .await;
                    let (mut a2, _) = listener.accept().await.unwrap();
                    let (aline2, _) = read_request(&mut a2).await.unwrap();
                    assert!(aline2.starts_with("GET /api/auth/status "));
                    write_response(
                        &mut a2,
                        "500 Internal Server Error",
                        "",
                        r#"{"error":"boom"}"#,
                    )
                    .await;

                    // Case 3: unmarked 401 + /api/auth/status authenticated=true -> Outcome(Unconfirmed)
                    let (mut s3, _) = listener.accept().await.unwrap();
                    let (line3, _) = read_request(&mut s3).await.unwrap();
                    assert!(line3.starts_with(
                        "POST /workspaces/workspace/instance/api/session/session/shell "
                    ));
                    write_response(
                        &mut s3,
                        "401 Unauthorized",
                        "",
                        r#"{"error":"Unauthorized"}"#,
                    )
                    .await;
                    let (mut a3, _) = listener.accept().await.unwrap();
                    let (aline3, _) = read_request(&mut a3).await.unwrap();
                    assert!(aline3.starts_with("GET /api/auth/status "));
                    write_response(&mut a3, "200 OK", "", r#"{"authenticated":true}"#).await;
                });

            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();

            let r1 = receipts::shell(&backend, "msg_sh_1", "echo 1", None).await;
            assert!(matches!(
                r1,
                receipts::ShellSettlement::AuthExpired {
                    outcome: PromptOutcome::Rejected,
                    confirmed: false,
                }
            ));

            let r2 = receipts::shell(&backend, "msg_sh_2", "echo 2", None).await;
            assert!(matches!(
                r2,
                receipts::ShellSettlement::AuthExpired {
                    outcome: PromptOutcome::Unconfirmed,
                    confirmed: false,
                }
            ));

            let r3 = receipts::shell(&backend, "msg_sh_3", "echo 3", None).await;
            assert!(matches!(
                r3,
                receipts::ShellSettlement::Outcome(PromptOutcome::Unconfirmed)
            ));

            server.await.unwrap();
        })
        .await
        .expect("shell 401 classification cases must finish");
    });
}

#[test]
fn shell_401_with_failed_auth_status_emits_unconfirmed_authentication_required() {
    run_async(async {
        timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let server = tokio::spawn(async move {
                let mut sse_hold = None;
                let mut done_status = false;
                while !done_status {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let Some((line, _)) = read_request(&mut socket).await else {
                        continue;
                    };
                    if line.starts_with("GET /api/events?") {
                        socket
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"type\":\"server.connected\"}\n\n",
                            )
                            .await
                            .unwrap();
                        sse_hold = Some(socket);
                    } else if line.starts_with(
                        "POST /workspaces/workspace/instance/api/session/session/shell ",
                    ) {
                        write_response(
                            &mut socket,
                            "401 Unauthorized",
                            "x-codenomad-before-dispatch: 1\r\n",
                            r#"{"error":"Unauthorized"}"#,
                        )
                        .await;
                    } else if line.starts_with("GET /api/auth/status ") {
                        write_response(
                            &mut socket,
                            "500 Internal Server Error",
                            "",
                            r#"{"error":"status failed"}"#,
                        )
                        .await;
                        done_status = true;
                    } else if line.starts_with("POST /api/workspaces/workspace/session-history/window ") {
                        write_response(
                            &mut socket,
                            "200 OK",
                            "",
                            r#"{"status":"window","messages":[],"running":false,"latest":true}"#,
                        )
                        .await;
                    } else if line
                        == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1"
                    {
                        write_response(&mut socket, "200 OK", "", r#"{"data":{}}"#).await;
                    } else {
                        write_response(&mut socket, "200 OK", "", r#"{"data":[]}"#).await;
                    }
                }
                drop(sse_hold);
            });

            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (out, events) = bounded(32);
            let (commands, input) = bounded(8);
            let runner = tokio::spawn(run(backend, out, input, Arc::new(|| {})));

            while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}

            commands
                .send(Command::Shell {
                    attempt: "msg_shell_401".into(),
                    command: "echo auth".into(),
                    instructions: None,
                })
                .await
                .unwrap();

            let mut saw_rejected = false;
            let mut saw_auth = false;
            while let Ok(event) = events.recv().await {
                match event {
                    Event::PromptAcknowledged { attempted, outcome }
                        if attempted == "msg_shell_401" =>
                    {
                        assert!(matches!(outcome, PromptOutcome::Rejected));
                        saw_rejected = true;
                    }
                    Event::AuthenticationRequired(auth) => {
                        assert!(saw_rejected, "receipt must precede AuthenticationRequired");
                        assert!(
                            !auth.confirmed,
                            "failed /api/auth/status after shell 401 must set confirmed=false"
                        );
                        saw_auth = true;
                        break;
                    }
                    _ => {}
                }
            }
            assert!(saw_rejected);
            assert!(saw_auth);
            runner.await.unwrap().unwrap();
            server.await.unwrap();
        })
        .await
        .expect("transport shell 401 auth test must finish");
    });
}

#[test]
fn unconfirmed_slash_command_triggers_authoritative_history_refresh_once() {
    run_async(async {
        timeout(Duration::from_secs(5), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let slash_posts = Arc::new(AtomicUsize::new(0));
            let window_reads = Arc::new(AtomicUsize::new(0));
            let slash_posts_server = slash_posts.clone();
            let window_reads_server = window_reads.clone();

            let server = tokio::spawn(async move {
                let mut sse_hold = None;
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let Some((line, _)) = read_request(&mut socket).await else {
                        continue;
                    };
                    if line.starts_with("GET /api/events?") {
                        socket
                            .write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"instanceId\":\"workspace\",\"type\":\"instance.eventStatus\",\"status\":\"connected\"}\n\n",
                            )
                            .await
                            .unwrap();
                        sse_hold = Some(socket);
                    } else if line.starts_with(
                        "POST /workspaces/workspace/instance/api/session/session/command ",
                    ) {
                        slash_posts_server.fetch_add(1, SeqCst);
                        // Drop TCP after accepting the slash command without writing an HTTP response.
                        drop(socket);
                    } else if line.starts_with("POST /api/workspaces/workspace/session-history/window ") {
                        let n = window_reads_server.fetch_add(1, SeqCst) + 1;
                        let body = if n == 1 {
                            json!({
                                "status": "window",
                                "messages": [{"id": "cached", "type": "user", "text": "cached"}],
                                "older": null,
                                "newer": null,
                                "latest": true,
                            })
                        } else {
                            json!({
                                "status": "window",
                                "messages": [
                                    {"id": "cached", "type": "user", "text": "cached"},
                                    {"id": "msg_slash_seen", "type": "user", "text": "/review diff"},
                                ],
                                "older": null,
                                "newer": null,
                                "latest": true,
                            })
                        };
                        write_response(&mut socket, "200 OK", "", &body.to_string()).await;
                    } else if line == "GET /workspaces/workspace/instance/api/session/session HTTP/1.1" {
                        write_response(&mut socket, "200 OK", "", r#"{"data":{}}"#).await;
                    } else if line.starts_with(
                        "GET /workspaces/workspace/instance/api/session/session/inbox ",
                    ) {
                        write_response(&mut socket, "200 OK", "", r#"{"data":[]}"#).await;
                    } else {
                        write_response(&mut socket, "200 OK", "", "{}").await;
                    }
                }
                drop(sse_hold);
            });

            let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (commands, input) = bounded(8);
            let (out, events) = bounded(32);
            let (content_tx, content) = bounded(16);
            let (demand, observer) = demand::open();
            demand.publish(Some(demand::Target::Latest));
            let lane = ReadingLane {
                demand: observer,
                events: content_tx,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: Arc::new(AtomicBool::new(false)),
            };
            let runner = tokio::spawn(run_with_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                Some(lane),
            ));

            // Wait for initial window sync so reader.dirty is false before dispatching /review.
            loop {
                let (_, _, ev) = content.recv().await.unwrap();
                if matches!(ev, Event::ReaderSync { .. }) {
                    break;
                }
            }
            assert_eq!(window_reads.load(SeqCst), 1);

            commands
                .send(Command::Slash {
                    attempt: "msg_slash_1".into(),
                    name: "review".into(),
                    text: "diff".into(),
                    instructions: None,
                })
                .await
                .unwrap();

            // Expect Unconfirmed receipt followed by an automatic authoritative window refresh.
            loop {
                if let Event::PromptAcknowledged { attempted, outcome } =
                    events.recv().await.unwrap()
                    && attempted == "msg_slash_1"
                {
                    assert!(matches!(outcome, PromptOutcome::Unconfirmed));
                    break;
                }
            }
            loop {
                let (_, _, ev) = content.recv().await.unwrap();
                if let Event::ReaderSync { page, .. } = ev
                    && page.rows.iter().any(|row| row.id == "msg_slash_seen")
                {
                    break;
                }
            }

            let _ = commands.send(Command::Close).await;
            runner.await.unwrap().unwrap();
            server.abort();
            assert_eq!(
                slash_posts.load(SeqCst),
                1,
                "unconfirmed slash command must never be automatically replayed"
            );
            assert!(window_reads.load(SeqCst) >= 2);
        })
        .await
        .expect("unconfirmed slash authoritative refresh test must finish");
    });
}
