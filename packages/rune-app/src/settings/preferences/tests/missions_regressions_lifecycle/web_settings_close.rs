use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    missions_regressions::{depth_snapshot_json, drain_location_catalog_and_depth},
    *,
};
use crate::settings::{providers::Target, view};
use std::{cell::Cell, rc::Rc, sync::Arc};

#[test]
fn closing_web_settings_preserves_inflight_depth_put_acknowledgement() {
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

        // Start a depth PUT and hold it open on the server.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let put = next_request(&listener, &mut rt).await;
        assert_eq!(
            put.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );

        // Simulate Web Settings close: clear provider_target and poll missions with active = false.
        let wake: rune::Waker = Arc::new(|| {});
        let mut closed_missions = crate::settings::missions::Missions::default();
        shared.borrow_mut().provider_target = None;
        closed_missions.poll(&mut shared.borrow_mut(), &wake, false);

        // Server now acknowledges the PUT with 204 No Content: must settle confirmed, not Uncertain.
        put.reply_no_content().await;
        wait_until(|| {
            closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
    });
}

#[test]
fn closing_web_settings_drains_queued_depth_choice_after_first_put_acknowledgement() {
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

        let exp_1 = "2".repeat(64);
        let exp_2 = "3".repeat(64);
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

        // Start PUT(4), then queue 5 while PUT(4) is in flight, then close Web Settings.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let put_4 = next_request(&listener, &mut rt).await;
        assert_eq!(put_4.body["depth"], json!(4));

        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "5");
        tick(&mut rt);

        let wake: rune::Waker = Arc::new(|| {});
        let mut closed_missions = crate::settings::missions::Missions::default();
        shared.borrow_mut().provider_target = None;
        closed_missions.poll(&mut shared.borrow_mut(), &wake, false);

        // Acknowledge PUT(4): the closed background loop must fetch the fresh expectation and send PUT(5).
        put_4.reply_no_content().await;
        let followup_get = timeout(Duration::from_secs(30), async {
            loop {
                closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
                if let Ok(accepted) = timeout(Duration::from_millis(20), listener.accept()).await {
                    let (socket, _) = accepted.unwrap();
                    if let Some(req) = try_read_request(socket, Duration::from_secs(30)).await {
                        return req;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            followup_get.first,
            "GET /api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a HTTP/1.1"
        );
        followup_get
            .reply(200, depth_snapshot_json("/repo/wt-a", Some(4), &exp_2))
            .await;

        let put_5 = timeout(Duration::from_secs(30), async {
            loop {
                closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
                if let Ok(accepted) = timeout(Duration::from_millis(20), listener.accept()).await {
                    let (socket, _) = accepted.unwrap();
                    if let Some(req) = try_read_request(socket, Duration::from_secs(30)).await {
                        return req;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            put_5.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(
            put_5.body,
            json!({
                "location": { "directory": "/repo/wt-a" },
                "depth": 5,
                "expectation": exp_2
            })
        );
        put_5.reply_no_content().await;

        wait_until(|| {
            closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
    });
}

#[test]
fn depth_choice_queued_during_post_save_get_drains_after_web_settings_close() {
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

        let exp_1 = "6".repeat(64);
        let exp_2 = "7".repeat(64);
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

        // Finish PUT(4) with no queued choice yet, then hold its post-save GET open.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        tick(&mut rt);
        let put_4 = next_request(&listener, &mut rt).await;
        assert_eq!(put_4.body["depth"], json!(4));
        put_4.reply_no_content().await;

        let post_save_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            post_save_get.first,
            "GET /api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a HTTP/1.1"
        );

        // Queue 5 during the held post-save GET, then close Web Settings before the GET replies.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "5");
        tick(&mut rt);

        let wake: rune::Waker = Arc::new(|| {});
        let mut closed_missions = crate::settings::missions::Missions::default();
        shared.borrow_mut().provider_target = None;
        closed_missions.poll(&mut shared.borrow_mut(), &wake, false);

        post_save_get
            .reply(200, depth_snapshot_json("/repo/wt-a", Some(4), &exp_2))
            .await;

        let put_5 = timeout(Duration::from_secs(30), async {
            loop {
                closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
                if let Ok(accepted) = timeout(Duration::from_millis(20), listener.accept()).await {
                    let (socket, _) = accepted.unwrap();
                    if let Some(req) = try_read_request(socket, Duration::from_secs(30)).await {
                        return req;
                    }
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(
            put_5.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(
            put_5.body,
            json!({
                "location": { "directory": "/repo/wt-a" },
                "depth": 5,
                "expectation": exp_2
            })
        );
        put_5.reply_no_content().await;

        wait_until(|| {
            closed_missions.poll(&mut shared.borrow_mut(), &wake, false);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
    });
}
