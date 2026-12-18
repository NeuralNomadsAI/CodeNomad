use super::*;
use serde_json::json;

#[test]
fn pruning_a_child_revokes_only_its_transcript_watch() {
    let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    backend.workspace = "project".into();
    backend.session = "ses_parent".into();
    let (dirty, child) = backend.watch_child("ses_child").unwrap();
    let (sibling_dirty, _sibling) = backend.watch_child("ses_sibling").unwrap();
    let before = child.revocation_gen();
    let (out, _input) = crate::bounded(8);
    let state = State::default();
    let frame = json!({
        "type": "instance.event", "instanceId": "project",
        "event": {
            "type": "rpc.codenomad.session-pruning.pruned",
            "data": {"sessionID": "ses_child", "messageID": "msg_tool", "revision": "a".repeat(64)}
        }
    })
    .to_string();
    futures_lite::future::block_on(dispatch(
        &backend, 1, &out, &state, "stream", "message", &frame,
    ))
    .unwrap();

    assert!(
        dirty.try_recv().is_ok(),
        "an idle child must reload after pruning"
    );
    assert_ne!(child.revocation_gen(), before);
    assert!(child.take().revoked);
    assert!(sibling_dirty.is_empty());
}

#[test]
fn owner_changes_invalidate_the_intended_consumers_without_recovering_history() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let backend = Backend::connect("http://127.0.0.1:9/", "").await.unwrap();
            let (out, recovery) = crate::bounded(4);
            let (send, events) = crate::bounded(4);
            let state = State::observing_preferences(send, Arc::new(|| {}));
            opened(1, &out, &state).await.unwrap();
            assert!(matches!(recovery.try_recv().unwrap(), Input::Opened(1)));
            assert!(matches!(
                events.try_recv().unwrap(),
                crate::transport::Event::Preferences(crate::settings::Owner::Config)
            ));
            assert!(matches!(
                events.try_recv().unwrap(),
                crate::transport::Event::Preferences(crate::settings::Owner::State)
            ));
            let stamp = state.version.load(SeqCst);
            dispatch(
                &backend,
                1,
                &out,
                &state,
                "integration-test",
                "message",
                r#"{"owner":"ui","type":"storage.stateChanged","value":{}}"#,
            )
            .await
            .unwrap();
            assert!(recovery.is_empty() && state.valid(stamp));
            assert!(matches!(
                events.try_recv().unwrap(),
                crate::transport::Event::Preferences(crate::settings::Owner::State)
            ));
            let data = json!({"owner":"ui","type":"storage.configChanged",
                              "value":{"padding":"x".repeat(300 * 1024)}});
            dispatch(
                &backend,
                1,
                &out,
                &state,
                "integration-test",
                "message",
                &data.to_string(),
            )
            .await
            .unwrap();
            assert!(matches!(
                events.try_recv().unwrap(),
                crate::transport::Event::Preferences(crate::settings::Owner::Config)
            ));
            assert!(matches!(
                events.try_recv().unwrap(),
                crate::transport::Event::Workspace(WorkspaceEvent::UiPreferencesChanged)
            ));
            assert!(events.is_empty() && recovery.is_empty() && state.valid(stamp));
        });
}

#[test]
fn a_matching_move_cancels_the_body_before_waiting_for_queue_space() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::connect("http://127.0.0.1:9/", "").await.unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            let (out, inbox) = crate::bounded(1);
            let (events, _receiver) = crate::bounded(1);
            let state = State::observing_preferences(events, Arc::new(|| {}));
            out.try_send(Input::Opened(1)).ok().unwrap();
            let move_event = json!({"type":"instance.event","instanceId":"project","event":{
                "type":"session.moved","data":{"sessionID":"session"}
            }});
            let payload = move_event.to_string();
            let mut dispatch_move = std::pin::pin!(dispatch(
                &backend, 1, &out, &state, "stream", "message", &payload
            ));
            assert!(
                futures_lite::future::poll_once(&mut dispatch_move)
                    .await
                    .is_none()
            );
            assert!(
                futures_lite::future::poll_once(state.placement_changed())
                    .await
                    .is_some()
            );
            assert!(matches!(inbox.try_recv().unwrap(), Input::Opened(1)));
            dispatch_move.await.unwrap();
            assert!(matches!(
                inbox.try_recv().unwrap(),
                Input::Native(1, _, _, _)
            ));
        });
}

#[test]
fn delayed_session_moved_into_bound_directory_does_not_revoke_placement() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::connect("http://127.0.0.1:9/", "").await.unwrap();
            backend.workspace = "project".into();
            backend.session = "session".into();
            backend.session_directory = Some(r"D:\repo\review".into());

            let (out, inbox) = crate::bounded(4);
            let (events, _receiver) = crate::bounded(4);
            let state = State::observing_preferences(events, Arc::new(|| {}));
            let same_dest = json!({
                "type": "instance.event",
                "instanceId": "project",
                "event": {
                    "type": "session.moved",
                    "location": { "directory": r"D:\repo\main" },
                    "data": {
                        "sessionID": "session",
                        "location": { "directory": "d:/repo/review/" }
                    }
                }
            });
            let payload = same_dest.to_string();
            let rev_before = state.history_revision.load(SeqCst);
            let mark = sessions::note_inbox_frame(
                &backend.workspace,
                &backend.session,
                backend.session_directory.as_deref(),
                &state.inbox,
                Some(&state.history_revision),
                None,
                None,
                Some(&state.fence_watch),
                &payload,
            );
            assert_eq!(mark, 0);
            assert_eq!(state.history_revision.load(SeqCst), rev_before);
            routing::dispatch_marked(&backend, 1, &out, &state, "stream", "message", &payload, mark)
                .await
                .unwrap();
            assert_eq!(state.history_revision.load(SeqCst), rev_before);
            assert!(
                futures_lite::future::poll_once(state.placement_changed())
                    .await
                    .is_none(),
                "delayed session.moved targeting the bound directory must not revoke placement"
            );
            assert!(!state.placement_closed());
            assert!(state.inbox.applied_caught_up());
            while let Ok(input) = inbox.try_recv() {
                assert!(
                    !matches!(input, Input::Native(_, _, _, ref native) if native["type"] == "session.moved"),
                    "delayed same-directory move must not forward Input::Native(session.moved)"
                );
            }

            // Moving to a different directory or foreign workspace still revokes immediately.
            for (label, dest_location) in [
                ("other-dir", json!({ "directory": r"D:\repo\other" })),
                (
                    "foreign-workspace",
                    json!({ "directory": r"D:\repo\review", "workspaceID": "ws_foreign" }),
                ),
                ("missing-dir", json!({})),
            ] {
                let (out, inbox) = crate::bounded(4);
                let (events, _receiver) = crate::bounded(4);
                let state = State::observing_preferences(events, Arc::new(|| {}));
                let moved = json!({
                    "type": "instance.event",
                    "instanceId": "project",
                    "event": {
                        "type": "session.moved",
                        "location": { "directory": r"D:\repo\review" },
                        "data": {
                            "sessionID": "session",
                            "location": dest_location
                        }
                    }
                });
                dispatch(&backend, 1, &out, &state, "stream", "message", &moved.to_string())
                    .await
                    .unwrap();
                assert!(
                    state.placement_closed(),
                    "{label}: session.moved must still revoke placement"
                );
                let mut saw_native_move = false;
                while let Ok(input) = inbox.try_recv() {
                    if matches!(input, Input::Native(_, _, _, ref native) if native["type"] == "session.moved") {
                        saw_native_move = true;
                    }
                }
                assert!(
                    saw_native_move,
                    "{label}: session.moved must still reach transport recovery"
                );
            }
        });
}

#[test]
fn goal_changed_emits_for_non_active_and_detached_workspace_sessions() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            backend.workspace = "ws_1".into();
            backend.session = "ses_other".into();
            backend.session_directory = Some("/active-worktree".into());
            backend
                .client
                .attest("srv_1", vec![crate::session_goal::CAPABILITY.into()]);
            let (out, rx) = crate::bounded(8);
            let state = State::default();

            // 1. Coordinator session goal change is emitted even while another session is active.
            let coord_event = json!({
                "type": "instance.event",
                "instanceId": "ws_1",
                "event": {
                    "type": crate::session_goal::CHANGED_EVENT,
                    "location": {"directory": "/coord-worktree"},
                    "data": {
                        "sessionID": "ses_coord_goal",
                        "goal": {
                            "id": "goal_1",
                            "objective": "Ship parity",
                            "status": "active",
                            "rounds": 2,
                            "maxRounds": 10,
                            "updatedAt": 1700000000000.0
                        }
                    }
                }
            });
            routing::dispatch(
                &backend,
                1,
                &out,
                &state,
                "conn-1",
                "message",
                &coord_event.to_string(),
            )
            .await
            .unwrap();
            match rx.try_recv().unwrap() {
                Input::Workspace(
                    1,
                    WorkspaceEvent::SessionGoalChanged {
                        workspace_id,
                        session_id,
                        snapshot: crate::session_goal::Snapshot::Goal(Some(goal)),
                    },
                ) => {
                    assert_eq!(workspace_id, "ws_1");
                    assert_eq!(session_id, "ses_coord_goal");
                    assert_eq!(goal.id, "goal_1");
                    assert_eq!(goal.objective, "Ship parity");
                }
                _ => panic!("expected SessionGoalChanged for coordinator"),
            }

            // 2. Active session goal change still verifies b.session_directory and degrades on mismatch.
            let active_mismatch = json!({
                "type": "instance.event",
                "instanceId": "ws_1",
                "event": {
                    "type": crate::session_goal::CHANGED_EVENT,
                    "location": {"directory": "/wrong-worktree"},
                    "data": {
                        "sessionID": "ses_other",
                        "goal": {
                            "id": "goal_2",
                            "objective": "Wrong dir",
                            "status": "active",
                            "rounds": 1,
                            "maxRounds": 5,
                            "updatedAt": 1700000000001.0
                        }
                    }
                }
            });
            routing::dispatch(
                &backend,
                1,
                &out,
                &state,
                "conn-1",
                "message",
                &active_mismatch.to_string(),
            )
            .await
            .unwrap();
            assert!(matches!(
                rx.try_recv().unwrap(),
                Input::Workspace(
                    1,
                    WorkspaceEvent::SessionGoalChanged {
                        workspace_id,
                        session_id,
                        snapshot: crate::session_goal::Snapshot::Unavailable,
                    }
                ) if workspace_id == "ws_1" && session_id == "ses_other"
            ));

            // 3. PreferencesWatch-shaped backend (empty session) also receives coordinator goal updates.
            while rx.try_recv().is_ok() {}
            backend.session.clear();
            backend.session_directory = None;
            routing::dispatch(
                &backend,
                1,
                &out,
                &state,
                "conn-1",
                "message",
                &coord_event.to_string(),
            )
            .await
            .unwrap();
            assert!(matches!(
                rx.try_recv().unwrap(),
                Input::Workspace(
                    1,
                    WorkspaceEvent::SessionGoalChanged {
                        workspace_id,
                        session_id,
                        snapshot: crate::session_goal::Snapshot::Goal(Some(_)),
                    }
                ) if workspace_id == "ws_1" && session_id == "ses_coord_goal"
            ));

            // 4. Detached Launcher parser decodes rpc.opencode.goal.changed and gates workspaceID.
            match routing::parse_detached_workspace_event(&coord_event) {
                Some(WorkspaceEvent::SessionGoalChanged {
                    workspace_id,
                    session_id,
                    snapshot: crate::session_goal::Snapshot::Goal(Some(goal)),
                }) => {
                    assert_eq!(workspace_id, "ws_1");
                    assert_eq!(session_id, "ses_coord_goal");
                    assert_eq!(goal.id, "goal_1");
                }
                other => panic!("expected detached SessionGoalChanged, got {other:?}"),
            }
            let with_workspace_id = json!({
                "type": "instance.event",
                "instanceId": "ws_1",
                "event": {
                    "type": crate::session_goal::CHANGED_EVENT,
                    "location": {"directory": "/coord-worktree", "workspaceID": "remote_ws"},
                    "data": {"sessionID": "ses_coord_goal", "goal": null}
                }
            });
            assert!(matches!(
                routing::parse_detached_workspace_event(&with_workspace_id),
                Some(WorkspaceEvent::SessionGoalChanged {
                    workspace_id,
                    session_id,
                    snapshot: crate::session_goal::Snapshot::Unavailable,
                }) if workspace_id == "ws_1" && session_id == "ses_coord_goal"
            ));
        });
}
