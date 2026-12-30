use super::super::{Backend, Input, SeqCst, State, opened, opened_at};
use super::{note_inbox_frame, relay};
use serde_json::json;

#[test]
fn instance_storage_updates_leave_the_window_valid_but_native_hints_do_not() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            let (out, inbox) = crate::bounded(2);
            let state = State::default();
            opened(1, &out, &state).await.unwrap();
            assert!(matches!(inbox.try_recv().unwrap(), Input::Opened(1)));
            let stamp = state.version.load(SeqCst);
            relay(
                &backend,
                1,
                &out,
                &state,
                json!({
                    "type":"instance.dataChanged", "instanceId":"project",
                    "data":{"messageHistory":["attempt"],"agentModelSelections":{}}
                }),
                0,
            )
            .await
            .unwrap();
            assert!(state.valid(stamp));
            assert!(inbox.is_empty());

            relay(
                &backend,
                1,
                &out,
                &state,
                json!({
                    "type":"instance.event", "instanceId":"project",
                    "event":{"type":"session.synthetic","data":{"sessionID":"session"}}
                }),
                0,
            )
            .await
            .unwrap();
            assert!(!state.valid(stamp));
            assert!(matches!(inbox.try_recv().unwrap(), Input::Hint(1, _, _)));

            // Project-owned global form events must relay to the active session so the dock refreshes.
            for event in [
                json!({
                    "type": "form.created",
                    "location": {"directory": "/repo"},
                    "data": {"form": {"id": "frm_global", "sessionID": "global"}}
                }),
                json!({
                    "type": "form.replied",
                    "location": {"directory": "/repo"},
                    "data": {"id": "frm_global", "sessionID": "global"}
                }),
                json!({
                    "type": "form.cancelled",
                    "location": {"directory": "/repo"},
                    "data": {"id": "frm_global", "sessionID": "global"}
                }),
            ] {
                relay(
                    &backend,
                    1,
                    &out,
                    &state,
                    json!({"type": "instance.event", "instanceId": "project", "event": event.clone()}),
                    0,
                )
                .await
                .unwrap();
                let mut saw_native = false;
                while let Ok(item) = inbox.try_recv() {
                    if matches!(item, Input::Native(1, _, _, ref native) if native["type"] == event["type"])
                    {
                        saw_native = true;
                    }
                }
                assert!(
                    saw_native,
                    "global form event {} must be relayed",
                    event["type"]
                );
            }
        });
}

#[test]
fn session_deleted_closes_placement_before_waiting_on_a_full_relay_channel() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            let (out, inbox) = crate::bounded(1);
            let (events_tx, _events_rx) = crate::bounded(1);
            let state = std::sync::Arc::new(State::observing_preferences(
                events_tx,
                std::sync::Arc::new(|| {}),
            ));
            out.send(Input::Opened(1)).await.unwrap();
            let payload = json!({
                "type": "instance.event",
                "instanceId": "project",
                "event": {"type": "session.deleted", "data": {"sessionID": "session"}}
            });
            let relay_task = tokio::spawn({
                let out = out.clone();
                let state = state.clone();
                async move { relay(&backend, 1, &out, &state, payload, 0).await }
            });
            // Even while relay awaits space in the full inbox for StatsChanged, placement is closed.
            tokio::time::timeout(std::time::Duration::from_secs(1), async {
                while !state.placement_closed() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("placement must close before relay waits on the full channel");
            assert!(
                !relay_task.is_finished(),
                "relay must still be blocked on the full inbox"
            );
            tokio::time::timeout(std::time::Duration::from_secs(2), async {
                while !relay_task.is_finished() {
                    if inbox.try_recv().is_err() {
                        tokio::task::yield_now().await;
                    }
                }
            })
            .await
            .expect("relay task must finish once inbox is drained");
            relay_task.await.unwrap().unwrap();
            assert!(state.placement_closed());
        });
}

#[test]
fn revert_staged_and_cleared_bump_history_revision_while_normal_deltas_do_not() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            let (out, inbox) = crate::bounded(8);
            let state = State::default();
            opened(1, &out, &state).await.unwrap();
            state.upstream.store(true, SeqCst);
            let _ = inbox.try_recv();

            let rev0 = state.history_revision.load(SeqCst);
            let ver0 = state.version.load(SeqCst);
            relay(
                &backend,
                1,
                &out,
                &state,
                json!({
                    "type": "instance.event",
                    "instanceId": "project",
                    "event": {"type": "message.part.updated", "data": {"sessionID": "session"}}
                }),
                0,
            )
            .await
            .unwrap();
            assert!(!state.valid(ver0));
            assert!(
                state.history_current(rev0),
                "normal streaming delta must not invalidate history_revision"
            );

            for kind in [
                "session.revert.staged",
                "session.revert.cleared",
                "session.inbox.cancelled",
                "session.inbox.delivered",
                "session.compaction.started",
                "session.compaction.ended",
            ] {
                while inbox.try_recv().is_ok() {}
                let frame = json!({
                    "type": "instance.event",
                    "instanceId": "project",
                    "event": {"type": kind, "data": {"sessionID": "session"}}
                });
                let before_wire = state.history_revision.load(SeqCst);
                let _ = note_inbox_frame(
                    &backend.workspace,
                    &backend.session,
                    backend.session_directory.as_deref(),
                    &state.inbox,
                    Some(state.history_revision.as_ref()),
                    Some(state.upstream.as_ref()),
                    Some(state.disconnect_mark.as_ref()),
                    Some(state.fence_watch.as_ref()),
                    &frame.to_string(),
                );
                assert!(
                    !state.history_current(before_wire),
                    "{kind} must invalidate history_revision synchronously on wire ingress"
                );
                let before = state.history_revision.load(SeqCst);
                relay(&backend, 1, &out, &state, frame, 0).await.unwrap();
                assert!(
                    !state.history_current(before),
                    "{kind} must invalidate history_revision"
                );
            }

            let connected_frame = json!({
                "type": "instance.eventStatus",
                "instanceId": "project",
                "status": "connected"
            });
            let earlier_connected_mark = note_inbox_frame(
                &backend.workspace,
                &backend.session,
                backend.session_directory.as_deref(),
                &state.inbox,
                Some(state.history_revision.as_ref()),
                Some(state.upstream.as_ref()),
                Some(state.disconnect_mark.as_ref()),
                Some(state.fence_watch.as_ref()),
                &connected_frame.to_string(),
            );
            let before_disconnect = state.history_revision.load(SeqCst);
            let disconnect_frame = json!({
                "type": "instance.eventStatus",
                "instanceId": "project",
                "status": "disconnected"
            });
            let disconnect_mark = note_inbox_frame(
                &backend.workspace,
                &backend.session,
                backend.session_directory.as_deref(),
                &state.inbox,
                Some(state.history_revision.as_ref()),
                Some(state.upstream.as_ref()),
                Some(state.disconnect_mark.as_ref()),
                Some(state.fence_watch.as_ref()),
                &disconnect_frame.to_string(),
            );
            assert!(disconnect_mark > earlier_connected_mark);
            assert!(
                !state.upstream.load(SeqCst),
                "instance.eventStatus disconnect must clear upstream synchronously on wire ingress"
            );
            let after_disconnect = state.history_revision.load(SeqCst);
            assert_ne!(
                after_disconnect, before_disconnect,
                "instance.eventStatus disconnect must increment history_revision synchronously on wire ingress"
            );
            assert!(
                !state.history_current(after_disconnect),
                "history_current must stay false even with the post-disconnect revision while upstream is false"
            );
            // A queued earlier connected status or Opened must NOT flip upstream back to true
            // while a newer wire disconnect is pending in the queue.
            while inbox.try_recv().is_ok() {}
            relay(
                &backend,
                1,
                &out,
                &state,
                connected_frame.clone(),
                earlier_connected_mark,
            )
            .await
            .unwrap();
            assert!(
                !state.upstream.load(SeqCst),
                "stale queued connected status must not re-enable upstream past a newer wire disconnect"
            );
            while inbox.try_recv().is_ok() {}
            opened_at(1, &out, &state, earlier_connected_mark)
                .await
                .unwrap();
            assert!(
                !state.upstream.load(SeqCst),
                "stale queued Opened must not re-enable upstream past a newer wire disconnect"
            );
            // A later connected status after the disconnect cleanly restores upstream.
            while inbox.try_recv().is_ok() {}
            let later_connected_mark = note_inbox_frame(
                &backend.workspace,
                &backend.session,
                backend.session_directory.as_deref(),
                &state.inbox,
                Some(state.history_revision.as_ref()),
                Some(state.upstream.as_ref()),
                Some(state.disconnect_mark.as_ref()),
                Some(state.fence_watch.as_ref()),
                &connected_frame.to_string(),
            );
            relay(
                &backend,
                1,
                &out,
                &state,
                connected_frame,
                later_connected_mark,
            )
            .await
            .unwrap();
            assert!(
                state.upstream.load(SeqCst),
                "a newer connected status after disconnect must restore upstream"
            );
        });
}

#[test]
fn only_a_reconnection_waits_for_the_hello_before_reading() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            let (out, inbox) = crate::bounded(32);
            let state = State::default();
            let status = |status| {
                json!({"type":"instance.eventStatus","instanceId":"project",
                    "status":status})
            };
            let hello = json!({"type":"instance.event","instanceId":"project",
                "event":{"type":"server.connected","data":{}}});
            // A subscriber's first status may be replayed, with no hello behind it.
            relay(&backend, 1, &out, &state, status("connected"), 0)
                .await
                .unwrap();
            assert!(state.hello_by().is_none());
            for next in ["error", "connecting", "connected"] {
                relay(&backend, 1, &out, &state, status(next), 0)
                    .await
                    .unwrap();
            }
            assert!(state.hello_by().is_some());
            // With a full queue, look each time the relay waits for room: the wait must be over
            // while the hello, sent last, is not yet there to be read.
            while out.try_send(Input::Native(1, 0, 0, json!({}))).is_ok() {}
            let mut sending = std::pin::pin!(relay(&backend, 1, &out, &state, hello, 0));
            let mut over_before_the_hello = false;
            while futures_lite::future::poll_once(sending.as_mut())
                .await
                .is_none()
            {
                over_before_the_hello = state.hello_by().is_none();
                inbox.try_recv().unwrap();
            }
            assert!(over_before_the_hello);
        });
}

#[test]
fn relay_moves_native_event_without_cloning_payload_buffers() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            let (out, inbox) = crate::bounded(8);
            let state = State::default();

            for (label, frame, field) in [
                (
                    "family_other_session",
                    json!({
                        "type": "instance.event",
                        "instanceId": "project",
                        "event": {
                            "type": "session.usage.updated",
                            "data": {"sessionID": "child_1", "marker": "s1-usage-payload"}
                        }
                    }),
                    "marker",
                ),
                (
                    "synthetic",
                    json!({
                        "type": "instance.event",
                        "instanceId": "project",
                        "event": {
                            "type": "session.synthetic",
                            "data": {"sessionID": "session", "text": "s2-synthetic-payload"}
                        }
                    }),
                    "text",
                ),
                (
                    "active_session",
                    json!({
                        "type": "instance.event",
                        "instanceId": "project",
                        "event": {
                            "type": "session.text.delta",
                            "data": {"sessionID": "session", "delta": "s3-delta-payload"}
                        }
                    }),
                    "delta",
                ),
                (
                    "foreign_attention",
                    json!({
                        "type": "instance.event",
                        "instanceId": "project",
                        "event": {
                            "type": "permission.asked",
                            "data": {"sessionID": "child_1", "marker": "s4-permission-payload"}
                        }
                    }),
                    "marker",
                ),
            ] {
                let expected_ptr = frame["event"]["data"][field].as_str().unwrap().as_ptr();
                relay(&backend, 1, &out, &state, frame, 0).await.unwrap();
                let mut saw_native = None;
                while let Ok(item) = inbox.try_recv() {
                    if let Input::Native(1, _, _, native) = item {
                        saw_native = Some(native);
                    }
                }
                let native =
                    saw_native.unwrap_or_else(|| panic!("expected Input::Native for {label}"));
                let actual_ptr = native["data"][field].as_str().unwrap().as_ptr();
                assert_eq!(actual_ptr, expected_ptr, "event payload cloned for {label}");
            }
        });
}
