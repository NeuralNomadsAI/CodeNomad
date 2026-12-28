use super::*;
use crate::transport::{HistoryEdge, PromptOutcome};
use futures_lite::future::or;
use std::sync::atomic::AtomicBool;

struct Session {
    listener: TcpListener,
    sse: TcpStream,
    demand: demand::Demand,
    revoked: Arc<AtomicBool>,
    commands: crate::Sender<Command>,
    events: crate::Receiver<Event>,
    content: crate::Receiver<(u64, u64, Event)>,
}

fn with_session(test: impl AsyncFnOnce(Session)) {
    run(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut backend =
                Backend::unauthenticated(&format!("http://{}/", listener.local_addr().unwrap()))
                    .unwrap();
            backend.workspace = "workspace".into();
            backend.session = "session".into();
            let (commands, input) = bounded(4);
            let (out, events) = bounded(32);
            let (tx, content) = bounded(16);
            let (demand, observer) = demand::open();
            demand.publish(None);
            let revoked = Arc::new(AtomicBool::new(false));
            let lane = ReadingLane {
                demand: observer,
                events: tx,
                connection: Default::default(),
                on_session_deleted: None,
                revoked: revoked.clone(),
            };
            let transport = Box::pin(run_with_reading(
                backend,
                out,
                input,
                Arc::new(|| {}),
                Some(lane),
            ));
            or(
                async {
                    transport.await.expect("transport failed");
                    // A terminal auth refusal leaves its final receipts queued for the test.
                    std::future::pending().await
                },
                async {
                    let (mut sse, _) = listener.accept().await.unwrap();
                    let (line, _) = read_http_request(&mut sse).await;
                    assert!(line.starts_with("GET /api/events?"));
                    sse.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
                        .await
                        .unwrap();
                    while !matches!(events.recv().await.unwrap(), Event::AgentHint(true)) {}
                    test(Session {
                        listener,
                        sse,
                        demand,
                        revoked,
                        commands,
                        events,
                        content,
                    })
                    .await;
                },
            )
            .await;
        })
        .await
        .expect("recovery did not settle");
    });
}

impl Session {
    async fn request(&self) -> (TcpStream, String, Value) {
        loop {
            let (mut socket, _) = self.listener.accept().await.unwrap();
            let (line, body) = read_http_request(&mut socket).await;
            if line.contains("/session/session/inbox") {
                write_http_response(&mut socket, 200, r#"{"data":[]}"#).await;
            } else if !line.is_empty() {
                return (socket, line, body);
            }
        }
    }

    async fn window(&self, kind: &str, body: Value, busy: Option<bool>) {
        let (mut socket, line, request) = self.request().await;
        assert!(line.contains("/session-history/window"));
        assert_eq!(request["target"]["kind"], kind);
        if matches!(kind, "around" | "after") {
            assert_eq!(request["target"]["messageID"], "pivot");
        }
        write_http_response(&mut socket, 200, &body.to_string()).await;
        if let Some(busy) = busy {
            let (mut status, line, _) = self.request().await;
            assert!(line.starts_with("GET /workspaces/workspace/instance/api/session/session "));
            let state = json!({"id":"session","time":{"busy":1,"idle":if busy { 0 } else { 2 }}});
            write_http_response(&mut status, 200, &state.to_string()).await;
        }
    }

    async fn next_content(&self) -> Event {
        loop {
            let (_, _, event) = self.content.recv().await.unwrap();
            if !matches!(event, Event::Inbox { .. }) {
                return event;
            }
        }
    }

    async fn send(&mut self, kind: &str, data: Value) {
        self.sse.write_all(&sse_frame(kind, data)).await.unwrap();
    }

    async fn finish_execution(&mut self) {
        self.send(
            "session.execution.succeeded",
            json!({"sessionID":"session"}),
        )
        .await;
        while !matches!(
            self.events.recv().await.unwrap(),
            Event::ObservedRunning { running: false, .. }
        ) {}
    }

    async fn start_voice(&self, command: Command) -> TcpStream {
        self.commands.send(command).await.unwrap();
        let (voice, line, _) = self.request().await;
        assert!(line.contains("/instructions/entries/codenomad.voice-mode "));
        voice
    }

    async fn start_placement(&self, command: Command) -> TcpStream {
        let mut voice = self.start_voice(command).await;
        write_http_response(&mut voice, 200, "{}").await;
        let (placement, line, _) = self.request().await;
        assert!(line.starts_with("PUT "));
        assert!(line.contains("/instructions/entries/codenomad.session-placement "));
        placement
    }

    async fn receipt(&self) -> PromptOutcome {
        loop {
            match self.events.recv().await.unwrap() {
                Event::PromptAcknowledged { attempted, outcome } => {
                    assert_eq!(attempted, "msg_attempt");
                    return outcome;
                }
                Event::AuthenticationRequired(_) => panic!("missing receipt before auth refusal"),
                _ => {}
            }
        }
    }

    async fn expect_rejection(&self) {
        or(
            async {
                let (_, line, _) = self.request().await;
                panic!("unexpected dispatch after revocation: {line}");
            },
            async { assert!(matches!(self.receipt().await, PromptOutcome::Rejected)) },
        )
        .await;
    }
}

fn revoke_during_instructions(command: Command) {
    with_session(async move |s| {
        let mut placement = s.start_placement(command).await;
        s.revoked.store(true, SeqCst);
        write_http_response(&mut placement, 200, "{}").await;
        s.expect_rejection().await;
    });
}

#[test]
fn revocation_during_instructions_blocks_prompt() {
    revoke_during_instructions(Command::Prompt(crate::prompt::Prompt {
        id: Some("msg_attempt".into()),
        text: "hello".into(),
        instructions: Some(Default::default()),
        ..Default::default()
    }));
}

#[test]
fn revocation_during_instructions_blocks_slash() {
    revoke_during_instructions(Command::Slash {
        attempt: "msg_attempt".into(),
        name: "review".into(),
        text: String::new(),
        instructions: Some(Default::default()),
    });
}

#[test]
fn revocation_during_instructions_blocks_shell() {
    revoke_during_instructions(shell_command());
}

fn shell_command() -> Command {
    Command::Shell {
        attempt: "msg_attempt".into(),
        command: "echo example".into(),
        instructions: Some(Default::default()),
    }
}

#[test]
fn revocation_during_voice_mode_blocks_placement_put() {
    with_session(async |s| {
        let mut voice = s.start_voice(shell_command()).await;
        s.revoked.store(true, SeqCst);
        write_http_response(&mut voice, 200, "{}").await;
        s.expect_rejection().await;
    });
}

#[test]
fn reconnect_auth_refusal_but_not_sse_loss_blocks_preparing_shell() {
    for refuse in [false, true] {
        with_session(async move |mut s| {
            let mut placement = s.start_placement(shell_command()).await;
            s.sse.shutdown().await.unwrap();
            while !matches!(s.events.recv().await.unwrap(), Event::ConnectionLost) {}
            let (mut reconnect, line, _) = s.request().await;
            assert!(line.starts_with("GET /api/events?"));
            if refuse {
                write_http_response(&mut reconnect, 401, "{}").await;
                // Admission closes before the transport drains the detached Shell.
                s.commands.closed().await;
            }
            write_http_response(&mut placement, 200, "{}").await;
            if refuse {
                s.expect_rejection().await;
                assert!(matches!(
                    s.events.recv().await.unwrap(),
                    Event::AuthenticationRequired(_)
                ));
            } else {
                let (mut post, line, body) = or(s.request(), async {
                    panic!("SSE loss alone settled the Shell: {:?}", s.receipt().await)
                })
                .await;
                assert!(
                    line.starts_with(
                        "POST /workspaces/workspace/instance/api/session/session/shell "
                    )
                );
                assert_eq!(body["id"], "msg_attempt");
                write_http_response(&mut post, 204, "").await;
                assert!(
                    matches!(s.receipt().await, PromptOutcome::Confirmed(id) if id == "msg_attempt")
                );
            }
        });
    }
}

#[test]
fn admission_review_workspace_stop_rejects_only_an_unsent_shell() {
    use crate::transport::WorkspaceEvent;

    for dispatched in [true, false] {
        with_session(async move |mut s| {
            let mut placement = s.start_placement(shell_command()).await;
            let mut post = if dispatched {
                write_http_response(&mut placement, 200, "{}").await;
                let (socket, line, body) = s.request().await;
                assert!(line.starts_with("POST ") && line.contains("/session/session/shell "));
                assert_eq!(body["id"], "msg_attempt");
                Some(socket)
            } else {
                // Keep the placement PUT unanswered through the terminal event.
                None
            };
            s.sse
                .write_all(
                    b"data: {\"type\":\"workspace.stopped\",\"workspaceId\":\"workspace\"}\n\n",
                )
                .await
                .unwrap();
            let mut stopped = false;
            let mut received = false;
            loop {
                match s.events.recv().await.unwrap() {
                    Event::Workspace(WorkspaceEvent::Stopped { .. }) => {
                        stopped = true;
                        if let Some(mut socket) = post.take() {
                            write_http_response(&mut socket, 204, "").await;
                        }
                    }
                    Event::PromptAcknowledged { attempted, outcome } => {
                        assert_eq!(attempted, "msg_attempt");
                        assert!(!received, "duplicate Shell receipt");
                        assert_eq!(
                            matches!(outcome, PromptOutcome::Rejected),
                            !dispatched,
                            "only the unsent Shell should be rejected"
                        );
                        received = true;
                    }
                    Event::Failed(_) => break,
                    _ => {}
                }
            }
            assert!(stopped);
            assert!(
                dispatched || received,
                "missing Rejected before Failed for unsent Shell"
            );
        });
    }
}

#[test]
fn evicted_text_does_not_block_settlement_of_a_late_tail() {
    with_session(async |mut s| {
        s.demand.publish(Some(demand::Target::Latest));
        let empty = json!({"status":"window","latest":true,"messages":[]});
        s.window("latest", empty, Some(true)).await;
        assert!(matches!(s.next_content().await, Event::ReaderSync { .. }));
        let fragment = "a".repeat(crate::content::LIVE_TEXT_BUDGET + 1);
        for id in ["old", "pivot", "late"] {
            let mut data = json!({"sessionID":"session","assistantMessageID":id});
            s.send("session.step.started", data.clone()).await;
            assert!(matches!(s.next_content().await, Event::Message(row) if row.id == id));
            if id != "pivot" {
                data["ordinal"] = json!(0);
                s.send("session.text.started", data.clone()).await;
                data["delta"] = json!(fragment);
                s.send("session.text.delta", data).await;
                for _ in 0..2 {
                    assert!(matches!(s.next_content().await, Event::Text(row, _) if row == id));
                }
            }
        }
        s.finish_execution().await;
        let completed = |id: &str, text: &str| {
            json!({"id":id,"type":"assistant","time":{"completed":2},
                "content":[{"type":"text","text":text}]})
        };
        // The server already has old. Only the client's resident budget drops it before pivot.
        let old = completed("old", &"a".repeat(history::MAX_BYTES / 2));
        let pivot = completed("pivot", "middle");
        let first = json!({"status":"window","latest":true,"messages":[old,pivot]});
        s.window("latest", first, Some(false)).await;
        let tail = json!({"status":"window","latest":true,
            "older":{"kind":"before","messageID":"pivot"},
            "messages":[pivot,completed("late", &fragment)]});
        or(
            async {
                loop {
                    s.window("around", tail.clone(), Some(false)).await;
                }
            },
            async {
                let Event::ReaderSync { page, .. } = s.next_content().await else {
                    panic!("expected settled history");
                };
                assert!(!page.running && page.older.is_some());
                assert_eq!(
                    page.rows.len(),
                    2,
                    "the newer fragment still needs persistence"
                );
                assert_eq!(page.rows[0].id, "pivot");
                assert_eq!(page.rows[1].id, "late");
                assert_eq!(page.rows[1].body.len(), fragment.len());
            },
        )
        .await;
    });
}

#[test]
fn paging_back_to_live_settles_an_execution_finished_in_history() {
    with_session(async |mut s| {
        s.demand.publish(Some(demand::Target::Oldest));
        let pivot = json!({"id":"pivot","type":"user","text":"go"});
        let oldest = json!({"status":"window","latest":false,"messages":[pivot],
            "newer":{"kind":"after","messageID":"pivot"}});
        s.window("oldest", oldest, Some(true)).await;
        assert!(matches!(
            s.next_content().await,
            Event::ReaderNavigation { preview: false, .. }
        ));
        s.finish_execution().await;
        let (_ticket, cancelled) = bounded(1);
        s.commands
            .send(Command::Page(HistoryEdge::After, cancelled))
            .await
            .unwrap();
        let window = |status| {
            json!({"status":"window","latest":true,"messages":[pivot,
                {"id":"reply","type":"assistant","time":{"completed":2},"content":[
                    {"type":"tool","id":"call","name":"read","state":{"status":status}}]}]})
        };
        s.window("after", window("running"), None).await;
        let Event::PageOffered { admit, .. } = s.next_content().await else {
            panic!("expected live page offer");
        };
        assert!(admit.accept());
        let settle = s.window("around", window("completed"), Some(false));
        tokio::time::timeout(Duration::from_secs(2), settle)
            .await
            .expect("missing settlement read after returning to live history");
        let Event::ReaderSync { page, .. } = s.next_content().await else {
            panic!("expected settled history");
        };
        assert!(matches!(
            &page.rows[1].parts[0], crate::content::Part::Tool(t) if t.status == "completed"
        ));
    });
}

#[test]
fn permissions_during_a_reconnection_read_do_not_schedule_another_read() {
    with_session(async |mut s| {
        let _gen = s.demand.publish(Some(demand::Target::Latest));
        let body = serde_json::from_str::<Value>(&window_body(
            json!([{"id": "u1", "type": "user", "text": "hello"}]),
            false,
        ))
        .unwrap();
        s.window("latest", body.clone(), Some(false)).await;
        assert!(matches!(s.next_content().await, Event::ReaderSync { .. }));

        s.sse
            .write_all(&status_frame("disconnected"))
            .await
            .unwrap();
        while !matches!(s.events.recv().await.unwrap(), Event::ConnectionLost) {}
        s.sse.write_all(&status_frame("connected")).await.unwrap();
        s.send("server.connected", json!({})).await;

        let (mut socket, _) = loop {
            let (mut socket, line, _) = s.request().await;
            if line.contains("/session-history/window") {
                break (socket, line);
            }
            write_http_response(&mut socket, 200, r#"{"data":[]}"#).await;
        };
        // Give the SSE relay time to process session.permissions and enqueue its workspace event
        // while the read stays in flight; TransportLoop does not drain rx during sync().
        s.send("session.permissions", json!({"sessionID": "session"}))
            .await;
        s.send("command.updated", json!({})).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        write_http_response(&mut socket, 200, &body.to_string()).await;
        let (mut status, line, _) = s.request().await;
        assert!(line.starts_with("GET /workspaces/workspace/instance/api/session/session "));
        write_http_response(
            &mut status,
            200,
            r#"{"id":"session","time":{"busy":1,"idle":2}}"#,
        )
        .await;
        assert!(matches!(s.next_content().await, Event::ReaderSync { .. }));
        let mut mode_changed = false;
        loop {
            match s.events.recv().await.unwrap() {
                Event::Workspace(crate::transport::WorkspaceEvent::PermissionModeChanged {
                    root: Some(root),
                }) if root == "session" => mode_changed = true,
                Event::Workspace(crate::transport::WorkspaceEvent::CommandsChanged) => break,
                _ => {}
            }
        }
        assert!(mode_changed);

        // A Streaming admission would schedule a second read after 1.5 s.
        let extra = tokio::time::timeout(Duration::from_millis(1900), async {
            loop {
                let (mut socket, line, _) = s.request().await;
                if line.contains("/session-history/window") {
                    break;
                }
                write_http_response(&mut socket, 200, "{}").await;
            }
        })
        .await;
        assert!(
            extra.is_err(),
            "session.permissions triggered a second read"
        );
    });
}
