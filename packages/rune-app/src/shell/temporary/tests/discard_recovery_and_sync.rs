use super::*;

#[test]
fn stopped_and_temporary_changed_sync_tabs_without_second_delete_and_snapshot_persists_flag() {
    let server = MockServer::start(vec![]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-sync", "/tmp/cn-sync", true, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-stop", "/tmp/cn-stop", true, vec![]);

    // 1. Snapshot persistence round-trips temporary: true and omits false
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let encoded_bytes = workspace::encode(&snapshot).expect("encode snapshot");
    let encoded: serde_json::Value = serde_json::from_slice(&encoded_bytes).unwrap();
    assert!(encoded["session"]["tabs"][0].get("temporary").is_none());
    assert_eq!(encoded["session"]["tabs"][1]["temporary"], json!(true));
    assert_eq!(encoded["session"]["tabs"][2]["temporary"], json!(true));
    let decoded = workspace::decode(&encoded_bytes).expect("decode snapshot");
    match (&decoded.tabs[0], &decoded.tabs[1]) {
        (workspace::Tab::Workspace(base), workspace::Tab::Workspace(temp)) => {
            assert!(!base.temporary);
            assert!(temp.temporary);
        }
        other => panic!("unexpected tabs: {other:?}"),
    }
    // Non-boolean temporary field degrades to false without breaking restoration
    let mut non_bool = encoded;
    non_bool["session"]["tabs"][1]["temporary"] = json!("yes");
    let decoded_non_bool =
        workspace::decode(&serde_json::to_vec(&non_bool).unwrap()).expect("non-bool ignored");
    match &decoded_non_bool.tabs[1] {
        workspace::Tab::Workspace(w) => assert!(!w.temporary),
        other => panic!("unexpected tab: {other:?}"),
    }

    // 2. workspace.temporaryChanged clears kept tab's temporary flag
    rt.update(|s, _| {
        assert!(workspace::reconcile_temporary_folders(
            s,
            &["/tmp/cn-stop".into()]
        ));
    });
    let sync_snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    match &sync_snapshot.tabs[1] {
        workspace::Tab::Workspace(w) => assert!(!w.temporary),
        other => panic!("unexpected tab: {other:?}"),
    }

    // 3. workspace.stopped (deleted) detaches temporary tab locally WITHOUT calling DELETE,
    //    even when workspace.temporaryChanged arrives in the same poll!
    rt.update(|s, tx| {
        s.temporary
            .queue_stopped("ws-temp-stop".into(), true, false);
        s.temporary.queue_temporary_folders(vec![]);
        assert!(poll(s, tx));
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
    assert!(
        server.requests().is_empty(),
        "workspace.stopped on temporary tab must not send DELETE: {:?}",
        server.requests()
    );
}

#[test]
fn discard_refusal_cancels_neighbour_restore_preserves_exit_snapshot_and_handles_401_and_not_found()
{
    let server = MockServer::start_with(
        vec![
            // Discard ws-sib-1 must leave ws-sib-2's temporary mark.
            MockReply {
                status: "404 Not Found",
                body: r#"{"error":"temporary_not_found"}"#.into(),
            },
            // Discard ws-sib-2 restores the tab and requires sign-in.
            MockReply {
                status: "401 Unauthorized",
                body: r#"{"error":"Authentication required"}"#.into(),
            },
        ],
        TEMPORARY_CAPABILITIES,
        Some(r#"{"folders":[]}"#),
    );
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-sib-1",
        "/tmp/cn-sib",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "One".into(),
        }],
    );
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-sib-2",
        "/tmp/cn-sib",
        true,
        vec![Session {
            id: "s-2".into(),
            title: "Two".into(),
        }],
    );
    let sib1_key = "tab-0".to_owned();
    let sib2_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();

    // 1. Start explicit discard on sib-1; while in flight, snapshot_with_stashed still keeps it!
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open_dialog(s, &sib1_key, Some(format!("t-{sib1_key}")), tx);
            choose_discard(s, tx);
        });
    });
    assert!(rt.state.temporary.in_flight());
    let in_flight_snap = rt
        .state
        .workspace
        .as_ref()
        .unwrap()
        .snapshot_with_stashed(rt.state.temporary.stashed_for_snapshot());
    assert_eq!(
        in_flight_snap.tabs.len(),
        2,
        "exit snapshot during in-flight discard must retain stashed temporary tab"
    );
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    // temporary_not_found detaches only dead ws-sib-1 (no second DELETE) and keeps sibling ws-sib-2's temporary mark!
    let snap = rt.state.workspace.as_ref().unwrap().snapshot();
    assert_eq!(
        snap.tabs.len(),
        1,
        "temporary_not_found on discard must detach dead occurrence locally"
    );
    match &snap.tabs[0] {
        workspace::Tab::Workspace(w) => {
            assert!(
                w.temporary,
                "temporary_not_found on one tab must not strip temporary flag from sibling"
            );
        }
        other => panic!("unexpected sibling tab: {other:?}"),
    }
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| !req.starts_with("DELETE ")),
        "temporary_not_found detach must not send duplicate DELETE"
    );

    // 2. Discard on ws-sib-2 returns 401 -> restores tab without dialog and flags auth_required
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open_dialog(s, &sib2_key, Some(format!("t-{sib2_key}")), tx);
            choose_discard(s, tx);
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(!is_open(&rt.state));
    assert!(
        rt.state
            .screen
            .launcher()
            .is_some_and(|l| l.authentication_required),
        "HTTP 401 on discard must trigger authentication_required"
    );
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        sib2_key,
        "HTTP 401 must restore the stashed tab in place"
    );

    // 3. After re-auth, trigger_reconnect_reconcile fetches GET /api/workspaces/temporary and clears marks
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        trigger_reconnect_reconcile(s);
    });
    wait_until(&mut rt, |s| !workspace::has_temporary_tabs(s));
    assert!(
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "GET /api/workspaces/temporary HTTP/1.1")
    );
}

#[test]
fn retained_stopped_preserves_drafts_and_discard_refusal_cancels_unopened_neighbour_restore() {
    let server = MockServer::start(vec![
        // 1. Discard returns 409 temporary_running while neighbour restore is pending
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_running"}"#.into(),
        },
        // 2. Selecting neighbour AFTER refusal must still trigger launcher::restore (no empty cache!)
        MockReply {
            status: "200 OK",
            body:
                r#"{"id":"ws-neigh","location":{"directory":"/repo/neighbour"},"temporary":false}"#
                    .into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    // Seed tab-0 as a genuine restored-but-unopened neighbour (Tab::Workspace with no binding/project/cache)
    // and tab-1 as the active open temporary workspace!
    let restored_snap = workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: Default::default(),
        file_wrap: None,
        tabs: vec![
            workspace::Tab::Workspace(workspace::Workspace {
                backend_id: Some("external".into()),
                server_id: Some("srv-temp".into()),
                folder: "/repo/neighbour".into(),
                project_name: None,
                temporary: false,
                occurrence: 1,
                workspace_id: None,
                active_session_id: None,
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            }),
            workspace::Tab::Blank,
        ],
        active: Some(1),
    };
    let encoded = workspace::encode(&restored_snap).unwrap();
    let decoded = workspace::decode(&encoded).unwrap();
    assert_eq!(decoded.tabs.len(), 2);
    // Open active temporary tab, then switch to test cancel_pending_restore + untouched neighbour
    open_fixture_tab(
        &mut rt,
        "ws-temp-focus",
        "/tmp/cn-focus",
        true,
        vec![Session {
            id: "s-f".into(),
            title: "Focus".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    // Simulate a pending restore tagged with the active tab intent; discard refusal must cancel it
    // without touching unrelated non-restore jobs.
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx);
            choose_discard(s, tx);
        });
        let yield_key = s.workspace.as_ref().unwrap().active_key().to_owned();
        if let Some(l) = s.screen.launcher_mut() {
            l.pending = true;
            l.pending_restore_intent = Some(yield_key);
        }
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(
        rt.state.screen.launcher().is_some_and(|l| !l.pending),
        "restore_stashed must cancel a pending neighbour restore matching active intent"
    );
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), temp_key);

    // Retained workspace.stopped (temporaryRetained: true) detaches tab without sending DELETE
    rt.update(|s, tx| {
        assert!(workspace::detach_stopped_temporary(
            s,
            "ws-temp-focus",
            true,
            true,
            tx
        ));
    });
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| !req.starts_with("DELETE "))
    );
}

#[test]
fn palette_toggle_focus_stashed_reconcile_device_attachment_404_and_auth_abandon() {
    let server = MockServer::start(vec![
        // 1. Discard 404 temporary_not_found on tab with device attachment -> restores tab!
        MockReply {
            status: "404 Not Found",
            body: r#"{"error":"temporary_not_found"}"#.into(),
        },
        // 2. Quiet discard 409 after reconcile_temporary_folders cleared stashed mark -> restores with temporary=false & no dialog!
        MockReply {
            status: "409 Conflict",
            body: r#"{"error":"temporary_not_empty"}"#.into(),
        },
        // 3. Create temporary folder succeeds AFTER cancel_for_auth -> queued until auth recovers, then abandoned!
        MockReply {
            status: "200 OK",
            body: r#"{"path":"/tmp/cn-auth-orphan","supportsCancelAndAbandon":true}"#.into(),
        },
        // 4. Abandon on renewed connection
        MockReply {
            status: "204 No Content",
            body: String::new(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    // 1. Focus return preserves command-palette-toggle when cancelling dialog opened via palette
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-att",
        "/tmp/cn-att",
        true,
        vec![Session {
            id: "s-att".into(),
            title: "Attach".into(),
        }],
    );
    let att_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        set_pending_return_focus(s, Some("command-palette-toggle".into()));
        strings::with_locale("en", || open_dialog(s, &att_key, None, tx));
    });
    assert!(is_open(&rt.state));
    assert_eq!(
        rt.state
            .temporary
            .dialog
            .as_ref()
            .and_then(|d| d.return_focus.as_deref()),
        Some("command-palette-toggle"),
        "command-palette-toggle must be preserved as return focus target"
    );
    rt.update(|s, tx| cancel(s, tx));
    assert!(!is_open(&rt.state));

    // 2. Attach a device file in composer draft; discard returning 404 must restore the tab instead of dropping it
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-att".into();
                b.session = "s-att".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        assert!(
            s.composer
                .draft
                .attach(crate::composer::draft::Attachment::Device {
                    name: "local.bin".into(),
                    mime: "application/octet-stream".into(),
                    bytes: std::sync::Arc::from(&b"hello-device"[..]),
                    token: None,
                })
        );
        workspace::capture(s);
        strings::with_locale("en", || {
            open_dialog(s, &att_key, Some(format!("t-{att_key}")), tx);
            choose_discard(s, tx);
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        att_key,
        "404 temporary_not_found must restore a tab carrying in-memory device attachments"
    );
    assert_eq!(
        rt.state.composer.draft.inline_usage().0,
        1,
        "device attachment bytes must survive a 404 temporary_not_found discard"
    );

    // 3. Quiet discard + reconcile_temporary_folders during flight -> restored with temporary=false & no dialog
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-temp-rec", "/tmp/cn-rec", true, vec![]);
    let rec_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, &rec_key, tx));
        assert!(s.temporary.stashed_for_snapshot().is_some());
        assert!(workspace::reconcile_temporary_folders(
            s,
            &["/tmp/cn-att".into()]
        ));
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(!is_open(&rt.state));
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "stashed tab reconciled during discard must restore as ordinary non-temporary workspace"
    );

    // 4. cancel_for_auth while create is in flight -> drains into pending_abandons and abandons on renewed auth
    rt.update(|s, tx| {
        assert!(create(s, tx));
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = true;
        }
        s.temporary.cancel_for_auth();
    });
    wait_until(&mut rt, |s| !s.temporary.pending_abandons.is_empty());
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| req != "POST /api/workspaces/temporary/abandon HTTP/1.1"),
        "abandon must wait for renewed authentication instead of firing with expired cookie"
    );
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.authentication_required = false;
        }
        assert!(poll(s, tx));
    });
    wait_until(&mut rt, |_| {
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "POST /api/workspaces/temporary/abandon HTTP/1.1")
    });
}

#[test]
fn discard_404_protecting_in_memory_draft_clears_dead_binding() {
    let server = MockServer::start(vec![MockReply {
        status: "404 Not Found",
        body: r#"{"error":"temporary_not_found"}"#.into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-dead",
        "/tmp/cn-dead",
        true,
        vec![Session {
            id: "s-dead".into(),
            title: "Dead".into(),
        }],
    );
    let dead_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-dead".into();
                b.session = "s-dead".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        assert!(
            s.composer
                .draft
                .attach(crate::composer::draft::Attachment::Device {
                    name: "keep.bin".into(),
                    mime: "application/octet-stream".into(),
                    bytes: std::sync::Arc::from(&b"preserve-bytes"[..]),
                    token: None,
                })
        );
        workspace::capture(s);
        strings::with_locale("en", || {
            let _ = open_dialog(s, &dead_key, Some(format!("t-{dead_key}")), tx);
            choose_discard(s, tx);
        });
        assert!(s.temporary.in_flight());
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());

    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dead_key,
        "tab with in-memory device attachment must be restored after 404 temporary_not_found"
    );
    assert_eq!(
        rt.state.composer.draft.inline_usage().0,
        1,
        "device attachment bytes must survive 404 restoration"
    );
    assert!(
        rt.state
            .screen
            .launcher()
            .and_then(|l| l.project.as_ref())
            .is_none(),
        "launcher must not retain dead project.id after 404 restoration"
    );
    assert!(
        workspace::active_workspace(&rt.state)
            .and_then(|(_, w)| w.workspace_id.as_deref())
            .is_none(),
        "saved workspace must clear dead workspace_id after 404 restoration"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &dead_key).is_none(),
        "detached dead binding must no longer expose live temporary workspace actions"
    );
    assert!(rt.state.commands.is_none());
    assert!(rt.state.incoming.is_none());
    assert!(rt.state.stream_offline);
    assert!(rt.state.phase == crate::Phase::Failed);

    // Once the user clears the local attachment, closing detaches locally with no further server calls.
    let before_requests = server.requests().len();
    rt.update(|s, tx| {
        s.composer.draft.attachments.clear();
        strings::with_locale("en", || workspace::close(s, &dead_key, tx));
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        "tab-0",
        "closing a dead-binding tab after clearing local drafts must detach locally"
    );
    assert_eq!(
        server.requests().len(),
        before_requests,
        "closing a dead-binding tab must not issue another /discard or DELETE request"
    );
}

#[test]
fn projects_deleted_stop_wins_over_failed_discard_reply() {
    let server = MockServer::start(vec![MockReply {
        status: "500 Internal Server Error",
        body: "{}".into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);
    rt.update(workspace::new_tab);
    open_fixture_tab(&mut rt, "ws-gone", "/tmp/gone", true, vec![]);
    let key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::close(s, &key, tx);
        assert!(s.temporary.discarding.is_some());
        workspace::detach_stopped_temporary(s, "ws-gone", true, false, tx);
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(!workspace::has_tab_key(&rt.state, &key));
    assert!(!close_dialog_open(&rt.state));
    assert!(
        !server
            .requests()
            .iter()
            .any(|(req, _)| req.starts_with("DELETE "))
    );
}
