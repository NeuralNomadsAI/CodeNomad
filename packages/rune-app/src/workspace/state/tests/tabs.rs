use super::*;

#[test]
fn closing_uses_visit_order_after_reordering_and_skips_removed_tabs() {
    let mut rt = runtime(draft_state());
    rt.update(|s, tx| {
        for _ in 0..3 {
            new_tab(s, tx);
        }
        select(s, "tab-0", tx);
        select(s, "tab-3", tx);
        select(s, "tab-1", tx);
        super::super::tabs::move_tab(s, "tab-3", "tab-0", false, tx);
        close(s, "tab-0", tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-1");
        close(s, "tab-1", tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-3");
        close(s, "tab-3", tx);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-2");
    });
}

#[test]
fn two_tabs_with_the_same_sidecar_have_independent_activation() {
    let mut s = draft_state();
    let ui = s.workspace.as_mut().unwrap();
    ui.entries = vec![
        entry("tab-0".into(), Tab::SideCar("sidecar".into())),
        entry("tab-1".into(), Tab::SideCar("sidecar".into())),
    ];
    ui.sidecar_activation = Some(("tab-0".into(), true));
    let mut rt = runtime(s);
    rt.update(|s, tx| select(s, "tab-1", tx));
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.active_key(), "tab-1");
    assert_eq!(ui.sidecar_activation, Some(("tab-1".into(), false)));
}

#[test]
fn opening_sidecar_replaces_blank_appends_over_workspace_and_never_bleeds_across_tabs() {
    use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};

    fn fixture_sidecar(id: &str, name: &str) -> SideCar {
        SideCar {
            id: id.into(),
            name: name.into(),
            port: 4000,
            insecure: true,
            prefix_mode: PrefixMode::Strip,
            status: SideCarStatus::Running,
            created_at: "2026-01-01T00:00:00Z".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        }
    }

    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();

    // 1. From Home (active Tab::Blank), opening a SideCar replaces the Blank tab in place.
    let mut s = draft_state();
    s.workspace.as_mut().unwrap().entries = vec![entry("tab-0".into(), Tab::Blank)];
    s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        assert!(super::super::tabs::open_sidecar_in_tab(
            s,
            fixture_sidecar("docs", "Docs"),
            None,
            tx,
        ));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert_eq!(ui.entries.len(), 1);
        assert!(matches!(&ui.entries[0].saved, Tab::SideCar(id) if id == "docs"));
        assert!(crate::preview::is_active_sidecar(&rt.state));
    }

    // 2. Opening a new blank tab or switching away closes the SideCar so it never covers other tabs.
    rt.update(new_tab);
    assert!(!crate::preview::is_active_sidecar(&rt.state));
    assert!(!crate::preview::has_sidecar_preview(&rt.state));
    assert!(matches!(
        rt.state.workspace.as_ref().unwrap().entries[1].saved,
        Tab::Blank
    ));

    // 3. Defense-in-depth: an orphaned active_sidecar on a non-SideCar tab is never shown or synced.
    rt.update(|s, _| {
        s.preview.active_sidecar = Some(crate::preview::SideCarPreview::new(
            fixture_sidecar("docs", "Docs"),
            backend.clone(),
        ));
        s.preview.viewport_bounds = Some([0.0, 40.0, 800.0, 600.0]);
        crate::preview::sync(s);
    });
    assert!(!crate::preview::is_active_sidecar(&rt.state));
    assert!(!rt.state.preview.last_visible_for_test);

    // 4. Opening a SideCar from Settings while on a Workspace tab appends a new SideCar tab.
    rt.update(|s, tx| {
        let ui = s.workspace.as_mut().unwrap();
        ui.entries[1].saved = Tab::Workspace(workspace("sess-1", "/repo"));
        assert!(super::super::tabs::open_sidecar_in_tab(
            s,
            fixture_sidecar("storybook", "Storybook"),
            Some(backend.clone()),
            tx,
        ));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert_eq!(ui.entries.len(), 3);
        assert_eq!(ui.active, 2);
        assert!(matches!(&ui.entries[2].saved, Tab::SideCar(id) if id == "storybook"));
        assert!(crate::preview::is_active_sidecar(&rt.state));
    }

    // 5. Opening a project while on a SideCar tab creates a new tab instead of overwriting it.
    rt.update(|s, tx| {
        assert!(crate::workspace::prepare_open(s, tx));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert_eq!(ui.entries.len(), 4);
        assert_eq!(ui.active, 3);
        assert!(matches!(&ui.entries[2].saved, Tab::SideCar(id) if id == "storybook"));
        assert!(matches!(&ui.entries[3].saved, Tab::Blank));
        assert!(!crate::preview::is_active_sidecar(&rt.state));
    }

    // 6. Clicking the SideCar toolbar close button closes the active SideCar tab itself.
    rt.update(|s, tx| {
        select(s, "tab-2", tx);
        s.preview.active_sidecar = Some(crate::preview::SideCarPreview::new(
            fixture_sidecar("storybook", "Storybook"),
            backend.clone(),
        ));
        crate::preview::close_active(s, tx);
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        assert!(
            !ui.entries
                .iter()
                .any(|e| matches!(&e.saved, Tab::SideCar(id) if id == "storybook")),
            "closing active SideCar must close its tab"
        );
        assert!(!crate::preview::is_active_sidecar(&rt.state));
    }

    // 7. A removal from any stream closes the SideCar's remaining tabs once the host's list
    // drops it; tabs of SideCars it still lists stay.
    rt.update(|s, tx| {
        crate::settings::seed_host_sidecars_for_test(
            s,
            vec![
                fixture_sidecar("docs", "Docs"),
                fixture_sidecar("storybook", "Storybook"),
            ],
        );
        crate::workspace::open_sidecar_tab(s, "storybook", tx);
        assert!(!super::super::tabs::close_unlisted_sidecar_tabs(s, tx));
        crate::settings::apply_sidecar_event(
            s,
            None,
            codenomad_client::transport::WorkspaceEvent::SidecarRemoved { id: "docs".into() },
        );
        assert!(super::super::tabs::close_unlisted_sidecar_tabs(s, tx));
    });
    let ui = rt.state.workspace.as_ref().unwrap();
    assert!(
        !ui.entries
            .iter()
            .any(|e| matches!(&e.saved, Tab::SideCar(id) if id == "docs"))
    );
    assert!(
        ui.entries
            .iter()
            .any(|e| matches!(&e.saved, Tab::SideCar(id) if id == "storybook"))
    );
}

#[test]
fn a_restored_tab_of_a_deleted_sidecar_closes_once_the_host_list_loads() {
    let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9898/").unwrap();
    let mut s = draft_state();
    s.screen.launcher_mut().unwrap().connection = Some(backend);
    s.workspace.as_mut().unwrap().entries = vec![
        entry("tab-0".into(), Tab::Blank),
        entry("tab-1".into(), Tab::SideCar("deleted".into())),
    ];
    s.workspace.as_mut().unwrap().active = 1;
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        // Before a successful read, the tab stays: the SideCar may still exist.
        assert!(!super::super::tabs::close_unlisted_sidecar_tabs(s, tx));
        crate::settings::seed_host_sidecars_for_test(s, Vec::new());
        assert!(super::super::tabs::close_unlisted_sidecar_tabs(s, tx));
    });
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.entries.len(), 1);
    assert_eq!(ui.active_key(), "tab-0");
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn a_recorded_notification_click_returns_to_its_own_project_and_conversation_once() {
    use crate::files::test_http::{Http as Fixture, wait};
    use serde_json::json;
    crate::platform::block_on(async {
        let http = Fixture::new().await;
        let (wake, events) = bounded(1);
        let mut s = draft_state();
        s.screen.launcher_mut().unwrap().connection = Some(http.backend.clone());
        let mut first = workspace("session-first", "");
        first.workspace_id = Some("workspace-first".into());
        let mut second = workspace("session-second", "");
        second.workspace_id = Some("workspace-second".into());
        let ui = s.workspace.as_mut().unwrap();
        ui.entries[0].saved = Tab::Workspace(first);
        ui.entries[0].binding = Some(Backend {
            workspace: "workspace-first".into(),
            session: "session-first".into(),
            ..http.backend.clone()
        });
        ui.entries
            .push(entry("tab-1".into(), Tab::Workspace(second)));
        s.notifications.record();
        let mut other = init();
        other.notifications.record();
        let original = notification_target(&s).unwrap().0;
        assert_eq!(original.backend_url, http.backend.base);
        let mut rt = runtime(s);
        rt.update(|s, tx| {
            let (target, title) = notification_target(s).unwrap();
            s.notifications
                .present(&title, "Question", target.clone(), s.wake.clone());
            other.notifications.present(
                &title,
                "Another window",
                target.clone(),
                other.wake.clone(),
            );
            assert_eq!(s.notifications.recorded()[0].1, "fixture");
            assert_eq!(other.notifications.recorded()[0].2, "Another window");
            select(s, "tab-1", tx);
            assert_eq!(active_session(s), Some("session-second"));
            assert!(owns_notification(s, &target));
            s.screen.launcher_mut().unwrap().pending = true;
            s.wake = std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            });
            s.notifications.simulate_click(0);
            assert!(!crate::shell::notifications::poll(&mut other, tx));
            assert!(!crate::shell::notifications::poll(s, tx));
            assert_eq!(active_session(s), Some("session-second"));
        });
        let project = http.accept().await;
        assert!(project.header.starts_with("GET /api/workspaces HTTP/"));
        project
            .reply(
                200,
                json!([{"id":"workspace-first","location":{"directory":"/fixture"}}]),
            )
            .await;
        let session = http.accept().await;
        assert!(session.header.starts_with(
            "GET /workspaces/workspace-first/instance/api/session/session-first HTTP/"
        ));
        rt.update(|s, tx| {
            assert!(!crate::shell::notifications::poll(s, tx));
            assert_eq!(active_session(s), Some("session-second"));
        });
        session
            .reply(
                200,
                json!({"data":{"id":"session-first","location":{"directory":"/fixture"}}}),
            )
            .await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            assert!(!crate::shell::notifications::poll(s, tx));
            s.screen.launcher_mut().unwrap().pending = false;
            assert!(!crate::shell::notifications::poll(s, tx));
            assert_eq!(active_session(s), Some("session-second"));
        });
        http.accept()
            .await
            .reply(
                200,
                json!([{"id":"workspace-first","location":{"directory":"/fixture"}}]),
            )
            .await;
        http.accept()
            .await
            .reply(
                200,
                json!({"data":{"id":"session-first","location":{"directory":"/fixture"}}}),
            )
            .await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            assert!(crate::shell::notifications::poll(s, tx));
            assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-0");
            assert_eq!(active_session(s), Some("session-first"));
            select(s, "tab-1", tx);
            s.notifications.simulate_click(0);
            assert!(!crate::shell::notifications::poll(s, tx));
            assert_eq!(active_session(s), Some("session-second"));
            s.notifications
                .present("fixture", "Deleted", original.clone(), s.wake.clone());
            s.notifications.simulate_click(1);
            assert!(!crate::shell::notifications::poll(s, tx));
        });
        http.accept()
            .await
            .reply(
                200,
                json!([{"id":"workspace-first","location":{"directory":"/fixture"}}]),
            )
            .await;
        http.accept()
            .await
            .reply(
                404,
                json!({"_tag":"SessionNotFoundError","sessionID":"session-first"}),
            )
            .await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            assert!(!crate::shell::notifications::poll(s, tx));
            assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-1");
            let mut stale = original;
            stale.occurrence += 1;
            s.notifications
                .present("fixture", "Stale", stale, s.wake.clone());
            s.notifications.simulate_click(2);
            assert!(!crate::shell::notifications::poll(s, tx));
            assert_eq!(active_session(s), Some("session-second"));
        });
    });
}

#[test]
fn closing_the_active_tab_supersedes_a_pending_notification_click() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries.push(entry("tab-1".into(), Tab::Blank));
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        let pending = s.notifications.navigation_ticket();
        close(s, "tab-0", tx);
        assert_ne!(s.notifications.navigation_ticket(), pending);
        assert_eq!(s.workspace.as_ref().unwrap().active_key(), "tab-1");
    });
}

#[test]
fn panel_visibility_returns_only_with_its_own_project_tab() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries.push(entry("tab-1".into(), Tab::Blank));
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        s.shell.wanted = [Some([false, true]), None];
        select(s, "tab-1", tx);
        assert_eq!(s.shell.wanted, [None; 2]);
        s.shell.wanted = [Some([true, false]), None];
        select(s, "tab-0", tx);
        assert_eq!(s.shell.wanted, [Some([false, true]), None]);
        select(s, "tab-1", tx);
        assert_eq!(s.shell.wanted, [Some([true, false]), None]);
    });
}

#[test]
fn right_panel_selection_is_specific_to_each_project_occurrence() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("first", ""));
    ui.entries.push(entry(
        "tab-1".into(),
        Tab::Workspace(workspace("second", "")),
    ));
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        assert!(files_tab(s));
        set_files_tab(s, false);
        assert!(!files_tab(s));
        select(s, "tab-1", tx);
        assert!(files_tab(s));
        select(s, "tab-0", tx);
        assert!(!files_tab(s));
        let saved = s.workspace.as_ref().unwrap().snapshot();
        assert!(
            matches!(&saved.tabs[0], Tab::Workspace(w) if w.view.files_mode == Some("workspace"))
        );
        assert!(
            matches!(&saved.tabs[1], Tab::Workspace(w) if w.view.files_mode == Some("workspace"))
        );
    });
}

#[test]
fn opened_project_defaults_to_files_and_unsupported_missions_falls_back_to_files() {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = Ui::new();
    ui.ready = true;
    s.workspace = Some(ui);
    opened(&mut s, &project);

    assert_eq!(right_panel_tab(&s), crate::workspace::RightPanelTab::Files);
    assert!(files_tab(&s));
    let saved = s.workspace.as_ref().unwrap().snapshot();
    assert!(matches!(
        &saved.tabs[0],
        Tab::Workspace(w) if w.view.files_mode == Some("workspace")
    ));

    set_right_panel_tab(&mut s, crate::workspace::RightPanelTab::Missions);
    assert!(!mission_supported(&s));
    assert_eq!(right_panel_tab(&s), crate::workspace::RightPanelTab::Files);

    set_right_panel_tab(&mut s, crate::workspace::RightPanelTab::Status);
    assert_eq!(right_panel_tab(&s), crate::workspace::RightPanelTab::Status);
    assert!(!files_tab(&s));
}

#[test]
fn sidebar_search_and_title_edits_are_kept_only_by_their_origin_tab() {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].project = s.screen.launcher().unwrap().project.clone();
    ui.entries.push(entry("tab-1".into(), Tab::Blank));
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.update(|s, tx| {
        let launcher = s.screen.launcher_mut().unwrap();
        launcher.search = TextEdit::new("alpha");
        launcher.title = TextEdit::new("unsent title");
        launcher.show_title = true;
        launcher.show_search = true;
        launcher.creation_uncertain = true;
        select(s, "tab-1", tx);
        assert!(s.screen.launcher().unwrap().search.text.is_empty());
        assert!(!s.screen.launcher().unwrap().creation_uncertain);
        select(s, "tab-0", tx);
        let launcher = s.screen.launcher_mut().unwrap();
        assert_eq!(launcher.search.text, "alpha");
        assert_eq!(launcher.title.text, "unsent title");
        assert!(launcher.show_title && launcher.show_search);
        assert!(launcher.creation_uncertain);
        assert_eq!(launcher.error, Some("rune.create_error"));
        launcher.creation_uncertain = false;
        launcher.error = None;
        assert!(!s.workspace.as_ref().unwrap().entries[0].creation_uncertain);
        resume(s, tx);
        let launcher = s.screen.launcher().unwrap();
        assert!(!launcher.creation_uncertain);
        assert_eq!(launcher.error, None);
        assert_eq!(launcher.title.text, "unsent title");
    });
}

#[test]
fn a_press_held_on_send_is_cancelled_when_the_pending_selection_binds() {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = Ui::new();
    ui.ready = true;
    let mut saved = workspace("old-session", "Old draft");
    saved
        .drafts
        .insert("new-session".into(), "New draft".into());
    ui.entries[0].saved = Tab::Workspace(saved);
    ui.entries[0].binding = Some(backend("old-session"));
    let (old_commands, old) = bounded(1);
    s.commands = Some(old_commands);
    s.draft = TextEdit::new("Old draft");
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    for _ in 0..8 {
        rt.frame(0.02);
    }
    let (x, y) = rt.find("send").unwrap();
    rt.pointer_down(x, y);
    rt.frame(0.02);
    let (new_commands, new) = bounded(1);
    rt.update(move |s, tx| {
        s.draft = TextEdit::new(bound(s, &backend("new-session")));
        s.commands = Some(new_commands);
        s.renew_scope();
        tx.instant();
    });
    rt.frame(0.02);
    rt.pointer_up(x, y);
    rt.frame(0.02);
    assert!(old.try_recv().is_err() && new.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "New draft");
}

#[test]
fn retry_rebinds_when_the_event_lane_is_gone_even_if_the_command_relay_is_open() {
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let backend = backend("session");
    let launcher = s.screen.launcher_mut().unwrap();
    launcher.connection = Some(backend.clone());
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("session", "keep this draft"));
    ui.entries[0].binding = Some(backend);
    s.workspace = Some(ui);
    s.draft = TextEdit::new("keep this draft");
    s.phase = Phase::Failed;
    let (events, incoming) = bounded(1);
    drop(events);
    s.incoming = Some(incoming);
    let (out, relay) = bounded(1);
    s.commands = Some(out);
    let mut rt = runtime(s);
    rt.update(crate::retry_connection);
    assert!(
        rt.state.screen.launcher().unwrap().pending,
        "retry starts a targeted read"
    );
    assert!(relay.try_recv().is_err());
    assert_eq!(rt.state.draft.text, "keep this draft");
}

#[test]
fn confirmed_missing_selection_does_not_block_future_project_restoration() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("missing", "saved draft"));
    ui.entries[0].binding = Some(backend("missing"));
    s.workspace = Some(ui);
    s.draft = TextEdit::new("unsent latest");
    assert!(!unselect_missing(&mut s, "another"));
    assert!(unselect_missing(&mut s, "missing"));
    let snapshot = s.workspace.as_ref().unwrap().snapshot();
    let saved = crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap();
    let Tab::Workspace(project) = &saved.tabs[0] else {
        panic!("workspace must remain")
    };
    assert_eq!(project.active_session_id, None);
    assert!(!project.drafts.contains_key("missing"));
    assert_eq!(
        project.drafts[crate::workspace::NO_SESSION_DRAFT_ID],
        "unsent latest"
    );
}

#[test]
fn waiting_saved_session_keeps_its_draft_until_native_binding() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("native-session", "été\n日本語🦀"));
    s.workspace = Some(ui);
    capture(&mut s);
    let Tab::Workspace(saved) = &s.workspace.as_ref().unwrap().snapshot().tabs[0] else {
        panic!()
    };
    assert_eq!(saved.drafts["native-session"], "été\n日本語🦀");
    assert!(s.commands.is_none());
}

#[test]
fn files_follow_their_occurrence_through_tab_switches_and_hidden_stream_events() {
    use codenomad_client::{
        files::{Entry as File, EntryKind},
        transport::WorkspaceEvent,
    };
    fn files(s: &State, name: &str) -> crate::files::Ui {
        let mut b = backend("same-session");
        b.workspace = name.into();
        let mut ui = crate::files::Ui::new(b, "/fixture".into(), s.reads.clone(), s.wake.clone());
        ui.tree.activate(true);
        let read = ui.tree.take_refresh().pop().unwrap();
        assert!(ui.tree.complete(
            read,
            Ok(vec![File {
                path: name.into(),
                name: name.into(),
                kind: EntryKind::File,
                absolute_path: None,
                directory_identity: None,
                size: None,
                modified_at: None,
            }]),
            Ok
        ));
        ui.tree.select(name.into());
        ui.activate(false);
        ui
    }
    let mut s = init();
    s.phase = Phase::Ready;
    s.files = Some(files(&s, "alpha"));
    let (out, incoming) = bounded(64);
    s.incoming = Some(incoming);
    let mut ui = Ui::new();
    ui.ready = true;
    let mut other = init();
    other.phase = Phase::Ready;
    other.files = Some(files(&other, "beta"));
    let mut second = entry("tab-1".into(), Tab::Blank);
    second.cache = Some(Cache::take(&mut other));
    ui.entries.push(second);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    rt.update(|s, tx| select(s, "tab-1", tx));
    assert_eq!(
        rt.state.files.as_ref().unwrap().tree.selected(),
        Some("beta")
    );
    out.try_send(crate::transport::Event::Workspace(
        WorkspaceEvent::Stopped {
            workspace_id: "alpha".into(),
            deleted: false,
            temporary_retained: false,
        },
    ))
    .unwrap();
    rt.frame(0.1);
    let active = rt.state.files.as_ref().unwrap();
    assert!(!active.stopped);
    assert_eq!(active.tree.selected(), Some("beta"));
    rt.update(|s, tx| select(s, "tab-0", tx));
    let restored = rt.state.files.as_ref().unwrap();
    assert!(restored.stopped);
    assert_eq!(restored.tree.selected(), Some("alpha"));
    assert_eq!(restored.tree.rows()[0].entry.name, "alpha");
    rt.update(|s, tx| select(s, "tab-1", tx));
    rt.update(|s, tx| close(s, "tab-0", tx));
    assert_eq!(
        rt.state.files.as_ref().unwrap().tree.selected(),
        Some("beta")
    );
}

#[test]
fn two_occurrences_keep_their_drafts_when_the_user_selects_another_tab() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.draft = TextEdit::new("Alpha local");
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(workspace("alpha", "Alpha saved"));
    ui.entries[0].binding = Some(backend("alpha"));
    let mut other = init();
    other.phase = Phase::Ready;
    other.draft = TextEdit::new("Beta\n🦀");
    let mut second = entry(
        "tab-1".into(),
        Tab::Workspace(workspace("beta", "Beta\n🦀")),
    );
    second.binding = Some(backend("beta"));
    second.cache = Some(Cache::take(&mut other));
    ui.entries.push(second);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.frame(0.0);
    rt.update(|s, tx| select(s, "tab-1", tx));
    assert_eq!(rt.state.draft.text, "Beta\n🦀");
    rt.update(|s, tx| select(s, "tab-0", tx));
    assert_eq!(rt.state.draft.text, "Alpha local");
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(alpha) = &snapshot.tabs[0] else {
        panic!()
    };
    let Tab::Workspace(beta) = &snapshot.tabs[1] else {
        panic!()
    };
    assert_eq!(alpha.drafts["alpha"], "Alpha local");
    assert_eq!(beta.drafts["beta"], "Beta\n🦀");
}

#[test]
fn six_tabs_leave_only_the_fresh_draft_when_a_large_recall_is_suspended() {
    use crate::composer::draft::{Attachment, MAX_FILE};
    use crate::transport::{Command, PromptOutcome};
    use std::sync::{Arc, Weak};

    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries.clear();
    let (send, requests) = bounded(1);
    for i in 0..6 {
        let session = format!("session-{i}");
        let fresh = format!("fresh-{i}");
        let mut item = entry(
            format!("tab-{i}"),
            Tab::Workspace(workspace(&session, &fresh)),
        );
        item.binding = Some(backend(&session));
        let mut state = init();
        state.phase = Phase::Ready;
        state.commands = Some(send.clone());
        state.draft = TextEdit::new(&fresh);
        state.composer.picker.set_attachments_supported(true);
        item.cache = Some(Cache::take(&mut state));
        ui.entries.push(item);
    }
    ui.entries[0].cache.take().unwrap().apply(&mut s);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    let mut first: Option<Weak<[u8]>> = None;
    for i in 0..6 {
        rt.update(|s, tx| select(s, &format!("tab-{i}"), tx));
        rt.update(|s, tx| {
            s.draft.replace_text(format!("attempt-{i}"));
            for file in 0..3 {
                let bytes: Arc<[u8]> = Arc::from(vec![i as u8; MAX_FILE]);
                if i == 0 && file == 0 {
                    first = Some(Arc::downgrade(&bytes));
                }
                assert!(s.composer.draft.attach(Attachment::Device {
                    name: format!("file-{file}"),
                    mime: "application/octet-stream".into(),
                    bytes,
                    token: None,
                }));
            }
            crate::composer::send(s, tx, false);
        });
        let Command::Prompt(prompt) = requests.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        rt.update(|s, tx| {
            crate::composer::acknowledge(s, &id, PromptOutcome::Confirmed(id.clone()));
            s.draft.replace_text(format!("fresh-{i}"));
            draft_changed(s, tx);
            assert!(crate::composer::recall::step(s, true, true, tx));
            assert_eq!(s.draft.text, format!("attempt-{i}"));
            assert_eq!(s.composer.draft.inline_usage().1, 3 * MAX_FILE);
        });
    }
    assert!(
        first.unwrap().upgrade().is_none(),
        "inactive recall pinned an evicted payload"
    );
    for i in 0..6 {
        rt.update(|s, tx| select(s, &format!("tab-{i}"), tx));
        assert!(rt.state.composer.recall.is_none());
        assert_eq!(rt.state.draft.text, format!("fresh-{i}"));
        assert!(rt.state.composer.draft.attachments.is_empty());
    }
}

#[test]
fn a_follow_up_waiting_for_the_pipe_stays_with_its_hidden_tab() {
    use crate::transport::Command;
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0] = entry("origin".into(), Tab::Workspace(workspace("ses_origin", "")));
    ui.entries[0].binding = Some(backend("ses_origin"));
    s.workspace = Some(ui);
    s.phase = Phase::Streaming;
    s.draft = TextEdit::new("Follow-up for the origin");
    let (commands, requests) = bounded(1);
    commands.try_send(Command::SyncInbox(1)).unwrap();
    s.commands = Some(commands);
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    rt.update(new_tab);
    assert!(matches!(requests.try_recv(), Ok(Command::SyncInbox(1))));

    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.1, tx);
    });
    let Command::Prompt(prompt) = requests.try_recv().unwrap() else {
        panic!("hidden conversation must submit its own follow-up");
    };
    assert_eq!(prompt.text, "Follow-up for the origin");
    assert!(requests.is_empty());
    assert!(!rt.state.composer.pending());
    let snapshot = rt.state.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(origin) = &snapshot.tabs[0] else {
        panic!("missing origin")
    };
    assert_eq!(
        Some(&origin.view.pending_prompts["ses_origin"].id),
        prompt.id.as_ref()
    );
}

#[test]
fn hidden_tab_drains_events_without_changing_active_conversation() {
    let mut s = init();
    s.phase = Phase::Ready;
    s.draft = TextEdit::new("Active draft");
    let mut ui = Ui::new();
    ui.ready = true;
    let mut other = init();
    other.phase = Phase::Streaming;
    let (out, incoming) = bounded(64);
    other.incoming = Some(incoming);
    out.try_send(crate::transport::Event::Done).unwrap();
    let mut second = entry("tab-1".into(), Tab::Blank);
    second.cache = Some(Cache::take(&mut other));
    ui.entries.push(second);
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.poll = Some(crate::poll);
    rt.frame(0.0);
    assert!(rt.state.phase == Phase::Ready);
    assert_eq!(rt.state.draft.text, "Active draft");
    let hidden = rt.state.workspace.as_mut().unwrap().entries[1]
        .cache
        .take()
        .unwrap();
    let mut scratch = init();
    hidden.apply(&mut scratch);
    assert!(scratch.phase == Phase::Ready);
    assert!(scratch.incoming.as_ref().unwrap().try_recv().is_err());
}

#[test]
fn ba106_authoritative_shell_row_unlocks_the_cached_tab_before_http_settlement() {
    use crate::transport::{Command, Event, PromptOutcome};
    let mut s = draft_state();
    bound(&mut s, &backend("ses_shell"));
    s.show_chat();
    let (sender, commands) = bounded(1);
    let (out, incoming) = bounded(2);
    s.commands = Some(sender);
    s.incoming = Some(incoming);
    s.phase = Phase::Ready;
    s.composer.shell_mode = true;
    s.draft = TextEdit::new("x".repeat(33 * 1024));
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Shell { attempt, .. } = commands.try_recv().unwrap() else {
        panic!("expected shell");
    };
    rt.update(new_tab);
    assert!(tabs::close_blocked(&rt.state, 0));
    out.try_send(Event::ShellObserved {
        id: attempt.clone(),
    })
    .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.0, tx);
        assert!(!tabs::close_blocked(s, 0));
        close(s, "tab-0", tx);
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 1);
    assert!(rt.state.command_receipts.has_for_session("ses_shell"));
    out.try_send(Event::PromptAcknowledged {
        attempted: attempt,
        outcome: PromptOutcome::Unconfirmed,
    })
    .unwrap();
    rt.update(|s, tx| {
        crate::workspace::poll(s, 0.1, tx);
    });
    assert!(!rt.state.command_receipts.has_for_session("ses_shell"));
}
#[test]
fn polling_preserves_the_active_editor_scope_and_tab_switch_expires_it() {
    let mut s = init();
    s.phase = Phase::Ready;
    let mut ui = Ui::new();
    ui.ready = true;
    s.workspace = Some(ui);
    let mut rt = runtime(s);
    rt.poll = Some(crate::poll);
    let scope = rt.state.input_scope.clone();
    for _ in 0..8 {
        rt.frame(0.02);
    }
    assert!(rt.state.current_scope(&scope));
    let (x, y) = rt.find("composer").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.paste("active input");
    rt.frame(0.02);
    assert_eq!(rt.state.draft.text, "active input");
    rt.update(|s, tx| new_tab(s, tx));
    assert!(!rt.state.current_scope(&scope));
    let active = rt.state.draft.text.clone();
    rt.state
        .editor(&scope, crate::screen::Editor::Composer)
        .text
        .push_str("late");
    assert_eq!(rt.state.draft.text, active);
}

#[test]
fn ba106_late_shell_confirmation_preserves_an_independent_oversized_edit_after_rebind() {
    use crate::transport::{Command, PromptOutcome};
    let mut s = draft_state();
    let original = backend("ses_shell");
    bound(&mut s, &original);
    s.show_chat();
    let (sender, commands) = bounded(1);
    s.commands = Some(sender);
    s.phase = Phase::Ready;
    s.composer.shell_mode = true;
    s.draft = TextEdit::new("an earlier shell command");
    let mut rt = runtime(s);
    rt.update(|s, tx| crate::composer::send(s, tx, false));
    let Command::Shell { attempt, .. } = commands.try_recv().unwrap() else {
        panic!("expected shell");
    };
    let independent = "retained text ".repeat(3_000);
    rt.update(|s, tx| {
        crate::composer::settle_pending(s, PromptOutcome::Unconfirmed);
        s.draft = TextEdit::new(&independent);
        draft_changed(s, tx);
        s.draft = TextEdit::new(bound(s, &backend("ses_other")));
        s.draft = TextEdit::new(bound(s, &original));
        crate::composer::observe_shell(s, &attempt);
    });
    assert_eq!(rt.state.draft.text, independent);
    assert!(tabs::close_blocked(&rt.state, 0));
}

#[test]
#[cfg(feature = "test-support")]
fn closing_active_or_cached_tab_keeps_a_draft_after_its_reader_closed() {
    let mut s = init();
    s.phase = Phase::Ready;
    let mut workspace = Ui::new();
    workspace.ready = true;
    let mut other = init();
    other.phase = Phase::Ready;
    let mut second = entry("tab-1".into(), Tab::Blank);
    second.cache = Some(Cache::take(&mut other));
    workspace.entries.push(second);
    s.workspace = Some(workspace);
    let mut files = crate::files::Ui::new(
        backend("draft-session"),
        "/fixture".into(),
        s.reads.clone(),
        s.wake.clone(),
    )
    .with_documents(s.documents.clone(), "tab-0".into());
    files.open("draft.txt".into());
    files.reader.scene(Ok(codenomad_client::files::Preview {
        workspace_id: "fixture".into(),
        path: "draft.txt".into(),
        bytes: b"original".to_vec(),
        version: Some("v1".into()),
    }));
    files.document.online(true);
    files.document.poll(&mut files.reader);
    let scope = files.document.scope();
    files.document.input(scope).replace_text("unsaved");
    files.document.changed(scope);
    files.close_reader();
    s.files = Some(files);
    let mut rt = runtime(s);
    rt.frame(0.0);
    rt.update(|s, tx| close(s, "tab-0", tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 2);
    rt.update(|s, tx| select(s, "tab-1", tx));
    rt.update(|s, tx| close(s, "tab-0", tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().entries.len(), 2);
    rt.update(|s, tx| select(s, "tab-0", tx));
    rt.update(|s, _| s.files.as_mut().unwrap().open("draft.txt".into()));
    assert_eq!(
        rt.state.files.as_ref().unwrap().document.edit().text,
        "unsaved"
    );
}

#[test]
fn move_tab_persists_order_preserves_active_and_aligns_index_shortcuts() {
    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(Workspace {
        folder: "/alpha".into(),
        ..workspace("s-alpha", "")
    });
    ui.entries.push(entry(
        "tab-1".into(),
        Tab::Workspace(Workspace {
            folder: "/beta".into(),
            ..workspace("s-beta", "")
        }),
    ));
    ui.entries.push(entry(
        "tab-2".into(),
        Tab::Workspace(Workspace {
            folder: "/gamma".into(),
            ..workspace("s-gamma", "")
        }),
    ));
    ui.active = 1; // beta is active
    s.workspace = Some(ui);

    let mut rt = runtime(s);
    rt.frame(0.0);

    // Move inactive tab-0 after tab-2 -> order becomes [beta, gamma, alpha], active stays beta (index 0).
    rt.update(|s, tx| {
        assert!(super::super::tabs::move_tab(s, "tab-0", "tab-2", true, tx));
    });
    {
        let ui = rt.state.workspace.as_ref().unwrap();
        let keys: Vec<&str> = ui.entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["tab-1", "tab-2", "tab-0"]);
        assert_eq!(ui.active, 0, "active tab index tracks moved active tab");
        assert_eq!(ui.active_key(), "tab-1");
        let snapshot = ui.snapshot();
        assert_eq!(snapshot.active, Some(0));
        let folders: Vec<&str> = snapshot
            .tabs
            .iter()
            .filter_map(|t| match t {
                Tab::Workspace(w) => Some(w.folder.as_str()),
                Tab::Blank | Tab::SideCar(_) => None,
            })
            .collect();
        assert_eq!(folders, ["/beta", "/gamma", "/alpha"]);
    }

    // Ctrl+1..3 (`select_index`) follows the new visual order: index 2 selects alpha (tab-0).
    rt.update(|s, tx| select_index(s, 2, tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    rt.update(|s, tx| select_index(s, 1, tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-2");

    // No-op move (moving tab-2 before tab-0 when already immediately before it) returns false.
    rt.update(|s, tx| {
        assert!(!super::super::tabs::move_tab(
            s, "tab-2", "tab-0", false, tx
        ));
    });
}

#[test]
fn full_shell_tab_strip_scroll_buttons_and_pointer_drag_reorder_work_end_to_end() {
    use rune_theme_codenomad::tabs::scroll;

    let mut s = init();
    let mut ui = Ui::new();
    ui.ready = true;
    ui.entries[0].saved = Tab::Workspace(Workspace {
        folder: "/repo-00".into(),
        ..workspace("s-0", "")
    });
    for i in 1..10 {
        ui.entries.push(entry(
            format!("tab-{i}"),
            Tab::Workspace(Workspace {
                folder: format!("/repo-long-project-{i:02}"),
                ..workspace(&format!("s-{i}"), "")
            }),
        ));
    }
    ui.active = 0;
    s.workspace = Some(ui);

    let mut rt = rune::Runtime::new(s, crate::view, (640.0, 480.0), rune::Env::new(false, 1.0));
    rt.poll = Some(|s, _, tx| crate::shell::poll(s, tx));
    rt.frame(0.0);
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }

    // Overflowing tabs in 640px shell scroll with an overlay scrollbar (no chevron buttons).
    assert!(
        rt.state.shell.tab_strip.has_overflow(),
        "expected overflowing shell tab bar"
    );
    assert!(
        !rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("project-tabs-scroll-next")
                || e.key.as_deref() == Some("project-tabs-scroll-prev"))
    );

    // Wheel over the overflowing tab strip scrolls horizontally and returns cleanly to 0.
    let scroller = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(scroll::SCROLL_KEY))
        .unwrap();
    let sx = scroller.rect[0] + scroller.rect[2] * 0.5;
    let sy = scroller.rect[1] + scroller.rect[3] * 0.5;
    rt.wheel_event(rune::WheelEvent::new(0.0, -140.0).at(sx, sy));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.shell.tab_strip.scroll_offset() > 50.0);
    rt.wheel_event(rune::WheelEvent::new(0.0, 200.0).at(sx, sy));
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.state.shell.tab_strip.scroll_offset() <= 0.5);

    // Drag tab-0 after tab-1: tab-0 translates with pointer and tab-1 slides left to open the gap.
    let occ0_before = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("occurrence-tab-0"))
        .unwrap()
        .rect;
    let t0 = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("t-tab-0"))
        .unwrap();
    let occ1 = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("occurrence-tab-1"))
        .unwrap();
    rt.pointer_down(t0.rect[0] + t0.rect[2] * 0.5, t0.rect[1] + t0.rect[3] * 0.5);
    rt.pointer_move(
        occ1.rect[0] + occ1.rect[2] - 4.0,
        occ1.rect[1] + occ1.rect[3] * 0.5,
    );
    for _ in 0..12 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.shell.tab_strip.is_dragging(),
        "expected active tab drag state during shell tab drag"
    );
    let occ0_drag = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("occurrence-tab-0"))
        .unwrap()
        .rect;
    assert!(
        occ0_drag[0] > occ0_before[0] + 40.0,
        "expected dragged tab-0 to translate horizontally with pointer"
    );
    rt.pointer_up(
        occ1.rect[0] + occ1.rect[2] - 4.0,
        occ1.rect[1] + occ1.rect[3] * 0.5,
    );
    for _ in 0..4 {
        rt.frame(1.0 / 60.0);
    }
    let ui = rt.state.workspace.as_ref().unwrap();
    assert_eq!(ui.entries[0].key, "tab-1");
    assert_eq!(ui.entries[1].key, "tab-0");
    assert_eq!(ui.active, 1, "active tab-0 stays active at its new index 1");
}

#[test]
fn shell_restored_command_receipt_protects_blank_session() {
    let mut s = draft_state();
    let project = s.workspace.as_ref().unwrap().entries[0]
        .project
        .clone()
        .unwrap();
    let mut snapshot = s.workspace.as_ref().unwrap().snapshot();
    let Tab::Workspace(w) = &mut snapshot.tabs[0] else {
        panic!()
    };
    w.view.pending_commands.insert(
        "msg_hold".into(),
        crate::workspace::SavedCommand {
            session: "ses_hold".into(),
            fingerprint: "a".repeat(64),
            draft_fingerprint: None,
            shell: true,
        },
    );
    let mut ui = Ui::new();
    ui.fixture_hydrate(
        crate::workspace::decode(&crate::workspace::encode(&snapshot).unwrap()).unwrap(),
    );
    ui.fixture_ready();
    s.workspace = Some(ui);
    let l = s.screen.launcher_mut().unwrap();
    l.project = Some(project.clone());
    l.sessions.push(Session {
        id: "ses_hold".into(),
        title: "Blank".into(),
    });
    opened(&mut s, &project);

    assert!(session_cleanup_protected(&s, &project.id, "ses_hold"));
    finish_saved_command(&mut s, "msg_hold", false);
    assert!(!session_cleanup_protected(&s, &project.id, "ses_hold"));
}

#[test]
fn shell_stale_catalogue_cannot_clear_linked_creation_hold() {
    for renewed in [false, true] {
        let mut s = draft_state();
        let entry = &mut s.workspace.as_mut().unwrap().entries[0];
        let l = s.screen.launcher_mut().unwrap();
        l.project = entry.project.clone();
        l.creation_uncertain = true;
        l.creation_uncertain_linked = Some("/linked".into());
        let (out, rx) = bounded(1);
        entry.catalogue = Default::default();
        entry.catalogue.urgent = true;
        entry.catalogue.request = Some((l.catalogue_generation, l.connection_generation, rx));
        if renewed {
            l.connection_generation += 1;
        }
        assert!(
            out.try_send(Some((
                crate::catalog::Sessions {
                    rows: vec![],
                    next: None
                },
                true,
                true,
                vec![],
                None,
            )))
            .is_ok()
        );
        catalogue::poll(&mut s, 1.0, &mut Tx::default());
        let l = s.screen.launcher().unwrap();
        assert_eq!(l.creation_uncertain, renewed);
        assert_eq!(
            l.creation_uncertain_linked.as_deref(),
            renewed.then_some("/linked")
        );
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shell_remote_recent_after_failed_restore_keeps_remote_backend() {
    use crate::launcher::saved_server::{self, Selection};
    use codenomad_client::settings::servers::RemoteServerProfile;

    crate::platform::block_on(async {
        let home = crate::files::test_http::Http::new().await;
        let remote = crate::files::test_http::Http::new().await;
        let mut s = draft_state();
        s.show_launcher();
        let l = s.screen.launcher_mut().unwrap();
        l.connection = Some(home.backend.clone());
        l.server_id = Some("home".into());
        l.project = None;
        saved_server::activate(
            l,
            Some(Selection::fixture_connected(
                RemoteServerProfile {
                    id: "studio".into(),
                    name: "Studio".into(),
                    base_url: remote.backend.base.clone(),
                    skip_tls_verify: false,
                    tls_pin: None,
                    ssh: None,
                    extra: Default::default(),
                },
                remote.backend.clone(),
                "remote".into(),
            )),
        );
        l.error = Some("rune.restore_error");
        let mut saved = workspace("ses_saved", "keep");
        saved.backend_id = Some("studio".into());
        saved.server_id = Some("remote".into());
        s.workspace.as_mut().unwrap().entries[0] = entry("tab-0".into(), Tab::Workspace(saved));

        crate::launcher::choose_project(&mut s, "/srv/other", &mut Tx::default());
        let l = s.screen.launcher().unwrap();
        assert!(l.pending);
        assert_eq!(l.openings.pending()[0].backend.base, remote.backend.base);
    });
}
