use super::*;

#[test]
fn keeping_an_inactive_temporary_tab_targets_its_own_workspace() {
    let server = MockServer::start(vec![MockReply {
        status: "204 No Content",
        body: String::new(),
    }]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-temp-background",
        "/tmp/background",
        true,
        vec![],
    );
    let temporary_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(workspace::new_tab);
    let active_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let (x, y) = rt
        .find(&format!("t-{temporary_key}"))
        .expect("temporary tab");
    rt.secondary_down(x, y);
    rt.secondary_up(x, y);
    settle(&mut rt);
    assert!(rt.popup_menu().unwrap().find("keep").unwrap().is_enabled());
    rt.resolve_popup(Some("keep")).unwrap();
    wait_until(&mut rt, |s| {
        workspace::temporary_tab_info(s, &temporary_key).is_none()
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        active_key
    );
    assert!(server.requests.lock().unwrap().iter().any(|(path, _)| {
        path.starts_with("POST /api/workspaces/ws-temp-background/keep HTTP/")
    }));
}

#[test]
fn keep_then_close_aborts_detach_when_in_memory_draft_arrives_in_flight() {
    let server = MockServer::start(vec![
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
        MockReply {
            status: "404 Not Found",
            body: r#"{"error":"temporary_not_found"}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(&mut rt, "ws-base", "/repo/base", false, vec![]);

    // 1. Oversized (> 32,768 UTF-16) draft typed while POST /keep is in flight
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep",
        "/tmp/cn-keep-draft",
        true,
        vec![Session {
            id: "s-keep".into(),
            title: "Keep".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let oversized = "x".repeat(32_769);
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-keep".into();
                b.session = "s-keep".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        s.draft.text = "short draft".into();
        workspace::capture(s);
        strings::with_locale("en", || {
            open_dialog(s, &temp_key, Some(format!("t-{temp_key}")), tx);
            choose_keep(s, tx);
        });
        assert!(s.temporary.keeping.is_some());
        s.draft.text = oversized.clone();
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        temp_key,
        "tab must stay open when an oversized draft makes close_blocked true during keep"
    );
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "temporary marker must still be cleared after keep succeeds"
    );
    assert_eq!(
        rt.state.draft.text, oversized,
        "in-flight oversized draft text must be preserved verbatim"
    );

    // 2. Local device attachment added while POST /keep is in flight
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep-att",
        "/tmp/cn-keep-att",
        true,
        vec![Session {
            id: "s-keep-att".into(),
            title: "Keep Att".into(),
        }],
    );
    let att_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-keep-att".into();
                b.session = "s-keep-att".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        s.draft.text = "short draft".into();
        workspace::capture(s);
        strings::with_locale("en", || {
            open_dialog(s, &att_key, Some(format!("t-{att_key}")), tx);
            choose_keep(s, tx);
        });
        assert!(s.temporary.keeping.is_some());
        assert!(
            s.composer
                .draft
                .attach(crate::composer::draft::Attachment::Device {
                    name: "local.bin".into(),
                    mime: "application/octet-stream".into(),
                    bytes: std::sync::Arc::from(&b"keep-device-bytes"[..]),
                    token: None,
                })
        );
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        att_key,
        "tab must stay open when a local device attachment arrives during keep"
    );
    assert!(
        !workspace::active_workspace(&rt.state).unwrap().1.temporary,
        "temporary marker must still be cleared after keep succeeds"
    );
    assert!(
        rt.state
            .composer
            .draft
            .attachments
            .iter()
            .any(|att| matches!(
                att,
                crate::composer::draft::Attachment::Device { name, bytes, .. }
                    if name == "local.bin" && bytes.as_ref() == b"keep-device-bytes"
            )),
        "in-flight local device attachment bytes must be preserved verbatim"
    );

    // 3. 404 temporary_not_found during Keep while device picker is busy must not detach or cancel it
    rt.update(workspace::new_tab);
    open_fixture_tab(
        &mut rt,
        "ws-temp-dead-busy",
        "/tmp/cn-dead-busy",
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
                b.workspace = "ws-temp-dead-busy".into();
                b.session = "s-dead".into();
                b
            })
            .unwrap();
        let _ = workspace::bound(s, &bound_backend);
        s.screen.show_chat();
        s.phase = crate::Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        strings::with_locale("en", || {
            open_dialog(s, &dead_key, Some(format!("t-{dead_key}")), tx);
            choose_keep(s, tx);
        });
        assert!(s.temporary.keeping.is_some());
        assert!(crate::composer::device::available(s));
        s.composer.device.choosing = true;
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        dead_key,
        "404 temporary_not_found must not detach while device attachment picker is busy"
    );
    assert!(
        rt.state.composer.device.choosing,
        "active device picker must remain untouched"
    );

    // 4. Retained workspace.stopped after agent.workspace_stopped sets scope_missing must still
    //    preserve unsent agent form / rejection drafts instead of detaching the tab.
    rt.update(|s, tx| {
        s.composer.device.choosing = false;
        let bound_backend = s
            .screen
            .launcher()
            .and_then(|l| l.connection.clone())
            .map(|mut b| {
                b.workspace = "ws-temp-dead-busy".into();
                b.session = "s-dead".into();
                b
            })
            .unwrap();
        let mut agent = crate::agent::Ui::new(crate::agent::start(bound_backend, s.wake.clone()));
        agent
            .reasons
            .insert("perm-1".into(), rune::edit::TextEdit::new("unsent reason"));
        assert!(agent.workspace_stopped("ws-temp-dead-busy"));
        assert!(agent.is_scope_missing());
        assert!(!agent.navigation_blocked());
        s.agent = Some(agent);
        assert!(
            !workspace::detach_stopped_temporary(s, "ws-temp-dead-busy", true, true, tx),
            "retained workspace.stopped must not detach a tab with unsent form/rejection drafts"
        );
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), dead_key);
    assert_eq!(
        rt.state
            .agent
            .as_ref()
            .and_then(|a| a.reasons.get("perm-1"))
            .map(|e| e.text.as_str()),
        Some("unsent reason")
    );
}

#[test]
fn keeping_temporary_workspace_records_folder_and_custom_name_in_recent_folders() {
    let server = MockServer::start(vec![
        // 1. POST /api/workspaces/ws-temp-keep-rec/keep
        MockReply {
            status: "200 OK",
            body: r#"{"ok":true}"#.into(),
        },
    ]);
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-temp-keep-rec",
        "/tmp/cn-kept-recent",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "Work".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        crate::settings::fixture_state(
            s,
            serde_json::json!({
                "locale": "en",
                "recentFolders": []
            }),
        );
        workspace::rename_tab(s, &temp_key, "Kept Scratch");
        strings::with_locale("en", || {
            assert!(keep_tab(s, &temp_key, tx));
        });
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .any(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
    });
    let patch_body = server
        .requests()
        .into_iter()
        .find_map(|(req, body)| (req == "PATCH /api/storage/state/ui HTTP/1.1").then_some(body))
        .expect("expected recentFolders PATCH after Keep");
    assert!(
        patch_body.contains("/tmp/cn-kept-recent") && patch_body.contains("Kept Scratch"),
        "Keep must persist the kept folder and its custom name to ui.recentFolders, got: {patch_body}"
    );
}

#[test]
fn keeping_primary_host_temp_tab_while_saved_server_active_patches_primary_and_not_temporary_skips_patch()
 {
    let server = MockServer::start_with_ui_state(
        vec![
            // 1. First Keep succeeds while saved-server tab is active -> patches primary host recentFolders.
            MockReply {
                status: "200 OK",
                body: r#"{"ok":true}"#.into(),
            },
            // 2. Second Keep in a row while saved-server tab is active -> chains on optimistic snapshot.
            MockReply {
                status: "200 OK",
                body: r#"{"ok":true}"#.into(),
            },
            // 3. Keep returns 409 temporary_not_temporary -> clears mark without overwriting recentFolders.
            MockReply {
                status: "409 Conflict",
                body: r#"{"error":"temporary_not_temporary"}"#.into(),
            },
        ],
        json!({
            "recentFolders": [],
            "remoteServers": [{
                "id": "srv-remote",
                "name": "Remote",
                "baseUrl": "http://127.0.0.1:9999"
            }]
        }),
    );
    let mut rt = connected_runtime(server.backend.clone());
    open_fixture_tab(
        &mut rt,
        "ws-temp-primary-bg",
        "/tmp/cn-primary-bg",
        true,
        vec![Session {
            id: "s-1".into(),
            title: "Work".into(),
        }],
    );
    let temp_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::new_tab(s, tx);
    });
    open_fixture_tab(
        &mut rt,
        "ws-temp-primary-bg-2",
        "/tmp/cn-primary-bg-2",
        true,
        vec![Session {
            id: "s-2".into(),
            title: "Work 2".into(),
        }],
    );
    let temp_key_2 = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    rt.update(|s, tx| {
        workspace::rename_tab(s, &temp_key, "BG Kept");
        workspace::rename_tab(s, &temp_key_2, "BG Kept 2");
        // Switch launcher to a saved server while keeping both primary-host temp tabs open.
        workspace::new_tab(s, tx);
        let profile = crate::settings::remote_servers_snapshot(s)
            .into_iter()
            .next()
            .expect("seeded saved server profile");
        if let Some(l) = s.screen.launcher_mut() {
            let remote = Backend::unauthenticated(&profile.base_url).unwrap();
            crate::launcher::saved_server::activate(
                l,
                Some(crate::launcher::saved_server::Selection::fixture_connected(
                    profile,
                    remote,
                    "remote-id".into(),
                )),
            );
        }
        strings::with_locale("en", || {
            assert!(keep_tab(s, &temp_key, tx));
        });
    });
    let launcher_tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    let has_recent = |s: &State, path: &str, name: &str| {
        crate::settings::recent_folders(s)
            .iter()
            .any(|(p, _, n)| p == path && n.as_deref() == Some(name))
    };
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
                .count()
                == 1
            && has_recent(s, "/tmp/cn-primary-bg", "BG Kept")
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        launcher_tab_key,
        "active tab must stay on the saved-server launcher tab during primary-host Keep"
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| {
            l.saved_server
                .as_ref()
                .is_some_and(|sel| sel.profile.id == "srv-remote")
        }),
        "saved server selection must remain active during primary-host Keep"
    );
    assert!(
        has_recent(&rt.state, "/tmp/cn-primary-bg", "BG Kept"),
        "remember_kept_recent must update local settings snapshot so chained Keeps do not overwrite earlier recents"
    );

    // Second Keep while saved-server is still active must preserve the first kept folder.
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(keep_tab(s, &temp_key_2, tx));
        });
    });
    wait_until(&mut rt, |s| {
        !s.temporary.in_flight()
            && server
                .requests()
                .iter()
                .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
                .count()
                == 2
            && has_recent(s, "/tmp/cn-primary-bg", "BG Kept")
            && has_recent(s, "/tmp/cn-primary-bg-2", "BG Kept 2")
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_key(),
        launcher_tab_key,
        "active tab must stay on the saved-server launcher tab after chained primary-host Keep"
    );
    assert!(
        rt.state.screen.launcher().is_some_and(|l| {
            l.saved_server
                .as_ref()
                .is_some_and(|sel| sel.profile.id == "srv-remote")
        }),
        "saved server selection must remain active after chained primary-host Keep"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &temp_key_2).is_none(),
        "second kept tab must clear its temporary mark"
    );
    assert!(
        has_recent(&rt.state, "/tmp/cn-primary-bg", "BG Kept")
            && has_recent(&rt.state, "/tmp/cn-primary-bg-2", "BG Kept 2"),
        "client recent folders must retain both kept folders and names after chained primary-host Keep"
    );
    let second_patch = server
        .requests()
        .into_iter()
        .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
        .nth(1)
        .map(|(_, body)| body)
        .expect("expected second recentFolders PATCH");
    assert!(
        second_patch.contains("/tmp/cn-primary-bg")
            && second_patch.contains("BG Kept")
            && second_patch.contains("/tmp/cn-primary-bg-2")
            && second_patch.contains("BG Kept 2"),
        "chained Keep while saved-server active must retain earlier kept recent: {second_patch}"
    );

    // Switch back to the primary host before opening key2 so keep_tab actually reaches the
    // primary-host server and exercises the 409 temporary_not_temporary response path.
    rt.update(|s, _| {
        if let Some(l) = s.screen.launcher_mut() {
            crate::launcher::saved_server::activate(l, None);
        }
    });
    open_fixture_tab(
        &mut rt,
        "ws-temp-already-not-temp",
        "/tmp/cn-not-temp",
        true,
        vec![],
    );
    let key2 = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
    assert!(workspace::temporary_tab_info(&rt.state, &key2).is_some());
    rt.update(|s, tx| {
        strings::with_locale("en", || {
            assert!(keep_tab(s, &key2, tx));
        });
    });
    wait_until(&mut rt, |s| !s.temporary.in_flight());
    assert!(
        server
            .requests()
            .iter()
            .any(|(req, _)| req == "POST /api/workspaces/ws-temp-already-not-temp/keep HTTP/1.1"),
        "second Keep must actually hit the primary-host mock server"
    );
    assert!(
        workspace::temporary_tab_info(&rt.state, &key2).is_none(),
        "409 temporary_not_temporary Keep response must still clear the tab's temporary mark"
    );
    let patches_after_third = server
        .requests()
        .iter()
        .filter(|(req, _)| req == "PATCH /api/storage/state/ui HTTP/1.1")
        .count();
    assert_eq!(
        patches_after_third, 2,
        "temporary_not_temporary Keep response must not overwrite or re-add recentFolders"
    );
}
