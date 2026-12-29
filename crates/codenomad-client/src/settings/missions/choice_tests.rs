//! Unit tests for three-tier Mission profile choice resolution, freezing, legacy conversion, and serde.
use super::*;
use serde_json::json;

fn model(provider: &str, id: &str, variants: &[&str]) -> ProfileModel {
    ProfileModel {
        provider_id: provider.into(),
        provider_name: provider.into(),
        id: id.into(),
        name: id.into(),
        variants: variants.iter().map(|v| (*v).to_owned()).collect(),
    }
}

fn sample_defaults() -> Vec<MissionProfileDefault> {
    normalize_mission_defaults(Some(&json!([
        {
            "template": "all",
            "profiles": {
                "coordinator": {
                    "agent": "plan",
                    "model": { "providerID": "p", "id": "coord-global" },
                    "variant": "low"
                },
                "roles": {
                    "specialist": {
                        "agent": "build",
                        "model": { "providerID": "p", "id": "task-global" },
                        "variant": "medium"
                    }
                }
            }
        },
        {
            "template": "debug",
            "profiles": {
                "coordinator": { "agent": "architect" },
                "roles": {
                    "diagnostician": { "variant": "high" },
                    "implementer": { "model": { "providerID": "p", "id": "task-scen" } }
                }
            }
        },
        {
            "template": "compare",
            "profiles": {
                "roles": {
                    "model-a": { "model": { "providerID": "p", "id": "arm-a" } }
                }
            }
        }
    ])))
}

#[test]
fn resolves_three_tier_mission_choices_and_breaks_inheritance_with_default() {
    let defaults = sample_defaults();
    let choices: ProfileChoices = serde_json::from_value(json!({
        "coordinator": { "variant": null },
        "roles": {
            "diagnostician": { "agent": "custom-diag" },
            "implementer": { "model": { "providerID": "p", "id": "task-own" } },
            "validator": { "model": null }
        }
    }))
    .unwrap();

    let resolved = resolve_mission_choices(&defaults, MissionTemplate::Debug, &choices).unwrap();
    let coord = resolved.coordinator.as_ref().unwrap();
    assert_eq!(coord.agent.as_deref(), Some("architect"));
    assert_eq!(
        coord
            .model
            .as_ref()
            .map(|m| (m.id.as_str(), m.variant.as_deref())),
        Some(("coord-global", None))
    );

    let diag = &resolved.roles["diagnostician"];
    assert_eq!(diag.agent.as_deref(), Some("custom-diag"));
    assert_eq!(
        diag.model
            .as_ref()
            .map(|m| (m.id.as_str(), m.variant.as_deref())),
        Some(("task-global", Some("high")))
    );

    let impl_role = &resolved.roles["implementer"];
    assert_eq!(
        impl_role
            .model
            .as_ref()
            .map(|m| (m.id.as_str(), m.variant.as_deref())),
        Some(("task-own", Some("medium")))
    );

    let validator = &resolved.roles["validator"];
    assert_eq!(validator.agent.as_deref(), Some("build"));
    assert!(validator.model.is_none());
}

#[test]
fn compare_arms_inherit_scenario_only_and_comparator_tracks_mission_coordinator() {
    let defaults = sample_defaults();
    let mut choices = ProfileChoices::default();
    choices.coordinator.model = FieldChoice::Value(MissionModelId {
        provider_id: "p".into(),
        id: "judge-own".into(),
    });
    choices.coordinator.variant = FieldChoice::Value("xhigh".into());

    let resolved = resolve_mission_choices(&defaults, MissionTemplate::Compare, &choices).unwrap();
    assert_eq!(
        resolved.roles["model-a"]
            .model
            .as_ref()
            .map(|m| (m.id.as_str(), m.variant.as_deref())),
        Some(("arm-a", Some("medium")))
    );
    assert!(resolved.roles["model-b"].model.is_none());
    assert_eq!(
        resolved.roles["comparator"]
            .model
            .as_ref()
            .map(|m| (m.id.as_str(), m.variant.as_deref())),
        Some(("judge-own", Some("xhigh")))
    );
    assert_eq!(
        inherited_variant_for_mission(&defaults, MissionTemplate::Compare, &choices, "comparator")
            .as_deref(),
        Some("xhigh")
    );
    let compare_override = normalize_mission_defaults(Some(&json!([
        {
            "template": "all",
            "profiles": {
                "coordinator": { "model": { "providerID": "p", "id": "coord-global" }, "variant": "low" }
            }
        },
        {
            "template": "compare",
            "profiles": { "roles": { "comparator": { "variant": "high" } } }
        }
    ])));
    assert_eq!(
        inherited_variant_for_mission(
            &compare_override,
            MissionTemplate::Compare,
            &ProfileChoices::default(),
            "comparator"
        )
        .as_deref(),
        Some("high")
    );
    let compare_null_override = normalize_mission_defaults(Some(&json!([
        {
            "template": "all",
            "profiles": {
                "coordinator": { "model": { "providerID": "p", "id": "coord-global" }, "variant": "low" }
            }
        },
        {
            "template": "compare",
            "profiles": { "roles": { "comparator": { "variant": null } } }
        }
    ])));
    assert_eq!(
        inherited_variant_for_mission(
            &compare_null_override,
            MissionTemplate::Compare,
            &ProfileChoices::default(),
            "comparator"
        ),
        None
    );
    assert_eq!(
        inherited_variant_for_mission(&defaults, MissionTemplate::Debug, &choices, "diagnostician")
            .as_deref(),
        Some("high")
    );
    choices.coordinator.model = FieldChoice::Default;
    assert_eq!(
        inherited_variant_for_mission(&defaults, MissionTemplate::Compare, &choices, "comparator"),
        None
    );
}

#[test]
fn freeze_sanitizes_variants_and_turns_empty_fields_into_explicit_default() {
    let defaults = sample_defaults();
    let models = [
        model("p", "coord-global", &["low"]),
        model("p", "task-global", &["low"]),
        model("p", "task-scen", &[]),
    ];
    let choices = ProfileChoices::default();
    assert!(choices.has_inheriting_field(MissionTemplate::Debug));
    let frozen = freeze_mission_choices(&defaults, MissionTemplate::Debug, &choices, &models);
    assert!(!frozen.has_inheriting_field(MissionTemplate::Debug));
    assert_eq!(
        frozen.coordinator.agent,
        FieldChoice::Value("architect".into())
    );
    assert_eq!(frozen.coordinator.variant, FieldChoice::Value("low".into()));
    // Scenario variant "high" is unsupported by p/task-global (only "low"), so it freezes to Default.
    assert_eq!(frozen.roles["diagnostician"].variant, FieldChoice::Default);
    assert_eq!(frozen.roles["implementer"].variant, FieldChoice::Default);

    // Changing Global afterward does not affect frozen choices.
    let updated = normalize_mission_defaults(Some(&json!([{
        "template": "all",
        "profiles": {
            "coordinator": { "agent": "other", "model": { "providerID": "p", "id": "new" }, "variant": "max" }
        }
    }])));
    let resolved = resolve_mission_choices(&updated, MissionTemplate::Debug, &frozen).unwrap();
    assert_eq!(
        resolved
            .coordinator
            .as_ref()
            .and_then(|c| c.agent.as_deref()),
        Some("architect")
    );
}

#[test]
fn legacy_conversion_and_profile_choices_serde_round_trip() {
    let profiles = MissionProfiles {
        coordinator: Some(MissionExecution {
            agent: Some("plan".into()),
            model: Some(MissionModelRef {
                provider_id: "p".into(),
                id: "m".into(),
                variant: None,
            }),
        }),
        roles: BTreeMap::new(),
    };
    let legacy = profile_choices_from_legacy(MissionTemplate::Custom, Some(&profiles));
    assert!(!legacy.has_inheriting_field(MissionTemplate::Custom));
    assert_eq!(legacy.coordinator.agent, FieldChoice::Value("plan".into()));
    assert_eq!(legacy.coordinator.variant, FieldChoice::Default);
    assert_eq!(legacy.roles["specialist"].agent, FieldChoice::Default);
    assert_eq!(legacy.roles["specialist"].model, FieldChoice::Default);

    let encoded = serde_json::to_value(&legacy).unwrap();
    let decoded: ProfileChoices = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded, legacy);
    assert!(serde_json::from_value::<ProfileChoices>(json!({"extra": {}})).is_err());
    assert!(serde_json::from_value::<ProfileChoices>(json!({"roles": {" ": {}}})).is_err());
}
