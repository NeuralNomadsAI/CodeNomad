use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    missions_regressions::drain_location_catalog_and_depth,
    *,
};
use crate::settings::{providers::Target, view};
use std::{cell::Cell, rc::Rc, sync::Arc};

#[test]
fn depth_put_aborts_when_sse_session_moved_arrives_during_flush_attestation() {
    let (
        listener,
        shared,
        _rt,
        mut sse_stream,
        attest_meta,
        backend_client,
        post_attest_entered,
        release_post_attest,
    ) = platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let backend_client = backend.client.clone();

        // Establish initial server attestation so depth PUT runs GET /api/meta before PUT.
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
                json!({"apiContract":1,"serverId":"srv-flush-depth","capabilities":[]}),
            )
            .await;
        attest_rx.recv().await.unwrap().unwrap();

        // Open a live multiplexed SSE stream on the same Http client (shared by CatalogueWatch
        // and PreferencesWatch) so session.moved is observed on the background SSE task.
        let (wake_tx, wake_rx) = bounded(16);
        let watch_wake: rune::Waker = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        prefs.watch(&watch_wake);
        let mut sse_stream = loop {
            let req = request(&listener).await;
            if req.first == "GET /api/meta HTTP/1.1" {
                req.reply(
                    200,
                    json!({"apiContract":1,"serverId":"srv-flush-depth","capabilities":[]}),
                )
                .await;
                continue;
            }
            assert!(
                req.first.starts_with("GET /api/events?"),
                "expected SSE stream open, got {}",
                req.first
            );
            break req;
        };
        sse_stream
            .socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        timeout(Duration::from_secs(30), wake_rx.recv())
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

        let exp_a = "f".repeat(64);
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

        // Pause the depth PUT worker right after authorize_send finishes and
        // immediately before set_subagent_depth_checked sends the PUT.
        let (entered_post_attest, post_attest_entered) = bounded(1);
        let (release_post_attest, post_attest_gate) = bounded(1);
        shared
            .borrow_mut()
            .missions
            .set_post_attest_depth_gate(entered_post_attest, post_attest_gate);

        // Choose depth 4 and hold GET /api/meta open while closing Preferences into flush().
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let attest_meta = next_request(&listener, &mut rt).await;
        assert_eq!(attest_meta.first, "GET /api/meta HTTP/1.1");

        shared.borrow_mut().provider_target = None;
        (
            listener,
            shared,
            rt,
            sse_stream,
            attest_meta,
            backend_client,
            post_attest_entered,
            release_post_attest,
        )
    });

    // While native flush() blocks the UI thread (no main-window poll running):
    // 1. Reply 200 OK to GET /api/meta so authorize_send() finishes and returns true.
    // 2. Wait until the worker signals it is paused immediately before set_subagent_depth_checked,
    //    then deliver session.moved on the open SSE stream and wait for Hub::location_revision.
    // 3. Resume the worker: set_subagent_depth_checked's synchronous pre-send guard must abort.
    let loc_before = backend_client.location_revision("captured", Some("session"));
    let driver = std::thread::spawn(move || {
        platform::block_on(async move {
            attest_meta
                .reply(
                    200,
                    json!({"apiContract":1,"serverId":"srv-flush-depth","capabilities":[]}),
                )
                .await;
            post_attest_entered.recv().await.unwrap();
            sse_stream
                .socket
                .write_all(
                    b"data: {\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"session\"}}}\n\n",
                )
                .await
                .unwrap();
            wait_until(|| {
                backend_client.location_revision("captured", Some("session")) > loc_before
            })
            .await;
            release_post_attest.send(()).await.unwrap();
            sse_stream
        })
    });

    let flushed = shared.borrow_mut().flush();
    assert!(
        !flushed,
        "depth PUT aborted after SSE session.moved during flush must report unconfirmed"
    );
    let _sse_stream = driver.join().unwrap();

    platform::block_on(async {
        assert!(
            timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err(),
            "depth PUT must never reach worktree A after session.moved arrives during flush()"
        );
    });
}

#[test]
fn unrelated_workspace_session_move_does_not_block_depth_writes() {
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
        let mut sse_stream = request(&listener).await;
        assert!(sse_stream.first.starts_with("GET /api/events?"));
        sse_stream
            .socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        timeout(Duration::from_secs(30), wake_rx.recv())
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

        // Deliver session.moved for an unrelated workspace and an unrelated session on the same server.
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.event\",\"instanceId\":\"other-ws\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"other-ses\"}}}\n\n\
data: {\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"other-ses\"}}}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| {
            backend_client.location_revision("other-ws", Some("other-ses")) > 0
                && backend_client.location_revision("captured", Some("other-ses")) > 0
        })
        .await;
        assert_eq!(
            backend_client.location_revision("captured", Some("session")),
            0
        );

        // Choosing depth 4 on the unaffected workspace/session must still send PUT cleanly.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let put = next_request(&listener, &mut rt).await;
        assert_eq!(
            put.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(put.body["depth"], json!(4));
        put.reply_no_content().await;
    });
}

#[test]
fn stale_location_resolution_after_sse_session_moved_is_discarded_and_reresolved() {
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
        let mut sse_stream = request(&listener).await;
        assert!(sse_stream.first.starts_with("GET /api/events?"));
        sse_stream
            .socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")
            .await
            .unwrap();
        timeout(Duration::from_secs(30), wake_rx.recv())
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
            // Open Missions WITHOUT a pre-pinned directory so poll_location resolves the session.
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

        let first_lookup = next_request(&listener, &mut rt).await;
        assert_eq!(
            first_lookup.first,
            "GET /workspaces/captured/instance/api/session/session HTTP/1.1"
        );

        // Session moves on SSE while first_lookup is still in flight (catalogue poll delayed).
        sse_stream
            .socket
            .write_all(
                b"data: {\"type\":\"instance.event\",\"instanceId\":\"captured\",\"event\":{\"type\":\"session.moved\",\"data\":{\"sessionID\":\"session\"}}}\n\n",
            )
            .await
            .unwrap();
        wait_until(|| backend_client.location_revision("captured", Some("session")) > 0).await;

        // Returning stale /repo/wt-a must be discarded, triggering a fresh session lookup for /repo/wt-b.
        first_lookup
            .reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/repo/wt-a"}}}),
            )
            .await;

        let second_lookup = next_request(&listener, &mut rt).await;
        assert_eq!(
            second_lookup.first, "GET /workspaces/captured/instance/api/session/session HTTP/1.1",
            "stale /repo/wt-a resolution must be discarded without fetching wt-a depth/catalog"
        );
        second_lookup
            .reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/repo/wt-b"}}}),
            )
            .await;
        let exp_b = "4".repeat(64);
        drain_location_catalog_and_depth(
            &listener,
            &mut rt,
            "/repo/wt-b",
            "%2Frepo%2Fwt-b",
            Some(3),
            &exp_b,
            false,
        )
        .await;
        assert_eq!(
            shared.borrow().missions.pinned_directory(),
            Some("/repo/wt-b")
        );
    });
}

#[test]
fn revoked_location_token_blocks_queued_depth_background_followup_put() {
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

        let exp_a = "5".repeat(64);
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

        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let put_4 = next_request(&listener, &mut rt).await;
        assert_eq!(put_4.body["depth"], json!(4));

        // Queue 5 while PUT(4) is in flight, then explicitly revoke location (as on tab close).
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "5");
        tick(&mut rt);

        let wake: rune::Waker = Arc::new(|| {});
        let mut closed_missions = crate::settings::missions::Missions::default();
        {
            let mut prefs = shared.borrow_mut();
            prefs.provider_target = None;
            prefs.missions.revoke_location();
        }
        closed_missions.poll(&mut shared.borrow_mut(), &wake, false);

        // Even after PUT(4) returns 204, the revoked location_token must block any follow-up GET/PUT(5).
        put_4.reply_no_content().await;
        wait_until(|| {
            closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
            !shared.borrow().missions.depth_save_in_flight()
        })
        .await;
        assert!(
            timeout(Duration::from_millis(150), listener.accept())
                .await
                .is_err(),
            "revoked location_token must prevent background follow-up GET/PUT(5)"
        );
        assert!(shared.borrow().missions.has_unconfirmed());
    });
}
