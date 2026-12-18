use super::*;

fn seed_active_base_and_unopened_temp_tab(
    rt: &mut Runtime<State>,
    temp_folder: &str,
    temp_server_id: Option<&str>,
    temp_backend_id: Option<&str>,
) {
    rt.update(|s, _| {
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("external".into()),
                    server_id: Some("srv-temp".into()),
                    folder: "/repo/base".into(),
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
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: temp_backend_id.map(str::to_owned),
                    server_id: temp_server_id.map(str::to_owned),
                    folder: temp_folder.into(),
                    project_name: Some("Restored Scratch".into()),
                    temporary: true,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        let base = Project {
            id: "ws-base".into(),
            path: "/repo/base".into(),
            temporary: false,
        };
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(base.clone());
        }
        workspace::opened(s, &base);
    });
}

#[test]
fn closing_unopened_restored_temporary_tab_restores_and_runs_temporary_close() {
    let server = MockServer::start(vec![
        // 1. Activating the unopened restored temporary tab restores its workspace + sessions
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-restored-temp","location":{"directory":"/tmp/cn-restored"},"temporary":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
        // 2. Once bound and untouched, queued temporary close runs quiet onlyIfEmpty discard
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    // Seed tab-0 as active ordinary workspace and tab-1 as an unopened restored temporary tab.
    rt.update(|s, _| {
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(workspace::Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: Default::default(),
            file_wrap: None,
            tabs: vec![
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("external".into()),
                    server_id: Some("srv-temp".into()),
                    folder: "/repo/base".into(),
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
                workspace::Tab::Workspace(workspace::Workspace {
                    backend_id: Some("external".into()),
                    server_id: Some("srv-temp".into()),
                    folder: "/tmp/cn-restored".into(),
                    project_name: None,
                    temporary: true,
                    occurrence: 1,
                    workspace_id: None,
                    active_session_id: None,
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.project = Some(Project {
                id: "ws-base".into(),
                path: "/repo/base".into(),
                temporary: false,
            });
        }
        workspace::opened(
            s,
            &Project {
                id: "ws-base".into(),
                path: "/repo/base".into(),
                temporary: false,
            },
        );
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 2);
    assert!(workspace::temporary_tab_info(&rt.state, "tab-1").is_none());

    // Closing the unopened restored temporary tab must restore it and dispatch /discard rather
    // than silently detaching it as an ordinary tab and orphaning the temporary folder.
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().tab_count(),
        2,
        "unopened restored temporary tab must not detach before binding"
    );
    wait_until(&mut rt, |s| {
        s.workspace.as_ref().is_some_and(|ui| ui.tab_count() == 1) && !s.temporary.in_flight()
    });
    assert!(
        server.requests().iter().any(|(req, body)| {
            req == "POST /api/workspaces/ws-restored-temp/discard HTTP/1.1"
                && body.contains("\"onlyIfEmpty\":true")
        }),
        "closing an unopened restored temporary tab must run temporary discard after restore"
    );
}

#[test]
fn closing_non_empty_unopened_restored_temp_tab_opens_dialog_and_keep_with_close_persists_recent() {
    let server = MockServer::start(vec![
        // 1. Restore returns a temporary workspace with an existing session (non-empty).
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-restored-nonempty","location":{"directory":"/tmp/cn-nonempty"},"temporary":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[{"id":"s-1","title":"Work","location":{"directory":"/tmp/cn-nonempty"},"time":{"created":1,"updated":1}}],"cursor":{}}"#.into(),
        },
        // 2. User chooses Keep in the dialog (close_after = true).
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    seed_active_base_and_unopened_temp_tab(
        &mut rt,
        "/tmp/cn-nonempty",
        Some("srv-temp"),
        Some("external"),
    );
    rt.update(|s, _| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({ "locale": "en", "recentFolders": [] }),
        );
    });
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    wait_until(&mut rt, close_dialog_open);
    assert!(
        rt.state.temporary.pending_close_tab.is_none(),
        "pending_close_tab must clear once the Keep/Discard dialog opens"
    );

    rt.update(|s, tx| {
        strings::with_locale("en", || choose_keep(s, tx));
    });
    wait_until(&mut rt, |s| {
        s.workspace.as_ref().is_some_and(|ui| ui.tab_count() == 1)
            && !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
    });
    let patch_body = server
        .requests()
        .into_iter()
        .find_map(|(req, body)| (req == "PATCH /api/storage/state/ui HTTP/1.1").then_some(body))
        .expect("expected recentFolders PATCH after dialog Keep");
    assert!(
        patch_body.contains("/tmp/cn-nonempty") && patch_body.contains("Restored Scratch"),
        "Keep with close_after must persist kept folder and name: {patch_body}"
    );
}

#[test]
fn closing_unopened_restored_temp_tab_that_restores_non_temporary_closes_as_ordinary() {
    let server = MockServer::start(vec![
        // Server reports workspace is no longer temporary (already kept elsewhere).
        MockReply {
            status: "200 OK",
            body: r#"{"id":"ws-already-kept","location":{"directory":"/tmp/cn-kept-elsewhere"},"temporary":false}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"data":[],"cursor":{}}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    seed_active_base_and_unopened_temp_tab(
        &mut rt,
        "/tmp/cn-kept-elsewhere",
        Some("srv-temp"),
        Some("external"),
    );
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    wait_until(&mut rt, |s| {
        s.workspace.as_ref().is_some_and(|ui| ui.tab_count() == 1)
            && s.temporary.pending_close_tab.is_none()
    });
    assert!(
        server
            .requests()
            .iter()
            .all(|(req, _)| !req.contains("/discard")),
        "workspace restored as temporary=false must close as ordinary without /discard"
    );
}

#[test]
fn closing_unrestorable_unopened_temp_tab_detaches_without_switching_tabs() {
    // Disconnected, auth-required, and mismatched-server unopened temporary tabs must detach
    // immediately without switching away from the active tab or queuing pending_close_tab.
    for case in ["disconnected", "auth_required", "mismatched_server"] {
        let server = MockServer::start(vec![]);
        let mut rt = connected_runtime(server.backend.clone());
        let server_id = if case == "mismatched_server" {
            Some("srv-other")
        } else {
            Some("srv-temp")
        };
        seed_active_base_and_unopened_temp_tab(
            &mut rt,
            "/tmp/cn-unrestorable",
            server_id,
            Some("external"),
        );
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                if case == "disconnected" {
                    l.connection = None;
                } else if case == "auth_required" {
                    l.authentication_required = true;
                }
            }
        });
        rt.update(|s, tx| {
            strings::with_locale("en", || workspace::close(s, "tab-1", tx));
        });
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            1,
            "{case}: unrestorable unopened temporary tab must detach immediately"
        );
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().active_key(),
            "tab-0",
            "{case}: active tab must not switch away"
        );
        assert!(
            rt.state.temporary.pending_close_tab.is_none(),
            "{case}: must not queue pending_close_tab"
        );
    }
}

#[test]
fn failed_restore_for_unopened_temporary_tab_clears_pending_close() {
    let server = MockServer::start(vec![MockReply {
        status: "500 Internal Server Error",
        body: r#"{"error":"boom"}"#.into(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    seed_active_base_and_unopened_temp_tab(
        &mut rt,
        "/tmp/cn-fail-restore",
        Some("srv-temp"),
        Some("external"),
    );
    rt.update(|s, tx| {
        strings::with_locale("en", || workspace::close(s, "tab-1", tx));
    });
    assert_eq!(
        rt.state.temporary.pending_close_tab.as_deref(),
        Some("tab-1")
    );
    wait_until(&mut rt, |s| {
        s.screen.launcher().is_some_and(|l| l.error.is_some())
            && s.temporary.pending_close_tab.is_none()
    });
}
