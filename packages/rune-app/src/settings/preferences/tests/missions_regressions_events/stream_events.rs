use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    missions_regressions::drain_location_catalog_and_depth,
    *,
};
use super::accept_sse_stream;
use crate::settings::{providers::Target, view};
use codenomad_client::stream::{CatalogueChanges, CatalogueWatch};
use std::{cell::Cell, rc::Rc, sync::Arc};

#[test]
fn upstream_error_blocks_depth_reresolution_and_put_until_connected() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let backend_client = backend.client.clone();

        let (wake_tx, wake_rx) = bounded(16);
        let watch_wake: rune::Waker = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        prefs.watch(&watch_wake);
        let mut sse_stream = accept_sse_stream(&listener).await;
        let _ = timeout(Duration::from_secs(2), wake_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let _ = prefs.stream.as_ref().unwrap().take();

        let root = crate::init();
        let shared = root.settings.shared.clone();
        prefs.window_wake = Some(Arc::new(|| {}));
        *shared.borrow_mut() = prefs;
        let target = Target::capture(&root).unwrap();
        {
            let mut prefs = shared.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&target));
            prefs.provider_target = Some(target);
        }
        let window = view::Window::new(shared.clone(), Rc::new(Cell::new(false)));
        let mut rt = rune::Runtime::new(
            window,
            view::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        let exp_a = "1".repeat(64);
        drain_location_catalog_and_depth(
            &listener,
            &mut rt,
            "/repo/wt-a",
            "%2Frepo%2Fwt-a",
            Some(2),
            &exp_a,
            true,
        )
        .await;
        wait_until(|| {
            tick(&mut rt);
            !shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-a"))
        })
        .await;

        // Upstream OpenCode event stream drops while HTTP stays reachable: must invalidate /repo/wt-a,
        // keep depth disabled, and avoid re-resolving or allowing PUT until `connected`.
        let before_err = backend_client.location_revision("captured", Some("session"));
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"error\",\"reason\":\"upstream closed\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| {
            backend_client.location_revision("captured", Some("session")) > before_err
                && !backend_client.workspace_upstream_healthy("captured")
        })
        .await;

        for _ in 0..5 {
            tick(&mut rt);
        }
        assert_eq!(shared.borrow().missions.pinned_directory(), None);
        assert!(shared.borrow().missions.depth_disabled(true, false, None));
        // Even reopening on a stale opener directory must not re-pin while upstream is unhealthy.
        let reopened = Target::capture(&root).unwrap();
        shared
            .borrow_mut()
            .missions
            .capture_opener(Some("/repo/wt-a".into()), Some(&reopened));
        assert_eq!(shared.borrow().missions.pinned_directory(), None);
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "depth must not re-resolve or issue PUT while upstream OpenCode stream is unhealthy"
        );

        // Once upstream reconnects, lookup resolves the moved worktree /repo/wt-b and PUT targets B.
        let before_ok = backend_client.location_revision("captured", Some("session"));
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"connected\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| {
            backend_client.location_revision("captured", Some("session")) > before_ok
                && backend_client.workspace_upstream_healthy("captured")
        })
        .await;

        let exp_b = "2".repeat(64);
        drain_location_catalog_and_depth(
            &listener,
            &mut rt,
            "/repo/wt-b",
            "%2Frepo%2Fwt-b",
            Some(3),
            &exp_b,
            true,
        )
        .await;
        wait_until(|| {
            tick(&mut rt);
            !shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-b"))
        })
        .await;

        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        let put_b = next_request(&listener, &mut rt).await;
        assert_eq!(
            put_b.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(put_b.body["location"]["directory"], json!("/repo/wt-b"));
        assert_eq!(put_b.body["depth"], json!(4));
        assert_eq!(put_b.body["expectation"], json!(exp_b));
        put_b.reply_no_content().await;
    });
}

#[test]
fn mission_catalog_events_refresh_missions_without_touching_providers() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let backend = backend.clone();

        let (watch, task) = CatalogueWatch::new(backend.clone(), Arc::new(|| {}));
        platform::spawn(task);
        let mut sse_stream = accept_sse_stream(&listener).await;
        wait_until(|| watch.generation() == 1).await;
        let _ = watch.take_provider_changes();
        let _ = watch.take_mission_catalog_changes();

        let mut target = Target::fixture(backend.clone(), "captured", Some("session"));
        for event_type in ["agent.updated", "plugin.updated", "models-dev.refreshed"] {
            let frame = format!(
                "data: {{\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{{\"type\":\"{event_type}\",\"data\":{{}}}}}}\n\n"
            );
            sse_stream.socket.write_all(frame.as_bytes()).await.unwrap();

            let mut received = CatalogueChanges::None;
            wait_until(|| {
                let changes = watch.take_mission_catalog_changes();
                if matches!(
                    changes,
                    CatalogueChanges::Workspaces(ref set) if set.contains("captured")
                ) {
                    received = changes;
                    true
                } else {
                    false
                }
            })
            .await;

            let (provider_changes, _, _) = watch.take_provider_changes();
            if event_type == "agent.updated" {
                assert!(
                    matches!(provider_changes, CatalogueChanges::None),
                    "agent.updated must not trigger Providers panel reload"
                );
            } else {
                assert!(
                    matches!(
                        provider_changes,
                        CatalogueChanges::Workspaces(ref set) if set.contains("captured")
                    ),
                    "{event_type} refreshes Providers (Web search / Images) alongside Missions"
                );
            }

            let provider_rev_before = target.revision();
            let catalog_rev_before = target.mission_catalog_revision();
            assert!(target.mission_catalog_catalogue(&received));
            assert_eq!(
                target.revision(),
                provider_rev_before,
                "{event_type} must not bump Target::revision"
            );
            assert_eq!(
                target.mission_catalog_revision(),
                catalog_rev_before.wrapping_add(1),
                "{event_type} must bump Target::mission_catalog_revision"
            );
        }

        // Direct chat path (no CatalogueWatch): WorkspaceEvent::MissionCatalogChanged wakes and bumps only Missions catalog.
        let root = crate::init();
        let woke = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let woke_flag = woke.clone();
        {
            let mut prefs = root.settings.shared.borrow_mut();
            prefs.window_wake = Some(Arc::new(move || {
                woke_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }));
            prefs.provider_target = Some(Target::fixture(backend, "captured", Some("session")));
        }
        let provider_rev_before = root
            .settings
            .shared
            .borrow()
            .provider_target
            .as_ref()
            .unwrap()
            .revision();
        let catalog_rev_before = root
            .settings
            .shared
            .borrow()
            .provider_target
            .as_ref()
            .unwrap()
            .mission_catalog_revision();
        crate::settings::connection_event(
            &root,
            &crate::transport::Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::MissionCatalogChanged {
                    workspace_id: "captured".into(),
                },
            ),
            true,
        );
        assert!(woke.load(std::sync::atomic::Ordering::SeqCst));
        let shared = root.settings.shared.borrow();
        let target = shared.provider_target.as_ref().unwrap();
        assert_eq!(target.revision(), provider_rev_before);
        assert_eq!(
            target.mission_catalog_revision(),
            catalog_rev_before.wrapping_add(1)
        );
        drop(watch);
    });
}

#[test]
fn session_moved_while_preferences_closed_ignores_stale_opener_and_resolves_moved_worktree() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        backend.session_directory = Some("/repo/wt-a".into());
        let backend_client = backend.client.clone();

        let (wake_tx, wake_rx) = bounded(16);
        let watch_wake: rune::Waker = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        prefs.watch(&watch_wake);
        let mut sse_stream = accept_sse_stream(&listener).await;
        let _ = timeout(Duration::from_secs(2), wake_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let _ = prefs.stream.as_ref().unwrap().take();

        // While Preferences is closed, another client moves the session from A to B.
        let before_move = backend_client.location_revision("captured", Some("session"));
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"session\"}}}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| backend_client.location_revision("captured", Some("session")) > before_move)
            .await;

        let root = crate::init();
        let shared = root.settings.shared.clone();
        prefs.window_wake = Some(Arc::new(|| {}));
        *shared.borrow_mut() = prefs;

        // Even though the backend still carries stale session_directory "/repo/wt-a",
        // opener_directory must return None for an active session and capture_opener must refuse stale A.
        assert_eq!(crate::settings::missions::opener_directory(&root), None);
        let target = Target::capture(&root).unwrap();
        {
            let mut prefs = shared.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&target));
            assert_eq!(prefs.missions.pinned_directory(), None);
            prefs.provider_target = Some(target);
        }

        let window = view::Window::new(shared.clone(), Rc::new(Cell::new(false)));
        let mut rt = rune::Runtime::new(
            window,
            view::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Authoritative session lookup resolves moved worktree B; depth GET and PUT must target B only.
        let exp_b = "9".repeat(64);
        drain_location_catalog_and_depth(
            &listener,
            &mut rt,
            "/repo/wt-b",
            "%2Frepo%2Fwt-b",
            Some(2),
            &exp_b,
            true,
        )
        .await;
        wait_until(|| {
            tick(&mut rt);
            !shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-b"))
        })
        .await;

        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        let put_b = next_request(&listener, &mut rt).await;
        assert_eq!(
            put_b.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(put_b.body["location"]["directory"], json!("/repo/wt-b"));
        assert_eq!(put_b.body["depth"], json!(4));
        assert_eq!(put_b.body["expectation"], json!(exp_b));
        put_b.reply_no_content().await;
    });
}

#[test]
fn worktrees_changed_wakes_open_preferences_window_without_manual_tick() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let backend = backend.clone();
        let backend_client = backend.client.clone();

        let (watch, task) = CatalogueWatch::new(backend.clone(), Arc::new(|| {}));
        platform::spawn(task);
        let mut sse_stream = accept_sse_stream(&listener).await;
        wait_until(|| watch.generation() == 1).await;
        let _ = watch.take_provider_changes();
        let _ = watch.take_mission_catalog_changes();

        let mut root = crate::init();
        root.screen =
            crate::screen::Screen::Launcher(Box::new(crate::launcher::Launcher::fixture()));
        root.workspace = Some(crate::workspace::Ui::new());
        let project = crate::catalog::Project {
            id: "captured".into(),
            path: "/repo/wt-a".into(),
            temporary: false,
        };
        crate::workspace::opened(&mut root, &project);
        crate::workspace::bound(&mut root, &backend);
        {
            let launcher = root.screen.launcher_mut().unwrap();
            launcher.connection = Some(backend.clone());
            launcher.project = Some(project);
            launcher.catalogue_watch = Some(watch);
        }

        let wake_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wake_count_cb = wake_count.clone();
        let shared = root.settings.shared.clone();
        prefs.window_wake = Some(Arc::new(move || {
            wake_count_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }));
        *shared.borrow_mut() = prefs;

        let target = Target::capture(&root).unwrap();
        shared.borrow_mut().provider_target = Some(target);
        crate::settings::poll(&mut root, &mut rune::Tx::default());
        let wakes_before = wake_count.load(std::sync::atomic::Ordering::SeqCst);

        // Deliver ONLY workspace.worktreesChanged: settings::poll must detect the Hub location_revision
        // bump via Target::sync_location_state and wake the native Preferences window.
        let before_rev = backend_client.location_revision("captured", Some("session"));
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"workspace.worktreesChanged\",\"workspaceId\":\"captured\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| backend_client.location_revision("captured", Some("session")) > before_rev)
            .await;

        crate::settings::poll(&mut root, &mut rune::Tx::default());
        assert!(
            wake_count.load(std::sync::atomic::Ordering::SeqCst) > wakes_before,
            "workspace.worktreesChanged must wake the open native Preferences window"
        );
    });
}

#[test]
fn direct_mode_reopening_preferences_during_sse_outage_keeps_target_offline_after_http_refresh() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let client_id = backend.client_id.clone();

        let mut root = crate::init();
        let (_out, incoming) = codenomad_client::bounded(4);
        root.incoming = Some(incoming);
        root.conversation_client_id = Some(client_id);
        root.conversation_stream_connected = true;
        root.phase = crate::Phase::Ready;
        prefs.window_wake = Some(Arc::new(|| {}));
        let shared = root.settings.shared.clone();
        *shared.borrow_mut() = prefs;

        // Direct conversation SSE drops while HTTP stays reachable.
        crate::settings::connection_event(&root, &crate::transport::Event::ConnectionLost, true);
        root.conversation_stream_connected = false;
        root.phase = crate::Phase::Reconnecting;
        assert!(shared.borrow().is_transport_lost());

        // Reopen native Preferences during the SSE outage: Target::capture must see offline.
        let target = Target::capture(&root).unwrap();
        assert!(
            !target.online(),
            "direct-mode Target::capture must stay offline while conversation SSE is disconnected"
        );
        shared.borrow_mut().provider_target = Some(target);

        // Even after HTTP config refresh clears transport_lost, target must stay offline (no session/depth requests).
        shared.borrow_mut().refresh();
        let window = view::Window::new(shared.clone(), Rc::new(Cell::new(false)));
        let mut rt = rune::Runtime::new(
            window,
            view::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let (mut saw_meta, mut saw_config, mut saw_state) = (false, false, false);
        while !(saw_meta && saw_config && saw_state) {
            let req = next_request(&listener, &mut rt).await;
            match req.first.as_str() {
                "GET /api/meta HTTP/1.1" => {
                    saw_meta = true;
                    req.reply(200, json!({"capabilities":[]})).await;
                }
                "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" => {
                    saw_config = true;
                    req.reply(200, json!({"settings":{"locale":"en"}})).await;
                }
                "GET /api/storage/state/ui?authoritative=1 HTTP/1.1" => {
                    saw_state = true;
                    req.reply(200, json!({"state":{}})).await;
                }
                other => panic!("unexpected request while SSE offline: {other}"),
            }
        }
        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().is_transport_lost()
        })
        .await;
        assert!(
            !shared.borrow().provider_target.as_ref().unwrap().online(),
            "HTTP refresh must not mark direct-mode Target online while SSE is still down"
        );

        // Open Missions tab while SSE is still down: must NOT issue any session or depth HTTP request.
        click(&mut rt, "settings-missions");
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "Missions must not resolve session or allow depth reads/writes during direct-mode SSE outage"
        );

        // Once SSE reconnects (AgentHint(true)), target becomes online and resolves live location.
        root.conversation_stream_connected = true;
        root.phase = crate::Phase::Ready;
        crate::settings::connection_event(&root, &crate::transport::Event::AgentHint(true), true);
        assert!(shared.borrow().provider_target.as_ref().unwrap().online());
        let req = next_request(&listener, &mut rt).await;
        assert!(
            req.first == "GET /workspaces/captured/instance/api/session/session HTTP/1.1",
            "expected live session lookup after SSE reconnect, got {}",
            req.first
        );
    });
}
