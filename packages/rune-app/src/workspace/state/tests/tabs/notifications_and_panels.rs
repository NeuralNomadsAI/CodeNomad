use super::super::*;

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
    crate::shell::right_panel_customize::reset();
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
        assert!(!files_tab(s));
        set_files_tab(s, true);
        assert!(files_tab(s));
        select(s, "tab-1", tx);
        assert!(!files_tab(s));
        select(s, "tab-0", tx);
        assert!(files_tab(s));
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
fn opened_project_defaults_to_first_visible_tab_and_unsupported_missions_falls_back() {
    crate::shell::right_panel_customize::reset();
    let mut s = init();
    crate::gallery::shell::fixture(&mut s);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = Ui::new();
    ui.ready = true;
    s.workspace = Some(ui);
    opened(&mut s, &project);

    assert_eq!(right_panel_tab(&s), crate::workspace::RightPanelTab::Status);
    assert!(!files_tab(&s));
    let saved = s.workspace.as_ref().unwrap().snapshot();
    assert!(matches!(
        &saved.tabs[0],
        Tab::Workspace(w) if w.view.files_mode == Some("workspace")
    ));

    set_right_panel_tab(&mut s, crate::workspace::RightPanelTab::Missions);
    assert!(!mission_supported(&s));
    assert_eq!(right_panel_tab(&s), crate::workspace::RightPanelTab::Status);

    crate::shell::right_panel_customize::reset();
    crate::shell::right_panel_customize::set_for_test(
        crate::shell::right_panel_customize::RightPanelCustomization::parse(
            r#"{"tabOrder":["files","status"]}"#,
        ),
    );
    let mut fresh = init();
    crate::gallery::shell::fixture(&mut fresh);
    let project = fresh.screen.launcher().unwrap().project.clone().unwrap();
    let mut ui = Ui::new();
    ui.ready = true;
    fresh.workspace = Some(ui);
    opened(&mut fresh, &project);
    assert_eq!(
        right_panel_tab(&fresh),
        crate::workspace::RightPanelTab::Files
    );
    assert!(files_tab(&fresh));

    set_right_panel_tab(&mut fresh, crate::workspace::RightPanelTab::Status);
    assert_eq!(
        right_panel_tab(&fresh),
        crate::workspace::RightPanelTab::Status
    );
    assert!(!files_tab(&fresh));
    crate::shell::right_panel_customize::reset();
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
