//! What the reader asks for, and keeps, when the history window cannot be read.
use super::*;

const BLOCKED: &str =
    r#"{"status":"blocked","reason":"unavailable","cause":"unsupported_opencode"}"#;

struct Read {
    backend: Backend,
    events: crate::Receiver<(u64, u64, Event)>,
    sse: TcpStream,
    /// The bodies of the window requests, and how many other requests asked for messages.
    windows: Arc<Mutex<Vec<Value>>>,
    tails: Arc<AtomicUsize>,
}

/// Opens a conversation at `target`, `older_page` while its screen keeps one, whose window answers
/// `answer(attempt)`.
async fn open(
    (target, older_page): (demand::Target, bool),
    answer: fn(usize) -> (u16, String),
    test: impl AsyncFnOnce(&mut Read),
) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let windows = Arc::new(Mutex::new(Vec::new()));
    let tails = Arc::new(AtomicUsize::new(0));
    let (asked, read) = (windows.clone(), tails.clone());
    let (sse_tx, sse_rx) = bounded(2);
    let server = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (asked, read, sse_tx) = (asked.clone(), read.clone(), sse_tx.clone());
            tokio::spawn(async move {
                let (req, body) = read_http_request(&mut socket).await;
                if req.contains("/api/events") {
                    let head = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";
                    let _ = socket.write_all(head).await;
                    let _ = sse_tx.send(socket).await;
                } else if req.contains("/session-history/window") {
                    let attempt = {
                        let mut asked = asked.lock().unwrap();
                        asked.push(body);
                        asked.len()
                    };
                    let (status, window) = answer(attempt);
                    write_http_response(&mut socket, status, &window).await;
                } else if req.contains("/message?") {
                    read.fetch_add(1, SeqCst);
                    write_http_response(&mut socket, 200, r#"{"data":[],"cursor":{}}"#).await;
                } else if req.contains("/api/session/active") {
                    write_http_response(&mut socket, 200, r#"{"data":[]}"#).await;
                } else {
                    write_http_response(&mut socket, 200, "{}").await;
                }
            });
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
    backend.workspace = "workspace".into();
    backend.session = "session".into();
    let (out, _out) = bounded(256);
    let (cmd_tx, cmd_rx) = bounded(8);
    let (demand_tx, demand_rx) = demand::open();
    let _generation = demand_tx.publish_over(Some(target), older_page);
    let (reader_tx, reader_rx) = bounded(32);
    let reading = ReadingLane {
        demand: demand_rx,
        events: reader_tx,
        connection: Default::default(),
        on_session_deleted: None,
        revoked: Default::default(),
    };
    let wake: crate::Wake = Arc::new(|| {});
    let task = tokio::spawn(run_with_reading(
        backend.clone(),
        out,
        cmd_rx,
        wake,
        Some(reading),
    ));
    let mut opened = Read {
        backend,
        events: reader_rx,
        sse: sse_rx.recv().await.unwrap(),
        windows,
        tails,
    };
    test(&mut opened).await;
    cmd_tx.send(Command::Close).await.unwrap();
    drop(opened);
    task.await.unwrap().unwrap();
    server.abort();
    let _ = server.await;
}

#[test]
fn a_short_failure_keeps_the_reading_position() {
    let answer = |attempt: usize| match attempt {
        1 => (503, r#"{"error":"busy"}"#.to_owned()),
        _ => (
            200,
            window_body(
                json!([{"id": "u1", "type": "user", "text": "question"}]),
                false,
            ),
        ),
    };
    run(open(
        (demand::Target::Around("u1".into()), false),
        answer,
        async |read| {
            loop {
                let (_, _, event) = read.events.recv().await.unwrap();
                match event {
                    Event::Failed(_) => panic!("a short failure must not reach the screen"),
                    Event::ReaderSync { .. }
                    | Event::GuardedReaderSync { .. }
                    | Event::ReaderNavigation { .. } => break,
                    _ => {}
                }
            }
            let windows = read.windows.lock().unwrap();
            assert_eq!(windows[0], windows[1], "the retry asks for the same place");
            assert!(windows[1].to_string().contains("u1"));
            assert_eq!(read.tails.load(SeqCst), 0);
        },
    ));
}

#[test]
fn a_history_that_cannot_be_read_is_asked_for_once() {
    run(open(
        (demand::Target::Latest, false),
        |_| (200, BLOCKED.to_owned()),
        async |read| {
            while !matches!(read.events.recv().await.unwrap().2, Event::Failed(_)) {}
            assert!(read.backend.history_unreadable().is_some());
            let delta = json!({"sessionID": "session", "assistantMessageID": "a1", "delta": "x"});
            read.sse
                .write_all(&sse_frame("session.text.delta", delta))
                .await
                .unwrap();
            // Real time: the reader's deadlines do not follow a paused runtime.
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert_eq!(read.windows.lock().unwrap().len(), 1);
            assert_eq!(read.tails.load(SeqCst), 0);
            // Another OpenCode or CodeNomad may answer after a lost connection.
            read.sse
                .write_all(&status_frame("disconnected"))
                .await
                .unwrap();
            while read.backend.history_unreadable().is_some() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        },
    ));
}

#[test]
fn an_older_page_stays_owed_its_read_while_history_cannot_be_read() {
    let answer = |attempt: usize| match attempt {
        1 => (200, BLOCKED.to_owned()),
        _ => (
            200,
            window_body(
                json!([{"id": "u1", "type": "user", "text": "question"}]),
                false,
            ),
        ),
    };
    run(open(
        (demand::Target::Around("u1".into()), true),
        answer,
        async |read| {
            while !matches!(read.events.recv().await.unwrap().2, Event::Failed(_)) {}
            for status in ["disconnected", "connected"] {
                read.sse.write_all(&status_frame(status)).await.unwrap();
            }
            let read_again = async {
                while !matches!(
                    read.events.recv().await.unwrap().2,
                    Event::ReaderSync { .. }
                        | Event::GuardedReaderSync { .. }
                        | Event::ReaderNavigation { .. }
                ) {}
            };
            tokio::time::timeout(Duration::from_secs(10), read_again)
                .await
                .expect("not read again");
        },
    ));
}

#[test]
fn an_unreadable_history_still_delivers_what_is_live() {
    // From the end, then from an older page, which goes with the history.
    for older_page in [false, true] {
        run(open(
            (demand::Target::JumpLatest, older_page),
            |_| (200, BLOCKED.to_owned()),
            async |read| {
                while !matches!(read.events.recv().await.unwrap().2, Event::Failed(_)) {}
                // A reply already under way has no row here, so its text is lost; the next is not.
                for (kind, id) in [
                    ("session.text.delta", "a1"),
                    ("session.step.started", "a2"),
                    ("session.text.started", "a2"),
                ] {
                    let data = json!({"sessionID": "session", "assistantMessageID": id, "ordinal": 0, "delta": "x"});
                    read.sse.write_all(&sse_frame(kind, data)).await.unwrap();
                }
                let mut live = Vec::new();
                let delivered = async {
                    while live.len() < 2 {
                        match read.events.recv().await.unwrap().2 {
                            Event::Message(row) => live.push(row.id),
                            Event::Text(id, _) => live.push(id),
                            _ => {}
                        }
                    }
                };
                tokio::time::timeout(Duration::from_secs(10), delivered)
                    .await
                    .expect("no live row");
                assert_eq!(live, ["a2", "a2"]);
            },
        ));
    }
}
