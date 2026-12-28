use super::*;

fn model_ref(provider: &str, id: &str, variant: Option<&str>) -> Model {
    Model {
        provider: provider.into(),
        id: id.into(),
        variant: variant.map(Into::into),
    }
}

fn call(
    store: &mut Store,
    session: &str,
    tool: &str,
    arguments: Value,
    defaults: &ProfileDefaults,
    now: i64,
) -> Value {
    let action = serde_json::from_value(json!({ "tool": tool, "arguments": arguments })).unwrap();
    act_with_defaults(store, session, action, defaults, now).unwrap()
}

#[test]
fn resolves_fields_independently_and_keeps_explicit_separate_from_inherit() {
    let raw_defaults = json!([
        {
            "template": "custom",
            "profiles": {
                "coordinator": {
                    "agent": "build",
                    "model": { "providerID": "p", "id": "m1", "variant": "low" }
                },
                "roles": {
                    "specialist": {
                        "agent": "general",
                        "model": { "providerID": "p", "id": "m2" },
                        "variant": "medium"
                    }
                }
            }
        },
        {
            "template": "debug",
            "profiles": {
                "coordinator": { "agent": "plan" },
                "roles": {
                    "implementer": { "variant": null },
                    "validator": { "model": { "providerID": "p", "id": "m2" } }
                }
            }
        }
    ]);
    // Legacy `custom` becomes `all` when no `all` entry exists.
    let defaults = parse_profile_defaults(Some(&raw_defaults));
    let mut mission_choices = ProfileChoices::default();
    mission_choices.roles.insert(
        "validator".into(),
        ExecutionChoice {
            agent: FieldChoice::Inherit,
            model: FieldChoice::Value(ModelId {
                provider: "p".into(),
                id: "m2".into(),
            }),
            variant: FieldChoice::Inherit,
        },
    );
    let resolved = resolve_profiles("debug", &defaults, &mission_choices);
    // Changing only agent in the scenario preserves Global's model and variant.
    assert_eq!(
        resolved.coordinator,
        Execution {
            agent: Some("plan".into()),
            model: Some(model_ref("p", "m1", Some("low"))),
        }
    );
    // Explicit null variant overrides Global's medium variant without clearing the inherited model.
    assert_eq!(
        resolved.roles.get("implementer"),
        Some(&Execution {
            agent: Some("general".into()),
            model: Some(model_ref("p", "m2", None)),
        })
    );
    assert_eq!(
        resolved.roles.get("validator"),
        Some(&Execution {
            agent: Some("general".into()),
            model: Some(model_ref("p", "m2", Some("medium"))),
        })
    );

    // Changing Global updates Inherit fields while explicit choices stay pinned.
    let updated_raw = json!([
        {
            "template": "all",
            "profiles": {
                "coordinator": {
                    "agent": "build",
                    "model": { "providerID": "p", "id": "m3" },
                    "variant": "high"
                },
                "roles": {
                    "specialist": {
                        "agent": "general",
                        "model": { "providerID": "p", "id": "m3" },
                        "variant": "xhigh"
                    }
                }
            }
        },
        {
            "template": "debug",
            "profiles": { "coordinator": { "agent": "plan" } }
        }
    ]);
    let updated = parse_profile_defaults(Some(&updated_raw));
    let resolved2 = resolve_profiles("debug", &updated, &mission_choices);
    assert_eq!(
        resolved2.coordinator.model,
        Some(model_ref("p", "m3", Some("high")))
    );
    assert_eq!(
        resolved2
            .roles
            .get("validator")
            .and_then(|e| e.model.as_ref()),
        Some(&model_ref("p", "m2", Some("xhigh")))
    );
}

#[test]
fn compare_never_inherits_global_model_into_arms_and_judge_follows_coordinator() {
    let raw_defaults = json!([{
        "template": "all",
        "profiles": {
            "coordinator": {
                "agent": "build",
                "model": { "providerID": "p", "id": "judge" },
                "variant": "high"
            },
            "roles": {
                "specialist": {
                    "agent": "general",
                    "model": { "providerID": "p", "id": "shared" },
                    "variant": "low"
                }
            }
        }
    }]);
    let defaults = parse_profile_defaults(Some(&raw_defaults));
    let mut choices = ProfileChoices::default();
    for (role, id) in [("model-a", "a"), ("model-b", "b")] {
        choices.roles.insert(
            role.into(),
            ExecutionChoice {
                model: FieldChoice::Value(ModelId {
                    provider: "p".into(),
                    id: id.into(),
                }),
                ..Default::default()
            },
        );
    }
    let empty_resolved = resolve_profiles("compare", &defaults, &ProfileChoices::default());
    assert!(
        empty_resolved
            .roles
            .get("model-a")
            .and_then(|e| e.model.as_ref())
            .is_none()
    );
    assert!(
        empty_resolved
            .roles
            .get("model-b")
            .and_then(|e| e.model.as_ref())
            .is_none()
    );
    assert_eq!(
        empty_resolved.roles.get("comparator"),
        Some(&Execution {
            agent: Some("general".into()),
            model: Some(model_ref("p", "judge", Some("high"))),
        })
    );
    let resolved = resolve_profiles("compare", &defaults, &choices);
    assert_eq!(
        resolved.roles.get("model-a"),
        Some(&Execution {
            agent: Some("general".into()),
            model: Some(model_ref("p", "a", Some("low"))),
        })
    );
    check("compare", &resolved).unwrap();
}

#[test]
fn dedicated_session_rejects_preexisting_draft_and_shared_sessions() {
    let mut store = Store::in_memory().unwrap();
    // Created for Mission and exclusive -> true.
    let owned = store
        .create(
            &NewMission {
                title: "Owned".into(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert!(!store.dedicated_session(&owned.id).unwrap());
    let pass = store.open_pass(&owned.id, &manual(), 2).unwrap().unwrap();
    let made = session_id(&pass.id);
    store.give_session(&pass.id, &made).unwrap();
    assert!(store.dedicated_session(&owned.id).unwrap());

    // Pre-existing session -> false.
    let reused = store
        .create(
            &NewMission {
                title: "Reused".into(),
                session: Some("ses_user".into()),
                ..Default::default()
            },
            3,
        )
        .unwrap();
    assert!(!store.dedicated_session(&reused.id).unwrap());

    // Shared with any other Mission (even Draft) -> false.
    let other = store
        .create(
            &NewMission {
                title: "Other".into(),
                session: Some(made.clone()),
                ..Default::default()
            },
            4,
        )
        .unwrap();
    assert!(!store.dedicated_session(&owned.id).unwrap());
    assert!(!store.dedicated_session(&other.id).unwrap());

    store.remove(&other.id, 5).unwrap();
    assert!(store.dedicated_session(&owned.id).unwrap());
}

#[test]
fn plan_merges_sub_missions_field_by_field_and_start_returns_frozen_profile() {
    let mut store = Store::in_memory().unwrap();
    let defaults = parse_profile_defaults(Some(&json!([
        {
            "template": "all",
            "profiles": {
                "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "coord" }, "variant": "low" },
                "roles": { "specialist": { "agent": "general", "model": { "providerID": "p", "id": "task" }, "variant": "medium" } }
            }
        },
        {
            "template": "debug",
            "profiles": {
                "roles": { "diagnostician": { "model": { "providerID": "p", "id": "diag" }, "variant": "high" } }
            }
        }
    ])));
    let parent_profiles = resolve_profiles("debug", &defaults, &ProfileChoices::default());
    let parent = store
        .create(
            &NewMission {
                title: "Parent".into(),
                playbook: "debug".into(),
                profiles: parent_profiles,
                session: Some("ses_parent".into()),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    store.open_pass(&parent.id, &manual(), 2).unwrap();

    // Same playbook inherits parent roles and merges partial patch; different playbook uses target scenario defaults.
    call(
        &mut store,
        "ses_parent",
        "plan",
        json!({
            "set": [
                { "key": "same", "title": "Same", "brief": "B", "playbook": "debug",
                  "profiles": { "roles": { "diagnostician": { "agent": "plan" } } } },
                { "key": "other", "title": "Other", "brief": "B", "playbook": "wayfinder",
                  "profiles": { "coordinator": { "agent": "build" } } },
                { "key": "work", "title": "Work", "brief": "B", "role": "diagnostician" }
            ]
        }),
        &defaults,
        3,
    );
    let plan = store
        .plan(&parent.id, store.mission(&parent.id).unwrap().plan)
        .unwrap();
    let child_id = |key: &str| match &plan.iter().find(|s| s.key == key).unwrap().kind {
        StepKind::Mission { id } => id.clone(),
        _ => panic!("expected sub-mission"),
    };
    let same = store.mission(&child_id("same")).unwrap();
    assert_eq!(
        same.profiles.roles.get("diagnostician"),
        Some(&Execution {
            agent: Some("plan".into()),
            model: Some(model_ref("p", "diag", Some("high"))),
        })
    );
    let other = store.mission(&child_id("other")).unwrap();
    assert_eq!(
        other.profiles.coordinator.model,
        Some(model_ref("p", "coord", Some("low")))
    );
    assert_eq!(other.profiles.roles.get("diagnostician"), None);

    // Updating a sub-Mission partially keeps omitted fields intact.
    call(
        &mut store,
        "ses_parent",
        "plan",
        json!({ "set": [{ "key": "same", "profiles": { "roles": { "diagnostician": { "model": { "providerID": "p", "id": "diag2" } } } } }] }),
        &defaults,
        4,
    );
    let same_after = store.mission(&child_id("same")).unwrap();
    assert_eq!(
        same_after.profiles.roles.get("diagnostician"),
        Some(&Execution {
            agent: Some("plan".into()),
            model: Some(model_ref("p", "diag2", None)),
        })
    );

    // `start` freezes the resolved profile so attaching a session after an edit returns the first attempt's profile.
    let started = call(
        &mut store,
        "ses_parent",
        "start",
        json!({ "step": "work" }),
        &defaults,
        5,
    );
    assert_eq!(
        started["profile"],
        json!({ "agent": "general", "model": { "providerID": "p", "id": "diag", "variant": "high" } })
    );
    let mut edited_profiles = parent.profiles.clone();
    edited_profiles.roles.insert(
        "diagnostician".into(),
        Execution {
            agent: Some("other".into()),
            model: Some(model_ref("p", "changed", Some("low"))),
        },
    );
    store
        .edit(
            &parent.id,
            None,
            &Edit {
                profiles: Some(edited_profiles),
                ..Default::default()
            },
            6,
        )
        .unwrap();
    let linked = call(
        &mut store,
        "ses_parent",
        "start",
        json!({ "step": "work", "session": "ses_worker" }),
        &defaults,
        7,
    );
    assert_eq!(linked["already_started"], json!(true));
    assert_eq!(linked["profile"], started["profile"]);
}

#[test]
fn existing_mission_without_choices_row_keeps_profiles_untouched() {
    let mut store = Store::in_memory().unwrap();
    let profiles = Profiles {
        coordinator: Execution {
            agent: Some("build".into()),
            model: Some(model_ref("p", "old", Some("high"))),
        },
        roles: Default::default(),
    };
    let mission = store
        .create(
            &NewMission {
                title: "Legacy".into(),
                playbook: "custom".into(),
                profiles: profiles.clone(),
                ..Default::default()
            },
            1,
        )
        .unwrap();
    assert_eq!(store.profile_choices(&mission.id).unwrap(), None);
    let doc = document(&store, &mission, "/repo").unwrap();
    assert_eq!(doc["profiles"], json!(profiles));
    assert!(doc.get("profileChoices").is_none());
    assert_eq!(doc["coordinatorDedicated"], json!(false));
    assert_eq!(doc["coordinatorSyncPending"], json!(false));
}
