use super::super::{
    missions::{click, make_window, next_request, settle_meta, tick},
    *,
};

#[test]
fn delete_sessions_lost_ack_clears_error_after_authoritative_get_confirms_value() {
    platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Toggle missionDeleteSessions on and drop the PATCH response without replying (lost ack).
        click(&mut rt, "mission-delete-sessions");
        let patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        drop(patch);

        // Authoritative GET returns missionDeleteSessions=true (the server did apply the write).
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

        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
        assert!(
            !shared.borrow().missions.has_unconfirmed(),
            "authoritative GET confirming missionDeleteSessions=true must clear delete_failed"
        );
    });
}

#[test]
fn native_flush_drains_more_than_eight_queued_missions_defaults_edits() {
    let (listener, shared, first_patch, _rt) = platform::block_on(async {
        let (listener, prefs) = fixture().await;
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // Start 1st Role edit and hold its PATCH open, then queue 9 more toggles (10 total = 20 ops).
        let role_exec = |agent: &str| codenomad_client::settings::missions::ExecutionChoice {
            agent: codenomad_client::settings::missions::FieldChoice::Value(agent.into()),
            ..Default::default()
        };
        shared.borrow_mut().missions.queue_role_edit(
            codenomad_client::settings::missions::MissionDefaultScope::All,
            "coordinator",
            codenomad_client::settings::missions::ExecutionChoice::default(),
            role_exec("agent-0"),
        );
        let first_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            first_patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        for i in 0..9 {
            shared.borrow_mut().missions.queue_role_edit(
                codenomad_client::settings::missions::MissionDefaultScope::All,
                "coordinator",
                role_exec(&format!("agent-{i}")),
                role_exec(&format!("agent-{}", i + 1)),
            );
            tick(&mut rt);
        }
        (listener, shared, first_patch, rt)
    });

    let server = std::thread::spawn(move || {
        platform::block_on(async move {
            let mut latest =
                first_patch.body["patch"]["settings"]["missionProfileDefaults"].clone();
            assert!(!latest.is_null());
            first_patch
                .reply(
                    200,
                    json!({"settings":{"locale":"en","missionProfileDefaults":latest}}),
                )
                .await;
            let mut patches = 1usize;
            while patches < 10 {
                let req = request(&listener).await;
                if req.first == "GET /api/storage/config/ui?authoritative=1 HTTP/1.1" {
                    req.reply(
                        200,
                        json!({"settings":{"locale":"en","missionProfileDefaults":latest}}),
                    )
                    .await;
                } else {
                    assert_eq!(
                        req.first,
                        "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
                    );
                    latest = req.body["patch"]["settings"]["missionProfileDefaults"].clone();
                    assert!(!latest.is_null());
                    patches += 1;
                    req.reply(
                        200,
                        json!({"settings":{"locale":"en","missionProfileDefaults":latest}}),
                    )
                    .await;
                }
            }
            let final_get = request(&listener).await;
            assert_eq!(
                final_get.first,
                "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
            );
            final_get
                .reply(
                    200,
                    json!({"settings":{"locale":"en","missionProfileDefaults":latest}}),
                )
                .await;
            patches
        })
    });

    let flushed = shared.borrow_mut().flush();
    let count = server.join().unwrap();
    assert_eq!(count, 10, "all 10 queued defaults PATCHes must be sent");
    assert!(
        flushed,
        "native flush() must drain all 10 queued Missions defaults edits cleanly"
    );
}

#[test]
fn reset_profiles_works_without_project_and_succeeds_after_inflight_role_patch() {
    platform::block_on(async {
        let initial_defaults = json!([{
            "template": "all",
            "taskMode": "native",
            "profiles": {
                "coordinator": {
                    "agent": "build",
                    "model": { "providerID": "anthropic", "id": "claude" }
                }
            }
        }]);
        let (listener, mut prefs) = fixture().await;
        prefs.config.snapshot = Some(json!({
            "settings": {
                "locale": "en",
                "missionProfileDefaults": initial_defaults
            }
        }));
        let (shared, mut rt) = make_window(prefs);
        rt.frame(0.0);
        settle_meta(&listener, &mut rt).await;
        click(&mut rt, "settings-missions");
        tick(&mut rt);

        // No project open (provider_target == None): expand profiles disclosure and start a Role PATCH.
        assert!(shared.borrow().provider_target.is_none());
        shared.borrow_mut().missions.queue_role_edit(
            codenomad_client::settings::missions::MissionDefaultScope::All,
            "specialist",
            codenomad_client::settings::missions::ExecutionChoice::default(),
            codenomad_client::settings::missions::ExecutionChoice {
                agent: codenomad_client::settings::missions::FieldChoice::Value("worker".into()),
                ..Default::default()
            },
        );
        let role_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            role_patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        let after_role = role_patch.body["patch"]["settings"]["missionProfileDefaults"].clone();
        assert!(!after_role.is_null());

        // While Role PATCH is still in flight (and without a project!), click Reset profiles & confirm.
        click(&mut rt, "trigger");
        tick(&mut rt);
        click(&mut rt, "mission-reset-profiles");
        tick(&mut rt);
        click(&mut rt, "file-decision-confirm");
        tick(&mut rt);

        // Complete Role PATCH + authoritative GET.
        role_patch
            .reply(
                200,
                json!({"settings":{"locale":"en","missionProfileDefaults":after_role}}),
            )
            .await;
        let role_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            role_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        role_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionProfileDefaults":after_role}}),
            )
            .await;

        // Confirmed ResetProfiles must now send its PATCH preserving any wire taskMode and clearing profiles.
        let reset_patch = next_request(&listener, &mut rt).await;
        assert_eq!(
            reset_patch.first,
            "PATCH /api/storage/config/ui?conditional=missions-v1 HTTP/1.1"
        );
        let after_reset = reset_patch.body["patch"]["settings"]["missionProfileDefaults"].clone();
        assert_eq!(
            after_reset,
            json!([{"template":"all","profiles":{},"taskMode":"native"}]),
            "ResetProfiles must clear profiles while preserving existing wire taskMode"
        );
        reset_patch
            .reply(
                200,
                json!({"settings":{"locale":"en","missionProfileDefaults":after_reset}}),
            )
            .await;
        let reset_get = next_request(&listener, &mut rt).await;
        assert_eq!(
            reset_get.first,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
        );
        reset_get
            .reply(
                200,
                json!({"settings":{"locale":"en","missionProfileDefaults":after_reset}}),
            )
            .await;

        wait_until(|| {
            tick(&mut rt);
            !shared.borrow().missions.has_unconfirmed()
        })
        .await;
    });
}
