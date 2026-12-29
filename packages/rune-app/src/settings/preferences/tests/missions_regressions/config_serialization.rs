use super::super::{
    missions::{click, click_option, make_window, next_request, settle_meta, tick},
    *,
};

#[test]
fn missions_config_writes_serialize_with_document_and_publish_via_authoritative_read() {
    platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Stage a Document write and trigger a Missions write concurrently:
        // Document runs first while Missions waits.
        shared.borrow_mut().set_locale("fr");
        click(&mut rt, "mission-delete-sessions");
        tick(&mut rt);

        let first = next_request(&listener, &mut rt).await;
        assert_eq!(first.first, "PATCH /api/storage/config/ui HTTP/1.1");
        assert_eq!(first.body, json!({"settings":{"locale":"fr"}}));
        // Missions must not overlap its PATCH while Document is in flight.
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "Missions PATCH must wait until in-flight Document PATCH completes"
        );
        first
            .reply(
                200,
                json!({"settings":{"locale":"fr","missionDeleteSessions":false}}),
            )
            .await;

        // Now Missions PATCH runs.
        let second = next_request(&listener, &mut rt).await;
        assert_eq!(
            second.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        assert_eq!(
            second.body["patch"]["settings"]["missionDeleteSessions"],
            json!(true)
        );

        // Stage another Document write while Missions PATCH is in flight:
        // Document must wait until Missions PATCH finishes and authoritative GET runs.
        shared.borrow_mut().set_contrast("on");
        tick(&mut rt);
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "Document PATCH must wait while Missions PATCH is in flight"
        );

        // Reply to Missions PATCH with a stale locale ("en"): it must NEVER overwrite Document's
        // confirmed "fr" snapshot directly; Document must publish via authoritative GET instead.
        second
            .reply(
                200,
                json!({"settings":{"locale":"en","missionDeleteSessions":true}}),
            )
            .await;

        let third = next_request(&listener, &mut rt).await;
        assert_eq!(
            third.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        assert_eq!(
            shared.borrow().locale(),
            Some("fr"),
            "stale Missions ACK must never clobber Document's confirmed locale"
        );
        third
            .reply(
                200,
                json!({"settings":{"locale":"fr","missionDeleteSessions":true}}),
            )
            .await;

        // After authoritative GET publishes both locale=fr and missionDeleteSessions=true,
        // Document sends the queued highContrast PATCH.
        let fourth = next_request(&listener, &mut rt).await;
        assert_eq!(fourth.first, "PATCH /api/storage/config/ui HTTP/1.1");
        assert_eq!(fourth.body, json!({"settings":{"highContrast":"on"}}));
        fourth
            .reply(
                200,
                json!({"settings":{"locale":"fr","highContrast":"on","missionDeleteSessions":true}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            let prefs = shared.borrow();
            prefs.locale() == Some("fr")
                && prefs.contrast() == "on"
                && prefs
                    .saved(Owner::Config)
                    .is_some_and(|doc| doc["settings"]["missionDeleteSessions"] == true)
        })
        .await;
    });
}

#[test]
fn authoritative_config_read_survives_sse_invalidation_ahead_of_queued_document_patch() {
    platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        click(&mut rt, "mission-delete-sessions");
        tick(&mut rt);
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );

        // Queue a Document write while Missions PATCH is in flight.
        shared.borrow_mut().set_contrast("on");
        patch
            .reply(
                200,
                json!({"settings":{"locale":"en","missionDeleteSessions":true}}),
            )
            .await;

        // First authoritative GET starts.
        let first_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            first_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );

        // An invalidation arrives while the first authoritative GET is in flight,
        // causing its response to be discarded as stale.
        shared.borrow_mut().invalidate(Owner::Config);
        first_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionDeleteSessions":true}}),
            )
            .await;

        // The replacement authoritative GET must still run ahead of the queued contrast PATCH.
        let second_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            second_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        second_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionDeleteSessions":true}}),
            )
            .await;

        // Only after the authoritative GET publishes cleanly does Document send highContrast PATCH.
        let contrast_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            contrast_patch.first,
            "PATCH /api/storage/config/ui HTTP/1.1"
        );
        assert_eq!(
            contrast_patch.body,
            json!({"settings":{"highContrast":"on"}})
        );
        contrast_patch
            .reply(
                200,
                json!({"settings":{"locale":"en","highContrast":"on","missionDeleteSessions":true}}),
            )
            .await;
        wait_until(|| {
            tick(&mut rt);
            let prefs = shared.borrow();
            prefs.contrast() == "on"
                && prefs
                    .saved(Owner::Config)
                    .is_some_and(|doc| doc["settings"]["missionDeleteSessions"] == true)
        })
        .await;
    });
}

#[test]
fn library_post_send_conflict_triggers_authoritative_read_ahead_of_queued_document_patch() {
    platform::block_on(async {
        let initial_model = json!({
            "version": 1,
            "id": "004633fb-53c4-477c-8b01-4cc5c177724b",
            "name": "Alpha",
            "objective": "Check alpha",
            "notes": "",
            "template": "custom"
        });
        let updated_model = json!({
            "version": 1,
            "id": "114633fb-53c4-477c-8b01-4cc5c177724b",
            "name": "Beta",
            "objective": "Check beta",
            "notes": "",
            "template": "custom"
        });
        let (listener, mut prefs) = fixture().await;
        prefs.apply_mission_config(json!({
            "settings": {
                "locale": "en",
                "missionModels": [initial_model]
            }
        }));
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        click(&mut rt, "mission-model-library-trigger");
        click_option(&mut rt, "mission-model-library", "Alpha");
        click(&mut rt, "mission-models-remove");
        click(&mut rt, "file-decision-confirm");
        tick(&mut rt);

        let remove_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            remove_patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        assert_eq!(
            remove_patch.body["patch"]["settings"]["missionModels"],
            json!([])
        );

        // Queue a Document PATCH while the library PATCH is in flight.
        shared.borrow_mut().set_contrast("on");
        remove_patch.reply(409, json!({"error":"conflict"})).await;

        // Post-send 409 must trigger an authoritative GET before Document's queued PATCH
        // and must never replay the failed library PATCH.
        let reconcile_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            reconcile_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        reconcile_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionModels":[updated_model]}}),
            )
            .await;

        let contrast_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            contrast_patch.first,
            "PATCH /api/storage/config/ui HTTP/1.1"
        );
        assert_eq!(
            contrast_patch.body,
            json!({"settings":{"highContrast":"on"}})
        );
        contrast_patch
            .reply(
                200,
                json!({"settings":{"locale":"en","highContrast":"on","missionModels":[updated_model]}}),
            )
            .await;

        wait_until(|| {
            tick(&mut rt);
            let prefs = shared.borrow();
            prefs.contrast() == "on"
                && prefs.saved(Owner::Config).is_some_and(|doc| {
                    doc["settings"]["missionModels"][0]["id"]
                        == "114633fb-53c4-477c-8b01-4cc5c177724b"
                })
                && prefs.missions.has_unconfirmed()
        })
        .await;
    });
}

#[test]
fn native_flush_exits_promptly_when_missions_queued_edit_cannot_start_after_transport_loss() {
    let (listener, shared, _rt) = platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Hold delete_flight at pre_patch_gate and queue a DefaultsEdit behind it.
        let (release_patch, patch_gate) = bounded(1);
        shared.borrow_mut().missions.set_pre_patch_gate(patch_gate);
        click(&mut rt, "mission-delete-sessions");
        tick(&mut rt);
        shared.borrow_mut().missions.queue_role_edit(
            codenomad_client::settings::missions::MissionDefaultScope::All,
            "coordinator",
            codenomad_client::settings::missions::ExecutionChoice::default(),
            codenomad_client::settings::missions::ExecutionChoice {
                agent: codenomad_client::settings::missions::FieldChoice::Value("lead".into()),
                ..Default::default()
            },
        );
        tick(&mut rt);
        assert!(
            shared.borrow().missions.defaults_writing(),
            "DefaultsEdit must be queued behind the gated delete_flight"
        );

        // Lose transport with no config GET scheduled and wait for the gated pre-send abort
        // to settle deterministically before exercising flush() outside block_on.
        shared.borrow_mut().mark_transport_lost();
        release_patch.send(()).await.unwrap();
        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().missions.config_write_in_flight()
        })
        .await;
        (listener, shared, rt)
    });

    let started = std::time::Instant::now();
    let flushed = shared.borrow_mut().flush();
    assert!(
        !flushed,
        "flush must report unconfirmed Missions writes when transport is lost"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "flush must not spin waiting for an unstartable Missions edit, took {:?}",
        started.elapsed()
    );
    platform::block_on(async {
        assert!(
            timeout(Duration::from_millis(100), listener.accept())
                .await
                .is_err(),
            "no HTTP write may be sent during flush after transport loss"
        );
    });
}
