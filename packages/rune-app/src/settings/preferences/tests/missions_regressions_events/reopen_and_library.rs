use super::super::{
    missions::{click, click_option, next_request, settle_meta, tick},
    missions_regressions::{depth_snapshot_json, drain_location_catalog_and_depth},
    *,
};
use super::accept_sse_stream;
use crate::settings::{providers::Target, view};
use codenomad_client::stream::CatalogueWatch;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

#[test]
fn reopening_web_preferences_with_steady_catalogue_watch_keeps_queued_depth_write() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.as_mut().unwrap();
        backend.workspace = "captured".into();
        backend.session = "session".into();
        let backend = backend.clone();

        let (watch, task) = CatalogueWatch::new(backend.clone(), Arc::new(|| {}));
        platform::spawn(task);
        let _sse_stream = accept_sse_stream(&listener).await;
        wait_until(|| watch.generation() == 1).await;
        let _ = watch.take_provider_changes();
        let _ = watch.take_provider_location_changes();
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
        assert!(crate::workspace::contains_project(&root, "captured"));
        {
            let launcher = root.screen.launcher_mut().unwrap();
            launcher.connection = Some(backend.clone());
            launcher.project = Some(project);
            launcher.catalogue_watch = Some(watch);
        }

        let shared = root.settings.shared.clone();
        prefs.window_wake = Some(Arc::new(|| {}));
        *shared.borrow_mut() = prefs;

        let target = Target::capture(&root).unwrap();
        assert!(target.online());
        assert_eq!(target.authority(), 0);
        {
            let mut prefs = shared.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&target));
            prefs.provider_target = Some(target);
        }
        crate::settings::poll(&mut root, &mut rune::Tx::default());
        assert_eq!(
            shared
                .borrow()
                .provider_target
                .as_ref()
                .unwrap()
                .authority(),
            0,
            "initial validate against unchanged CatalogueWatch generation must not bump authority"
        );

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
                other => panic!("unexpected bootstrap request: {other}"),
            }
        }
        wait_until(|| {
            tick(&mut rt);
            shared.borrow().config_loaded()
        })
        .await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        let exp_1 = "3".repeat(64);
        let exp_2 = "4".repeat(64);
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

        // Start PUT(4), queue 5 while PUT(4) is in flight, then close and reopen Preferences.
        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "4");
        let put_4 = next_request(&listener, &mut rt).await;
        assert_eq!(put_4.body["depth"], json!(4));

        click(&mut rt, "mission-subagent-depth-trigger");
        click_option(&mut rt, "mission-subagent-depth", "5");
        tick(&mut rt);

        {
            let mut prefs = shared.borrow_mut();
            prefs.provider_target = None;
            prefs.missions.suspend_reads();
        }
        let reopened = Target::capture(&root).unwrap();
        assert!(reopened.online());
        assert_eq!(reopened.authority(), 0);
        {
            let mut prefs = shared.borrow_mut();
            prefs
                .missions
                .capture_opener(Some("/repo/wt-a".into()), Some(&reopened));
            prefs.provider_target = Some(reopened);
        }
        // Real settings::poll runs Target::validate against the steady generation=1 CatalogueWatch.
        crate::settings::poll(&mut root, &mut rune::Tx::default());
        assert_eq!(
            shared
                .borrow()
                .provider_target
                .as_ref()
                .unwrap()
                .authority(),
            0,
            "reopening Preferences with unchanged CatalogueWatch generation must not revoke location"
        );
        tick(&mut rt);

        // Reply 204 to PUT(4): follow-up GET and queued PUT(5) must still succeed.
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
    });
}

#[test]
fn native_preferences_reopen_preserves_missions_scope_and_profiles_disclosure() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.window_wake = Some(Arc::new(|| {}));
        prefs.config.snapshot = Some(json!({
            "settings": {
                "locale": "en",
                "missionProfileDefaults": []
            }
        }));
        let shared = Rc::new(RefCell::new(prefs));
        let target_scope = codenomad_client::settings::missions::MissionDefaultScope::ALL[1];

        fn scope_trigger_value(a11y: &rune::rune_json::Value) -> Option<String> {
            if a11y["key"] == "mission-scope-trigger" {
                return a11y["value"].as_str().map(str::to_owned);
            }
            a11y["children"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(scope_trigger_value)
        }

        // Open native Preferences window #1, choose a non-default scope and expand Profiles disclosure.
        let initial_value;
        let chosen_value;
        {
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
            initial_value = scope_trigger_value(&rt.accessibility_json())
                .expect("mission-scope-trigger must expose initial value");
            click(&mut rt, "mission-scope-trigger");
            click(&mut rt, "option1");
            click(&mut rt, "trigger");
            tick(&mut rt);
            chosen_value = scope_trigger_value(&rt.accessibility_json())
                .expect("mission-scope-trigger must expose chosen value");
            assert_ne!(chosen_value, initial_value);
            assert_eq!(shared.borrow().missions.scope(), target_scope);
            assert!(shared.borrow().missions.profiles_open());
            assert!(
                rt.find("mission-reset-profiles").is_some(),
                "expanding Profiles disclosure must render mission-reset-profiles"
            );
        }

        // Reopen native Preferences window #2 on the same Preferences state: scope and disclosure must persist.
        {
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
            let reopened_value = scope_trigger_value(&rt.accessibility_json())
                .expect("reopened mission-scope-trigger must expose chosen value");
            assert_ne!(
                reopened_value, initial_value,
                "reopened native Preferences window must preserve selected Missions scope"
            );
            assert!(
                rt.find("mission-reset-profiles").is_some(),
                "reopened native Preferences window must preserve expanded Profiles disclosure"
            );
            assert_eq!(shared.borrow().missions.scope(), target_scope);
            assert!(shared.borrow().missions.profiles_open());
        }

        // Switching to a different backend clears the remembered scope and disclosure state.
        shared.borrow_mut().missions.rebind(false);
        assert_eq!(
            shared.borrow().missions.scope(),
            codenomad_client::settings::missions::MissionDefaultScope::All
        );
        assert!(!shared.borrow().missions.profiles_open());
    });
}

#[test]
fn library_remove_lost_ack_clears_error_when_authoritative_get_confirms_removal() {
    platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.window_wake = Some(Arc::new(|| {}));
        prefs.config.snapshot = Some(json!({
            "settings": {
                "locale": "en",
                "missionProfileDefaults": [],
                "missionModels": [
                    {
                        "version": 1,
                        "id": "11111111-1111-4111-8111-111111111111",
                        "name": "Saved preset",
                        "objective": "Check build",
                        "notes": "",
                        "template": "custom"
                    }
                ]
            }
        }));
        let shared = Rc::new(RefCell::new(prefs));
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

        click(&mut rt, "mission-model-library-trigger");
        click_option(&mut rt, "mission-model-library", "Saved preset");
        click(&mut rt, "mission-models-remove");
        click(&mut rt, "file-decision-confirm");

        // Drop the PATCH response without replying (server applied removal, ack was lost).
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        drop(patch);

        // Authoritative reconciliation GET returns missionModels: [] confirming removal.
        let get = next_request(&listener, &mut rt).await;
        assert_eq!(
            get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        get.reply(
            200,
            json!({
                "settings": {
                    "locale": "en",
                    "missionProfileDefaults": [],
                    "missionModels": []
                }
            }),
        )
        .await;

        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
        assert!(
            rt.find("mission-models-reload").is_none(),
            "confirmed lost-ack removal must clear library reload/error lock"
        );
    });
}
