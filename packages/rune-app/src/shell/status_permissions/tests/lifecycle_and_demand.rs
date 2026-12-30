use super::super::*;
use super::request;
use crate::files::test_http::{Http, wait};
use serde_json::json;
use std::sync::Arc;

#[test]
fn reconnection_remains_unconfirmed_until_the_delayed_get_succeeds() {
    platform::block_on(async {
        let mut http = Http::new().await;
        http.backend.session = "ses_child".into();
        let (wake, events) = bounded::<()>(1);
        let mut s = crate::init();
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        s.status_permissions = Box::new(Permissions {
            backend: Some(http.backend.clone()),
            visible: true,
            online: true,
            expanded: true,
            confirmed: Some(Snapshot {
                mode: Mode::Supervised,
                root: None,
            }),
            ..Permissions::default()
        });
        let poll = |s: &mut State| s.status_permissions.poll(&s.reads, &s.wake);
        s.status_permissions.online(false);
        assert!(s.status_permissions.unconfirmed());
        s.status_permissions.online(true);
        poll(&mut s);
        let delayed = request(&http, "GET").await;
        assert!(s.status_permissions.unconfirmed());
        assert!(!s.status_permissions.available());
        assert!(!poll(&mut s));
        delayed.reply(200, json!({"mode":"supervised"})).await;
        wait(events.recv()).await.unwrap();
        poll(&mut s);
        assert!(!s.status_permissions.unconfirmed());
        assert!(s.status_permissions.available());
    });
}

#[test]
fn demand_honors_effective_status_fallback_and_hides_customized_section() {
    use crate::shell::right_panel_customize::{
        self, CORE_STATUS_SECTION_IDS, RightPanelCustomization, SECTION_PERMISSIONS,
    };
    use rune::{Env, Runtime};

    struct ResetCustomize;
    impl Drop for ResetCustomize {
        fn drop(&mut self) {
            right_panel_customize::reset();
        }
    }

    platform::block_on(async {
        let _reset = ResetCustomize;
        right_panel_customize::reset();
        let http = Http::new().await;
        let mut backend = http.backend.clone();
        backend.session = "ses_child".into();
        let attest_backend = backend.clone();
        let attestation = tokio::spawn(async move { attest_backend.attest_server().await });
        let meta = http.accept().await;
        assert!(meta.header.starts_with("GET /api/meta HTTP/"));
        meta.reply(
            200,
            json!({"serverId":"private", "apiContract":1, "capabilities":["conversation-permissions"]}),
        )
        .await;
        attestation.await.unwrap().unwrap();

        let (wake, events) = bounded::<()>(4);
        let mut s = crate::init();
        s.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        // Without a launcher `opened` does nothing and the tab cannot remember Files.
        s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        s.show_chat();
        s.workspace = Some(crate::workspace::Ui::new());
        crate::workspace::opened(
            &mut s,
            &crate::catalog::Project {
                id: backend.workspace.clone(),
                path: "/repo".into(),
                temporary: false,
            },
        );
        let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(false, 1.0));
        rt.frame(0.0);
        rt.update(|s, tx| {
            crate::shell::toggle_panel(s, 1, tx);
            crate::workspace::set_right_panel_tab(s, crate::workspace::RightPanelTab::Files);
            s.status_permissions.bind(&backend);
            s.status_permissions.online(true);
        });

        // With Files visible and selected, Status -> Permissions is not demanded.
        assert!(!demand(&rt.state));
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(!rt.state.status_permissions.visible);
        http.quiet().await;

        // Hiding the Files tab makes effective_active_tab fall back to Status: demand must become
        // true so initial GET, Reload, and mode switches work.
        let mut cfg = RightPanelCustomization::default();
        assert!(cfg.set_tab_hidden("files", true));
        right_panel_customize::set_for_test(cfg.clone());
        assert!(demand(&rt.state));
        rt.update(|s, tx| {
            assert!(poll(s, tx));
        });
        assert!(rt.state.status_permissions.visible);
        let get = request(&http, "GET").await;
        get.reply(200, json!({"mode":"autonomous"})).await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.available());

        Permissions::change(&mut rt.state, Mode::Supervised);
        let put = request(&http, "PUT").await;
        assert_eq!(put.body, json!({"mode":"supervised"}));
        put.reply(200, json!({"mode":"supervised"})).await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.write.is_none());
        let follow_up = request(&http, "GET").await;
        follow_up.reply(200, json!({"mode":"supervised"})).await;
        wait(events.recv()).await.unwrap();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.status_permissions.available());

        // Hiding the Permissions section itself suppresses polling even while Status is active.
        assert!(cfg.set_section_hidden(&CORE_STATUS_SECTION_IDS, SECTION_PERMISSIONS, true));
        right_panel_customize::set_for_test(cfg);
        assert!(!demand(&rt.state));
        rt.update(|s, tx| {
            s.status_permissions.invalidate(None);
            let _ = poll(s, tx);
        });
        assert!(!rt.state.status_permissions.visible);
        http.quiet().await;
    });
}

#[test]
fn real_teardown_callers_preserve_or_clear_settling_as_contracted() {
    use codenomad_client::transport::{Event, WorkspaceEvent};
    use rune::{Env, Runtime};

    let make_state = |workspace_id: &str| {
        let mut backend = platform::block_on(Backend::connect("http://127.0.0.1:9/", "")).unwrap();
        backend.workspace = workspace_id.into();
        backend.session = "ses_dead".into();
        let project = crate::catalog::Project {
            id: workspace_id.into(),
            path: format!("/Users/alice/work/{workspace_id}"),
            temporary: false,
        };
        let mut s = crate::init();
        s.screen = crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some("srv-perm".into());
            l.projects = vec![project.clone()];
            l.project = Some(project.clone());
        }
        crate::workspace::opened(&mut s, &project);
        crate::workspace::bound(&mut s, &backend);
        s.show_chat();
        s.status_permissions = Box::new(Permissions {
            backend: Some(backend.clone()),
            online: true,
            visible: true,
            expanded: false,
            failed: true,
            checking: Some((Mode::Supervised, WriteIssue::Unconfirmed)),
            ..Permissions::default()
        });
        (s, backend, project)
    };

    // 1. `close_session` -> `clear_conversation_only` keeps `attach(None)` so settling state stays
    //    intact for reconnect/reopen reconciliation.
    let (s, _, _) = make_state("ws-close");
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        assert!(crate::launcher::close_session(s, tx));
    });
    assert!(rt.state.status_permissions.settling());
    assert!(!rt.state.status_permissions.online);

    // 2. `handle_workspace_missing` (via `Event::WorkspaceMissing`) keeps `online(false)` so
    //    browser restore can still reconcile unless restore fails terminally.
    let (mut s, _, _) = make_state("ws-missing");
    let (relay, incoming) = bounded(4);
    s.incoming = Some(incoming);
    relay.try_send(Event::WorkspaceMissing).unwrap();
    assert!(crate::poll_chat(&mut s, 4));
    assert!(s.status_permissions.settling());
    assert!(!s.status_permissions.online);

    // 3. `WorkspaceEvent::Stopped` (via `chat::events::workspace`) clears settling while preserving
    //    the user's `expanded` preference.
    let (mut s, _, _) = make_state("ws-stopped");
    let (relay, incoming) = bounded(4);
    s.incoming = Some(incoming);
    relay
        .try_send(Event::Workspace(WorkspaceEvent::Stopped {
            workspace_id: "ws-stopped".into(),
            deleted: false,
            temporary_retained: false,
        }))
        .unwrap();
    assert!(crate::poll_chat(&mut s, 4));
    assert!(!s.status_permissions.settling());
    assert!(!s.status_permissions.has_backend());
    assert!(!s.status_permissions.expanded);

    // 4. `disconnected::show` ignores unrelated workspaces, clears settling for the stopped
    //    workspace, and lets `disconnected::close_instance` close the dead tab immediately.
    let (s, _, project) = make_state("ws-dead");
    let mut rt = Runtime::new(s, |_, _| rune::el(), (400.0, 300.0), Env::new(false, 1.0));
    rt.update(|s, tx| {
        crate::workspace::new_tab(s, tx);
        let tab_key = crate::workspace::open_tab_for_folder(s, &project.path).unwrap();
        crate::workspace::select(s, &tab_key, tx);
    });
    // Put active tab back into settling state after switching.
    rt.state.status_permissions.online = true;
    rt.state.status_permissions.failed = true;
    rt.state.status_permissions.checking = Some((Mode::Supervised, WriteIssue::Unconfirmed));
    rt.state.status_permissions.expanded = false;
    assert!(rt.state.status_permissions.settling());
    rt.update(|s, tx| {
        crate::launcher::disconnected::show(s, "ws-other".into(), None, None, None, tx);
    });
    assert!(
        rt.state.status_permissions.settling(),
        "unrelated disconnected workspace must not clear active settling state"
    );
    rt.update(|s, tx| {
        let tab_key = crate::workspace::open_tab_for_folder(s, &project.path);
        crate::launcher::disconnected::show(
            s,
            "ws-dead".into(),
            tab_key,
            Some(project.path.clone()),
            None,
            tx,
        );
    });
    assert!(!rt.state.status_permissions.settling());
    assert!(!rt.state.status_permissions.has_backend());
    assert!(!rt.state.status_permissions.expanded);
    rt.update(|s, tx| {
        crate::launcher::disconnected::close_instance(s, tx);
    });
    assert!(
        crate::workspace::open_tab_for_folder(&rt.state, &project.path).is_none(),
        "dead workspace tab must close instead of stalling on status_permissions.settling()"
    );
}
