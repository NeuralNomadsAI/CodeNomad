use super::super::*;

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn message_actions_guards_unsupported_multi_overrides_and_shadowed_tooltips() {
    use crate::files::test_http::Http as Fixture;
    crate::platform::block_on(async {
        let http = Fixture::new().await;
        let mut s = workspace_state(2);
        let bound = Backend {
            workspace: "header-windows".into(),
            session: "session".into(),
            ..http.backend.clone()
        };
        workspace::bound(&mut s, &bound);
        let mut rt = project_runtime(s);
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

        // Open transcript message action menu blocks tab switching.
        rt.state
            .transcript_display
            .messages
            .fixture_open_menu(Some("m-1"));
        send_key(&mut rt, Key::Command('2'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        rt.state.transcript_display.messages.fixture_open_menu(None);

        // Open prune confirmation modal blocks both tab switching and close-session.
        let preview_task = tokio::spawn({
            let bound = bound.clone();
            async move { bound.preview_message_prune("m-1").await.unwrap() }
        });
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /api/workspaces/header-windows/session-pruning/preview ")
        );
        req.reply(
            200,
            json!({
                "status": "preview",
                "liveMutation": true,
                "revision": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "parts": [{"index": 0, "type": "tool"}]
            }),
        )
        .await;
        let preview = preview_task.await.unwrap();
        let scope = rt.state.input_scope.clone();
        rt.state
            .transcript_display
            .messages
            .fixture_confirmation(&scope, Some(preview));
        send_key(&mut rt, Key::Command('2'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        send_key(&mut rt, Key::Command('w'), primary_mods(true));
        assert!(!rt.state.screen.is_launcher());
        rt.state
            .transcript_display
            .messages
            .fixture_confirmation(&scope, None);

        // History search scope dropdown blocks global shortcuts.
        crate::timeline::search::fixture_scope_open(&mut rt.state, Some(bound.clone()), true);
        send_key(&mut rt, Key::Command(']'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        crate::timeline::search::fixture_scope_open(&mut rt.state, None, false);

        // Multi-binding override with one unsupported key keeps the valid alternative instead of reverting to default.
        settings::fixture_shortcuts(
            &rt.state,
            json!({"instance-next": [{"key": "f8"}, {"key": "AudioVolumeUp"}]}),
        );
        send_key(&mut rt, Key::Command(']'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        send_key(&mut rt, Key::Function(8), Mods::default());
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

        // Return to the bound project tab; Solid's " " Space override is accepted instead of reverting to default.
        send_key(&mut rt, Key::Command('1'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        settings::fixture_shortcuts(
            &rt.state,
            json!({"instance-next": [{"key": " ", "mod": true}]}),
        );
        assert!(
            settings::with_shortcut_label(&rt.state, "Next", "instance-next").contains("Space")
        );
        send_key(&mut rt, Key::Command(']'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        send_key(&mut rt, Key::Command(' '), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 1);

        // Return to the bound project tab and verify session-new / new-instance shadowing hides overridden tooltips.
        send_key(&mut rt, Key::Command('1'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        settings::fixture_shortcuts(
            &rt.state,
            json!({
                "session-new": [{"key": "n", "mod": true}],
                "new-instance": [{"key": "f8"}],
                "close-instance": [{"key": "f8"}]
            }),
        );
        rt.update(|s, _| s.revision += 1);
        settle(&mut rt);
        let help_of = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some(key))
                .and_then(|el| el.help)
                .unwrap()
        };
        assert_eq!(
            help_of(&rt, "c-tab-0"),
            crate::strings::with_locale("en", || {
                crate::strings::t("instanceTab.actions.close.ariaLabel")
            })
        );
        settings::fixture_shortcuts(
            &rt.state,
            json!({"session-new": [{"key": "n", "mod": true}]}),
        );
        rt.update(|s, _| s.revision += 1);
        settle(&mut rt);
        let new_help = help_of(&rt, "project-tabs-new");
        assert!(
            !new_help.contains('('),
            "unexpected shadowed hint: {new_help}"
        );

        // Control-character overrides are invalid and revert to default instead of disabling the shortcut.
        settings::fixture_shortcuts(&rt.state, json!({"close-instance": [{"key": "\u{001b}"}]}));
        assert!(
            settings::with_shortcut_label(&rt.state, "Close", "close-instance").contains('('),
            "control char override must revert to default"
        );

        // Enlarged attachment preview modal blocks tab switching.
        rt.state.transcript_display.pictures.fixture_preview(true);
        send_key(&mut rt, Key::Command('2'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        rt.state.transcript_display.pictures.fixture_preview(false);

        // Remapping new-instance to Ctrl+F opens search when session-search is still active (matching Solid),
        // and runs new-instance once session-search is remapped to Ctrl+G or disabled.
        let tabs_before = rt.state.workspace.as_ref().unwrap().tab_count();
        settings::fixture_shortcuts(
            &rt.state,
            json!({
                "new-instance": [{"key": "f", "mod": true}],
                "close-instance": [{"key": "f", "mod": true}]
            }),
        );
        rt.update(|s, _| s.revision += 1);
        settle(&mut rt);
        assert_eq!(
            help_of(&rt, "c-tab-0"),
            crate::strings::with_locale("en", || {
                crate::strings::t("instanceTab.actions.close.ariaLabel")
            })
        );
        send_key(&mut rt, Key::Command('f'), primary_mods(false));
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tabs_before
        );
        send_key(&mut rt, Key::Escape, Mods::default());

        settings::fixture_shortcuts(
            &rt.state,
            json!({
                "new-instance": [{"key": "f", "mod": true}],
                "session-search": [{"key": "g", "mod": true}]
            }),
        );
        send_key(&mut rt, Key::Command('f'), primary_mods(false));
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tabs_before + 1
        );
        send_key(&mut rt, Key::Command('1'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

        settings::fixture_shortcuts(
            &rt.state,
            json!({"new-instance": [{"key": "f", "mod": true}], "session-search": []}),
        );
        send_key(&mut rt, Key::Command('f'), primary_mods(false));
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tabs_before + 2
        );
        send_key(&mut rt, Key::Command('1'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);

        // Pending message edit also blocks tab switching via global shortcuts.
        rt.state.transcript_display.messages.fixture_set_pending();
        send_key(&mut rt, Key::Command('2'), primary_mods(false));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        rt.state.transcript_display.messages = Default::default();

        // Remapping session-search to a bare letter does not swallow typing while the search input
        // is focused, but keeps priority over new-instance when focus moves outside the input.
        settings::fixture_shortcuts(
            &rt.state,
            json!({"session-search": [{"key": "s"}], "new-instance": [{"key": "s"}]}),
        );
        let tabs_before_search = rt.state.workspace.as_ref().unwrap().tab_count();
        rt.update(|s, tx| {
            let open_ev = KeyEvent {
                key: Key::Text("s".into()),
                mods: Mods::default(),
            };
            assert!(crate::timeline::search::open_key(s, &open_ev, tx));
            assert!(
                !crate::timeline::search::open_key(s, &open_ev, tx),
                "bare text key must not be swallowed while the search query is focused"
            );
            crate::timeline::search::fixture_blur(s);
        });
        send_key(&mut rt, Key::Text("s".into()), Mods::default());
        assert_eq!(
            rt.state.workspace.as_ref().unwrap().tab_count(),
            tabs_before_search
        );
        rt.update(|s, _| {
            crate::timeline::search::close(s);
        });
        settings::fixture_shortcuts(&rt.state, json!({}));

        // Closing and rebinding a session in the same project preserves the Files tree expanded folders
        // and revalidates the tree across the conversation-to-detached handoff.
        let mut files = crate::files::Ui::new(
            bound.clone(),
            "/repo".into(),
            rt.state.reads.clone(),
            rt.state.wake.clone(),
        );
        files.host_width = Some(1200.0);
        files.show(true);
        files.activate(true);
        files.online(true);
        let _ = files.tree.take_refresh();
        files.tree.select("src".into());
        files.tree.toggle("src");
        let _ = files.tree.take_refresh();
        assert!(files.tree.expanded("src"));
        assert_eq!(files.tree.selected(), Some("src"));
        rt.state.files = Some(files);
        crate::git::connected_placed(&mut rt.state, &bound, "wt-a");
        crate::git::fixture_commit_draft(&mut rt.state, Some("wip commit"));
        rt.state.composer.device.choosing = true;
        rt.update(|s, tx| {
            assert!(
                !crate::launcher::close_session(s, tx),
                "close-session must refuse while composer device attachment work is active"
            );
        });
        rt.state.composer.device.choosing = false;
        rt.update(|s, tx| {
            assert!(crate::launcher::close_session(s, tx));
        });
        assert_eq!(
            crate::git::fixture_commit_draft(&mut rt.state, None).as_deref(),
            Some("wip commit")
        );
        assert!(rt.state.files.as_ref().unwrap().tree.expanded("src"));
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("src")
        );
        assert!(
            !rt.state
                .files
                .as_mut()
                .unwrap()
                .tree
                .take_refresh()
                .is_empty(),
            "close-session handoff must revalidate Files tree"
        );
        // Passive file change schedules a wake deadline even when idle in detached mode.
        rt.state.files.as_mut().unwrap().event(
            codenomad_client::transport::WorkspaceEvent::FilesChanged {
                workspace_id: bound.workspace.clone(),
                changes: vec![codenomad_client::transport::DirectoryChange {
                    directory: "/repo".into(),
                    path: "src/new.rs".into(),
                }],
            },
        );
        rt.update(|s, tx| {
            crate::files::poll(s, 1.0, tx);
            assert!(
                s.files.as_ref().unwrap().next_wake().is_some(),
                "detached passive file change must keep a wake deadline"
            );
        });
        // Re-authentication on the same server identity preserves detached Files tree state.
        let attest_old = tokio::spawn({
            let backend = bound.clone();
            async move { backend.attest_server().await.unwrap() }
        });
        http.accept()
            .await
            .reply(200, json!({"apiContract": 1, "serverId": "srv-1"}))
            .await;
        assert_eq!(attest_old.await.unwrap(), "srv-1");
        let mut renewed = Backend::unauthenticated(&http.backend.base).unwrap();
        renewed.workspace = bound.workspace.clone();
        let attest_new = tokio::spawn({
            let backend = renewed.clone();
            async move { backend.attest_server().await.unwrap() }
        });
        http.accept()
            .await
            .reply(200, json!({"apiContract": 1, "serverId": "srv-1"}))
            .await;
        assert_eq!(attest_new.await.unwrap(), "srv-1");
        assert!(!bound.client.same_connection(&renewed.client));
        crate::files::bind(&mut rt.state, &renewed);
        assert!(rt.state.files.as_ref().unwrap().tree.expanded("src"));
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("src")
        );
        // Rebinding a root conversation from detached mode preserves an active commit draft in the browsed worktree.
        crate::git::connected_placed(&mut rt.state, &bound, "root");
        assert_eq!(
            crate::git::fixture_commit_draft(&mut rt.state, None).as_deref(),
            Some("wip commit")
        );
        crate::files::bind(&mut rt.state, &bound);
        assert!(rt.state.files.as_ref().unwrap().tree.expanded("src"));
        assert_eq!(
            rt.state.files.as_ref().unwrap().tree.selected(),
            Some("src")
        );
        // Rebinding a detached Files panel to a live conversation resets online state so
        // the conversation SSE's online(true) revalidates the tree without losing mid-handoff edits.
        rt.state.files.as_mut().unwrap().show(true);
        let _ = rt.state.files.as_mut().unwrap().tree.take_refresh();
        rt.state.files.as_mut().unwrap().online(true);
        assert!(
            !rt.state
                .files
                .as_mut()
                .unwrap()
                .tree
                .take_refresh()
                .is_empty(),
            "conversation stream online(true) must revalidate a rebound detached Files tree"
        );

        // project_opened during a catalogue SSE outage keeps detached Files/Git offline.
        let (watch, _watch_task) = codenomad_client::stream::CatalogueWatch::new(
            http.backend.clone(),
            std::sync::Arc::new(|| {}),
        );
        if let Some(l) = rt.state.screen.launcher_mut() {
            l.connection = Some(http.backend.clone());
            l.catalogue_watch = Some(watch);
            l.workspace_stream_generation = 2;
        }
        rt.state.git.owner = None;
        crate::files::project_opened(&mut rt.state);
        assert_eq!(crate::git::fixture_online(&rt.state), Some(false));
        if let Some(l) = rt.state.screen.launcher_mut() {
            l.catalogue_watch = None;
            l.workspace_stream_generation = 1;
        }

        // WorkspaceEvent::Stopped reaches active Files/Git even while a conversation stream is open.
        let (_stop_tx, stop_rx) = codenomad_client::bounded(1);
        rt.state.incoming = Some(stop_rx);
        assert!(crate::workspace::deliver_detached_events(
            &mut rt.state,
            &[codenomad_client::transport::WorkspaceEvent::Stopped {
                workspace_id: bound.workspace.clone(),
                deleted: false,
                temporary_retained: false,
            }],
        ));
        assert!(rt.state.files.as_ref().unwrap().stopped);
        rt.state.incoming = None;

        // Creating an untitled session whose directory matches the project root under different casing/slashes
        // omits ?directory= and sends the project's canonical root path in the body.
        let canonical_project = Project {
            id: "proj-win".into(),
            path: r"D:\Repo".into(),
            temporary: false,
        };
        let create_task = tokio::spawn({
            let backend = http.backend.clone();
            let project = canonical_project.clone();
            async move {
                backend
                    .create_untitled_session(&project, "d:/repo")
                    .await
                    .unwrap()
            }
        });
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("POST /workspaces/proj-win/instance/api/session "),
            "unexpected query on root match: {}",
            req.header
        );
        assert_eq!(
            req.body["location"]["directory"],
            json!(r"D:\Repo"),
            "expected canonical root path in body: {}",
            req.body
        );
        req.reply(
            200,
            json!({"data":{"id":"s-root","title":"","location":{"directory":r"D:\Repo"}}}),
        )
        .await;
        assert_eq!(create_task.await.unwrap().id, "s-root");

        // Proxy-attested alias worktree slug succeeds in session_directory and bind_created_session
        // without requiring the alias string to match the inventory path verbatim.
        let alias_project = Project {
            id: "proj-alias".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let dir_task = tokio::spawn({
            let backend = http.backend.clone();
            let project = alias_project.clone();
            async move {
                backend
                    .session_directory(&project, "s-alias")
                    .await
                    .unwrap()
            }
        });
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /workspaces/proj-alias/instance/api/session/s-alias ")
        );
        req.reply(
            200,
            json!({
                "data": {
                    "id": "s-alias",
                    "title": "",
                    "location": {"directory": "/alias-wt"},
                    "listWorktreeSlug": "wt-a"
                }
            }),
        )
        .await;
        assert_eq!(dir_task.await.unwrap(), "/alias-wt");
        let bind_task = tokio::spawn({
            let backend = http.backend.clone();
            let project = alias_project.clone();
            async move {
                backend
                    .bind_created_session(&project, "s-new", "/alias-wt")
                    .await
                    .unwrap()
            }
        });
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /workspaces/proj-alias/instance/api/session/s-new ")
        );
        req.reply(
            200,
            json!({
                "data": {
                    "id": "s-new",
                    "title": "",
                    "location": {"directory": "/alias-wt"},
                    "listWorktreeSlug": "wt-a"
                }
            }),
        )
        .await;
        let (_, _, slug) = bind_task.await.unwrap();
        assert_eq!(slug, "wt-a");

        // Refused session-next while launcher is pending does not supersede an active navigation ticket.
        settings::fixture_shortcuts(&rt.state, json!({}));
        let ticket = rt.state.notifications.navigation_ticket();
        if let Some(l) = rt.state.screen.launcher_mut() {
            l.pending = true;
        }
        send_key(&mut rt, Key::Command(']'), primary_mods(true));
        assert_eq!(rt.state.notifications.navigation_ticket(), ticket);
        if let Some(l) = rt.state.screen.launcher_mut() {
            l.pending = false;
        }

        // Closed conversation stream must not be treated as detached by set_detached_online.
        rt.state.show_chat();
        rt.state
            .transcript_display
            .timeline
            .fixture_set_backend(Some(bound.clone()));
        let (closed_tx, closed_rx) = codenomad_client::bounded(1);
        drop(closed_tx);
        rt.state.incoming = Some(closed_rx);
        crate::git::connected_placed(&mut rt.state, &bound, "root");
        crate::git::online(&mut rt.state, false);
        assert!(!crate::workspace::set_detached_online(&mut rt.state, true));
        assert_eq!(crate::git::fixture_online(&rt.state), Some(false));
        rt.state.incoming = None;

        // Remapped session-search to PageUp does not open search while composer has focus.
        settings::fixture_shortcuts(&rt.state, json!({"session-search": [{"key": "PageUp"}]}));
        rt.update(|_, tx| {
            tx.focus("composer", true);
        });
        settle(&mut rt);
        send_key(&mut rt, Key::PageUp, Mods::default());
        assert!(!crate::timeline::search::is_open(&rt.state));

        // Remapped session-search to F8 is blocked while the composer picker overlay is open.
        settings::fixture_shortcuts(&rt.state, json!({"session-search": [{"key": "F8"}]}));
        let s = &mut rt.state;
        s.draft = TextEdit::new("@");
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
        assert!(rt.state.composer.picker.open());
        send_key(&mut rt, Key::Function(8), Mods::default());
        assert!(!crate::timeline::search::is_open(&rt.state));
        rt.state.composer.picker.reset();
        rt.state.draft = TextEdit::new("");

        // Conversation header search toggle tooltip reflects confirmed session-search override,
        // and key repeat does not reopen session-search.
        rt.update(|_, tx| tx.instant());
        settle(&mut rt);
        let search_help = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("history-search-toggle"))
            .and_then(|el| el.help)
            .unwrap_or_default();
        assert!(
            search_help.contains("F8"),
            "expected F8 shortcut in search tooltip: {search_help:?}"
        );
        rt.repeat_key(KeyEvent {
            key: Key::Function(8),
            mods: Mods::default(),
        });
        settle(&mut rt);
        assert!(!crate::timeline::search::is_open(&rt.state));

        // Repeat of a shadowed session-search shortcut is consumed and does not fall through to instance-next.
        settings::fixture_shortcuts(
            &rt.state,
            json!({"instance-next": [{"key": "f", "mod": true}]}),
        );
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        rt.repeat_key(KeyEvent {
            key: Key::Command('f'),
            mods: primary_mods(false),
        });
        settle(&mut rt);
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        assert!(!crate::timeline::search::is_open(&rt.state));

        // Opening search then closing the session closes search so Escape does not hit an invisible search overlay.
        crate::workspace::bound(&mut rt.state, &bound);
        // Trimmed sidebar filter matches sessions even with leading/trailing spaces.
        if let Some(l) = rt.state.screen.launcher_mut() {
            l.sessions = vec![
                Session {
                    id: "s1".into(),
                    title: "Alpha".into(),
                },
                Session {
                    id: "s2".into(),
                    title: "Beta".into(),
                },
            ];
            l.show_search = true;
            l.search = TextEdit::new(" Alpha ");
        }
        assert_eq!(
            crate::shell::sidebar::visible_session_ids(&rt.state),
            vec!["s1".to_string()]
        );
        if let Some(l) = rt.state.screen.launcher_mut() {
            l.show_search = false;
            l.search = TextEdit::new("");
        }
        send_key(&mut rt, Key::Command('f'), primary_mods(false));
        assert!(crate::timeline::search::is_open(&rt.state));
        settings::fixture_shortcuts(&rt.state, json!({}));
        send_key(&mut rt, Key::Command('w'), primary_mods(true));
        assert!(rt.state.screen.is_launcher());
        assert!(!crate::timeline::search::is_open(&rt.state));
        rt.update(|s, tx| {
            let esc = KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            };
            assert!(!crate::timeline::search::close_key(s, &esc, tx));
        });
    });
}
