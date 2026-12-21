use super::*;

fn open_chat_tab(
    rt: &mut Runtime<State>,
    backend: &Backend,
    project: &crate::catalog::Project,
    server_id: &str,
    expected_index: usize,
    messages: Vec<crate::history::Row>,
) -> Sender<Event> {
    rt.update(|s, tx| {
        crate::workspace::new_tab(s, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.server_id = Some(server_id.into());
        }
        crate::workspace::opened(s, project);
        s.show_chat();
        let _ = crate::workspace::bound(s, backend);
        s.transcript_display
            .bind(&backend.base, &backend.workspace, &backend.session);
        s.messages = messages;
    });
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().active_index(),
        expected_index
    );
    install_connected_channel(rt, backend.clone())
}

fn select_and_rebind_tab(
    rt: &mut Runtime<State>,
    index: usize,
    backend: &Backend,
    server_id: &str,
) -> Sender<Event> {
    rt.update(|s, tx| {
        crate::workspace::select_index(s, index, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.server_id = Some(server_id.into());
            l.rebind_after_send = None;
        }
        s.show_chat();
        let _ = crate::workspace::bound(s, backend);
    });
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), index);
    install_connected_channel(rt, backend.clone())
}

#[test]
fn auth_loss_and_renew_connection_unbind_same_server_caches_while_preserving_other_servers() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server_a =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-a")
                .await;
        let server_b =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-b")
                .await;
        let mut backend_a = server_a.backend.clone();
        backend_a.session = SESSION_ACTIVE.into();
        backend_a.attest_server().await.unwrap();
        let mut backend_b = server_b.backend.clone();
        backend_b.session = SESSION_ACTIVE.into();
        backend_b.attest_server().await.unwrap();

        let project_a = crate::catalog::Project {
            id: "owned".into(),
            path: "C:/fixture-a".into(),
            temporary: false,
        };
        let project_b = crate::catalog::Project {
            id: "owned".into(),
            path: "C:/fixture-b".into(),
            temporary: false,
        };

        let mut s = init();
        s.phase = Phase::Ready;
        let mut launcher = Launcher::fixture();
        launcher.connection = Some(backend_a.clone());
        launcher.project = Some(project_a.clone());
        launcher.server_id = Some("srv-a".into());
        s.screen = Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        crate::workspace::opened(&mut s, &project_a);
        s.show_chat();
        let _ = crate::workspace::bound(&mut s, &backend_a);
        s.transcript_display
            .bind(&backend_a.base, &backend_a.workspace, &backend_a.session);
        s.messages = prehydrated_messages(&sha_a, &sha_b, &sha_off);
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || view(s, cx)),
            (960.0, 500.0),
            Env::new(false, 1.0),
        );

        let tx_a = install_connected_channel(&mut rt, backend_a.clone());
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Open tab 1 on the same server A (so tab 0 is cached) and tab 2 on distinct server B
        // (so both server A tabs are cached while server B is active).
        server_a.reads.lock().unwrap().clear();
        let _tx_a1 = open_chat_tab(
            &mut rt,
            &backend_a,
            &project_a,
            "srv-a",
            1,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        let _tx_b = open_chat_tab(
            &mut rt,
            &backend_b,
            &project_b,
            "srv-b",
            2,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_b.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Expire cached tab 0 (server A) via workspace::poll while server B is active:
        // server B must stay untouched, while both cached server A tabs (including sibling tab 1
        // hidden inside the taken workspace UI) are revoked on restore in the same turn.
        server_a.reads.lock().unwrap().clear();
        server_b.reads.lock().unwrap().clear();
        tx_a.try_send(Event::authentication_required(backend_a.clone()))
            .unwrap();
        rt.update(|s, tx| {
            assert!(crate::workspace::poll(s, 0.0, tx));
            assert!(!s.screen.launcher().unwrap().authentication_required);
        });
        settle_quiet(&mut rt).await;
        assert!(has_both_visible_enlarge_buttons(&rt));
        assert!(server_b.reads.lock().unwrap().is_empty());

        for tab in [1, 0] {
            rt.update(|s, tx| crate::workspace::select_index(s, tab, tx));
            assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), tab);
            settle_quiet(&mut rt).await;
            assert!(
                server_a.reads.lock().unwrap().is_empty(),
                "cached server A tab {tab} must not issue reads after hidden auth expiry: {:?}",
                server_a.reads.lock().unwrap()
            );
            assert_pictures_unbound(&rt, "cached server A tab after hidden auth expiry");
        }

        // Returning to cached tab 2 (server B) must preserve its live connection and reload cleanly.
        rt.update(|s, tx| crate::workspace::select_index(s, 2, tx));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_b.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Rebind tab 0 and tab 1 on server A, keep tab 1 active (so workspace::poll parks it via
        // Cache::park), then expire cached tab 0: the parked active tab must also be revoked.
        let tx_a2 = select_and_rebind_tab(&mut rt, 0, &backend_a, "srv-a");
        drive_until_both_enlarge(&mut rt).await;
        let _tx_a3 = select_and_rebind_tab(&mut rt, 1, &backend_a, "srv-a");
        drive_until_both_enlarge(&mut rt).await;
        server_a.reads.lock().unwrap().clear();
        tx_a2
            .try_send(Event::authentication_required(backend_a.clone()))
            .unwrap();
        rt.update(|s, tx| {
            assert!(crate::workspace::poll(s, 0.0, tx));
            assert!(
                s.screen
                    .launcher()
                    .is_some_and(|l| l.authentication_required),
                "expiring hidden server A tab while server A is active must require auth"
            );
            if let Some(l) = s.screen.launcher_mut() {
                l.authentication_required = false;
            }
            s.show_chat();
        });
        settle_quiet(&mut rt).await;
        assert!(
            server_a.reads.lock().unwrap().is_empty(),
            "parked active tab on expired server A must not issue reads: {:?}",
            server_a.reads.lock().unwrap()
        );
        assert_pictures_unbound(&rt, "parked active tab on expired server A");

        // Rebind tab 0 on server A, stash it again, then renew server A's connection (new Http client):
        // renew_connection sets rebind_after_send and must unbind cached old-connection reads until rebound.
        let _tx_a4 = select_and_rebind_tab(&mut rt, 0, &backend_a, "srv-a");
        drive_until_both_enlarge(&mut rt).await;
        rt.update(|s, tx| crate::workspace::select_index(s, 2, tx));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);

        let mut renewed_a = Backend::unauthenticated(&server_a.backend.base).unwrap();
        renewed_a.workspace = "owned".into();
        renewed_a.session = SESSION_ACTIVE.into();
        renewed_a.attest_server().await.unwrap();
        server_a.reads.lock().unwrap().clear();
        server_b.reads.lock().unwrap().clear();
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(renewed_a.clone());
                l.server_id = Some("srv-a".into());
            }
            crate::workspace::renew_connection(s);
        });
        assert_pictures_bound_to(
            &rt,
            &backend_b,
            "renew_connection on server A preserves active server B",
        );
        rt.update(|s, tx| crate::workspace::select_index(s, 0, tx));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 0);
        assert_eq!(
            crate::workspace::active_session(&rt.state),
            Some(SESSION_ACTIVE),
            "cached tab must keep its recorded active session across renew_connection"
        );
        assert!(!rt.state.screen.is_launcher());
        assert_eq!(
            rt.state
                .screen
                .launcher()
                .and_then(|l| l.rebind_after_send.as_deref()),
            Some(SESSION_ACTIVE),
            "renew_connection must defer rebind on cached tab with an active session"
        );
        settle_quiet(&mut rt).await;
        assert!(
            server_a.reads.lock().unwrap().is_empty(),
            "renewed cached tab waiting on rebind_after_send must not read via old connection: {:?}",
            server_a.reads.lock().unwrap()
        );
        assert!(server_b.reads.lock().unwrap().is_empty());
        assert_pictures_unbound(&rt, "renewed cached tab waiting on rebind_after_send");

        // Harness completes the deferred rebind on the renewed server A connection.
        let _tx_renewed = select_and_rebind_tab(&mut rt, 0, &renewed_a, "srv-a");
        drive_until_both_enlarge(&mut rt).await;
        assert_eq!(
            crate::workspace::active_session(&rt.state),
            Some(SESSION_ACTIVE)
        );
        assert_pictures_bound_to(&rt, &renewed_a, "rebound tab 0 on renewed server A");
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
        assert!(
            server_b.reads.lock().unwrap().is_empty(),
            "rebind on renewed server A must not issue reads to server B: {:?}",
            server_b.reads.lock().unwrap()
        );
    });
}

#[test]
fn catalogue_stopped_unbinds_active_tab_only_for_exact_workspace_and_connection() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server_a =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-a")
                .await;
        let server_b =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-b")
                .await;
        let (mut rt, events_tx, target) = build_chat_runtime(
            &server_a.backend,
            None,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );

        events_tx
            .try_send(Event::Connected(target.clone()))
            .unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
        server_a.reads.lock().unwrap().clear();

        let snapshot = BoundMediaSnapshot::capture(&rt, &target, "initial server A bind");

        // Different workspace on the same server must not disturb active workspace media.
        rt.update(|s, _| {
            let _ = crate::workspace::deliver_detached_events(
                s,
                &[WorkspaceEvent::Stopped {
                    workspace_id: "other-workspace".into(),
                    deleted: false,
                    temporary_retained: false,
                }],
            );
        });
        settle_quiet(&mut rt).await;
        snapshot.assert_unchanged(&rt, &target, "different-workspace Stopped");
        assert!(server_a.reads.lock().unwrap().is_empty());
        assert!(server_b.reads.lock().unwrap().is_empty());

        // Same workspace ID on a different server connection must not disturb server A's media
        // even when detached Git/status/agent panels match the workspace ID.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(server_b.backend.clone());
            }
            let _ = crate::workspace::deliver_detached_events(
                s,
                &[WorkspaceEvent::Stopped {
                    workspace_id: "owned".into(),
                    deleted: false,
                    temporary_retained: false,
                }],
            );
        });
        settle_quiet(&mut rt).await;
        snapshot.assert_unchanged(&rt, &target, "different-server Stopped");
        assert!(server_a.reads.lock().unwrap().is_empty());
        assert!(server_b.reads.lock().unwrap().is_empty());

        // Exact workspace + connection Stopped via catalogue must unbind active tab immediately.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(target.clone());
            }
            assert!(crate::workspace::deliver_detached_events(
                s,
                &[WorkspaceEvent::Stopped {
                    workspace_id: "owned".into(),
                    deleted: false,
                    temporary_retained: false,
                }],
            ));
        });
        settle_quiet(&mut rt).await;
        assert!(
            server_a.reads.lock().unwrap().is_empty(),
            "catalogue Stopped on active workspace must not rearm reads: {:?}",
            server_a.reads.lock().unwrap()
        );
        assert!(server_b.reads.lock().unwrap().is_empty());
        assert_ne!(
            rt.state.transcript_display.pictures.bind_gen(),
            snapshot.bind_gen,
            "exact catalogue Stopped must advance pictures bind_gen"
        );
        assert_pictures_unbound(&rt, "exact catalogue Stopped");

        drop(events_tx);
        let _events_tx = install_connected_channel(&mut rt, target.clone());
        drive_until_both_enlarge(&mut rt).await;
        assert_pictures_bound_to(&rt, &target, "rebound after exact catalogue Stopped");
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
        assert!(server_b.reads.lock().unwrap().is_empty());
    });
}
