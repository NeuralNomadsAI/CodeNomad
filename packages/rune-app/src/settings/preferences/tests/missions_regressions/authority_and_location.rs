use super::super::{
    missions::{click, click_option, make_window, next_request, settle_meta, tick},
    *,
};
use super::{depth_snapshot_json, drain_location_catalog_and_depth};
use crate::settings::{providers::Target, view};
use codenomad_client::transport::{Event, WorkspaceEvent};
use std::{cell::Cell, rc::Rc, sync::Arc};

#[test]
fn missions_session_moved_and_rebind_invalidate_pinned_directory_and_retarget_writes() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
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

        let exp_a = "a".repeat(64);
        let exp_b = "b".repeat(64);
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
            shared.borrow().missions.pinned_directory() == Some("/repo/wt-a")
                && !shared
                    .borrow()
                    .missions
                    .depth_disabled(true, true, Some("/repo/wt-a"))
        })
        .await;

        // session.moved invalidates pinned_directory and pending choices until re-resolved.
        crate::settings::connection_event(
            &root,
            &Event::Workspace(WorkspaceEvent::SessionMoved {
                workspace_id: "captured".into(),
                session_id: "session".into(),
            }),
            true,
        );
        tick(&mut rt);
        assert_eq!(shared.borrow().missions.pinned_directory(), None);
        assert!(shared.borrow().missions.depth_disabled(true, true, None));

        // While session resolution is in flight, no PUT can be sent to the old worktree.
        let session_req = next_request(&listener, &mut rt).await;
        assert_eq!(
            session_req.first,
            "GET /workspaces/captured/instance/api/session/session HTTP/1.1"
        );
        shared
            .borrow_mut()
            .missions
            .choose_depth("4".into(), true, true, None);
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(80), listener.accept())
                .await
                .is_err(),
            "depth PUT must not target old worktree while location is resolving"
        );

        // Session resolves to /repo/wt-b -> catalog and depth must retarget /repo/wt-b.
        session_req
            .reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/repo/wt-b"}}}),
            )
            .await;
        drain_location_catalog_and_depth(
            &listener,
            &mut rt,
            "/repo/wt-b",
            "%2Frepo%2Fwt-b",
            Some(1),
            &exp_b,
            false,
        )
        .await;
        wait_until(|| {
            tick(&mut rt);
            shared.borrow().missions.pinned_directory() == Some("/repo/wt-b")
                && !shared
                    .borrow()
                    .missions
                    .depth_disabled(true, true, Some("/repo/wt-b"))
        })
        .await;

        // Writing depth now targets /repo/wt-b with exp_b.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let put = next_request(&listener, &mut rt).await;
        assert_eq!(
            put.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(
            put.body,
            json!({
                "location": { "directory": "/repo/wt-b" },
                "depth": 4,
                "expectation": exp_b
            })
        );
        put.reply_no_content().await;
        let refresh_b = next_request(&listener, &mut rt).await;
        assert_eq!(
            refresh_b.first,
            "GET /api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-b HTTP/1.1"
        );
        let exp_b2 = "c".repeat(64);
        refresh_b
            .reply(200, depth_snapshot_json("/repo/wt-b", Some(4), &exp_b2))
            .await;
        wait_until(|| {
            tick(&mut rt);
            !shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-b"))
        })
        .await;

        // Same-address rebind must also clear pinned_directory and disallow writes until re-resolved.
        shared.borrow_mut().missions.rebind(true);
        assert_eq!(shared.borrow().missions.pinned_directory(), None);
        assert!(shared.borrow().missions.depth_disabled(true, true, None));
        assert!(
            shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-b"))
        );
    });
}

#[test]
fn missions_patch_and_depth_put_check_shared_authority_and_attestation_before_send() {
    platform::block_on(async {
        // 1. require_authentication revokes Preferences::authority right before Missions PATCH.
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        let (release_patch, patch_gate) = bounded(1);
        shared.borrow_mut().missions.set_pre_patch_gate(patch_gate);
        click(&mut rt, "mission-delete-sessions");
        tick(&mut rt);
        shared.borrow_mut().require_authentication();
        release_patch.send(()).await.unwrap();
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "Missions PATCH must abort before sending once require_authentication revokes authority"
        );

        // 2. require_authentication revokes Preferences::authority right before subagent-depth PUT.
        let (listener2, mut prefs2) = fixture().await;
        let backend2 = prefs2.backend.as_mut().unwrap();
        backend2.workspace = "captured".into();
        backend2.session = "session".into();
        let root2 = crate::init();
        let shared2 = root2.settings.shared.clone();
        prefs2.window_wake = Some(Arc::new(|| {}));
        *shared2.borrow_mut() = prefs2;
        let target2 = Target::capture(&root2).unwrap();
        {
            let mut prefs = shared2.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&target2));
            prefs.provider_target = Some(target2);
        }
        let window2 = view::Window::new(shared2.clone(), Rc::new(Cell::new(false)));
        let mut rt2 = rune::Runtime::new(
            window2,
            view::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt2.frame(0.0);
        settle_meta(&listener2, &mut rt2).await;
        click(&mut rt2, "settings-missions");
        tick(&mut rt2);
        let exp = "d".repeat(64);
        drain_location_catalog_and_depth(
            &listener2,
            &mut rt2,
            "/repo/wt-a",
            "%2Frepo%2Fwt-a",
            Some(2),
            &exp,
            true,
        )
        .await;
        wait_until(|| {
            tick(&mut rt2);
            !shared2
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-a"))
        })
        .await;

        let (release_put, put_gate) = bounded(1);
        shared2
            .borrow_mut()
            .missions
            .set_pre_depth_put_gate(put_gate);
        click(&mut rt2, "mission-subagent-depth-trigger");
        click_option(&mut rt2, "mission-subagent-depth", "4");
        tick(&mut rt2);
        shared2.borrow_mut().require_authentication();
        release_put.send(()).await.unwrap();
        tick(&mut rt2);
        assert!(
            timeout(Duration::from_millis(120), listener2.accept())
                .await
                .is_err(),
            "depth PUT must abort before sending once require_authentication revokes authority"
        );

        // 3. Attested server identity mismatch blocks both Missions PATCH and depth PUT.
        let (listener3, mut prefs3) = fixture().await;
        let backend3 = prefs3.backend.as_mut().unwrap();
        backend3.workspace = "captured".into();
        backend3.session = "session".into();
        let attest_client = backend3.clone();
        let (attest_tx, attest_rx) = bounded(1);
        platform::spawn(async move {
            let _ = attest_tx.send(attest_client.attest_server().await).await;
        });
        let init_meta = request(&listener3).await;
        assert_eq!(init_meta.first, "GET /api/meta HTTP/1.1");
        init_meta
            .reply(
                200,
                json!({"apiContract":1,"serverId":"srv-original","capabilities":[]}),
            )
            .await;
        attest_rx.recv().await.unwrap().unwrap();

        let root3 = crate::init();
        let shared3 = root3.settings.shared.clone();
        prefs3.window_wake = Some(Arc::new(|| {}));
        *shared3.borrow_mut() = prefs3;
        let target3 = Target::capture(&root3).unwrap();
        {
            let mut prefs = shared3.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&target3));
            prefs.provider_target = Some(target3);
        }
        let window3 = view::Window::new(shared3.clone(), Rc::new(Cell::new(false)));
        let mut rt3 = rune::Runtime::new(
            window3,
            view::view,
            (1100.0, 760.0),
            rune::Env::new(false, 1.0),
        );
        rt3.frame(0.0);
        // Window's initial capability probe keeps the same serverId.
        let win_meta = next_request(&listener3, &mut rt3).await;
        assert_eq!(win_meta.first, "GET /api/meta HTTP/1.1");
        win_meta
            .reply(
                200,
                json!({"apiContract":1,"serverId":"srv-original","capabilities":[]}),
            )
            .await;
        click(&mut rt3, "settings-missions");
        tick(&mut rt3);
        drain_location_catalog_and_depth(
            &listener3,
            &mut rt3,
            "/repo/wt-a",
            "%2Frepo%2Fwt-a",
            Some(2),
            &exp,
            true,
        )
        .await;
        wait_until(|| {
            tick(&mut rt3);
            !shared3
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-a"))
        })
        .await;

        // Swapping serverId on the pre-send attestation check must abort depth PUT.
        click(&mut rt3, "mission-subagent-depth-trigger");
        click_option(&mut rt3, "mission-subagent-depth", "5");
        tick(&mut rt3);
        let pre_put_meta = next_request(&listener3, &mut rt3).await;
        assert_eq!(pre_put_meta.first, "GET /api/meta HTTP/1.1");
        pre_put_meta
            .reply(
                200,
                json!({"apiContract":1,"serverId":"srv-restarted","capabilities":[]}),
            )
            .await;
        tick(&mut rt3);
        assert!(
            timeout(Duration::from_millis(120), listener3.accept())
                .await
                .is_err(),
            "depth PUT must never send when server attestation fails"
        );
        // With attestation now revoked, Missions PATCH must also refuse to send.
        click(&mut rt3, "mission-delete-sessions");
        tick(&mut rt3);
        assert!(
            timeout(Duration::from_millis(120), listener3.accept())
                .await
                .is_err(),
            "Missions PATCH must never send once backend attestation is revoked"
        );
    });
}

#[test]
fn depth_put_aborts_when_session_moved_arrives_during_server_attestation() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();

        // Establish initial server attestation so subsequent writes call GET /api/meta before PUT.
        let attest_client = backend.clone();
        let (attest_tx, attest_rx) = bounded(1);
        platform::spawn(async move {
            let _ = attest_tx.send(attest_client.attest_server().await).await;
        });
        let init_meta = request(&listener).await;
        assert_eq!(init_meta.first, "GET /api/meta HTTP/1.1");
        init_meta
            .reply(
                200,
                json!({"apiContract":1,"serverId":"srv-depth","capabilities":[]}),
            )
            .await;
        attest_rx.recv().await.unwrap().unwrap();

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

        let exp_a = "e".repeat(64);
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

        // Choose a new depth: the save task starts by requesting GET /api/meta attestation.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let attest_meta = next_request(&listener, &mut rt).await;
        assert_eq!(attest_meta.first, "GET /api/meta HTTP/1.1");

        // While GET /api/meta is held open, session.moved arrives and revokes location_token
        // synchronously, even before the next UI poll runs.
        crate::settings::connection_event(
            &root,
            &Event::Workspace(WorkspaceEvent::SessionMoved {
                workspace_id: "captured".into(),
                session_id: "session".into(),
            }),
            true,
        );
        attest_meta
            .reply(
                200,
                json!({"apiContract":1,"serverId":"srv-depth","capabilities":[]}),
            )
            .await;

        // The post-attestation check must abort before any PUT reaches /repo/wt-a.
        assert!(
            timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err(),
            "depth PUT must not be sent to worktree A after session.moved during attestation"
        );
    });
}
