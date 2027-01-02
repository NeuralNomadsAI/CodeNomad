use super::super::{
    missions::{click, click_option, make_window, next_request, settle_meta, tick},
    *,
};
use std::sync::Arc;

#[test]
fn missions_confirmation_survives_failed_document_patch_started_in_same_poll() {
    platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Start a Missions PATCH and queue a Document contrast PATCH behind it.
        click(&mut rt, "mission-delete-sessions");
        tick(&mut rt);
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        shared.borrow_mut().set_contrast("on");
        patch
            .reply(
                200,
                json!({"settings":{"locale":"en","missionDeleteSessions":true}}),
            )
            .await;

        // Authoritative GET confirms missionDeleteSessions=true. On the very next poll,
        // Document settles this GET and immediately launches the queued highContrast PATCH.
        let auth_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            auth_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        auth_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionDeleteSessions":true}}),
            )
            .await;

        // Fail both the queued Document PATCH and its fallback GET with 503.
        let contrast_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            contrast_patch.first,
            "PATCH /api/storage/config/ui HTTP/1.1"
        );
        assert_eq!(
            contrast_patch.body,
            json!({"settings":{"highContrast":"on"}})
        );
        contrast_patch.reply(503, json!({"error":"down"})).await;

        let fallback_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            fallback_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        fallback_get.reply(503, json!({"error":"down"})).await;

        wait_until(|| {
            tick(&mut rt);
            shared.borrow().contrast_failed()
        })
        .await;
        assert!(
            !shared.borrow().missions.has_unconfirmed(),
            "already-confirmed Missions mutation must not be marked failed by a later Document 503"
        );
    });
}

#[test]
fn failed_config_get_unblocks_queued_missions_edits_and_exposes_reload() {
    platform::block_on(async {
        let model = json!({
            "version": 1,
            "id": "004633fb-53c4-477c-8b01-4cc5c177724b",
            "name": "Alpha",
            "objective": "Check alpha",
            "notes": "",
            "template": "custom"
        });
        let (listener, mut prefs) = fixture().await;
        prefs.apply_mission_config(json!({
            "settings": {
                "locale": "en",
                "missionModels": [model.clone()]
            }
        }));
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Trigger a config GET (e.g. SSE invalidation) and hold it open.
        shared.borrow_mut().invalidate(Owner::Config);
        tick(&mut rt);
        let held_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            held_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );

        // While the GET is in flight, queue a Defaults edit and confirm a Library removal.
        shared.borrow_mut().missions.queue_role_edit(
            codenomad_client::settings::missions::MissionDefaultScope::All,
            "coordinator",
            codenomad_client::settings::missions::ExecutionChoice::default(),
            codenomad_client::settings::missions::ExecutionChoice {
                agent: codenomad_client::settings::missions::FieldChoice::Value("lead".into()),
                ..Default::default()
            },
        );
        click(&mut rt, "mission-model-library-trigger");
        click_option(&mut rt, "mission-model-library", "Alpha");
        click(&mut rt, "mission-models-remove");
        click(&mut rt, "file-decision-confirm");
        tick(&mut rt);
        assert!(shared.borrow().missions.defaults_writing());

        // Fail the held GET with 503: both queued mutations must fail cleanly so Reload is usable.
        held_get.reply(503, json!({"error":"down"})).await;
        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().missions.defaults_writing()
                && rt.find("mission-defaults-reload-unavailable").is_some()
                && rt.find("mission-models-reload").is_some()
        })
        .await;

        // Clicking Reload in Saved configurations must trigger a fresh authoritative GET and recover.
        click(&mut rt, "mission-models-reload");
        tick(&mut rt);
        let reload_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            reload_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        reload_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionModels":[model]}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            shared.borrow().config_loaded()
        })
        .await;
    });
}

#[test]
fn native_flush_revalidates_sse_invalidated_config_before_queued_missions_edit() {
    let (listener, shared, _rt, _sse_stream, _other_watch) = platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let backend = prefs.backend.clone().unwrap();
        let backend_client = backend.client.clone();

        // Open a live SSE stream on the same Http client WITHOUT attaching PreferencesWatch to
        // `prefs.stream` (simulating a conversation SSE stream bumping preferences_revision while
        // PreferencesWatch is inactive).
        let (wake_tx, wake_rx) = bounded(16);
        let watch_wake: rune::Waker = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let (other_watch, task) = PreferencesWatch::task(backend.clone(), None, watch_wake);
        platform::spawn(task);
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

        prefs.apply_mission_config(json!({
            "settings": {
                "locale": "en",
                "missionProfileDefaults": []
            }
        }));
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Hold a config GET open so the Missions edit stays queued without any Document write.
        shared.borrow_mut().invalidate(Owner::Config);
        tick(&mut rt);
        let held_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            held_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        shared.borrow_mut().missions.queue_role_edit(
            codenomad_client::settings::missions::MissionDefaultScope::All,
            "specialist",
            codenomad_client::settings::missions::ExecutionChoice::default(),
            codenomad_client::settings::missions::ExecutionChoice {
                agent: codenomad_client::settings::missions::FieldChoice::Value("worker".into()),
                ..Default::default()
            },
        );
        tick(&mut rt);
        assert!(shared.borrow().missions.defaults_writing());

        // Complete the held GET with the old snapshot, then bump preferences_revision via SSE
        // BEFORE flush() runs (and without calling tick() first).
        held_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionProfileDefaults":[]}}),
            )
            .await;
        let rev_before = backend_client.preferences_revision(Owner::Config);
        sse_stream
            .socket
            .write_all(b"data: {\"type\":\"storage.configChanged\",\"owner\":\"ui\"}\n\n")
            .await
            .unwrap();
        wait_until(|| backend_client.preferences_revision(Owner::Config) > rev_before).await;

        (listener, shared, rt, sse_stream, other_watch)
    });

    // Server driver for flush(): expects an authoritative GET BEFORE Missions PATCH, returning
    // a concurrent profile change that Missions must preserve instead of hitting a stale 409.
    let server = std::thread::spawn(move || {
        platform::block_on(async move {
            let fresh_profile = json!([{
                "template": "all",
                "profiles": { "coordinator": { "agent": "lead" } }
            }]);
            let auth_get = request(&listener).await;
            assert_eq!(
                auth_get.first, "GET /api/storage/config/ui?authoritative=1 HTTP/1.1",
                "flush() must fetch fresh config/ui before launching queued Missions PATCH"
            );
            auth_get
                .reply(
                    200,
                    json!({"settings":{"locale":"en","missionProfileDefaults":fresh_profile}}),
                )
                .await;

            let patch = request(&listener).await;
            assert_eq!(
                patch.first,
                "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
            );
            assert_eq!(
                patch.body["patch"]["settings"]["missionProfileDefaults"][0]["profiles"]["roles"]["specialist"]
                    ["agent"],
                json!("worker")
            );
            assert_eq!(
                patch.body["patch"]["settings"]["missionProfileDefaults"][0]["profiles"]["coordinator"]
                    ["agent"],
                json!("lead")
            );
            let updated_doc = json!({
                "settings": {
                    "locale": "en",
                    "missionProfileDefaults": patch.body["patch"]["settings"]["missionProfileDefaults"]
                }
            });
            patch.reply(200, updated_doc.clone()).await;

            let confirm_get = request(&listener).await;
            assert_eq!(
                confirm_get.first,
                "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
            );
            confirm_get.reply(200, updated_doc).await;
        })
    });

    assert!(
        shared.borrow_mut().flush(),
        "flush() must cleanly revalidate, merge, and confirm the queued Missions edit"
    );
    server.join().unwrap();
}
