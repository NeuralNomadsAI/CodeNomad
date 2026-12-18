use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    missions_regressions::{depth_snapshot_json, drain_location_catalog_and_depth},
    *,
};
use crate::settings::{providers::Target, view};
use codenomad_client::stream::CatalogueWatch;
use std::{cell::Cell, rc::Rc, sync::Arc};

#[test]
fn worktrees_changed_and_upstream_event_status_invalidate_pinned_location_and_retarget() {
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
        let mut sse_stream = loop {
            let req = request(&listener).await;
            if req.first == "GET /api/meta HTTP/1.1" {
                req.reply(200, json!({"capabilities":[]})).await;
                continue;
            }
            assert!(
                req.first.starts_with("GET /api/events?"),
                "unexpected pre-SSE request: {}",
                req.first
            );
            let mut req = req;
            req.socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n",
                )
                .await
                .unwrap();
            break req;
        };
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

        let exp_a = "a".repeat(64);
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
        assert_eq!(
            shared.borrow().missions.pinned_directory(),
            Some("/repo/wt-a")
        );

        // 1. Upstream OpenCode stream drops while CodeNomad SSE stays open, then a move emits
        // workspace.worktreesChanged: Hub::location_revision must bump and force fresh resolution.
        let loc_before = backend_client.location_revision("captured", Some("session"));
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"disconnected\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| backend_client.location_revision("captured", Some("session")) > loc_before)
            .await;
        let loc_after_disc = backend_client.location_revision("captured", Some("session"));

        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"workspace.worktreesChanged\",\"workspaceId\":\"captured\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| {
            backend_client.location_revision("captured", Some("session")) > loc_after_disc
        })
        .await;
        let loc_after_wt = backend_client.location_revision("captured", Some("session"));

        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"connected\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| backend_client.location_revision("captured", Some("session")) > loc_after_wt)
            .await;

        tick(&mut rt);
        let exp_b = "b".repeat(64);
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
        assert_eq!(
            shared.borrow().missions.pinned_directory(),
            Some("/repo/wt-b")
        );
    });
}

#[test]
fn agent_updated_refreshes_missions_catalog_and_discarded_depth_does_not_repeat_get() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let watch_backend = backend.clone();

        let (wake_tx, _wake_rx) = bounded(16);
        let watch_wake: rune::Waker = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let (watch, watch_task) = CatalogueWatch::new(watch_backend, watch_wake);
        platform::spawn(watch_task);
        let mut sse_stream = loop {
            let req = request(&listener).await;
            if req.first == "GET /api/meta HTTP/1.1" {
                req.reply(200, json!({"capabilities":[]})).await;
                continue;
            }
            assert!(
                req.first.starts_with("GET /api/events?"),
                "unexpected pre-SSE request: {}",
                req.first
            );
            let mut req = req;
            req.socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n",
                )
                .await
                .unwrap();
            break req;
        };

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

        let exp_1 = "e".repeat(64);
        let exp_ext = "f".repeat(64);
        drain_location_catalog_and_depth(
            &listener,
            &mut rt,
            "/repo/wt-a",
            "%2Frepo%2Fwt-a",
            Some(2),
            &exp_1,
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

        // 1. Discarding a queued depth choice on follow-up GET must NOT repeat the depth GET.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        let put_4 = next_request(&listener, &mut rt).await;
        assert_eq!(
            put_4.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "5");
        tick(&mut rt);
        put_4.reply_no_content().await;

        let followup_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            followup_get.first,
            "GET /api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a HTTP/1.1"
        );
        // External client wrote 3 -> queued 5 is discarded; seen_revision must prevent a second GET.
        followup_get
            .reply(200, depth_snapshot_json("/repo/wt-a", Some(3), &exp_ext))
            .await;
        for _ in 0..5 {
            tick(&mut rt);
        }
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "discarding a queued depth choice after follow-up GET must not trigger a duplicate GET"
        );

        // 2. Delivering agent.updated must invalidate mission_catalog_changes without touching provider_changes.
        wait_until(|| watch.generation() == 1).await;
        let _ = watch.take_provider_changes();
        let _ = watch.take_mission_catalog_changes();
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{\"type\":\"agent.updated\",\"data\":{}}}\n\n",
            )
            .await
            .unwrap();
        let mut saw_mission_catalog_change = false;
        wait_until(|| {
            let changes = watch.take_mission_catalog_changes();
            if matches!(
                changes,
                codenomad_client::stream::CatalogueChanges::Workspaces(ref set)
                    if set.contains("captured")
            ) {
                saw_mission_catalog_change = true;
            }
            saw_mission_catalog_change
        })
        .await;
        let (provider_changes, _, _) = watch.take_provider_changes();
        assert!(matches!(
            provider_changes,
            codenomad_client::stream::CatalogueChanges::None
        ));
        let rev_before = shared.borrow().provider_target.as_ref().unwrap().revision();
        assert!(
            shared
                .borrow_mut()
                .provider_target
                .as_mut()
                .unwrap()
                .mission_catalog_hint("captured")
        );
        assert_eq!(
            shared.borrow().provider_target.as_ref().unwrap().revision(),
            rev_before,
            "mission_catalog_hint must not bump Providers revision"
        );
        // Only the Missions catalog (agents + providers + models) reloads; depth does not re-read.
        let mut saw_agents = false;
        let mut saw_providers = false;
        let mut saw_models = false;
        for _ in 0..3 {
            let req = next_request(&listener, &mut rt).await;
            if req
                .first
                .starts_with("GET /workspaces/captured/instance/api/agent")
            {
                saw_agents = true;
                req.reply(
                    200,
                    json!({"location":{"directory":"/repo/wt-a"},"data":[{"name":"build","mode":"primary"}]}),
                )
                .await;
            } else if req
                .first
                .starts_with("GET /workspaces/captured/instance/api/provider")
            {
                saw_providers = true;
                req.reply(
                    200,
                    json!({"location":{"directory":"/repo/wt-a"},"data":{"all":[],"connected":[]}}),
                )
                .await;
            } else if req
                .first
                .starts_with("GET /workspaces/captured/instance/api/model")
            {
                saw_models = true;
                req.reply(
                    200,
                    json!({"location":{"directory":"/repo/wt-a"},"data":[]}),
                )
                .await;
            } else {
                panic!("unexpected request after agent.updated: {}", req.first);
            }
        }
        assert!(saw_agents && saw_providers && saw_models);
        drop(watch);
    });
}

#[test]
fn upstream_error_status_and_worktree_updated_bump_location_and_retry_failed_lookup() {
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
        let mut sse_stream = loop {
            let req = request(&listener).await;
            if req.first == "GET /api/meta HTTP/1.1" {
                req.reply(200, json!({"capabilities":[]})).await;
                continue;
            }
            assert!(req.first.starts_with("GET /api/events?"));
            let mut req = req;
            req.socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n",
                )
                .await
                .unwrap();
            break req;
        };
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
            // Open without a pinned directory so session lookup runs and fails first.
            prefs.missions.capture_opener(None, Some(&target));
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

        // Fail initial session lookup (503) so location_failed is recorded.
        let first_lookup = next_request(&listener, &mut rt).await;
        assert_eq!(
            first_lookup.first,
            "GET /workspaces/captured/instance/api/session/session HTTP/1.1"
        );
        first_lookup.reply(503, json!({"error":"down"})).await;
        for _ in 0..4 {
            tick(&mut rt);
        }
        assert_eq!(shared.borrow().missions.pinned_directory(), None);

        // 1. instance.eventStatus:error, :connecting, and native worktree.updated must all bump Hub::location_revision,
        // and lookup must remain blocked while upstream OpenCode status is not connected.
        for frame in [
            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"error\",\"reason\":\"upstream closed\"}\n\n".as_slice(),
            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"connecting\"}\n\n".as_slice(),
            b"data: {\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{\"type\":\"worktree.updated\",\"data\":{}}}\n\n".as_slice(),
        ] {
            let before = backend_client.location_revision("captured", Some("session"));
            sse_stream.socket.write_all(frame).await.unwrap();
            wait_until(|| backend_client.location_revision("captured", Some("session")) > before)
                .await;
        }
        assert!(
            !backend_client.workspace_upstream_healthy("captured"),
            "error/connecting status must mark workspace upstream unhealthy"
        );
        for _ in 0..4 {
            tick(&mut rt);
        }
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "location lookup must stay blocked while workspace upstream is unhealthy"
        );

        // 2. Delivering instance.eventStatus:connected restores upstream health, advances location_revision,
        // clears location_failed, and retries lookup automatically.
        let before_connected = backend_client.location_revision("captured", Some("session"));
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"captured\",\"status\":\"connected\"}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| {
            backend_client.location_revision("captured", Some("session")) > before_connected
                && backend_client.workspace_upstream_healthy("captured")
        })
        .await;
        let exp_b = "8".repeat(64);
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
        assert_eq!(
            shared.borrow().missions.pinned_directory(),
            Some("/repo/wt-b")
        );
    });
}
