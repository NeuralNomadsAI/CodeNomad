use super::*;
use crate::chat::reading::Reading;
use std::sync::atomic::Ordering::SeqCst;

#[test]
fn losing_the_tail_preview_restores_the_original_confirmed_window() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let row = |id| {
        crate::history::decode_message(&serde_json::json!({
            "id":id, "type":"user", "text":"Passage"
        }))
        .unwrap()
        .into()
    };
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    let reading = Reading::default();
    reader.jump_latest(&reading);
    let mut displayed = vec![row("confirmed")];
    let mut can_older = false;
    for id in ["first-preview", "newer-preview"] {
        assert!(reader.preview_latest(
            backend.history_fence(),
            &reading,
            (&mut displayed, &mut can_older),
            crate::history::Page {
                rows: vec![row(id)],
                older: Some(serde_json::json!({"kind":"before","messageID":id})),
                newer: None,
                running: true,
                user_file_references: false,
            }
        ));
        assert_eq!(displayed[0].id, id);
        assert!(can_older);
    }
    let (restored, can_older) = reader.expire_preview();
    assert_eq!(restored[0].id, "confirmed");
    assert!(!can_older);
}
#[test]
fn a_live_preview_drops_the_watch_of_the_prefetched_or_cached_preview_it_replaces() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let page = |id: &str| crate::history::Page {
        rows: vec![
            crate::history::decode_message(&serde_json::json!({
                "id": id, "type": "user", "text": "Passage"
            }))
            .unwrap()
            .into(),
        ],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };
    // Live InitialWindowPreview (the event path) over a prefetched/cached one.
    let (mut reader, _lane) = Reader::open();
    reader.provisional_window = Some(Box::new(backend.history_fence().prefetched_window_fence()));
    reader.cached_preview = true;
    assert!(reader.mark_initial_preview(backend.history_fence()));
    assert!(reader.provisional_window.is_none() && !reader.cached_preview);
    // A cached snapshot marks itself cached again.
    assert!(reader.mark_cached_preview(backend.history_fence()));
    assert!(reader.cached_preview);

    // Initial live preview over a prefetched/cached one.
    let (mut reader, _lane) = Reader::open();
    reader.provisional_window = Some(Box::new(backend.history_fence().prefetched_window_fence()));
    reader.cached_preview = true;
    assert!(reader.preview_initial(backend.history_fence(), &page("live")));
    assert!(reader.provisional_window.is_none() && !reader.cached_preview);

    // Latest live preview over a prefetched/cached one.
    let (mut reader, _lane) = Reader::open();
    reader.install(true);
    let reading = Reading::default();
    reader.jump_latest(&reading);
    reader.provisional_window = Some(Box::new(backend.history_fence().prefetched_window_fence()));
    reader.cached_preview = true;
    let (mut displayed, mut can_older) = (Vec::new(), false);
    assert!(reader.preview_latest(
        backend.history_fence(),
        &reading,
        (&mut displayed, &mut can_older),
        page("latest"),
    ));
    assert!(reader.provisional_window.is_none() && !reader.cached_preview);
}

#[test]
fn take_prefetched_leaves_provisional_window_unset_and_clears_unhydrated_preview() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let page = crate::history::Page {
        rows: vec![
            crate::history::decode_message(&serde_json::json!({
                "id": "prefetched-1", "type": "user", "text": "Hydrated row"
            }))
            .unwrap()
            .into(),
        ],
        older: None,
        newer: None,
        running: false,
        user_file_references: false,
    };

    let (mut reader, _lane) = Reader::open();
    assert!(reader.mark_unhydrated_cached_preview(backend.history_fence()));
    assert!(reader.has_unhydrated_preview());

    let (tx, rx) = bounded(1);
    tx.try_send(("stamp-1".into(), page)).unwrap();
    reader.prefetch(
        "stamp-1".into(),
        rx,
        backend.history_fence().prefetched_window_fence(),
    );
    let taken = reader
        .take_prefetched()
        .expect("prefetched window should upgrade an unhydrated disk preview");
    assert_eq!(taken.rows.len(), 1);
    assert!(
        reader.provisional_window.is_none(),
        "take_prefetched must fence only on HistoryFence so live SSE events cannot wipe the preview to black"
    );
    assert!(!reader.has_unhydrated_preview());
    assert!(!reader.provisional_expired());
}

use crate::{Phase, init, poll_chat};
use rune::{Env, Runtime};

#[test]
fn recall_hydration_can_follow_only_an_installed_visible_window() {
    let (mut reader, _) = Reader::open();
    assert!(!reader.has_visible_window());
    reader.install(false);
    assert!(reader.has_visible_window());
    reader.stop_content();
    assert!(!reader.has_visible_window());
    reader.resume(Bookmark::Latest);
    assert!(!reader.has_visible_window());
    reader.install(false);
    assert!(reader.has_visible_window());
}

#[test]
fn receipt_updates_the_bookmark_of_a_hidden_optimistic_row() {
    let mut state = init();
    let (mut reader, lane) = Reader::open();
    reader.resume(Bookmark::Message {
        id: "attempt".into(),
        offset: -15.0,
    });
    reader.stop_content();
    state.reader = Some(reader);
    settle_bookmark(&mut state, "attempt", Some("confirmed"));
    assert!(lane.demand.current().target.is_none());
    assert_eq!(
        state.reader.as_ref().unwrap().bookmark,
        Bookmark::Message {
            id: "confirmed".into(),
            offset: -15.0,
        }
    );
    settle_bookmark(&mut state, "confirmed", None);
    assert_eq!(state.reader.as_ref().unwrap().bookmark, Bookmark::Latest);
}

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
    lane.events.try_send((0, 0, Event::Failed)).unwrap();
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
    reader.failed();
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
            out.try_send(Event::Failed).unwrap();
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
    lane.events.try_send((0, 0, Event::Failed)).unwrap();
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
