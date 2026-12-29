//! Mission execution-profile inheritance, mutation, and inline summary helpers.
use super::{
    ExecutionChoice, FieldChoice, MissionDefaultScope, MissionExecution, MissionModelId,
    MissionModelRef, MissionProfileDefault, MissionProfiles, MissionTemplate, ProfileChoices,
    ProfileModel,
};
use std::collections::BTreeMap;

fn resolve_choice_field<T: Clone>(own: &FieldChoice<T>, global: Option<&T>) -> Option<T> {
    match own {
        FieldChoice::Inherit => global.cloned(),
        FieldChoice::Default => None,
        FieldChoice::Value(value) => Some(value.clone()),
    }
}

fn resolve_three_tier<T: Clone>(
    own: &FieldChoice<T>,
    scen: &FieldChoice<T>,
    global: Option<&T>,
) -> Option<T> {
    match own {
        FieldChoice::Value(value) => Some(value.clone()),
        FieldChoice::Default => None,
        FieldChoice::Inherit => resolve_choice_field(scen, global),
    }
}

fn build_execution(
    agent: Option<String>,
    model: Option<MissionModelId>,
    variant: Option<String>,
) -> Option<MissionExecution> {
    let model = model.map(|m| MissionModelRef {
        provider_id: m.provider_id,
        id: m.id,
        variant,
    });
    let execution = MissionExecution { agent, model };
    (!execution.is_empty()).then_some(execution)
}

/// Resolves `Scenario -> Global` field by field, matching `codenomad_missions::resolve_profiles`.
pub fn mission_defaults_for(
    defaults: &[MissionProfileDefault],
    template: MissionTemplate,
    exceptions: bool,
) -> Option<MissionProfiles> {
    let empty = ProfileChoices::default();
    resolve_with_scope(defaults, template, exceptions, &empty)
}

/// Resolves `Mission -> Scenario -> Global` field by field, matching `codenomad_missions::resolve_profiles`.
pub fn resolve_mission_choices(
    defaults: &[MissionProfileDefault],
    template: MissionTemplate,
    choices: &ProfileChoices,
) -> Option<MissionProfiles> {
    resolve_with_scope(defaults, template, true, choices)
}

fn resolve_with_scope(
    defaults: &[MissionProfileDefault],
    template: MissionTemplate,
    exceptions: bool,
    choices: &ProfileChoices,
) -> Option<MissionProfiles> {
    let empty = ExecutionChoice::default();
    let base = defaults
        .iter()
        .find(|item| item.template == MissionDefaultScope::All)
        .map(|item| &item.profiles);
    let specific = exceptions
        .then(|| {
            defaults
                .iter()
                .find(|item| item.template == MissionDefaultScope::Template(template))
                .map(|item| &item.profiles)
        })
        .flatten();
    let global_coord = base.map(|p| &p.coordinator).unwrap_or(&empty);
    let global_task = base
        .and_then(|p| p.roles.get("specialist"))
        .unwrap_or(&empty);
    let scen_coord = specific.map(|p| &p.coordinator).unwrap_or(&empty);
    let coordinator = build_execution(
        resolve_three_tier(
            &choices.coordinator.agent,
            &scen_coord.agent,
            global_coord.agent.as_value(),
        ),
        resolve_three_tier(
            &choices.coordinator.model,
            &scen_coord.model,
            global_coord.model.as_value(),
        ),
        resolve_three_tier(
            &choices.coordinator.variant,
            &scen_coord.variant,
            global_coord.variant.as_value(),
        ),
    );
    let coord_model_id = coordinator.as_ref().and_then(|e| {
        e.model.as_ref().map(|m| MissionModelId {
            provider_id: m.provider_id.clone(),
            id: m.id.clone(),
        })
    });
    let coord_variant = coordinator
        .as_ref()
        .and_then(|e| e.model.as_ref()?.variant.as_ref());
    let mut roles = BTreeMap::new();
    for &role in template.roles() {
        let own = choices.roles.get(role).unwrap_or(&empty);
        let scen = specific.and_then(|p| p.roles.get(role)).unwrap_or(&empty);
        let agent = resolve_three_tier(&own.agent, &scen.agent, global_task.agent.as_value());
        let (model, variant) =
            if template == MissionTemplate::Compare && matches!(role, "model-a" | "model-b") {
                // Compare arms inherit their playbook override if set, never Global's model.
                (
                    resolve_three_tier(&own.model, &scen.model, None),
                    resolve_three_tier(&own.variant, &scen.variant, global_task.variant.as_value()),
                )
            } else if template == MissionTemplate::Compare && role == "comparator" {
                // Blind judge falls back to the coordinator's model and variant.
                (
                    resolve_three_tier(&own.model, &scen.model, coord_model_id.as_ref()),
                    resolve_three_tier(&own.variant, &scen.variant, coord_variant),
                )
            } else {
                (
                    resolve_three_tier(&own.model, &scen.model, global_task.model.as_value()),
                    resolve_three_tier(&own.variant, &scen.variant, global_task.variant.as_value()),
                )
            };
        if let Some(execution) = build_execution(agent, model, variant) {
            roles.insert(role.to_owned(), execution);
        }
    }
    let result = MissionProfiles { coordinator, roles };
    result.has_any().then_some(result)
}

/// Returns the variant `role` inherits in a Mission form when its own `variant` is `Inherit`.
pub fn inherited_variant_for_mission(
    defaults: &[MissionProfileDefault],
    template: MissionTemplate,
    choices: &ProfileChoices,
    role: &str,
) -> Option<String> {
    let empty = ExecutionChoice::default();
    let base = defaults
        .iter()
        .find(|item| item.template == MissionDefaultScope::All)
        .map(|item| &item.profiles);
    let specific = defaults
        .iter()
        .find(|item| item.template == MissionDefaultScope::Template(template))
        .map(|item| &item.profiles);
    let global_coord = base.map(|p| &p.coordinator).unwrap_or(&empty);
    let global_task = base
        .and_then(|p| p.roles.get("specialist"))
        .unwrap_or(&empty);
    let scen_coord = specific.map(|p| &p.coordinator).unwrap_or(&empty);
    if role == "coordinator" {
        return resolve_choice_field(&scen_coord.variant, global_coord.variant.as_value());
    }
    if template == MissionTemplate::Compare && role == "comparator" {
        let scen = specific.and_then(|p| p.roles.get(role)).unwrap_or(&empty);
        let coord_variant = resolve_three_tier(
            &choices.coordinator.model,
            &scen_coord.model,
            global_coord.model.as_value(),
        )
        .and_then(|_| {
            resolve_three_tier(
                &choices.coordinator.variant,
                &scen_coord.variant,
                global_coord.variant.as_value(),
            )
        });
        return resolve_choice_field(&scen.variant, coord_variant.as_ref());
    }
    let scen = specific.and_then(|p| p.roles.get(role)).unwrap_or(&empty);
    resolve_choice_field(&scen.variant, global_task.variant.as_value())
}

/// Replaces every `Inherit` field with its sanitized resolved value, or `Default` when empty.
pub fn freeze_mission_choices(
    defaults: &[MissionProfileDefault],
    template: MissionTemplate,
    choices: &ProfileChoices,
    models: &[ProfileModel],
) -> ProfileChoices {
    let resolved = resolve_mission_choices(defaults, template, choices)
        .map(|profiles| sanitize_profiles_with_catalog(profiles, models));
    let freeze_role = |own: &ExecutionChoice, exec: Option<&MissionExecution>| {
        let agent = match &own.agent {
            FieldChoice::Inherit => exec
                .and_then(|e| e.agent.clone())
                .map_or(FieldChoice::Default, FieldChoice::Value),
            other => other.clone(),
        };
        let model = match &own.model {
            FieldChoice::Inherit => {
                exec.and_then(|e| e.model.as_ref())
                    .map_or(FieldChoice::Default, |m| {
                        FieldChoice::Value(MissionModelId {
                            provider_id: m.provider_id.clone(),
                            id: m.id.clone(),
                        })
                    })
            }
            other => other.clone(),
        };
        let variant = match &own.variant {
            FieldChoice::Inherit => exec
                .and_then(|e| e.model.as_ref()?.variant.clone())
                .map_or(FieldChoice::Default, FieldChoice::Value),
            other => other.clone(),
        };
        ExecutionChoice {
            agent,
            model,
            variant,
        }
    };
    let coordinator = freeze_role(
        &choices.coordinator,
        resolved.as_ref().and_then(|p| p.coordinator.as_ref()),
    );
    let empty = ExecutionChoice::default();
    let mut roles = BTreeMap::new();
    for &role in template.roles() {
        roles.insert(
            role.to_owned(),
            freeze_role(
                choices.roles.get(role).unwrap_or(&empty),
                resolved.as_ref().and_then(|p| p.roles.get(role)),
            ),
        );
    }
    ProfileChoices { coordinator, roles }
}

/// Returns the variant `role` inherits when its own `variant` field is `FieldChoice::Inherit`.
pub fn inherited_variant_for(
    defaults: &[MissionProfileDefault],
    scope: MissionDefaultScope,
    role: &str,
) -> Option<String> {
    let template = scope.exception()?;
    let empty = ExecutionChoice::default();
    let base = defaults
        .iter()
        .find(|item| item.template == MissionDefaultScope::All)
        .map(|item| &item.profiles);
    let global_coord = base.map(|p| &p.coordinator).unwrap_or(&empty);
    let global_task = base
        .and_then(|p| p.roles.get("specialist"))
        .unwrap_or(&empty);
    if role == "coordinator" {
        return global_coord.variant.as_value().cloned();
    }
    if template == MissionTemplate::Compare && role == "comparator" {
        let scen_coord = defaults
            .iter()
            .find(|item| item.template == scope)
            .map(|item| &item.profiles.coordinator)
            .unwrap_or(&empty);
        resolve_choice_field(&scen_coord.model, global_coord.model.as_value())?;
        return resolve_choice_field(&scen_coord.variant, global_coord.variant.as_value());
    }
    global_task.variant.as_value().cloned()
}

/// Drops any variant that the cataloged model does not support, matching server sanitization.
pub fn sanitize_profiles_with_catalog(
    mut profiles: MissionProfiles,
    models: &[ProfileModel],
) -> MissionProfiles {
    let sanitize = |execution: &mut MissionExecution| {
        if let Some(model) = execution.model.as_mut()
            && let Some(variant) = model.variant.as_deref()
            && let Some(cataloged) = models
                .iter()
                .find(|m| m.provider_id == model.provider_id && m.id == model.id)
            && !cataloged.variants.iter().any(|v| v == variant)
        {
            model.variant = None;
        }
    };
    if let Some(coordinator) = profiles.coordinator.as_mut() {
        sanitize(coordinator);
    }
    for execution in profiles.roles.values_mut() {
        sanitize(execution);
    }
    profiles
}

pub fn role_profile(
    template: MissionTemplate,
    profiles: Option<&MissionProfiles>,
    role: &str,
) -> Option<MissionExecution> {
    let own = profiles.and_then(|p| p.role(role)).cloned();
    if template != MissionTemplate::Compare || role != "comparator" {
        return own;
    }
    let fallback_model = profiles.and_then(|p| p.coordinator.as_ref()?.model.clone());
    match (own, fallback_model) {
        (None, None) => None,
        (Some(mut own), fallback) => {
            if own.model.is_none() {
                own.model = fallback;
            }
            Some(own)
        }
        (None, Some(model)) => Some(MissionExecution {
            agent: None,
            model: Some(model),
        }),
    }
}

pub fn change_mission_profile(
    profiles: Option<&MissionProfiles>,
    role: &str,
    execution: MissionExecution,
) -> Option<MissionProfiles> {
    let selected = !execution.is_empty();
    let mut next = profiles.cloned().unwrap_or_default();
    if role == "coordinator" {
        next.coordinator = selected.then_some(execution);
    } else if selected {
        next.roles.insert(role.to_owned(), execution);
    } else {
        next.roles.remove(role);
    }
    next.has_any().then_some(next)
}

pub fn set_mission_profile_role(
    profiles: Option<&MissionProfiles>,
    role: &str,
    execution: Option<MissionExecution>,
) -> Option<MissionProfiles> {
    let mut next = profiles.cloned().unwrap_or_default();
    if role == "coordinator" {
        next.coordinator = execution;
    } else if let Some(execution) = execution {
        next.roles.insert(role.to_owned(), execution);
    } else {
        next.roles.remove(role);
    }
    next.has_any().then_some(next)
}

pub fn summary_groups(
    profiles: Option<&MissionProfiles>,
    template: MissionTemplate,
) -> Vec<(Vec<&'static str>, Option<MissionExecution>)> {
    let mut groups: Vec<(Vec<&'static str>, Option<MissionExecution>)> = Vec::new();
    for role in std::iter::once("coordinator").chain(template.roles().iter().copied()) {
        let requested = if role == "coordinator" {
            profiles.and_then(|p| p.coordinator.clone())
        } else {
            profiles.and_then(|p| p.role(role)).cloned()
        };
        let execution = requested.filter(|e| !e.is_empty());
        if let Some((list, _)) = groups
            .iter_mut()
            .find(|(_, existing)| existing == &execution)
        {
            list.push(role);
        } else {
            groups.push((vec![role], execution));
        }
    }
    groups
}

pub fn execution_label(
    execution: Option<&MissionExecution>,
    model_name: impl Fn(&MissionModelRef) -> Option<String>,
) -> Option<String> {
    let execution = execution?;
    let mut parts = Vec::new();
    if let Some(agent) = &execution.agent {
        parts.push(agent.clone());
    }
    if let Some(model) = &execution.model {
        parts.push(
            model_name(model).unwrap_or_else(|| format!("{}/{}", model.provider_id, model.id)),
        );
        if let Some(variant) = &model.variant {
            parts.push(variant.clone());
        }
    }
    (!parts.is_empty()).then(|| parts.join(" / "))
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use serde_json::json;

    #[test]
    fn audit_prefs_malformed_delete_choice_keeps_valid_mission_defaults() {
        use crate::missions::MissionPreferencesSnapshot;

        let mut config = json!({"settings": {
            "missionProfileDefaults": [{"template":"all","profiles":{"coordinator":{"agent":"plan"}}}]
        }});
        let snapshot = MissionPreferencesSnapshot::from_ui_config(&config);
        assert!(!snapshot.delete_managed_sessions);
        assert!(snapshot.defaults_valid);
        for choice in [json!("false"), json!("true"), json!(1), json!(null)] {
            config["settings"]["missionDeleteSessions"] = choice;
            assert_eq!(
                MissionPreferencesSnapshot::from_ui_config(&config),
                snapshot
            );
        }
        let profiles = mission_defaults_for(&snapshot.defaults, MissionTemplate::Debug, true);
        let agent = profiles.and_then(|p| p.coordinator?.agent);
        assert_eq!(agent.as_deref(), Some("plan"));

        let mut config = json!({"settings": {"missionDeleteSessions": true}});
        let snapshot = MissionPreferencesSnapshot::from_ui_config(&config);
        assert!(snapshot.delete_managed_sessions && snapshot.defaults_valid);
        assert!(snapshot.defaults.is_empty());
        config["settings"]["missionProfileDefaults"] = json!(null);
        assert_eq!(
            MissionPreferencesSnapshot::from_ui_config(&config),
            snapshot
        );
        config["settings"]["missionProfileDefaults"] =
            json!([{"template":"unknown","profiles":{}}]);
        let snapshot = MissionPreferencesSnapshot::from_ui_config(&config);
        assert!(snapshot.delete_managed_sessions);
        assert!(!snapshot.defaults_valid);
        assert!(snapshot.defaults.is_empty());

        let missing = MissionPreferencesSnapshot::from_ui_config(&json!({}));
        assert!(!missing.delete_managed_sessions);
        assert!(missing.defaults_valid && missing.defaults.is_empty());
    }

    #[test]
    fn defaults_migrate_legacy_custom_and_preserve_flexible_exception() {
        let legacy = json!([{
            "template": "custom",
            "profiles": { "coordinator": { "agent": "planner" } },
            "taskMode": "independent"
        }]);
        assert!(valid_mission_defaults(Some(&legacy)));
        let normalized = normalize_mission_defaults(Some(&legacy));
        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].template, MissionDefaultScope::All);
        assert_eq!(global_task_mode(&normalized), MissionTaskMode::Independent);
        let encoded = encode_mission_defaults(&[MissionProfileDefault {
            template: MissionDefaultScope::Template(MissionTemplate::Custom),
            profiles: ProfileChoices::default(),
            task_mode: None,
        }]);
        assert_eq!(encoded.as_array().unwrap().len(), 2);
        assert_eq!(encoded[0]["template"], "all");
        assert_eq!(encoded[1]["template"], "custom");
    }

    #[test]
    fn bom_only_id_and_unknown_role_fail_closed() {
        assert!(!valid_execution_id("\u{FEFF}"));
        assert!(!valid_execution_id(&"a".repeat(241)));
        assert!(!valid_mission_defaults(Some(
            &json!([{"template":"unknown","profiles":{}}])
        )));
        assert!(!valid_mission_defaults(Some(&json!([{
            "template": "custom",
            "profiles": { "roles": { "validator": { "agent": "a" } } }
        }]))));
    }

    #[test]
    fn compare_comparator_inherits_coordinator_model_not_global_specialist() {
        let defaults = normalize_mission_defaults(Some(&json!([{
            "template": "all",
            "profiles": {
                "coordinator": {
                    "agent": "plan",
                    "model": { "providerID": "p", "id": "coord-m" },
                    "variant": "high"
                },
                "roles": {
                    "specialist": {
                        "agent": "build",
                        "model": { "providerID": "p", "id": "task-m" },
                        "variant": "low"
                    }
                }
            }
        }])));
        let resolved = mission_defaults_for(&defaults, MissionTemplate::Compare, true).unwrap();
        assert_eq!(resolved.roles["model-a"].agent.as_deref(), Some("build"));
        assert!(resolved.roles["model-a"].model.is_none());
        let judge = role_profile(MissionTemplate::Compare, Some(&resolved), "comparator").unwrap();
        let judge_model = judge.model.unwrap();
        assert_eq!(
            (judge_model.id.as_str(), judge_model.variant.as_deref()),
            ("coord-m", Some("high"))
        );
    }

    #[test]
    fn resolves_fields_independently_and_reads_legacy_nested_variant() {
        let raw = json!([
            {
                "template": "all",
                "profiles": {
                    "coordinator": {
                        "agent": "build",
                        "model": { "providerID": "p", "id": "sonnet", "variant": "low" }
                    },
                    "roles": {
                        "specialist": {
                            "agent": "general",
                            "model": { "providerID": "p", "id": "sonnet" },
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
                        "validator": { "model": { "providerID": "p", "id": "sonnet" } }
                    }
                }
            }
        ]);
        assert!(valid_mission_defaults(Some(&raw)));
        let defaults = normalize_mission_defaults(Some(&raw));
        let resolved = mission_defaults_for(&defaults, MissionTemplate::Debug, true).unwrap();
        assert_eq!(
            resolved
                .coordinator
                .as_ref()
                .and_then(|e| e.agent.as_deref()),
            Some("plan")
        );
        assert_eq!(
            resolved
                .coordinator
                .as_ref()
                .and_then(|e| e.model.as_ref())
                .map(|m| (m.id.as_str(), m.variant.as_deref())),
            Some(("sonnet", Some("low")))
        );
        assert_eq!(
            resolved.roles["implementer"]
                .model
                .as_ref()
                .map(|m| (m.id.as_str(), m.variant.as_deref())),
            Some(("sonnet", None))
        );
        assert_eq!(
            resolved.roles["validator"]
                .model
                .as_ref()
                .map(|m| (m.id.as_str(), m.variant.as_deref())),
            Some(("sonnet", Some("medium")))
        );

        // When Global changes to gemini, validator keeps pinned sonnet while implementer follows gemini.
        let updated = normalize_mission_defaults(Some(&json!([
            {
                "template": "all",
                "profiles": {
                    "coordinator": { "agent": "build", "model": { "providerID": "p", "id": "gemini" }, "variant": "high" },
                    "roles": { "specialist": { "agent": "general", "model": { "providerID": "p", "id": "gemini" }, "variant": "xhigh" } }
                }
            },
            {
                "template": "debug",
                "profiles": {
                    "roles": {
                        "implementer": { "variant": null },
                        "validator": { "model": { "providerID": "p", "id": "sonnet" } }
                    }
                }
            }
        ])));
        let resolved2 = mission_defaults_for(&updated, MissionTemplate::Debug, true).unwrap();
        assert_eq!(
            resolved2.roles["implementer"]
                .model
                .as_ref()
                .map(|m| m.id.as_str()),
            Some("gemini")
        );
        assert_eq!(
            resolved2.roles["validator"]
                .model
                .as_ref()
                .map(|m| (m.id.as_str(), m.variant.as_deref())),
            Some(("sonnet", Some("xhigh")))
        );
    }

    #[test]
    fn compare_inherited_variant_requires_coordinator_model_and_preserves_null_model_variant() {
        let global_no_model = normalize_mission_defaults(Some(&json!([{
            "template": "all",
            "profiles": { "coordinator": { "variant": "high" } }
        }])));
        assert_eq!(
            inherited_variant_for(
                &global_no_model,
                MissionDefaultScope::Template(MissionTemplate::Compare),
                "comparator"
            ),
            None
        );

        let compare_null_model = normalize_mission_defaults(Some(&json!([
            {
                "template": "all",
                "profiles": {
                    "coordinator": { "model": { "providerID": "p", "id": "sonnet" }, "variant": "high" }
                }
            },
            {
                "template": "compare",
                "profiles": { "coordinator": { "model": null } }
            }
        ])));
        assert_eq!(
            inherited_variant_for(
                &compare_null_model,
                MissionDefaultScope::Template(MissionTemplate::Compare),
                "comparator"
            ),
            None
        );

        let with_model = normalize_mission_defaults(Some(&json!([{
            "template": "all",
            "profiles": {
                "coordinator": { "model": { "providerID": "p", "id": "sonnet" }, "variant": "high" }
            }
        }])));
        assert_eq!(
            inherited_variant_for(
                &with_model,
                MissionDefaultScope::Template(MissionTemplate::Compare),
                "comparator"
            )
            .as_deref(),
            Some("high")
        );

        let null_model_with_variant = normalize_mission_defaults(Some(&json!([{
            "template": "all",
            "profiles": { "coordinator": { "model": null, "variant": "high" } }
        }])));
        let coord = &null_model_with_variant[0].profiles.coordinator;
        assert_eq!(coord.model, FieldChoice::Default);
        assert_eq!(coord.variant, FieldChoice::Value("high".to_owned()));
        assert!(
            mission_defaults_for(&null_model_with_variant, MissionTemplate::Debug, true).is_none()
        );

        let compare_null_comparator = normalize_mission_defaults(Some(&json!([
            {
                "template": "all",
                "profiles": {
                    "coordinator": { "model": { "providerID": "p", "id": "sonnet" }, "variant": "high" }
                }
            },
            {
                "template": "compare",
                "profiles": { "roles": { "comparator": { "model": null } } }
            }
        ])));
        let resolved_compare =
            mission_defaults_for(&compare_null_comparator, MissionTemplate::Compare, true);
        let groups = summary_groups(resolved_compare.as_ref(), MissionTemplate::Compare);
        let judge_exec = groups
            .iter()
            .find(|(roles, _)| roles.contains(&"comparator"))
            .and_then(|(_, exec)| exec.as_ref());
        assert!(judge_exec.and_then(|e| e.model.as_ref()).is_none());
    }
}
