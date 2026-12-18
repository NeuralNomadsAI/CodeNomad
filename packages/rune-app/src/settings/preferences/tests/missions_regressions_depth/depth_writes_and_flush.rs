use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    missions_regressions::{depth_snapshot_json, drain_location_catalog_and_depth},
    *,
};
use crate::settings::{providers::Target, view};
use std::{cell::Cell, rc::Rc, sync::Arc};

fn masked_depth_snapshot_json(directory: &str, expectation: &str) -> Value {
    json!({
        "location": { "directory": directory },
        "capability": { "minimum": 1, "maximum": 5, "default": 2 },
        "effectiveDepth": 2,
        "nesting": { "effect": "allow", "hidden": false },
        "origin": format!("{directory}/opencode.jsonc"),
        "project": {
            "path": format!("{directory}/opencode.jsonc"),
            "depth": null,
            "expectation": expectation,
            "nestingSkipped": false,
            "emptyExperimental": true
        }
    })
}

#[test]
fn reopening_web_settings_on_same_session_preserves_queued_depth_write() {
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

        let exp_1 = "1".repeat(64);
        let exp_2 = "2".repeat(64);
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

        // Start PUT 4 and hold it open while queueing 5.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        let put_4 = next_request(&listener, &mut rt).await;
        assert_eq!(
            put_4.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(put_4.body["depth"], json!(4));

        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "5");
        tick(&mut rt);

        // Close Web Settings, then reopen on the EXACT same session and worktree before 204 arrives.
        {
            let mut prefs = shared.borrow_mut();
            prefs.provider_target = None;
            prefs.missions.suspend_reads();
        }
        let reopened_target = Target::capture(&root).unwrap();
        {
            let mut prefs = shared.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&reopened_target));
            prefs.provider_target = Some(reopened_target);
        }
        tick(&mut rt);

        // Reply 204 to PUT 4: follow-up GET and PUT 5 must proceed cleanly without Uncertain.
        put_4.reply_no_content().await;
        let followup_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            followup_get.first,
            "GET /api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a HTTP/1.1"
        );
        followup_get
            .reply(200, depth_snapshot_json("/repo/wt-a", Some(4), &exp_2))
            .await;

        let put_5 = next_request(&listener, &mut rt).await;
        assert_eq!(
            put_5.first,
            "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
        );
        assert_eq!(put_5.body["depth"], json!(5));
        assert_eq!(put_5.body["expectation"], json!(exp_2));
        put_5.reply_no_content().await;

        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
    });
}

#[test]
fn native_flush_launches_and_confirms_unsubmitted_pending_depth_choice() {
    let (listener, shared, _rt) = platform::block_on(async {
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

        let exp_1 = "c".repeat(64);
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

        // Stage a depth choice (`pending_save = true`) WITHOUT running a subsequent Missions poll.
        shared
            .borrow_mut()
            .missions
            .choose_depth("4".into(), true, true, Some("/repo/wt-a"));
        (listener, shared, rt)
    });

    let server = std::thread::spawn(move || {
        platform::block_on(async move {
            let put = request(&listener).await;
            assert_eq!(
                put.first,
                "PUT /api/workspaces/captured/subagent-depth HTTP/1.1"
            );
            assert_eq!(put.body["depth"], json!(4));
            put.reply_no_content().await;
        })
    });

    let flushed = shared.borrow_mut().flush();
    assert!(
        flushed,
        "native flush() must launch and confirm a staged pending depth choice"
    );
    server.join().unwrap();
}

#[test]
fn masked_empty_experimental_allows_queued_inherit_choice_during_reread() {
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

        let exp_masked = "d".repeat(64);
        let mut got_session = false;
        let mut got_catalog = 0usize;
        let mut got_depth = false;
        while !(got_session && got_catalog == 3 && got_depth) {
            let req = next_request(&listener, &mut rt).await;
            let url = req.first.split_whitespace().nth(1).unwrap();
            if url == "/workspaces/captured/instance/api/session/session" {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/repo/wt-a"}}}),
                )
                .await;
            } else if url == "/api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a" {
                got_depth = true;
                req.reply(200, masked_depth_snapshot_json("/repo/wt-a", &exp_masked))
                    .await;
            } else {
                got_catalog += 1;
                if url.contains("/agents") {
                    req.reply(200, json!({"data":[]})).await;
                } else {
                    req.reply(200, json!({"data":{"all":[],"default":{},"connected":[]}}))
                        .await;
                }
            }
        }
        wait_until(|| {
            tick(&mut rt);
            !shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-a"))
        })
        .await;

        // Trigger a config.updated reread and hold the depth GET open while choosing Inherit ("").
        shared
            .borrow_mut()
            .provider_target
            .as_mut()
            .unwrap()
            .hint("captured");
        let mut held_depth_get = None;
        for _ in 0..4 {
            let req = next_request(&listener, &mut rt).await;
            let url = req.first.split_whitespace().nth(1).unwrap();
            if url == "/api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a" {
                held_depth_get = Some(req);
                break;
            } else if url.contains("/agents") {
                req.reply(200, json!({"data":[]})).await;
            } else {
                req.reply(200, json!({"data":{"all":[],"default":{},"connected":[]}}))
                    .await;
            }
        }
        let held_depth_get = held_depth_get.expect("expected depth reread GET");

        // Choose Inherit ("") while the reread is in flight (promotes read to background_read).
        shared
            .borrow_mut()
            .missions
            .choose_depth(String::new(), true, true, Some("/repo/wt-a"));
        tick(&mut rt);

        // Reply with the same emptyExperimental=true snapshot: Inherit must STILL send PUT depth:null.
        held_depth_get
            .reply(200, masked_depth_snapshot_json("/repo/wt-a", &exp_masked))
            .await;

        let put_inherit = loop {
            let req = next_request(&listener, &mut rt).await;
            if req.first == "PUT /api/workspaces/captured/subagent-depth HTTP/1.1" {
                break req;
            }
            let url = req.first.split_whitespace().nth(1).unwrap();
            if url.contains("/agents") {
                req.reply(200, json!({"data":[]})).await;
            } else {
                req.reply(200, json!({"data":{"all":[],"default":{},"connected":[]}}))
                    .await;
            }
        };
        assert_eq!(put_inherit.body["depth"], json!(null));
        assert_eq!(put_inherit.body["expectation"], json!(exp_masked));
        put_inherit.reply_no_content().await;
    });
}

#[test]
fn depth_get_mismatched_directory_is_rejected_and_never_authorizes_foreign_put() {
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

        let exp_b = "9".repeat(64);
        let mut got_session = false;
        let mut got_catalog = 0usize;
        let mut got_depth = false;
        while !(got_session && got_catalog == 3 && got_depth) {
            let req = next_request(&listener, &mut rt).await;
            let url = req.first.split_whitespace().nth(1).unwrap();
            if url == "/workspaces/captured/instance/api/session/session" {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/repo/wt-a"}}}),
                )
                .await;
            } else if url == "/api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a" {
                got_depth = true;
                // Reply with a valid snapshot for a DIFFERENT checkout (/repo/wt-b).
                req.reply(200, depth_snapshot_json("/repo/wt-b", Some(2), &exp_b))
                    .await;
            } else {
                got_catalog += 1;
                if url.contains("/agents") {
                    req.reply(200, json!({"data":[]})).await;
                } else {
                    req.reply(200, json!({"data":{"all":[],"default":{},"connected":[]}}))
                        .await;
                }
            }
        }
        for _ in 0..4 {
            tick(&mut rt);
        }
        assert!(
            shared
                .borrow()
                .missions
                .depth_disabled(true, true, Some("/repo/wt-a")),
            "depth GET returning foreign checkout directory must be rejected"
        );
        shared
            .borrow_mut()
            .missions
            .choose_depth("4".into(), true, true, Some("/repo/wt-a"));
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(120), listener.accept())
                .await
                .is_err(),
            "mismatched depth GET must never authorize a PUT to the foreign checkout"
        );
    });
}

#[test]
fn transport_loss_during_queued_reread_marks_depth_uncertain_so_flush_warns() {
    let (shared, _rt) = platform::block_on(async {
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

        let exp_1 = "7".repeat(64);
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

        // Trigger a depth reread and hold GET open while queueing depth 4.
        shared
            .borrow_mut()
            .provider_target
            .as_mut()
            .unwrap()
            .hint("captured");
        let mut held_depth = None;
        for _ in 0..4 {
            let req = next_request(&listener, &mut rt).await;
            let url = req.first.split_whitespace().nth(1).unwrap();
            if url == "/api/workspaces/captured/subagent-depth?directory=%2Frepo%2Fwt-a" {
                held_depth = Some(req);
                break;
            } else if url.contains("/agents") {
                req.reply(200, json!({"data":[]})).await;
            } else {
                req.reply(200, json!({"data":{"all":[],"default":{},"connected":[]}}))
                    .await;
            }
        }
        let _held_depth = held_depth.expect("expected held depth reread");
        shared
            .borrow_mut()
            .missions
            .choose_depth("4".into(), true, true, Some("/repo/wt-a"));
        tick(&mut rt);

        // Lose transport before the reread completes: depth must become Uncertain (not Ready).
        shared.borrow_mut().missions.on_transport_lost();
        assert!(
            shared.borrow().missions.has_unconfirmed(),
            "dropping a queued depth choice on transport loss must report unconfirmed"
        );
        (shared, rt)
    });

    assert!(
        !shared.borrow_mut().flush(),
        "flush() must return false after transport loss dropped a queued depth choice"
    );
}
