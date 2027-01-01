use super::*;
use serde_json::json;

#[test]
fn calendar_configuration_validates_profiles_and_coordinator_serialization() {
    let mut cfg = sample_configuration(vec![cron("0 9 * * *", "UTC")]);
    cfg.validate().unwrap();
    let encoded = serde_json::to_value(&cfg).unwrap();
    assert!(encoded.get("coordinatorGoal").is_none());
    assert!(encoded.get("notes").is_none());
    assert!(encoded.get("coordinatorSessionID").is_none());
    assert!(encoded.get("watchedConversationIDs").is_none());

    // Reserved carrier session IDs are rejected.
    for reserved in ["ses_cn_schedule_calendar_abc", "ses_cn_goal_proj"] {
        cfg.coordinator_session_id = Some(reserved.into());
        assert!(cfg.validate().is_err(), "{reserved}");
    }

    cfg.coordinator_session_id = Some("ses_coord".into());
    cfg.validate().unwrap();

    // Roles left on the native defaults are accepted.
    cfg.profiles
        .as_mut()
        .unwrap()
        .roles
        .as_mut()
        .unwrap()
        .clear();
    cfg.validate().unwrap();

    // Compare template requires distinct models for model-a and model-b.
    let mut compare = sample_configuration(vec![cron("0 9 * * *", "UTC")]);
    compare.template = Some(Template::Compare);
    let same = explicit_profile("build", "openai", "gpt-5");
    compare.profiles = Some(Profiles {
        coordinator: Some(same.clone()),
        roles: Some(BTreeMap::from([
            ("model-a".into(), same.clone()),
            ("model-b".into(), same.clone()),
            ("comparator".into(), same),
        ])),
    });
    assert!(compare.validate().is_err());
    compare
        .profiles
        .as_mut()
        .unwrap()
        .roles
        .as_mut()
        .unwrap()
        .insert(
            "model-b".into(),
            explicit_profile("build", "anthropic", "claude-opus"),
        );
    compare.validate().unwrap();

    // One-time Compare configuration without profiles also fails closed.
    let mut one_time_compare = sample_configuration(vec![LaunchCriterion::Now]);
    one_time_compare.template = Some(Template::Compare);
    one_time_compare.profiles = None;
    assert!(one_time_compare.validate().is_err());

    // Saving an existing calendar without touching profiles (`profiles: None`, `paused: None`)
    // succeeds for both metadata-only and schedule-only updates. A creation (`paused: Some`)
    // without profiles and a save with partial ones use the native defaults.
    let mut update_cfg = sample_configuration(vec![cron("0 10 * * *", "UTC")]);
    update_cfg.profiles = None;
    let update_schedule_only = CalendarSaveRequest {
        configuration: update_cfg.clone(),
        directory: None,
        paused: None,
    };
    update_schedule_only.validate().unwrap();

    let mut update_metadata_only = update_schedule_only.clone();
    update_metadata_only.configuration.launch = None;
    update_metadata_only.validate().unwrap();

    let create_without_profiles = CalendarSaveRequest {
        configuration: update_cfg,
        directory: None,
        paused: Some(false),
    };
    create_without_profiles.validate().unwrap();

    let mut partial_profiles_save = update_metadata_only;
    partial_profiles_save.configuration.profiles = Some(Profiles {
        coordinator: Some(ExecutionProfile {
            agent: None,
            model: Some(ModelRef {
                provider_id: "openai".into(),
                id: "gpt-5".into(),
                variant: None,
            }),
        }),
        roles: None,
    });
    partial_profiles_save.validate().unwrap();

    // When a save patch omits `template` (playbook unchanged), client validation must not assume
    // `Custom` and reject non-Custom playbook roles such as Debug's roles.
    let debug_profile = explicit_profile("build", "anthropic", "claude-sonnet");
    let debug_roles = Template::Debug
        .allowed_roles()
        .iter()
        .map(|role| ((*role).to_owned(), debug_profile.clone()))
        .collect();
    let debug_profiles_patch = CalendarSaveRequest {
        configuration: CalendarConfiguration {
            title: None,
            objective: None,
            notes: None,
            template: None,
            profiles: Some(Profiles {
                coordinator: Some(debug_profile),
                roles: Some(debug_roles),
            }),
            profile_choices: None,
            task_mode: None,
            coordinator_session_id: None,
            parent_id: None,
            launch: None,
            unattended: None,
        },
        directory: None,
        paused: None,
    };
    debug_profiles_patch.validate().unwrap();
}

#[test]
fn calendar_configuration_and_view_round_trip_optional_parent_id() {
    let mut cfg = sample_configuration(vec![cron("0 9 * * *", "UTC")]);
    cfg.parent_id = Some("msn_root".into());
    cfg.validate().unwrap();
    let wire = serde_json::to_value(&cfg).unwrap();
    assert_eq!(wire["parentID"], "msn_root");
    let back: CalendarConfiguration = serde_json::from_value(wire).unwrap();
    assert_eq!(back.parent_id.as_deref(), Some("msn_root"));

    cfg.parent_id = Some(String::new());
    assert!(cfg.validate().is_err());

    let CalendarOutcome::Ok(views) = settle_calendar(
        StatusCode::OK,
        json!({
            "calendars": [{
                "id": "msn_child",
                "title": "Child UI Mission",
                "paused": false,
                "missionID": "msn_child",
                "mission": {
                    "title": "Child UI Mission",
                    "objective": "Build tree navigation",
                    "notes": null,
                    "template": "custom",
                    "taskMode": "native",
                    "parentID": "msn_root"
                },
                "rules": [{
                    "automationID": "aut_child_0",
                    "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
                    "tz": "UTC",
                    "runCount": 0
                }]
            }]
        }),
    )
    .unwrap() else {
        panic!("expected ok");
    };
    assert_eq!(views[0].mission.parent_id.as_deref(), Some("msn_root"));
}
