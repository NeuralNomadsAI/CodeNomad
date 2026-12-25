use super::super::*;
use crate::{Phase, init, poll_chat};
use rune::{Env, Runtime};
use std::sync::atomic::Ordering::SeqCst;

#[test]
fn queued_content_cannot_reopen_admission_after_a_disconnect() {
    let mut state = init();
    let (reader, lane) = Reader::open();
    state.reader = Some(reader);
    let (out, incoming) = bounded(1);
    state.incoming = Some(incoming);
    lane.events
        .try_send((
            0,
            0,
            Event::Sync(crate::history::Page {
                rows: vec![],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            }),
        ))
        .unwrap();
    lane.events.try_send((0, 0, Event::Done)).unwrap();
    lane.connection.store(1, SeqCst);
    out.try_send(Event::Reconnecting).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Reconnecting);
    lane.events
        .try_send((
            0,
            1,
            Event::Sync(crate::history::Page {
                rows: vec![],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            }),
        ))
        .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Ready);
}

#[test]
fn a_page_queued_before_an_activity_change_cannot_reopen_admission() {
    for previous in [false, true] {
        let mut state = init();
        let (reader, lane) = Reader::open();
        state.reader = Some(reader);
        let (out, incoming) = bounded(2);
        state.incoming = Some(incoming);
        let queue_page = |running, version| {
            lane.events
                .try_send((
                    0,
                    0,
                    Event::ReaderSync {
                        page: crate::history::Page {
                            rows: vec![],
                            older: None,
                            newer: None,
                            running,
                            user_file_references: false,
                        },
                        version,
                    },
                ))
                .unwrap();
        };
        queue_page(previous, 1);
        out.try_send(Event::ObservedRunning {
            running: !previous,
            version: 2,
        })
        .unwrap();
        assert!(poll_chat(&mut state, 8));
        assert!(state.phase == Phase::Streaming);
        assert_eq!(state.reader.as_ref().unwrap().blocks_send(), previous);
        out.try_send(Event::ObservedRunning {
            running: false,
            version: 3,
        })
        .unwrap();
        queue_page(false, 3);
        assert!(poll_chat(&mut state, 8));
        assert!(state.phase == Phase::Ready);
        assert!(!state.reader.as_ref().unwrap().blocks_send());
    }
}

#[test]
fn streaming_step_started_ahead_of_reader_sync_never_wedges_composer() {
    // 1. Warm streaming ReaderSync(running=true, v=1) followed in the same poll by
    //    ObservedRunning(running=true, v=2) (session.step.started): must stay Phase::Streaming
    //    and keep follow-ups sendable instead of wedging reader.settling = true.
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Streaming;
    let (cmd_tx, _cmd_rx) = bounded(4);
    state.commands = Some(cmd_tx);
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    state.draft = rune::edit::TextEdit::new("follow up while streaming");
    lane.events
        .try_send((
            0,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![],
                    older: None,
                    newer: None,
                    running: true,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    out.try_send(Event::ObservedRunning {
        running: true,
        version: 2,
    })
    .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Streaming);
    assert!(!state.reader.as_ref().unwrap().blocks_send());
    assert!(crate::composer::can_send(&state));

    // 2. Cold Phase::Loading ReaderSync(running=true, v=0) while ObservedRunning(running=true, v=1)
    //    arrived ahead of the initial snapshot: must install, enter Phase::Streaming, and stay sendable.
    let mut state = init();
    let (reader, lane) = Reader::open();
    state.reader = Some(reader);
    state.phase = Phase::Loading;
    let (cmd_tx, _cmd_rx) = bounded(4);
    state.commands = Some(cmd_tx);
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    state.draft = rune::edit::TextEdit::new("cold streaming follow up");
    out.try_send(Event::ObservedRunning {
        running: true,
        version: 1,
    })
    .unwrap();
    lane.events
        .try_send((
            0,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![],
                    older: None,
                    newer: None,
                    running: true,
                    user_file_references: false,
                },
                version: 0,
            },
        ))
        .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Streaming);
    assert!(!state.reader.as_ref().unwrap().blocks_send());
    assert!(crate::composer::can_send(&state));

    // 3. Idle ReaderSync(running=false, v=1) with newer idle ObservedRunning(running=false, v=2):
    //    must stay Phase::Ready and sendable (never falsely flip to Phase::Streaming / settling).
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    let (cmd_tx, _cmd_rx) = bounded(4);
    state.commands = Some(cmd_tx);
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    state.draft = rune::edit::TextEdit::new("idle prompt");
    lane.events
        .try_send((
            0,
            0,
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
    out.try_send(Event::ObservedRunning {
        running: false,
        version: 2,
    })
    .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Ready);
    assert!(!state.reader.as_ref().unwrap().blocks_send());
    assert!(crate::composer::can_send(&state));
}

#[test]
fn connected_live_session_recovers_before_the_transcript_refresh() {
    use crate::chat::message_actions::{can_delete_parts, can_fork, can_revert};
    use crate::transport::{Command, HistoryEdge};

    let mut state = init();
    state.show_chat();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Ready;
    state.can_older = true;
    let user_row = |id| {
        crate::history::decode_message(&serde_json::json!({
            "id": id, "type": "user", "text": "Previous turn",
        }))
        .unwrap()
        .into()
    };
    state.messages = vec![user_row("cached")];
    let mut backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "workspace".into();
    backend.session = "session".into();
    state
        .transcript_display
        .messages
        .seed_backend(backend.clone());
    state.composer.picker.bind(backend);
    let (commands, input) = bounded(1);
    state.commands = Some(commands);
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
    agent.online = true;
    agent.known = true;
    state.agent = Some(agent);
    state.draft = rune::edit::TextEdit::new("/undo");
    assert!(crate::composer::can_send(&state));
    assert!(can_fork(&state) && can_revert(&state) && can_delete_parts(&state));

    out.try_send(Event::ConnectionLost).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase.reconnecting());

    out.try_send(Event::UpstreamReady).unwrap();
    out.try_send(Event::AgentHint(true)).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Ready);
    assert!(!state.stream_offline);
    assert!(
        !crate::composer::can_send(&state),
        "/undo needs a fresh tail"
    );
    assert!(!can_fork(&state) && !can_revert(&state) && !can_delete_parts(&state));
    assert!(!older(&mut state));
    assert!(!request_page(&mut state, HistoryEdge::Oldest));
    assert!(input.is_empty());
    assert!(!state.paging && !state.history_error);
    assert!(state.transcript_display.timeline.page_retry.is_none());
    state.draft = rune::edit::TextEdit::new("Follow-up");
    assert!(crate::composer::can_send(&state));

    lane.events
        .try_send((
            0,
            0,
            Event::ReaderSync {
                page: crate::history::Page {
                    rows: vec![user_row("cached"), user_row("newer")],
                    older: Some(serde_json::json!({"kind": "before", "messageID": "cached"})),
                    newer: None,
                    running: false,
                    user_file_references: false,
                },
                version: 1,
            },
        ))
        .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert_eq!(state.messages.last().unwrap().id, "newer");
    state.draft = rune::edit::TextEdit::new("/undo");
    assert!(crate::composer::can_send(&state));
    assert!(can_fork(&state) && can_revert(&state) && can_delete_parts(&state));
    assert!(older(&mut state));
    assert!(matches!(
        input.try_recv().unwrap(),
        Command::Page(HistoryEdge::Before, _)
    ));
}

#[test]
fn failed_reconnect_refresh_uses_the_healthy_agent_idle_read() {
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Streaming;
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("session"));
    agent.fixture_ready();
    agent.running = true;
    state.agent = Some(agent);

    out.try_send(Event::ConnectionLost).unwrap();
    out.try_send(Event::UpstreamReady).unwrap();
    out.try_send(Event::AgentHint(true)).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Streaming);

    // The session point read settles before the history lane reports its failure.
    state.agent.as_mut().unwrap().running = false;
    lane.events.try_send((0, 0, Event::Failed(false))).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.phase == Phase::Ready);
    assert!(state.history_error);
    assert!(!crate::chat::message_actions::has_authoritative_history(
        &state
    ));
}

#[test]
fn anchor_install_clears_settling_and_cold_install_clears_pending_placement() {
    let mut state = init();
    let (mut reader, _lane) = Reader::open();
    reader.install(false);
    state.reader = Some(reader);
    state.phase = Phase::Streaming;
    let (out, incoming) = bounded(4);
    state.incoming = Some(incoming);
    out.try_send(Event::ObservedRunning {
        running: false,
        version: 1,
    })
    .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.reader.as_ref().unwrap().blocks_send());

    // Authoritative anchor install at the live tail clears stale settling so sending unblocks.
    install_anchor(
        &mut state,
        crate::history::Page {
            rows: vec![],
            older: None,
            newer: None,
            running: false,
            user_file_references: false,
        },
    );
    assert!(!state.reader.as_ref().unwrap().blocks_send());

    // Cold install clears pending_placement even if a previous placement was still pending.
    let (mut reader, _lane) = Reader::open();
    reader.pending_placement = true;
    assert!(reader.blocks_send());
    reader.install(false);
    assert!(!reader.blocks_send());
}

#[test]
fn a_disconnect_reissues_an_uninstalled_around_snapshot() {
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.resume(Bookmark::Message {
        id: "saved-anchor".into(),
        offset: -17.0,
    });
    let previous = lane.demand.current();
    state.reader = Some(reader);
    let (out, incoming) = bounded(1);
    state.incoming = Some(incoming);
    lane.events
        .try_send((
            previous.generation,
            0,
            Event::Sync(crate::history::Page {
                rows: vec![],
                older: None,
                newer: Some(serde_json::json!({"kind":"after"})),
                running: false,
                user_file_references: false,
            }),
        ))
        .unwrap();
    lane.connection.store(1, SeqCst);
    out.try_send(Event::Reconnecting).unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(state.reader.as_ref().unwrap().resume_pending);
    let resumed = lane.demand.current();
    assert_eq!(resumed.target, previous.target);
    assert_ne!(resumed.generation, previous.generation);
}

#[test]
fn terminal_observation_settles_when_suspension_cancels_the_tail_read() {
    let mut state = init();
    let (reader, _lane) = Reader::open();
    state.reader = Some(reader);
    state.phase = Phase::Streaming;
    let (out, incoming) = bounded(1);
    state.incoming = Some(incoming);
    out.try_send(Event::ObservedRunning {
        running: false,
        version: 1,
    })
    .unwrap();
    assert!(poll_chat(&mut state, 8));
    assert!(
        state.phase == Phase::Streaming,
        "visible tail still needs the content read"
    );
    assert!(state.reader.as_ref().unwrap().blocks_send());
    suspend(&mut state);
    assert!(
        state.phase == Phase::Ready,
        "hidden execution status settles without content"
    );
}

#[test]
fn retry_keeps_the_original_anchor_even_without_cached_rows() {
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    let anchor = Bookmark::Message {
        id: "saved-anchor".into(),
        offset: -17.0,
    };
    reader.resume(anchor.clone());
    let previous = lane.demand.current();
    reader.failed(false);
    state.reader = Some(reader);
    state.phase = Phase::Reconnecting;
    state.history_error = true;
    assert!(!state.can_older && state.messages.is_empty());
    let mut rt = Runtime::new(state, crate::view, (960.0, 760.0), Env::new(false, 1.0));
    rt.frame(0.02);
    let (x, y) = rt
        .find("older")
        .expect("Retry is available without an Older cursor");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(!rt.state.history_error);
    assert_eq!(rt.state.reader.as_ref().unwrap().bookmark, anchor);
    assert_eq!(lane.demand.current().target, previous.target);
    assert_ne!(lane.demand.current().generation, previous.generation);
}
