//! The last messages shown while the history window cannot be.
use super::super::*;
use crate::{Phase, State, chat::reading::Bookmark, init, poll_chat, transport::Event};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SESSION: &str = r#"{"data":{"id":"ses"}}"#;
const TAIL: &str = r#"{"data":[{"id":"a1","type":"assistant","time":{"created":2,"completed":3},"content":[{"type":"text","text":"answer"}]},{"id":"u1","type":"user","text":"question","time":{"created":1}}],"cursor":{}}"#;
/// The same, the reply still being written.
const OPEN_TAIL: &str = r#"{"data":[{"id":"a1","type":"assistant","time":{"created":2},"content":[{"type":"text","text":"ans"}]},{"id":"u1","type":"user","text":"question","time":{"created":1}}],"cursor":{}}"#;
const EMPTY_TAIL: &str = r#"{"data":[],"cursor":{}}"#;
const UNREADABLE: &str =
    r#"{"status":"blocked","reason":"unavailable","cause":"unsupported_opencode"}"#;
/// A message too large to serve: refused for good, the history still readable.
const OVERSIZED: &str = r#"{"status":"blocked","reason":"unsupported_storage"}"#;

/// A conversation whose window just gave up, on a server which holds its last two messages.
fn given_up(bookmark: Bookmark) -> (State, ReadingLane, Arc<AtomicUsize>) {
    given_up_on(bookmark, SESSION, &[TAIL])
}

/// `tails` answer the successive reads of the last messages; the last one repeats.
fn given_up_on(
    bookmark: Bookmark,
    session: &'static str,
    tails: &'static [&'static str],
) -> (State, ReadingLane, Arc<AtomicUsize>) {
    let (mut state, lane, reads) = waiting_on(bookmark, session, tails, UNREADABLE);
    fail(&mut state, &lane);
    (state, lane, reads)
}

/// The same, still waiting for its window.
fn waiting_on(
    bookmark: Bookmark,
    session: &'static str,
    tails: &'static [&'static str],
    window: &'static str,
) -> (State, ReadingLane, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    let listener = crate::platform::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    crate::platform::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let mut n = socket.read(&mut request).await.unwrap_or(0);
            // A posted body left unread would reset the connection under the reply.
            let head = String::from_utf8_lossy(&request[..n]);
            if head.starts_with("POST") && !head.contains("sessionID") {
                n += socket.read(&mut request[n..]).await.unwrap_or(0);
            }
            let request = String::from_utf8_lossy(&request[..n]);
            let body = if request.contains("/message?") {
                // Slow enough for rows to arrive first.
                tokio::time::sleep(Duration::from_millis(200)).await;
                tails[counted.fetch_add(1, SeqCst).min(tails.len() - 1)]
            } else if request.contains("/session-history/window") {
                window
            } else {
                session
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
    (state, lane, reads)
}

fn fail(state: &mut State, lane: &ReadingLane) {
    let generation = lane.demand.current().generation;
    lane.events
        .try_send((generation, 0, Event::Failed(false)))
        .unwrap();
    poll_chat(state, 8);
}

fn shown(state: &State) -> Vec<&str> {
    state.messages.iter().map(|row| row.id.as_str()).collect()
}

fn poll_until(state: &mut State, done: impl Fn(&State) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(state) {
        assert!(Instant::now() < deadline, "timed out: {:?}", shown(state));
        std::thread::sleep(Duration::from_millis(10));
        poll_chat(state, 8);
    }
}

/// The read of the last messages has been answered and taken.
fn answered(state: &State) -> bool {
    state.reader.as_ref().unwrap().fast_tail.is_none()
}

fn send(state: &mut State, lane: &ReadingLane, event: Event) {
    let generation = lane.demand.current().generation;
    lane.events.try_send((generation, 0, event)).unwrap();
    poll_chat(state, 8);
}

fn text(row: &crate::history::Row) -> String {
    row.parts
        .iter()
        .filter_map(|part| match part {
            crate::content::Part::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn what_is_undone_among_the_last_messages_is_not_shown() {
    const UNDONE: &str = r#"{"data":{"id":"ses","revert":{"messageID":"a1"}}}"#;
    let (mut state, _lane, _) = given_up_on(Bookmark::Latest, UNDONE, &[TAIL]);
    poll_until(&mut state, answered);
    assert_eq!(shown(&state), ["u1"]);
}

#[test]
fn an_undo_older_than_the_last_messages_shows_none_of_them() {
    const UNDONE: &str = r#"{"data":{"id":"ses","revert":{"messageID":"u0"}}}"#;
    let (mut state, _lane, _) = given_up_on(Bookmark::Latest, UNDONE, &[TAIL]);
    poll_until(&mut state, answered);
    assert!(state.messages.is_empty());
}

#[test]
fn an_empty_read_is_made_once_more_then_again_when_the_history_is_reset() {
    let (mut state, lane, reads) =
        given_up_on(Bookmark::Latest, SESSION, &[EMPTY_TAIL, EMPTY_TAIL, TAIL]);
    // The server counts a read late: wait for its answer too.
    poll_until(&mut state, |state| {
        reads.load(SeqCst) == 2 && answered(state)
    });
    fail(&mut state, &lane);
    assert!(answered(&state), "no third read");

    send(&mut state, &lane, Event::HistoryInvalidated);
    fail(&mut state, &lane);
    poll_until(&mut state, |state| !state.messages.is_empty());
    assert_eq!(shown(&state), ["u1", "a1"]);
    assert_eq!(reads.load(SeqCst), 3);
}

#[test]
fn a_reply_under_way_among_the_last_messages_is_completed_when_it_ends() {
    let (mut state, lane, reads) = given_up_on(Bookmark::Latest, SESSION, &[OPEN_TAIL, TAIL]);
    poll_until(&mut state, |state| !state.messages.is_empty());
    assert_eq!(text(&state.messages[1]), "ans");

    // A late start of the same reply empties its row, and newer rows arrive live.
    for message in [
        serde_json::json!({"id": "a1", "type": "assistant", "content": []}),
        serde_json::json!({"id": "u9", "type": "user", "text": "next"}),
    ] {
        let message = crate::history::decode_message(&message).unwrap();
        send(&mut state, &lane, Event::Message(message));
    }
    assert_eq!(text(&state.messages[1]), "");
    assert_eq!(reads.load(SeqCst), 1);

    fail(&mut state, &lane);
    poll_until(&mut state, |state| text(&state.messages[1]) == "answer");
    assert_eq!(shown(&state), ["u1", "a1", "u9"]);
    fail(&mut state, &lane);
    assert_eq!(reads.load(SeqCst), 2);
}

#[test]
fn a_deleted_workspace_takes_the_last_messages_with_it() {
    let (mut state, lane, _) = given_up(Bookmark::Latest);
    poll_until(&mut state, |state| !state.messages.is_empty());
    send(
        &mut state,
        &lane,
        Event::Workspace(codenomad_client::transport::WorkspaceEvent::Stopped {
            workspace_id: "ws".into(),
            deleted: true,
            temporary_retained: false,
        }),
    );
    assert!(state.messages.is_empty());
}

/// Ready to send what is typed, once the reader allows it.
fn typing(state: &mut State) -> codenomad_client::Receiver<crate::transport::Command> {
    state.phase = Phase::Ready;
    state.draft = rune::TextEdit::new("next");
    let (commands, sent) = codenomad_client::bounded(4);
    state.commands = Some(commands);
    sent
}

#[test]
fn only_a_lasting_cause_lets_the_user_write() {
    let (mut state, lane, _) = given_up(Bookmark::Latest);
    let _sent = typing(&mut state);
    assert!(!crate::composer::can_send(&state));
    send(&mut state, &lane, Event::Failed(true));
    assert!(crate::composer::can_send(&state));
    // Revert, fork, edit and cleanup still need the real history.
    assert!(!crate::chat::message_actions::has_authoritative_history(
        &state
    ));
    // A passing failure after it waits for a window again.
    send(&mut state, &lane, Event::Failed(false));
    assert!(!crate::composer::can_send(&state));
}

#[test]
fn an_unreadable_history_refuses_undo_and_redo() {
    use crate::composer::slash_builtin::{BuiltinKind, can_run};
    let (mut state, lane, _) = given_up(Bookmark::Latest);
    let _sent = typing(&mut state);
    let backend = state.transcript_display.messages.backend().unwrap().clone();
    let target = serde_json::json!({"type": "latest"});
    assert!(crate::platform::block_on(backend.page(target)).is_err());
    send(&mut state, &lane, Event::Failed(true));
    state.composer.picker.bind(backend);
    assert!(can_run(&state, BuiltinKind::Compact));
    assert!(!can_run(&state, BuiltinKind::Undo));
    assert!(!can_run(&state, BuiltinKind::Redo));
}

/// The preview stays for good, and the cleanup which shortens the conversation is needed there.
#[test]
fn a_window_refused_for_an_oversized_message_still_offers_cleanup_and_redo() {
    let (mut state, lane, _) = waiting_on(Bookmark::Latest, SESSION, &[TAIL], OVERSIZED);
    let backend = state.transcript_display.messages.backend().unwrap().clone();
    // The palette needs a conversation of an open project.
    crate::gallery::shell::fixture(&mut state);
    state.messages.clear();
    state.phase = Phase::Loading;
    state.composer.picker.bind(backend.clone());
    fail(&mut state, &lane);
    poll_until(&mut state, |state| !state.messages.is_empty());
    let target = serde_json::json!({"type": "latest"});
    assert!(crate::platform::block_on(backend.page(target)).is_err());
    state
        .transcript_display
        .messages
        .fixture_set_boundary(Some("u9"));
    assert!(state.reader.as_ref().unwrap().provisional());
    // Undo picks among rows of the window; redo and cleanup are proven by the server.
    assert_eq!(
        crate::shell::command_palette::history_writes(&state),
        [false, true, true]
    );
}

#[test]
fn a_prompt_sent_while_the_last_messages_are_read_comes_after_them() {
    let (mut state, lane, _) = given_up(Bookmark::Latest);
    let _sent = typing(&mut state);
    send(&mut state, &lane, Event::Failed(true));
    let size = (900.0, 600.0);
    let env = rune::Env::new(false, 1.0);
    let mut runtime = rune::Runtime::new(state, crate::view, size, env);
    runtime.update(|state, tx| crate::composer::send(state, tx, false));
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut rows = Vec::new();
    while rows.len() < 3 {
        assert!(Instant::now() < deadline, "timed out: {rows:?}");
        std::thread::sleep(Duration::from_millis(10));
        runtime.update(|state, _| {
            poll_chat(state, 8);
            rows = shown(state).into_iter().map(str::to_owned).collect();
        });
    }
    assert_eq!(rows[..2], ["u1", "a1"]);
}
#[test]
fn the_last_messages_are_read_once_and_make_way_for_the_window() {
    let (mut state, lane, reads) = given_up(Bookmark::Latest);
    poll_until(&mut state, |state| !state.messages.is_empty());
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

#[test]
fn rows_arriving_while_the_last_messages_are_read_come_after_them() {
    let (mut state, lane, _) = given_up(Bookmark::Latest);
    for message in [
        serde_json::json!({"id": "u1", "type": "user", "text": "question"}),
        serde_json::json!({"id": "u9", "type": "user", "text": "next"}),
    ] {
        let message = crate::history::decode_message(&message).unwrap();
        send(&mut state, &lane, Event::Message(message));
    }
    assert_eq!(shown(&state), ["u1", "u9"]);
    poll_until(&mut state, answered);
    assert_eq!(shown(&state), ["u1", "a1", "u9"]);
}

#[test]
fn a_reading_never_shortens_a_reply() {
    let (mut state, lane, reads) = given_up_on(Bookmark::Latest, SESSION, &[OPEN_TAIL]);
    poll_until(&mut state, |state| !state.messages.is_empty());
    let longer = serde_json::json!({"id": "a1", "type": "assistant", "content": [{"type": "text", "text": "answer so far"}]});
    let longer = crate::history::decode_message(&longer).unwrap();
    send(&mut state, &lane, Event::Message(longer));
    fail(&mut state, &lane);
    poll_until(&mut state, answered);
    assert_eq!(reads.load(SeqCst), 2);
    assert_eq!(text(&state.messages[1]), "answer so far");
}

#[test]
fn a_conversation_never_seen_gets_its_last_messages_once_opencode_answers() {
    let (mut state, lane, _) = waiting_on(Bookmark::Latest, SESSION, &[TAIL], UNREADABLE);
    state.phase = Phase::Reconnecting;
    state.stream_offline = true;
    assert!(crate::chat::view::awaiting_first_window(&state));
    send(&mut state, &lane, Event::UpstreamReady);
    poll_until(&mut state, |state| !state.messages.is_empty());
    assert_eq!(shown(&state), ["u1", "a1"]);
}

#[test]
fn a_lost_read_of_the_last_messages_is_made_once_more() {
    let (mut state, lane, _) = given_up(Bookmark::Latest);
    lane.connection.fetch_add(1, SeqCst);
    poll_until(&mut state, |state| !state.messages.is_empty());
    assert_eq!(shown(&state), ["u1", "a1"]);

    let (mut state, lane, _) = given_up(Bookmark::Latest);
    for _ in 0..3 {
        lane.connection.fetch_add(1, SeqCst);
        // One frame drops the outdated read, the next may ask again.
        poll_chat(&mut state, 8);
        poll_chat(&mut state, 8);
    }
    assert!(answered(&state));
    assert!(state.messages.is_empty());
}

#[test]
fn a_signed_out_server_leaves_no_loading_state() {
    let (mut state, _lane, _) = waiting_on(Bookmark::Latest, SESSION, &[TAIL], UNREADABLE);
    state.phase = Phase::Reconnecting;
    assert!(crate::chat::view::awaiting_first_window(&state));
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.authentication_required = true;
    state.screen = crate::Screen::Launcher(Box::new(launcher));
    assert!(!crate::chat::view::awaiting_first_window(&state));
}

/// Undone elsewhere: the rows come cut before the boundary, which is confirmed afterwards.
#[test]
fn the_last_messages_cut_at_an_undo_stay_visible_once_it_is_confirmed() {
    const UNDONE: &str = r#"{"data":{"id":"ses","revert":{"messageID":"a1"}}}"#;
    let (state, _lane, _) = given_up_on(Bookmark::Latest, UNDONE, &[TAIL]);
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 700.0),
        rune::Env::new(false, 1.0),
    );
    let deadline = Instant::now() + Duration::from_secs(30);
    while rt.state.messages.is_empty()
        || rt.state.transcript_display.messages.boundary() != Some("a1")
    {
        assert!(Instant::now() < deadline, "no rows or no boundary");
        std::thread::sleep(Duration::from_millis(10));
        rt.update_if(|s, tx| poll_chat(s, 8) | crate::chat::message_actions::poll(s, tx));
    }
    let visible = rt
        .state
        .transcript_display
        .messages
        .visible(&rt.state.messages);
    assert_eq!(visible.len(), 1, "the screen is empty");
}

/// A cleanup clears an installed window, and the next one is refused.
#[test]
fn a_cleanup_whose_window_is_refused_leaves_the_last_messages() {
    let (mut state, lane, _) = waiting_on(Bookmark::Latest, SESSION, &[TAIL], UNREADABLE);
    state.reader.as_mut().unwrap().installed = true;
    let cleaned = serde_json::json!({"id": "cleaned", "type": "user", "text": "before"});
    state.messages = vec![crate::history::decode_message(&cleaned).unwrap().into()];
    send(&mut state, &lane, Event::HistoryInvalidated);
    assert!(state.messages.is_empty());
    fail(&mut state, &lane);
    let mut rt = rune::Runtime::new(
        state,
        crate::view,
        (1000.0, 700.0),
        rune::Env::new(false, 1.0),
    );
    let visible = |s: &State| {
        let rows = s.transcript_display.messages.visible(&s.messages);
        rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>()
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    while visible(&rt.state).is_empty() {
        assert!(Instant::now() < deadline, "the screen is empty");
        std::thread::sleep(Duration::from_millis(10));
        rt.update_if(|s, tx| poll_chat(s, 8) | crate::chat::message_actions::poll(s, tx));
    }
    assert_eq!(visible(&rt.state), ["u1", "a1"]);
}
