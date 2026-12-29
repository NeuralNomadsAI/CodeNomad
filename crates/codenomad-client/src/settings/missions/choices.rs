//! Field-by-field Mission execution choices (`agent`, `model`, `variant`) matching server `choices.rs`.
use super::valid_execution_id;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use serde_json::{Map, Value, json};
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

    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }

    pub fn as_value(&self) -> Option<&T> {
        match self {
            Self::Value(value) => Some(value),
            Self::Inherit | Self::Default => None,
        }
    }

    pub fn normalize_global(self) -> Self {
        match self {
            Self::Default => Self::Inherit,
            other => other,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionModelId {
    pub provider_id: String,
    pub id: String,
}

impl MissionModelId {
    pub fn to_json(&self) -> Value {
        json!({ "providerID": self.provider_id, "id": self.id })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecutionChoice {
    pub agent: FieldChoice<String>,
    pub model: FieldChoice<MissionModelId>,
    pub variant: FieldChoice<String>,
}

impl ExecutionChoice {
    pub fn is_empty(&self) -> bool {
        self.agent.is_inherit() && self.model.is_inherit() && self.variant.is_inherit()
    }

    pub fn normalize_global(self) -> Self {
        Self {
            agent: self.agent.normalize_global(),
            model: self.model.normalize_global(),
            variant: self.variant.normalize_global(),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        insert_choice(&mut map, "agent", &self.agent, |s| json!(s));
        insert_choice(&mut map, "model", &self.model, MissionModelId::to_json);
        insert_choice(&mut map, "variant", &self.variant, |s| json!(s));
        Value::Object(map)
    }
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileChoices {
    pub coordinator: ExecutionChoice,
    pub roles: BTreeMap<String, ExecutionChoice>,
}

impl ProfileChoices {
    pub fn is_empty(&self) -> bool {
        self.coordinator.is_empty() && self.roles.values().all(ExecutionChoice::is_empty)
    }

    pub fn has_any(&self) -> bool {
        !self.is_empty()
    }

    pub fn role(&self, role: &str) -> Option<&ExecutionChoice> {
        if role == "coordinator" {
            (!self.coordinator.is_empty()).then_some(&self.coordinator)
        } else {
            self.roles.get(role).filter(|choice| !choice.is_empty())
        }
    }

    pub fn role_or_default(&self, role: &str) -> ExecutionChoice {
        self.role(role).cloned().unwrap_or_default()
    }

    pub fn with_role(&self, role: &str, choice: ExecutionChoice) -> Option<Self> {
        let mut next = self.clone();
        if role == "coordinator" {
            next.coordinator = choice;
        } else if choice.is_empty() {
            next.roles.remove(role);
        } else {
            next.roles.insert(role.to_owned(), choice);
        }
        next.has_any().then_some(next)
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        if !self.coordinator.is_empty() {
            map.insert("coordinator".into(), self.coordinator.to_json());
        }
        let roles: Map<String, Value> = self
            .roles
            .iter()
            .filter(|(_, choice)| !choice.is_empty())
            .map(|(role, choice)| (role.clone(), choice.to_json()))
            .collect();
        if !roles.is_empty() {
            map.insert("roles".into(), Value::Object(roles));
        }
        Value::Object(map)
    }

    pub fn has_inheriting_field(&self, template: super::MissionTemplate) -> bool {
        let has = |choice: &ExecutionChoice| {
            choice.agent.is_inherit() || choice.model.is_inherit() || choice.variant.is_inherit()
        };
        if has(&self.coordinator) {
            return true;
        }
        let empty = ExecutionChoice::default();
        template
            .roles()
            .iter()
            .any(|&role| has(self.roles.get(role).unwrap_or(&empty)))
    }
}

impl Serialize for ProfileChoices {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProfileChoices {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        parse_profile_choices_unfiltered(&value)
            .ok_or_else(|| D::Error::custom("invalid Mission profile choices"))
    }
}

/// Converts legacy applied profiles to explicit `Value`/`Default` choices without turning
/// absent fields into `Inherit`.
pub fn profile_choices_from_legacy(
    template: super::MissionTemplate,
    profiles: Option<&super::MissionProfiles>,
) -> ProfileChoices {
    let from_exec = |exec: Option<&super::MissionExecution>| {
        let agent = match exec.and_then(|e| e.agent.as_ref()) {
            Some(agent) => FieldChoice::Value(agent.clone()),
            None => FieldChoice::Default,
        };
        let (model, variant) = match exec.and_then(|e| e.model.as_ref()) {
            Some(model) => (
                FieldChoice::Value(MissionModelId {
                    provider_id: model.provider_id.clone(),
                    id: model.id.clone(),
                }),
                match &model.variant {
                    Some(variant) => FieldChoice::Value(variant.clone()),
                    None => FieldChoice::Default,
                },
            ),
            None => (FieldChoice::Default, FieldChoice::Default),
        };
        ExecutionChoice {
            agent,
            model,
            variant,
        }
    };
    let coordinator = from_exec(profiles.and_then(|p| p.coordinator.as_ref()));
    let mut roles = BTreeMap::new();
    for &role in template.roles() {
        roles.insert(
            role.to_owned(),
            from_exec(profiles.and_then(|p| p.roles.get(role))),
        );
    }
    ProfileChoices { coordinator, roles }
}

pub fn set_profile_choice_role(
    profiles: Option<&ProfileChoices>,
    role: &str,
    choice: ExecutionChoice,
) -> Option<ProfileChoices> {
    profiles
        .cloned()
        .unwrap_or_default()
        .with_role(role, choice)
}

fn non_empty_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| valid_execution_id(text))
        .map(str::to_owned)
}

fn parse_model_and_legacy_variant(
    value: &Value,
) -> Option<(MissionModelId, Option<FieldChoice<String>>)> {
    let model = value.as_object()?;
    if model
        .keys()
        .any(|key| !matches!(key.as_str(), "providerID" | "id" | "variant"))
    {
        return None;
    }
    let provider_id = non_empty_id(model.get("providerID")?)?;
    let id = non_empty_id(model.get("id")?)?;
    let legacy_variant = match model.get("variant") {
        None => None,
        Some(Value::Null) => Some(FieldChoice::Default),
        Some(v) => Some(FieldChoice::Value(non_empty_id(v)?)),
    };
    Some((MissionModelId { provider_id, id }, legacy_variant))
}

pub fn parse_execution_choice(value: &Value) -> Option<ExecutionChoice> {
    let map = value.as_object()?;
    if map
        .keys()
        .any(|key| !matches!(key.as_str(), "agent" | "model" | "variant"))
    {
        return None;
    }
    let agent = match map.get("agent") {
        None => FieldChoice::Inherit,
        Some(Value::Null) => FieldChoice::Default,
        Some(v) => FieldChoice::Value(non_empty_id(v)?),
    };
    let (model, legacy_variant) = match map.get("model") {
        None => (FieldChoice::Inherit, None),
        Some(Value::Null) => (FieldChoice::Default, None),
        Some(v) => {
            let (model_id, legacy_var) = parse_model_and_legacy_variant(v)?;
            (FieldChoice::Value(model_id), legacy_var)
        }
    };
    let variant = match map.get("variant") {
        Some(Value::Null) => FieldChoice::Default,
        Some(v) => FieldChoice::Value(non_empty_id(v)?),
        None => legacy_variant.unwrap_or(FieldChoice::Inherit),
    };
    Some(ExecutionChoice {
        agent,
        model,
        variant,
    })
}

pub fn parse_profile_choices_unfiltered(value: &Value) -> Option<ProfileChoices> {
    let map = value.as_object()?;
    if map.keys().any(|key| key != "coordinator" && key != "roles") {
        return None;
    }
    let coordinator = match map.get("coordinator") {
        None | Some(Value::Null) => ExecutionChoice::default(),
        Some(v) => parse_execution_choice(v)?,
    };
    let mut roles = BTreeMap::new();
    if let Some(raw_roles) = map.get("roles")
        && !raw_roles.is_null()
    {
        let raw_roles = raw_roles.as_object()?;
        for (role, entry) in raw_roles {
            if !valid_execution_id(role) {
                return None;
            }
            if entry.is_null() {
                continue;
            }
            let choice = parse_execution_choice(entry)?;
            if !choice.is_empty() {
                roles.insert(role.clone(), choice);
            }
        }
    }
    Some(ProfileChoices { coordinator, roles })
}

pub(super) fn parse_profile_choices(
    value: &Value,
    allowed_roles: &[&str],
) -> Option<ProfileChoices> {
    let choices = parse_profile_choices_unfiltered(value)?;
    if choices
        .roles
        .keys()
        .any(|role| !allowed_roles.contains(&role.as_str()))
    {
        return None;
    }
    Some(choices)
}
