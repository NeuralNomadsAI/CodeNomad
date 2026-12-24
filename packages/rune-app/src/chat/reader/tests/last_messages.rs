//! The last messages shown while the history window cannot be.
use super::super::*;
use crate::{Phase, State, chat::reading::Bookmark, init, poll_chat, transport::Event};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A conversation whose window just gave up, on a server which holds its last two messages.
fn given_up(bookmark: Bookmark) -> (State, ReadingLane, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    let listener = crate::platform::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    crate::platform::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let n = socket.read(&mut request).await.unwrap_or(0);
            let body = if String::from_utf8_lossy(&request[..n]).contains("/message?") {
                counted.fetch_add(1, SeqCst);
                r#"{"data":[{"id":"a1","type":"assistant","time":{"created":2,"completed":3},"content":[{"type":"text","text":"answer"}]},{"id":"u1","type":"user","text":"question","time":{"created":1}}],"cursor":{}}"#
            } else {
                r#"{"data":{"id":"ses"}}"#
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    let mut backend = crate::backend::Backend::unauthenticated(&base).unwrap();
    backend.workspace = "ws".into();
    backend.session = "ses".into();
    let mut state = init();
    state.show_chat();
    state.phase = Phase::Loading;
    state.transcript_display.messages.bind(backend);
    let (mut reader, lane) = Reader::open();
    reader.bookmark = bookmark;
    state.reader = Some(reader);
    fail(&mut state, &lane);
    (state, lane, reads)
}

fn fail(state: &mut State, lane: &ReadingLane) {
    let generation = lane.demand.current().generation;
    lane.events
        .try_send((generation, 0, Event::Failed))
        .unwrap();
    poll_chat(state, 8);
}

fn shown(state: &State) -> Vec<&str> {
    state.messages.iter().map(|row| row.id.as_str()).collect()
}

#[test]
fn the_last_messages_are_read_once_and_make_way_for_the_window() {
    let (mut state, lane, reads) = given_up(Bookmark::Latest);
    let deadline = Instant::now() + Duration::from_secs(5);
    while state.messages.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        poll_chat(&mut state, 8);
    }
    assert_eq!(shown(&state), ["u1", "a1"]);
    let reader = state.reader.as_ref().unwrap();
    assert!(reader.provisional() && !reader.is_installed());
    assert!(matches!(reader.bookmark, Bookmark::Latest));

    fail(&mut state, &lane);
    assert_eq!(shown(&state), ["u1", "a1"]);
    assert_eq!(reads.load(SeqCst), 1);

    let message = serde_json::json!({"id": "u9", "type": "user", "text": "window"});
    let page = crate::history::Page {
        rows: vec![Arc::new(crate::history::decode_message(&message).unwrap())],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    let generation = lane.demand.current().generation;
    lane.events
        .try_send((generation, 0, Event::ReaderSync { page, version: 1 }))
        .unwrap();
    poll_chat(&mut state, 8);
    assert_eq!(shown(&state), ["u9"]);
    assert!(!state.reader.as_ref().unwrap().provisional());
}

#[test]
fn a_reader_at_an_older_message_gets_no_preview() {
    let (state, _lane, reads) = given_up(Bookmark::Message {
        id: "old".into(),
        offset: 0.0,
    });
    assert!(state.reader.as_ref().unwrap().fast_tail.is_none());
    assert!(state.messages.is_empty());
    assert_eq!(reads.load(SeqCst), 0);
}
