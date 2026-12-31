//! Saved Mission configurations (`missionModels`) matching `server/src/missions/model-library.ts`.
use super::model::{MissionTaskMode, MissionTemplate, js_trim, parse_profiles};
use crate::missions::{MISSION_TITLE_MAX, Profiles, TaskMode, Template};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;

pub const MAX_MISSION_MODELS: usize = 20;

/// Instructions and optional selectors, independent of any execution or source.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionBrief {
    pub objective: String,
    pub notes: String,
    pub template: Template,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Profiles>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_mode: Option<TaskMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_on_creation: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UserMissionModel {
    pub id: String,
    pub name: String,
    pub brief: MissionBrief,
    raw: Value,
}

impl UserMissionModel {
    pub fn configuration_title(&self) -> String {
        let collapsed = self
            .name
            .split(js_whitespace)
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let mut units = 0;
        collapsed
            .chars()
            .take_while(|ch| {
                units += ch.len_utf16();
                units <= MISSION_TITLE_MAX
            })
            .collect::<String>()
            .trim_end()
            .to_owned()
    }
}

fn js_whitespace(ch: char) -> bool {
    let mut buffer = [0; 4];
    js_trim(ch.encode_utf8(&mut buffer)).is_empty()
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => *b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn parse_mission_model(value: &Value) -> Option<UserMissionModel> {
    let map = value.as_object()?;
    if map.keys().any(|key| {
        !matches!(
            key.as_str(),
            "version"
                | "id"
                | "name"
                | "objective"
                | "notes"
                | "template"
                | "profiles"
                | "taskMode"
                | "startOnCreation"
        )
    }) {
        return None;
    }
    let version = map.get("version")?;
    if version.as_u64() != Some(1) && version.as_f64() != Some(1.0) {
        return None;
    }
    let id = map.get("id")?.as_str()?;
    if !is_uuid(id) {
        return None;
    }
    let name = map.get("name")?.as_str()?;
    let trimmed_name = js_trim(name);
    if trimmed_name.is_empty() || !crate::within_utf16_units(name, 80) {
        return None;
    }
    let objective = map.get("objective")?.as_str()?;
    if js_trim(objective).is_empty() || !crate::within_utf16_units(objective, 20_000) {
        return None;
    }
    let notes = map.get("notes")?.as_str()?;
    if !crate::within_utf16_units(notes, 20_000) {
        return None;
    }
    let template = MissionTemplate::parse(map.get("template")?.as_str()?)?;
    if let Some(v) = map.get("taskMode") {
        MissionTaskMode::parse(v.as_str()?)?;
    }
    if let Some(v) = map.get("profiles") {
        parse_profiles(v, template.roles())?;
    }
    if let Some(v) = map.get("startOnCreation") {
        v.as_bool()?;
    }
    Some(UserMissionModel {
        id: id.to_owned(),
        name: trimmed_name.to_owned(),
        brief: MissionBrief {
            objective: js_trim(objective).to_owned(),
            ..serde_json::from_value(value.clone()).ok()?
        },
        raw: value.clone(),
    })
}

/// Apply a single record to a validated library while preserving siblings and
/// refusing to truncate a full library.
pub fn upsert_mission_model_value(
    models: &[UserMissionModel],
    id: &str,
    name: &str,
    brief: &MissionBrief,
) -> Option<Value> {
    let mut raw = serde_json::to_value(brief).ok()?;
    if brief.start_on_creation.is_none()
        && let Some(previous) = models.iter().find(|model| model.id == id)
        && let Some(start) = previous.brief.start_on_creation
    {
        raw["startOnCreation"] = json!(start);
    }
    raw["version"] = json!(1);
    raw["id"] = json!(id);
    raw["name"] = json!(js_trim(name));
    raw["objective"] = json!(js_trim(&brief.objective));
    let model = parse_mission_model(&raw)?;
    let mut next = remove_mission_model_value(models, id);
    next.as_array_mut()?.push(model.raw);
    valid_mission_models(Some(&next)).then_some(next)
}

fn parse_mission_models_strict(value: &Value) -> Option<Vec<UserMissionModel>> {
    let list = value.as_array()?;
    if list.len() > MAX_MISSION_MODELS {
        return None;
    }
    let mut ids = HashSet::with_capacity(list.len());
    let mut models = Vec::with_capacity(list.len());
    for item in list {
        let model = parse_mission_model(item)?;
        if !ids.insert(model.id.clone()) {
            return None;
        }
        models.push(model);
    }
    Some(models)
}

pub fn valid_mission_models(value: Option<&Value>) -> bool {
    match value {
        None => true,
        Some(value) => parse_mission_models_strict(value).is_some(),
    }
}

pub fn normalize_mission_models(value: Option<&Value>) -> Vec<UserMissionModel> {
    value
        .and_then(parse_mission_models_strict)
        .unwrap_or_default()
}

/// Filter out one validated configuration while preserving untouched siblings' exact JSON shape.
pub fn remove_mission_model_value(models: &[UserMissionModel], id: &str) -> Value {
    Value::Array(
        models
            .iter()
            .filter(|model| model.id != id)
            .map(|model| model.raw.clone())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn upsert_preserves_optional_selectors_and_sibling_records() {
        let record = json!({"version":1,"id":"004633fb-53c4-477c-8b01-4cc5c177724b",
            "name":" Old ","template":"debug","objective":"old","notes":" ","profiles":{"roles":{}}});
        let library = normalize_mission_models(Some(&json!([record])));
        let id = "114633fb-53c4-477c-8b01-4cc5c177724b";
        let mut brief = MissionBrief {
            objective: "  Objective ".into(),
            notes: "\n ".into(),
            template: Template::Custom,
            profiles: Some(Profiles::default()),
            task_mode: None,
            start_on_creation: Some(true),
        };
        let next = upsert_mission_model_value(&library, id, " New\n   name ", &brief).unwrap();
        assert_eq!(next[0], record);
        assert_eq!(library[0].brief.start_on_creation, None);
        let saved = normalize_mission_models(Some(&next));
        assert_eq!(saved[1].brief.start_on_creation, Some(true));
        assert_eq!(saved[1].configuration_title(), "New name");
        assert_eq!(saved[1].brief.objective, "Objective");
        assert_eq!(saved[1].brief.notes, "\n ");
        assert_eq!(next[1]["profiles"], json!({}));
        assert!(next[1].get("taskMode").is_none());
        brief.start_on_creation = None;
        let replaced = upsert_mission_model_value(&saved, id, "Updated", &brief).unwrap();
        assert_eq!(replaced.as_array().unwrap().len(), 2);
        assert_eq!(replaced[1]["name"], "Updated");
        assert_eq!(replaced[1]["startOnCreation"], true);
        brief.start_on_creation = Some(false);
        let paused = upsert_mission_model_value(&saved, id, "Paused", &brief).unwrap();
        assert_eq!(paused[1]["startOnCreation"], false);
    }

    #[test]
    fn validates_models_and_preserves_sibling_shape_on_removal() {
        assert!(!valid_mission_models(Some(&json!([{
            "version": 1,
            "id": "not-a-uuid",
            "name": "Brief",
            "objective": "Ship",
            "notes": "",
            "template": "custom"
        }]))));
        assert!(!valid_mission_models(Some(&json!([{
            "version": 1,
            "id": "004633fb-53c4-477c-8b01-4cc5c177724b",
            "name": "\u{FEFF}",
            "objective": "Ship",
            "notes": "",
            "template": "custom"
        }]))));
        let sibling = json!({
            "version": 1,
            "id": "114633fb-53c4-477c-8b01-4cc5c177724b",
            "name": "Keep",
            "objective": "Keep me",
            "notes": "",
            "template": "custom",
            "profiles": { "roles": {} }
        });
        let list = json!([
            {
                "version": 1,
                "id": "004633fb-53c4-477c-8b01-4cc5c177724b",
                "name": "  Daily check  ",
                "objective": "Verify build",
                "notes": "",
                "template": "debug",
                "taskMode": "native"
            },
            sibling
        ]);
        assert!(valid_mission_models(Some(&list)));
        let models = normalize_mission_models(Some(&list));
        assert_eq!(models[0].name, "Daily check");
        assert_eq!(
            remove_mission_model_value(&models, "004633fb-53c4-477c-8b01-4cc5c177724b"),
            json!([sibling])
        );
    }
}
