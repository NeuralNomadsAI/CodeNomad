//! Field-by-field Mission execution choices (`agent`, `model`, `variant`) and `Global -> Scenario -> Mission` resolution.
use crate::model::{Execution, Mission, Model, Profiles};
use crate::playbook::{has_role, role_ids};
use crate::store::{Error, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Three distinct states per field so an explicit value stays separate from inheriting defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FieldChoice<T> {
    #[default]
    Inherit,
    /// Explicitly requests OpenCode's default (serialized as JSON `null`).
    Default,
    Value(T),
}

impl<T> FieldChoice<T> {
    pub fn is_inherit(&self) -> bool {
        matches!(self, Self::Inherit)
    }

    pub fn as_value(&self) -> Option<&T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Inherit | Self::Default => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelId {
    #[serde(rename = "providerID")]
    pub provider: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecutionChoice {
    pub agent: FieldChoice<String>,
    pub model: FieldChoice<ModelId>,
    pub variant: FieldChoice<String>,
}

impl ExecutionChoice {
    pub fn is_empty(&self) -> bool {
        self.agent.is_inherit() && self.model.is_inherit() && self.variant.is_inherit()
    }
}

impl Serialize for ExecutionChoice {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = Map::new();
        insert_choice(&mut map, "agent", &self.agent, |v| Value::String(v.clone()));
        insert_choice(&mut map, "model", &self.model, |m| {
            serde_json::to_value(m).expect("ModelId serializes")
        });
        insert_choice(&mut map, "variant", &self.variant, |v| {
            Value::String(v.clone())
        });
        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ExecutionChoice {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        parse_execution_choice(&value, true).map_err(D::Error::custom)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileChoices {
    pub coordinator: ExecutionChoice,
    pub roles: BTreeMap<String, ExecutionChoice>,
}

impl ProfileChoices {
    pub fn is_empty(&self) -> bool {
        self.coordinator.is_empty() && self.roles.values().all(ExecutionChoice::is_empty)
    }
}

impl Serialize for ProfileChoices {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = Map::new();
        if !self.coordinator.is_empty() {
            map.insert(
                "coordinator".into(),
                serde_json::to_value(&self.coordinator).map_err(serde::ser::Error::custom)?,
            );
        }
        let roles: Map<String, Value> = self
            .roles
            .iter()
            .filter(|(_, choice)| !choice.is_empty())
            .map(|(role, choice)| {
                Ok((
                    role.clone(),
                    serde_json::to_value(choice).map_err(serde::ser::Error::custom)?,
                ))
            })
            .collect::<std::result::Result<_, S::Error>>()?;
        if !roles.is_empty() {
            map.insert("roles".into(), Value::Object(roles));
        }
        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProfileChoices {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        parse_profile_choices(&value).map_err(D::Error::custom)
    }
}

/// Server view of `ui.settings.missionProfileDefaults`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDefaults {
    pub global: ProfileChoices,
    pub scenarios: BTreeMap<String, ProfileChoices>,
}

/// Pending coordinator agent/model update queued for a dedicated session at rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoordinatorSync {
    pub mission: String,
    pub session: String,
    pub agent: Option<String>,
    pub model: Option<Model>,
    pub generation: i64,
}

fn insert_choice<T>(
    map: &mut Map<String, Value>,
    key: &str,
    choice: &FieldChoice<T>,
    encode: impl FnOnce(&T) -> Value,
) {
    match choice {
        FieldChoice::Inherit => {}
        FieldChoice::Default => {
            map.insert(key.into(), Value::Null);
        }
        FieldChoice::Value(value) => {
            map.insert(key.into(), encode(value));
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.chars().count() <= 240
}

fn parse_model_id_and_variant(
    value: &Value,
    strict: bool,
) -> std::result::Result<(ModelId, Option<FieldChoice<String>>), String> {
    let map = value
        .as_object()
        .ok_or_else(|| "Invalid model selection".to_owned())?;
    if strict
        && map
            .keys()
            .any(|k| !matches!(k.as_str(), "providerID" | "id" | "variant"))
    {
        return Err("Unknown field in model selection".into());
    }
    let provider = map
        .get("providerID")
        .and_then(Value::as_str)
        .filter(|s| valid_id(s))
        .ok_or_else(|| "Invalid model providerID".to_owned())?;
    let id = map
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| valid_id(s))
        .ok_or_else(|| "Invalid model id".to_owned())?;
    let legacy_variant = match map.get("variant") {
        None => None,
        Some(Value::Null) => Some(FieldChoice::Default),
        Some(Value::String(v)) if valid_id(v) => Some(FieldChoice::Value(v.clone())),
        Some(_) if strict => return Err("Invalid model variant".into()),
        Some(_) => None,
    };
    Ok((
        ModelId {
            provider: provider.to_owned(),
            id: id.to_owned(),
        },
        legacy_variant,
    ))
}

fn parse_execution_choice(
    value: &Value,
    strict: bool,
) -> std::result::Result<ExecutionChoice, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "Execution choice must be an object".to_owned())?;
    if strict
        && map
            .keys()
            .any(|k| !matches!(k.as_str(), "agent" | "model" | "variant"))
    {
        return Err("Unknown field in execution choice".into());
    }
    let agent = match map.get("agent") {
        None => FieldChoice::Inherit,
        Some(Value::Null) => FieldChoice::Default,
        Some(Value::String(s)) if valid_id(s) => FieldChoice::Value(s.clone()),
        Some(_) if strict => return Err("Invalid agent selection".into()),
        Some(_) => FieldChoice::Inherit,
    };
    let (model, legacy_variant) = match map.get("model") {
        None => (FieldChoice::Inherit, None),
        Some(Value::Null) => (FieldChoice::Default, None),
        Some(v) => match parse_model_id_and_variant(v, strict) {
            Ok((model_id, var)) => (FieldChoice::Value(model_id), var),
            Err(err) if strict => return Err(err),
            Err(_) => (FieldChoice::Inherit, None),
        },
    };
    let variant = match map.get("variant") {
        Some(Value::Null) => FieldChoice::Default,
        Some(Value::String(s)) if valid_id(s) => FieldChoice::Value(s.clone()),
        Some(_) if strict => return Err("Invalid variant selection".into()),
        Some(_) => FieldChoice::Inherit,
        None => legacy_variant.unwrap_or(FieldChoice::Inherit),
    };
    Ok(ExecutionChoice {
        agent,
        model,
        variant,
    })
}

fn parse_profile_choices(value: &Value) -> std::result::Result<ProfileChoices, String> {
    let map = value
        .as_object()
        .ok_or_else(|| "Profile choices must be an object".to_owned())?;
    if map.keys().any(|k| k != "coordinator" && k != "roles") {
        return Err("Unknown field in profile choices".into());
    }
    let coordinator = match map.get("coordinator") {
        None | Some(Value::Null) => ExecutionChoice::default(),
        Some(v) => parse_execution_choice(v, true)?,
    };
    let mut roles = BTreeMap::new();
    if let Some(raw_roles) = map.get("roles")
        && !raw_roles.is_null()
    {
        let raw_roles = raw_roles
            .as_object()
            .ok_or_else(|| "Profile roles must be an object".to_owned())?;
        for (role, entry) in raw_roles {
            if entry.is_null() {
                continue;
            }
            let choice = parse_execution_choice(entry, true)?;
            if !choice.is_empty() {
                roles.insert(role.clone(), choice);
            }
        }
    }
    Ok(ProfileChoices { coordinator, roles })
}

fn parse_profiles_lenient(value: &Value, allowed_roles: &[&str]) -> ProfileChoices {
    let Some(map) = value.as_object() else {
        return ProfileChoices::default();
    };
    let coordinator = map
        .get("coordinator")
        .and_then(|v| parse_execution_choice(v, false).ok())
        .unwrap_or_default();
    let mut roles = BTreeMap::new();
    if let Some(raw_roles) = map.get("roles").and_then(Value::as_object) {
        for (role, entry) in raw_roles {
            if !allowed_roles.contains(&role.as_str()) {
                continue;
            }
            if let Ok(choice) = parse_execution_choice(entry, false)
                && !choice.is_empty()
            {
                roles.insert(role.clone(), choice);
            }
        }
    }
    ProfileChoices { coordinator, roles }
}

/// Parses `ui.settings.missionProfileDefaults` leniently, treating legacy `custom` as `all` when `all` is absent.
pub fn parse_profile_defaults(value: Option<&Value>) -> ProfileDefaults {
    let Some(list) = value.and_then(Value::as_array) else {
        return ProfileDefaults::default();
    };
    let mut entries = Vec::with_capacity(list.len());
    for item in list {
        let Some(map) = item.as_object() else {
            continue;
        };
        let Some(template) = map.get("template").and_then(Value::as_str) else {
            continue;
        };
        let Some(profiles) = map.get("profiles").filter(|v| v.is_object()) else {
            continue;
        };
        let allowed = if template == "all" {
            vec!["specialist"]
        } else if let Some(roles) = role_ids(template) {
            roles
        } else {
            continue;
        };
        entries.push((
            template.to_owned(),
            parse_profiles_lenient(profiles, &allowed),
        ));
    }
    if !entries.iter().any(|(template, _)| template == "all") {
        for (template, _) in &mut entries {
            if template == "custom" {
                *template = "all".to_owned();
            }
        }
    }
    let mut defaults = ProfileDefaults::default();
    for (template, choices) in entries {
        if template == "all" {
            defaults.global = choices;
        } else {
            defaults.scenarios.insert(template, choices);
        }
    }
    defaults
}

/// Validates that `playbook` exists, every role belongs to it, and every explicit ID is bounded and non-empty.
pub fn validate_choices(playbook: &str, choices: &ProfileChoices) -> Result<()> {
    let Some(allowed) = role_ids(playbook) else {
        return Err(Error::Invalid(format!(
            "Playbook {playbook} does not exist"
        )));
    };
    let check_choice = |choice: &ExecutionChoice| -> Result<()> {
        let model_ok = choice
            .model
            .as_value()
            .is_none_or(|m| valid_id(&m.provider) && valid_id(&m.id));
        let agent_ok = choice.agent.as_value().is_none_or(|s| valid_id(s));
        let variant_ok = choice.variant.as_value().is_none_or(|s| valid_id(s));
        if model_ok && agent_ok && variant_ok {
            Ok(())
        } else {
            Err(Error::Invalid("Invalid agent or model".into()))
        }
    };
    check_choice(&choices.coordinator)?;
    for (role, choice) in &choices.roles {
        if !allowed.contains(&role.as_str()) {
            return Err(Error::Invalid(format!(
                "Playbook {playbook} has no role {role}"
            )));
        }
        check_choice(choice)?;
    }
    Ok(())
}

pub fn resolve_field<T: Clone>(
    mission: &FieldChoice<T>,
    scenario: &FieldChoice<T>,
    global: Option<&T>,
) -> Option<T> {
    match mission {
        FieldChoice::Value(value) => Some(value.clone()),
        FieldChoice::Default => None,
        FieldChoice::Inherit => match scenario {
            FieldChoice::Value(value) => Some(value.clone()),
            FieldChoice::Default => None,
            FieldChoice::Inherit => global.cloned(),
        },
    }
}

fn build_execution(
    agent: Option<String>,
    model: Option<ModelId>,
    variant: Option<String>,
) -> Execution {
    Execution {
        agent,
        model: model.map(|m| Model {
            provider: m.provider,
            id: m.id,
            variant,
        }),
    }
}

/// Resolves `Mission -> Scenario -> Global` field by field without copying inherited values into `choices`.
pub fn resolve_profiles(
    playbook: &str,
    defaults: &ProfileDefaults,
    choices: &ProfileChoices,
) -> Profiles {
    let empty = ExecutionChoice::default();
    let scenario = defaults.scenarios.get(playbook);
    let global_coord = &defaults.global.coordinator;
    let global_task = defaults.global.roles.get("specialist").unwrap_or(&empty);
    let scen_coord = scenario.map(|s| &s.coordinator).unwrap_or(&empty);
    let coordinator = build_execution(
        resolve_field(
            &choices.coordinator.agent,
            &scen_coord.agent,
            global_coord.agent.as_value(),
        ),
        resolve_field(
            &choices.coordinator.model,
            &scen_coord.model,
            global_coord.model.as_value(),
        ),
        resolve_field(
            &choices.coordinator.variant,
            &scen_coord.variant,
            global_coord.variant.as_value(),
        ),
    );
    let coord_model_id = coordinator.model.as_ref().map(|m| ModelId {
        provider: m.provider.clone(),
        id: m.id.clone(),
    });
    let coord_variant = coordinator.model.as_ref().and_then(|m| m.variant.as_ref());
    let mut roles = BTreeMap::new();
    for role in role_ids(playbook).unwrap_or_default() {
        let own = choices.roles.get(role).unwrap_or(&empty);
        let scen = scenario.and_then(|s| s.roles.get(role)).unwrap_or(&empty);
        let agent = resolve_field(&own.agent, &scen.agent, global_task.agent.as_value());
        let (model, variant) = if playbook == "compare" && (role == "model-a" || role == "model-b")
        {
            // Compare requires two explicit distinct models; never inherit global's model into either arm.
            (
                resolve_field(&own.model, &scen.model, None),
                resolve_field(&own.variant, &scen.variant, global_task.variant.as_value()),
            )
        } else if playbook == "compare" && role == "comparator" {
            // Blind judge falls back to the coordinator's model and variant to avoid favoring either arm.
            (
                resolve_field(&own.model, &scen.model, coord_model_id.as_ref()),
                resolve_field(&own.variant, &scen.variant, coord_variant),
            )
        } else {
            (
                resolve_field(&own.model, &scen.model, global_task.model.as_value()),
                resolve_field(&own.variant, &scen.variant, global_task.variant.as_value()),
            )
        };
        let execution = build_execution(agent, model, variant);
        if !execution.is_empty() {
            roles.insert(role.to_owned(), execution);
        }
    }
    Profiles { coordinator, roles }
}

/// Parses a partial JSON `profiles` object into `ProfileChoices`, keeping absent fields as `Inherit`.
pub fn choices_from_partial_json(playbook: &str, raw: &Value) -> Result<ProfileChoices> {
    let choices = parse_profile_choices(raw).map_err(Error::Invalid)?;
    validate_choices(playbook, &choices)?;
    Ok(choices)
}

fn apply_execution_patch(
    target: &mut Execution,
    mut choice_target: Option<&mut ExecutionChoice>,
    raw: &Value,
) -> Result<()> {
    let map = raw
        .as_object()
        .ok_or_else(|| Error::Invalid("Execution profile must be an object".into()))?;
    if map
        .keys()
        .any(|k| !matches!(k.as_str(), "agent" | "model" | "variant"))
    {
        return Err(Error::Invalid("Unknown field in execution profile".into()));
    }
    if let Some(agent) = map.get("agent") {
        match agent {
            Value::Null => {
                target.agent = None;
                if let Some(choice) = choice_target.as_deref_mut() {
                    choice.agent = FieldChoice::Default;
                }
            }
            Value::String(s) if valid_id(s) => {
                target.agent = Some(s.clone());
                if let Some(choice) = choice_target.as_deref_mut() {
                    choice.agent = FieldChoice::Value(s.clone());
                }
            }
            _ => return Err(Error::Invalid("Invalid agent selection".into())),
        }
    }
    let outer_variant = match map.get("variant") {
        None => None,
        Some(Value::Null) => Some(FieldChoice::Default),
        Some(Value::String(v)) if valid_id(v) => Some(FieldChoice::Value(v.clone())),
        Some(_) => return Err(Error::Invalid("Invalid variant selection".into())),
    };
    if let Some(model) = map.get("model") {
        match model {
            Value::Null => {
                target.model = None;
                if let Some(choice) = choice_target.as_deref_mut() {
                    choice.model = FieldChoice::Default;
                    choice.variant = FieldChoice::Default;
                }
            }
            _ => {
                let (model_id, legacy_variant) =
                    parse_model_id_and_variant(model, true).map_err(Error::Invalid)?;
                let same_model = target
                    .model
                    .as_ref()
                    .is_some_and(|m| m.provider == model_id.provider && m.id == model_id.id);
                let (next_variant, next_choice_variant) = match outer_variant
                    .clone()
                    .or(legacy_variant)
                {
                    Some(FieldChoice::Value(v)) => (Some(v.clone()), Some(FieldChoice::Value(v))),
                    Some(FieldChoice::Default) => (None, Some(FieldChoice::Default)),
                    Some(FieldChoice::Inherit) | None if same_model => {
                        (target.model.as_ref().and_then(|m| m.variant.clone()), None)
                    }
                    // Switching models without naming a variant resets to default, matching the prompt.
                    Some(FieldChoice::Inherit) | None => (None, Some(FieldChoice::Default)),
                };
                target.model = Some(Model {
                    provider: model_id.provider.clone(),
                    id: model_id.id.clone(),
                    variant: next_variant,
                });
                if let Some(choice) = choice_target.as_deref_mut() {
                    choice.model = FieldChoice::Value(model_id);
                    if let Some(var_choice) = next_choice_variant {
                        choice.variant = var_choice;
                    }
                }
            }
        }
    } else if let Some(var_choice) = outer_variant {
        if let Some(model) = target.model.as_mut() {
            model.variant = var_choice.as_value().cloned();
        }
        if let Some(choice) = choice_target.as_deref_mut() {
            choice.variant = var_choice;
        }
    }
    Ok(())
}

/// Whether a partial `profiles` JSON patch touches any role entry (or carries a non-object `roles` field to reject).
pub fn partial_touches_roles(raw_patch: &Value) -> bool {
    match raw_patch.get("roles") {
        None | Some(Value::Null) => false,
        Some(Value::Object(map)) => !map.is_empty(),
        Some(_) => true,
    }
}

/// Applies a coordinator-only partial `profiles` patch without changing or pruning stored role overrides.
pub fn merge_partial_coordinator(
    current: &Profiles,
    raw_patch: &Value,
    current_choices: Option<&ProfileChoices>,
) -> Result<(Profiles, Option<ProfileChoices>)> {
    let map = raw_patch
        .as_object()
        .ok_or_else(|| Error::Invalid("Profiles must be an object".into()))?;
    if map.keys().any(|k| k != "coordinator" && k != "roles") {
        return Err(Error::Invalid("Unknown field in profiles".into()));
    }
    if partial_touches_roles(raw_patch) {
        return Err(Error::Invalid(
            "Role updates require a known playbook".into(),
        ));
    }
    let mut next = current.clone();
    let mut next_choices = current_choices.cloned();
    if let Some(coordinator) = map.get("coordinator")
        && !coordinator.is_null()
    {
        apply_execution_patch(
            &mut next.coordinator,
            next_choices.as_mut().map(|c| &mut c.coordinator),
            coordinator,
        )?;
    }
    Ok((next, next_choices))
}

/// Merges only the roles and fields present in `raw_patch`, preserving omitted fields and dropping roles not in `playbook`.
pub fn merge_partial_profiles(
    playbook: &str,
    current: &Profiles,
    raw_patch: &Value,
    current_choices: Option<&ProfileChoices>,
) -> Result<(Profiles, Option<ProfileChoices>)> {
    let Some(allowed) = role_ids(playbook) else {
        return Err(Error::Invalid(format!(
            "Playbook {playbook} does not exist"
        )));
    };
    let map = raw_patch
        .as_object()
        .ok_or_else(|| Error::Invalid("Profiles must be an object".into()))?;
    if map.keys().any(|k| k != "coordinator" && k != "roles") {
        return Err(Error::Invalid("Unknown field in profiles".into()));
    }
    let mut next = current.clone();
    let mut next_choices = current_choices.cloned();
    if let Some(coordinator) = map.get("coordinator")
        && !coordinator.is_null()
    {
        apply_execution_patch(
            &mut next.coordinator,
            next_choices.as_mut().map(|c| &mut c.coordinator),
            coordinator,
        )?;
    }
    if let Some(raw_roles) = map.get("roles")
        && !raw_roles.is_null()
    {
        let raw_roles = raw_roles
            .as_object()
            .ok_or_else(|| Error::Invalid("Profile roles must be an object".into()))?;
        for (role, patch) in raw_roles {
            if !allowed.contains(&role.as_str()) {
                return Err(Error::Invalid(format!(
                    "Playbook {playbook} has no role {role}"
                )));
            }
            if patch.is_null() {
                continue;
            }
            let target = next.roles.entry(role.clone()).or_default();
            let choice_target = next_choices
                .as_mut()
                .map(|c| c.roles.entry(role.clone()).or_default());
            apply_execution_patch(target, choice_target, patch)?;
            if target.is_empty() {
                next.roles.remove(role);
            }
        }
    }
    next.roles
        .retain(|role, _| allowed.contains(&role.as_str()));
    if let Some(choices) = next_choices.as_mut() {
        choices
            .roles
            .retain(|role, choice| allowed.contains(&role.as_str()) && !choice.is_empty());
    }
    Ok((next, next_choices))
}

fn overlay_execution(target: &mut Execution, choice: &mut ExecutionChoice, parent: &Execution) {
    if let Some(agent) = &parent.agent {
        target.agent = Some(agent.clone());
        choice.agent = FieldChoice::Value(agent.clone());
    }
    if let Some(model) = &parent.model {
        target.model = Some(model.clone());
        choice.model = FieldChoice::Value(ModelId {
            provider: model.provider.clone(),
            id: model.id.clone(),
        });
        choice.variant = match &model.variant {
            Some(variant) => FieldChoice::Value(variant.clone()),
            None => FieldChoice::Default,
        };
    }
}

/// Resolves a new sub-Mission's profiles: child scenario defaults -> parent (coordinator, plus roles on same playbook) -> step patch.
pub fn merge_child_profiles(
    parent: &Mission,
    child_playbook: &str,
    raw_step_profiles: Option<&Value>,
    defaults: &ProfileDefaults,
) -> Result<(Profiles, ProfileChoices)> {
    let mut profiles = resolve_profiles(child_playbook, defaults, &ProfileChoices::default());
    let mut choices = ProfileChoices::default();
    overlay_execution(
        &mut profiles.coordinator,
        &mut choices.coordinator,
        &parent.profiles.coordinator,
    );
    if child_playbook == parent.playbook {
        for (role, parent_exec) in &parent.profiles.roles {
            if !has_role(child_playbook, role) || parent_exec.is_empty() {
                continue;
            }
            let target = profiles.roles.entry(role.clone()).or_default();
            let choice = choices.roles.entry(role.clone()).or_default();
            overlay_execution(target, choice, parent_exec);
        }
    }
    if let Some(raw) = raw_step_profiles {
        let (merged, merged_choices) =
            merge_partial_profiles(child_playbook, &profiles, raw, Some(&choices))?;
        return Ok((merged, merged_choices.unwrap_or_default()));
    }
    choices.roles.retain(|_, choice| !choice.is_empty());
    Ok((profiles, choices))
}

/// Effective execution profile for a task role, including Compare's blind-judge fallback to the coordinator model.
pub fn role_execution(mission: &Mission, role: &str) -> Execution {
    let mut chosen = mission
        .profiles
        .roles
        .get(role)
        .cloned()
        .unwrap_or_default();
    // Compared with one of the two models it judges, the comparator would favour it.
    if mission.playbook == "compare" && role == "comparator" && chosen.model.is_none() {
        chosen.model = mission.profiles.coordinator.model.clone();
    }
    chosen
}
