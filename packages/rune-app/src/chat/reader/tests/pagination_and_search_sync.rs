use super::super::*;
use crate::{Phase, init, poll_chat};
use std::sync::atomic::Ordering::SeqCst;

/// A conversation with messages on both sides, one page of it asked for on `edge`.
fn asking(edge: crate::transport::HistoryEdge) -> (crate::State, ReadingLane, Receiver<()>) {
    let mut state = init();
    state.show_chat();
    let (mut reader, lane) = Reader::open();
    reader.install(true);
    state.reader = Some(reader);
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    state.transcript_display.messages.seed_backend(backend);
    state.phase = Phase::Ready;
    state.history_detached = true;
    state.can_older = true;
    let (commands, queued) = bounded(4);
    state.commands = Some(commands);
    assert!(request_page(&mut state, edge));
    let crate::transport::Command::Page(_, cancelled) = queued.try_recv().unwrap() else {
        panic!("expected Command::Page");
    };
    (state, lane, cancelled)
}

fn read(state: &mut crate::State, lane: &ReadingLane, event: crate::transport::Event) {
    let generation = lane.demand.current().generation;
    lane.events.try_send((generation, 0, event)).unwrap();
    assert!(poll_chat(state, 8));
}

/// What a read finds once nothing is left on `edge`.
fn reached(edge: crate::transport::HistoryEdge) -> crate::transport::Event {
    let after = edge == crate::transport::HistoryEdge::After;
    let cursor = |kind| serde_json::json!({"kind": kind, "messageID": "m1"});
    crate::transport::Event::ReaderSync {
        page: crate::history::Page {
            rows: vec![],
            older: after.then(|| cursor("before")),
            newer: (!after).then(|| cursor("after")),
            running: false,
            user_file_references: false,
        },
        version: 2,
    }
}

fn offered(state: &crate::State) -> Option<crate::transport::HistoryEdge> {
    let retry = state.transcript_display.timeline.page_retry;
    assert_eq!(state.history_error, retry.is_some());
    retry
}

#[test]
fn a_reread_leaves_a_cut_page_on_offer() {
    use crate::transport::{Event, HistoryEdge};

    for edge in [HistoryEdge::After, HistoryEdge::Before] {
        let (mut state, lane, cancelled) = asking(edge);
        read(&mut state, &lane, Event::PageFailed(cancelled));
        // What changed under the reader is read again; the request is the person's and stays.
        let (out, incoming) = bounded(4);
        state.incoming = Some(incoming);
        out.try_send(Event::RevertChanged).unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(!state.paging);
        assert_eq!(offered(&state), Some(edge));
        // Until the read finds nothing left there.
        read(&mut state, &lane, reached(edge));
        assert_eq!(offered(&state), None);
    }
}

#[test]
fn a_new_filter_drops_a_cut_page() {
    use crate::transport::{Event, HistoryEdge};

    for edge in [HistoryEdge::After, HistoryEdge::Before] {
        let (mut state, lane, cancelled) = asking(edge);
        read(&mut state, &lane, Event::PageFailed(cancelled));
        refresh_for_filter_change(&mut state);
        assert_eq!(offered(&state), None);
    }
}

#[test]
fn a_page_which_fails_after_a_read_reached_its_end_is_not_offered() {
    use crate::transport::{Event, HistoryEdge};

    for edge in [HistoryEdge::After, HistoryEdge::Before] {
        let (mut state, lane, cancelled) = asking(edge);
        read(&mut state, &lane, reached(edge));
        assert!(!cancelled.is_closed(), "the page is still on its way");
        read(&mut state, &lane, Event::PageFailed(cancelled));
        assert_eq!(offered(&state), None);
    }
}

#[test]
fn linked_disconnect_during_historical_page_preserves_error_and_retry_direction() {
    use crate::transport::{Command, HistoryEdge};

    for edge in [HistoryEdge::After, HistoryEdge::Oldest] {
        // Order A: Input::Closed invalidates the lane connection before Rune drains PageFailed.
        let mut state = init();
        let (mut reader, lane) = Reader::open();
        reader.install(true);
        state.reader = Some(reader);
        state.phase = Phase::Ready;
        state.history_detached = true;
        state.can_older = true;
        let (cmd_tx, cmd_rx) = bounded(4);
        let (out, incoming) = bounded(4);
        state.commands = Some(cmd_tx);
        state.incoming = Some(incoming);

        assert!(request_page(&mut state, edge));
        let Command::Page(sent_edge, cancelled) = cmd_rx.try_recv().unwrap() else {
            panic!("expected Command::Page");
        };
        assert_eq!(sent_edge, edge);

        lane.events
            .try_send((0, 0, Event::PageFailed(cancelled.clone())))
            .unwrap();
        lane.connection.store(1, SeqCst);
        out.try_send(Event::ConnectionLost).unwrap();
        out.try_send(Event::Reconnecting).unwrap();

        assert!(poll_chat(&mut state, 8));
        assert!(!state.paging);
        assert!(
            cancelled.is_closed(),
            "disconnect must fence the superseded {edge:?} page ticket"
        );
        assert!(
            state.history_error,
            "disconnect during {edge:?} page must report history_error"
        );
        assert_eq!(
            state.transcript_display.timeline.page_retry,
            Some(edge),
            "disconnect during {edge:?} page must keep its retry direction"
        );
        assert!(
            !state.reader.as_ref().unwrap().resume_pending,
            "disconnect during explicit historical page must not clobber the window with resume"
        );
        assert!(!state.transcript_display.timeline.is_online());
        out.try_send(Event::AgentHint(true)).unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(
            state.transcript_display.timeline.is_online(),
            "reconnecting on a detached window must restore timeline online state"
        );
        assert!(older(&mut state));
        let Command::Page(retried_edge, _) = cmd_rx.try_recv().unwrap() else {
            panic!("expected retried Command::Page");
        };
        assert_eq!(retried_edge, edge);

        // Order B: PageFailed is drained before ConnectionLost/Reconnecting arrive.
        let mut state = init();
        let (mut reader, lane) = Reader::open();
        reader.install(true);
        state.reader = Some(reader);
        state.phase = Phase::Ready;
        state.history_detached = true;
        state.can_older = true;
        let (cmd_tx, cmd_rx) = bounded(4);
        let (out, incoming) = bounded(4);
        state.commands = Some(cmd_tx);
        state.incoming = Some(incoming);

        assert!(request_page(&mut state, edge));
        let Command::Page(sent_edge, cancelled) = cmd_rx.try_recv().unwrap() else {
            panic!("expected Command::Page");
        };
        assert_eq!(sent_edge, edge);

        lane.events
            .try_send((0, 0, Event::PageFailed(cancelled)))
            .unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(state.history_error && !state.paging);
        assert_eq!(state.transcript_display.timeline.page_retry, Some(edge));

        lane.connection.store(1, SeqCst);
        out.try_send(Event::ConnectionLost).unwrap();
        out.try_send(Event::Reconnecting).unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(state.history_error && !state.paging);
        assert_eq!(
            state.transcript_display.timeline.page_retry,
            Some(edge),
            "reconnecting after PageFailed must not wipe page_retry for {edge:?}"
        );
        assert!(
            !older(&mut state),
            "offline detached window must wait for stream reconnect before retrying {edge:?}"
        );
        out.try_send(Event::AgentHint(true)).unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(older(&mut state));
        let Command::Page(retried_edge, _) = cmd_rx.try_recv().unwrap() else {
            panic!("expected retried Command::Page");
        };
        assert_eq!(retried_edge, edge);
    }

    // On a non-detached window, disconnect during an explicit page still resumes and ReaderSync clears both error and retry.
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.can_older = true;
    let (cmd_tx, cmd_rx) = bounded(4);
    let (out, incoming) = bounded(4);
    state.commands = Some(cmd_tx);
    state.incoming = Some(incoming);
    assert!(request_page(&mut state, HistoryEdge::Oldest));
    let _ = cmd_rx.try_recv().unwrap();
    lane.connection.store(1, SeqCst);
    out.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::Oldest)
    );
    assert!(
        state.reader.as_ref().unwrap().resume_pending,
        "disconnect during a non-detached page must keep reconnect resume active"
    );
    lane.events
        .try_send((
            1,
            1,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![],
                    older: None,
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(!state.history_error);
    assert_eq!(state.transcript_display.timeline.page_retry, None);

    // When ReaderSync arrives with older still valid, the failed pagination retry direction is preserved.
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.can_older = true;
    let (cmd_tx, cmd_rx) = bounded(4);
    let (out, incoming) = bounded(4);
    state.commands = Some(cmd_tx);
    state.incoming = Some(incoming);
    assert!(request_page(&mut state, HistoryEdge::Oldest));
    let _ = cmd_rx.try_recv().unwrap();
    lane.connection.store(1, SeqCst);
    out.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::Oldest)
    );
    lane.events
        .try_send((
            1,
            1,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![],
                    older: Some(serde_json::json!({"kind":"before","messageID":"m1"})),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(!state.reader.as_ref().unwrap().resume_pending);
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::Oldest)
    );
    assert!(older(&mut state));
    let Command::Page(retried_edge, _) = cmd_rx.try_recv().unwrap() else {
        panic!("expected retried Command::Page");
    };
    assert_eq!(retried_edge, HistoryEdge::Oldest);

    // refresh_after_message_action cancels pending paging so a later disconnect cannot resurrect history_error.
    let mut state = init();
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.history_detached = true;
    state.can_older = true;
    let (cmd_tx, cmd_rx) = bounded(4);
    let (out, incoming) = bounded(4);
    state.commands = Some(cmd_tx);
    state.incoming = Some(incoming);
    assert!(request_page(&mut state, HistoryEdge::After));
    let _ = cmd_rx.try_recv().unwrap();
    refresh_after_message_action(&mut state);
    assert!(!state.paging && !state.history_error);
    assert_eq!(state.transcript_display.timeline.page_retry, None);
    out.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(!state.history_error);
    assert_eq!(state.transcript_display.timeline.page_retry, None);

    // suspend and HistoryInvalidated clear history_error together with page_retry.
    state.history_error = true;
    state.transcript_display.timeline.page_retry = Some(HistoryEdge::After);
    suspend(&mut state);
    assert!(!state.history_error);
    assert_eq!(state.transcript_display.timeline.page_retry, None);

    state.history_error = true;
    state.transcript_display.timeline.page_retry = Some(HistoryEdge::Oldest);
    out.try_send(Event::HistoryInvalidated).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(!state.history_error);
    assert_eq!(state.transcript_display.timeline.page_retry, None);

    // Terminal incoming channel closure preserves page_retry direction and history_error.
    let mut state = init();
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.history_detached = true;
    state.can_older = true;
    let (cmd_tx, cmd_rx) = bounded(4);
    let (out, incoming) = bounded(4);
    state.commands = Some(cmd_tx);
    state.incoming = Some(incoming);
    assert!(request_page(&mut state, HistoryEdge::After));
    let _ = cmd_rx.try_recv().unwrap();
    out.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::After)
    );
    drop(out);
    assert!(poll_chat(&mut state, 8));
    assert!(matches!(state.phase, Phase::Failed));
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::After)
    );

    // Direct terminal closure while a page is still in flight preserves its retry edge,
    // as does Event::Failed followed by channel closure.
    for send_failed in [false, true] {
        let mut state = init();
        let (mut reader, _lane) = Reader::open();
        reader.install(true);
        state.reader = Some(reader);
        state.phase = Phase::Ready;
        state.history_detached = true;
        state.can_older = true;
        let (cmd_tx, cmd_rx) = bounded(4);
        let (out, incoming) = bounded(4);
        state.commands = Some(cmd_tx);
        state.incoming = Some(incoming);
        assert!(request_page(&mut state, HistoryEdge::Oldest));
        let _ = cmd_rx.try_recv().unwrap();
        if send_failed {
            out.try_send(Event::Failed(false)).unwrap();
        }
        drop(out);
        assert!(poll_chat(&mut state, 8));
        assert!(matches!(state.phase, Phase::Failed));
        assert!(state.history_error);
        assert_eq!(
            state.transcript_display.timeline.page_retry,
            Some(HistoryEdge::Oldest)
        );
    }

    // Reader content-lane Event::Failed preserves the in-flight retry direction instead of wiping it.
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.install(true);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.history_detached = true;
    state.can_older = true;
    let (cmd_tx, cmd_rx) = bounded(4);
    let (_out, incoming) = bounded(4);
    state.commands = Some(cmd_tx);
    state.incoming = Some(incoming);
    assert!(request_page(&mut state, HistoryEdge::After));
    let _ = cmd_rx.try_recv().unwrap();
    lane.events.try_send((0, 0, Event::Failed(false))).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(!state.paging);
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::After)
    );

    // WorkspaceEvent::Stopped also preserves an in-flight page retry edge and history_error.
    let mut state = init();
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.history_detached = true;
    state.can_older = true;
    let (cmd_tx, cmd_rx) = bounded(4);
    let (out, incoming) = bounded(4);
    state.commands = Some(cmd_tx);
    state.incoming = Some(incoming);
    assert!(request_page(&mut state, HistoryEdge::Oldest));
    let _ = cmd_rx.try_recv().unwrap();
    out.try_send(Event::Workspace(
        codenomad_client::transport::WorkspaceEvent::Stopped {
            workspace_id: "workspace".into(),
            deleted: false,
            temporary_retained: false,
        },
    ))
    .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(matches!(state.phase, Phase::Failed));
    assert!(!state.paging);
    assert!(state.history_error);
    assert_eq!(
        state.transcript_display.timeline.page_retry,
        Some(HistoryEdge::Oldest)
    );
}

#[test]
fn restore_search_reads_new_history_detached_state_on_sync() {
    use crate::chat::search_hit::SearchHit;
    use codenomad_client::search::{Hit, Kind};
    use serde_json::json;

    crate::platform::block_on(async {
        let make_state = |initially_detached: bool| {
            let mut state = init();
            crate::settings::fixture_transcript(
                &mut state,
                json!({"toolCallExpansionDefaults":{"tools":{"websearch":"hidden"}}}),
            );
            let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            let mut agent = crate::agent::Ui::new(crate::agent::start(backend, state.wake.clone()));
            agent.forms = crate::agent_api::forms(
                &json!({"data":[{
                    "id":"form-ws","sessionID":"session","title":"Choose search provider",
                    "fields":[{"key":"provider"}],"metadata":{"kind":"websearch.provider"}
                }]}),
                "session",
            )
            .unwrap();
            state.agent = Some(agent);
            let (reader, lane) = Reader::open();
            state.reader = Some(reader);
            state.history_detached = initially_detached;
            (state, lane)
        };
        let make_hit = |message: &str| {
            let mut hit = SearchHit::new(
                &Hit {
                    session: "session".into(),
                    message: message.into(),
                    role: "assistant".into(),
                    part: 0,
                    kind: Kind::Tool,
                    excerpt: "Needle".into(),
                },
                "Needle",
                false,
            );
            hit.restore_pending = true;
            hit
        };
        let make_row = |id: &str, call: &str| -> crate::history::Row {
            crate::history::decode_message(&json!({
                "id": id,
                "type": "assistant",
                "time": {"completed": 1},
                "content": [{
                    "type": "tool",
                    "id": call,
                    "name": "websearch",
                    "state": {"status": "completed", "content": [{"type": "text", "text": "Needle"}]}
                }]
            }))
            .unwrap()
            .into()
        };

        // 1. Live -> detached historical window: restore_search must see history_detached = true
        //    and refuse inferring the active form onto a historical hidden websearch.
        let (mut state, lane) = make_state(false);
        state.transcript_display.search_highlight = Some(make_hit("past"));
        lane.events
            .try_send((
                0,
                0,
                Event::Sync(crate::history::Page {
                    rows: vec![make_row("past", "ws_past")],
                    older: None,
                    newer: Some("newer-cursor".into()),
                    running: false,
                    user_file_references: false,
                }),
            ))
            .unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(state.history_detached);
        assert!(
            state.transcript_display.search_highlight.is_none(),
            "detached sync must refuse hidden historical websearch during restore_search"
        );
        assert!(
            !state
                .transcript_display
                .search_revealed("tool-past:7:ws_past")
        );

        // 2. Detached -> live tail window: restore_search must see history_detached = false
        //    and admit the inferred websearch at the tail.
        let (mut state, lane) = make_state(true);
        state.transcript_display.search_highlight = Some(make_hit("tail"));
        lane.events
            .try_send((
                0,
                0,
                Event::Sync(crate::history::Page {
                    rows: vec![make_row("tail", "ws_tail")],
                    older: Some("older-cursor".into()),
                    newer: None,
                    running: false,
                    user_file_references: false,
                }),
            ))
            .unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(!state.history_detached);
        assert!(
            state.transcript_display.search_highlight.is_some(),
            "tail sync must admit inferred websearch during restore_search"
        );
        assert!(
            state
                .transcript_display
                .search_revealed("tool-tail:7:ws_tail")
        );
    });
}
