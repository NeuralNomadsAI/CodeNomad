use super::super::{SavedOpenFile, ViewState};
use super::*;
use crate::{
    files::{document::store::Store as FileStore, test_http::Http},
    preview::persistence::{SavedSession, encode as encode_preview_history, history_key},
};
use codenomad_client::previews::BrowserHistory;
use rune::{Env, Runtime};

fn saved_tab(
    session_id: Option<&str>,
    open_file: Option<SavedOpenFile>,
    preview_open: bool,
) -> Snapshot {
    Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![Tab::Workspace(Workspace {
            backend_id: None,
            server_id: None,
            folder: "/private".into(),
            project_name: None,
            temporary: false,
            occurrence: 0,
            workspace_id: Some("owned".into()),
            active_session_id: session_id.map(str::to_owned),
            drafts: Default::default(),
            attachment_drafts: Default::default(),
            attachment_parts: Default::default(),
            view: ViewState {
                preview_open,
                open_file,
                ..ViewState::default()
            },
        })],
        active: Some(0),
    }
}

#[test]
fn restoring_tab_reopens_markdown_scroll_and_web_preview_history() {
    let http = Http::attested("restore-server", &[]);
    let expected_file = SavedOpenFile {
        directory: "/private".into(),
        path: "guide.md".into(),
        source: false,
        session_preview: false,
        scroll_y: 280,
    };
    let mut rt = crate::platform::block_on(async {
        let mut backend = http.backend.clone();
        backend.session = "ses_restore".into();

        let mut history = BrowserHistory::new("http://localhost:4173/one");
        history.visit("http://localhost:4173/two");
        history.visit("http://localhost:4173/three");
        assert_eq!(history.back(), Some("http://localhost:4173/two"));
        let history_bytes = encode_preview_history(&[SavedSession {
            session_id: history_key(&backend.session, Some(&(&backend).into())).unwrap(),
            entries: history.urls(),
            index: history.index(),
            updated_at: 100,
        }]);

        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
        let mut ui = Ui::new();
        ui.hydrate(saved_tab(
            Some("ses_restore"),
            Some(expected_file.clone()),
            true,
        ));
        ui.mark_ready();
        s.workspace = Some(ui);
        s.preview.hydrate_history(&history_bytes);
        s.files = Some(http.ui(FileStore::default(), "restore-tab"));

        // Before session bind, capture must preserve pending restore state and restore must wait.
        capture_files_mode(&mut s);
        restore_files_mode(&mut s);
        assert!(s.files.as_ref().unwrap().reader.target().is_none());
        let Tab::Workspace(saved) = s.workspace.as_ref().unwrap().fixture_tab_saved(0).unwrap()
        else {
            panic!("expected workspace tab");
        };
        assert_eq!(saved.view.open_file.as_ref(), Some(&expected_file));
        assert!(saved.view.preview_open);

        // Once the saved session binds, restore_files_mode opens the Markdown document + scroll.
        let _ = bound(&mut s, &backend);
        restore_files_mode(&mut s);
        let files = s.files.as_ref().unwrap();
        let target = files
            .reader
            .target()
            .expect("restored file must open after bind");
        assert_eq!(target.directory, "/private");
        assert_eq!(target.path, "guide.md");
        assert!(!files.presentation.source);
        assert!(!files.session_preview());
        assert_eq!(files.presentation.rendered_scroll.scroll_y(), 280.0);

        // Showing chat and polling workspace reopens the web preview with hydrated URL & history.
        s.show_chat();
        let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(true, 1.0));
        rt.update(|s, tx| {
            assert!(poll(s, 1.0, tx));
        });
        let tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        assert!(crate::preview::is_open_for_session(
            &rt.state,
            "ses_restore",
            &tab_key
        ));
        let page = crate::preview::PreviewKey::new(&*tab_key, "ses_restore");
        let entry = &rt.state.preview.sessions[&page];
        assert_eq!(entry.target_url, "http://localhost:4173/two");
        assert!(entry.history.can_back());
        assert!(entry.history.can_forward());

        // Subsequent capture keeps both surfaces recorded accurately.
        capture_files_mode(&mut rt.state);
        let Tab::Workspace(saved) = rt
            .state
            .workspace
            .as_ref()
            .unwrap()
            .fixture_tab_saved(0)
            .unwrap()
        else {
            panic!("expected workspace tab");
        };
        assert!(saved.view.preview_open);
        assert_eq!(saved.view.open_file.as_ref(), Some(&expected_file));
        rt
    });

    // Quitting closes the preview but leaves it recorded as open for the next launch.
    rt.update(|s, tx| {
        crate::lifecycle::close_previews(s);
        crate::workspace::finish(s, tx);
    });
    let ui = rt.state.workspace.as_ref().unwrap();
    let key = ui.active_key().to_owned();
    let Tab::Workspace(saved) = ui.fixture_tab_saved(0).unwrap() else {
        panic!("expected workspace tab");
    };
    assert!(saved.view.preview_open);
    assert_eq!(saved.view.open_file.as_ref(), Some(&expected_file));
    assert!(!crate::preview::is_open_for_session(
        &rt.state,
        "ses_restore",
        &key
    ));
}

#[test]
fn source_mode_restores_scroll_and_manual_session_switch_cancels_pending_restore() {
    crate::platform::block_on(async {
        let http = Http::new().await;

        // Without an active session, a workspace file restores immediately in source mode.
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let mut ui = Ui::new();
        ui.hydrate(saved_tab(
            None,
            Some(SavedOpenFile {
                directory: "/private".into(),
                path: "notes.md".into(),
                source: true,
                session_preview: false,
                scroll_y: 410,
            }),
            false,
        ));
        ui.mark_ready();
        s.workspace = Some(ui);
        s.files = Some(http.ui(FileStore::default(), "source-restore"));
        restore_files_mode(&mut s);
        let files = s.files.as_ref().unwrap();
        assert!(files.presentation.source);
        assert_eq!(files.document.source_viewport().captured_scroll()[1], 410.0);

        // Manually binding another session before restoration finishes cancels pending restores.
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let mut ui = Ui::new();
        ui.hydrate(saved_tab(
            Some("ses_old"),
            Some(SavedOpenFile {
                directory: "/private".into(),
                path: "guide.md".into(),
                source: false,
                session_preview: true,
                scroll_y: 120,
            }),
            true,
        ));
        ui.mark_ready();
        s.workspace = Some(ui);
        s.files = Some(http.ui(FileStore::default(), "cancel-restore"));

        let mut other = http.backend.clone();
        other.session = "ses_other".into();
        let _ = bound(&mut s, &other);
        restore_files_mode(&mut s);
        assert!(s.files.as_ref().unwrap().reader.target().is_none());
        s.show_chat();
        let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(true, 1.0));
        rt.update(|s, tx| {
            let _ = poll(s, 1.0, tx);
        });
        let tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        assert!(!crate::preview::is_open_for_session(
            &rt.state,
            "ses_other",
            &tab_key
        ));
        assert!(!crate::preview::is_open_for_session(
            &rt.state, "ses_old", &tab_key
        ));
    });
}

#[test]
fn scroll_capture_debounces_active_scroll_and_flushes_on_boundary() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        let mut ui = Ui::new();
        ui.hydrate(saved_tab(None, None, false));
        ui.mark_ready();
        s.workspace = Some(ui);
        let mut files = http.ui(FileStore::default(), "scroll-debounce");
        files.open("guide.md".into());
        s.files = Some(files);

        let mut rt = Runtime::new(s, |_, _| rune::el(), (800.0, 600.0), Env::new(true, 1.0));
        // Initial open captures immediately.
        rt.update(|s, tx| poll_surface_capture(s, 1.0, tx));
        let rev_after_open = rt.state.workspace.as_ref().unwrap().workspace_revision();
        let saved_scroll = |state: &State| {
            let Tab::Workspace(saved) = state
                .workspace
                .as_ref()
                .unwrap()
                .fixture_tab_saved(0)
                .unwrap()
            else {
                panic!("expected workspace tab");
            };
            saved.view.open_file.as_ref().unwrap().scroll_y
        };
        assert_eq!(saved_scroll(&rt.state), 0);

        // Active scrolling must not bump workspace revision on every frame.
        rt.update(|s, tx| {
            s.files
                .as_mut()
                .unwrap()
                .presentation
                .rendered_scroll
                .set_for_remount(120.0);
            poll_surface_capture(s, 1.1, tx);
            s.files
                .as_mut()
                .unwrap()
                .presentation
                .rendered_scroll
                .set_for_remount(240.0);
            poll_surface_capture(s, 1.5, tx);
            poll_surface_capture(s, 3.0, tx);
        });
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().workspace_revision(),
            rev_after_open
        );
        assert_eq!(saved_scroll(&rt.state), 0);

        // Once the settle window (2.0 s from last scroll at 1.5) elapses, scroll commits once.
        rt.update(|s, tx| poll_surface_capture(s, 3.5, tx));
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().workspace_revision(),
            rev_after_open + 1
        );
        assert_eq!(saved_scroll(&rt.state), 240);

        // Tab-switch / exit boundary flushes scroll immediately without waiting for debounce.
        rt.update(|s, _| {
            s.files
                .as_mut()
                .unwrap()
                .presentation
                .rendered_scroll
                .set_for_remount(510.0);
            capture_files_mode(s);
        });
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().workspace_revision(),
            rev_after_open + 2
        );
        assert_eq!(saved_scroll(&rt.state), 510);
    });
}

#[test]
fn a_restored_tab_refused_for_an_outdated_opencode_comes_back_by_itself() {
    let http = Http::attested("restore-server", &[]);
    crate::platform::block_on(async {
        let mut s = crate::init();
        s.screen = crate::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        let (wake, woken) = crate::files::test_http::wake_channel();
        let l = s.screen.launcher_mut().unwrap();
        l.wake = wake;
        l.connection = Some(http.backend.clone());
        l.server_id = Some("restore-server".into());
        let mut ui = Ui::new();
        let mut snapshot = saved_tab(None, None, false);
        // Without a local server, a tab comes back only on the server it names.
        if let Tab::Workspace(saved) = &mut snapshot.tabs[0] {
            saved.backend_id = Some("external".into());
            saved.server_id = Some("restore-server".into());
        }
        ui.hydrate(snapshot);
        ui.mark_ready();
        s.workspace = Some(ui);

        resume(&mut s, &mut rune::Tx::default());
        let first = http.accept().await;
        assert!(
            first.header.starts_with("POST /api/workspaces "),
            "{}",
            first.header
        );
        first
            .reply(
                426,
                serde_json::json!({"error": "opencode_update_required",
                    "actualVersion": "2.4.2", "minimumVersion": "2.6.7"}),
            )
            .await;
        let timeout = std::time::Duration::from_secs(3);
        crate::files::test_http::wait_woken(&woken, timeout, "the refusal", || {
            let _ = crate::launcher::poll(&mut s, &mut rune::Tx::default());
            !s.screen.launcher().unwrap().pending
        });

        // The old service is read, then the restarted one: nothing to click.
        for (service, daemon) in [("restart_required", "2.4.2"), ("ready", "2.6.7")] {
            let status = http.accept().await;
            assert!(
                status
                    .header
                    .starts_with("GET /api/opencode/update?local=1 "),
                "{}",
                status.header
            );
            while woken.try_recv().is_ok() {}
            status
                .reply(
                    200,
                    serde_json::json!({"state": "ready", "serviceState": service,
                        "currentVersion": "2.6.7", "daemonVersion": daemon}),
                )
                .await;
            if service == "restart_required" {
                woken.recv_timeout(timeout).unwrap();
                let _ = crate::launcher::poll(&mut s, &mut rune::Tx::default());
                crate::shell::notifications::focus_changed(&mut s, true, &mut rune::Tx::default());
            }
        }
        crate::files::test_http::wait_woken(&woken, timeout, "the retry", || {
            let _ = crate::launcher::poll(&mut s, &mut rune::Tx::default());
            s.screen.launcher().unwrap().pending
        });
        let second = http.accept().await;
        assert!(
            second.header.starts_with("POST /api/workspaces "),
            "{}",
            second.header
        );
    });
}
