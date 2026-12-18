use super::{DetailRead, SAFE, TaskPage, invalid, units, valid_bodies};
use crate::{
    backend::Backend,
    history::Result,
    missions::{
        BodyDescriptor, BriefingTarget, CalendarLaunch, ControlReceipt, Profiles, RunState, Status,
        TaskMode, Template,
        codec::decode_row,
        directory::{PageRead, Source, Verified, digest_id, panel_id},
    },
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Header {
    pub id: String,
    pub title: Option<String>,
    pub excerpt: String,
    pub status: Status,
    pub run_state: Option<RunState>,
    pub graceful_pause: Option<bool>,
    #[serde(default)]
    pub stop_pending: bool,
    #[serde(rename = "runningTaskSessionIDs")]
    pub running_task_session_ids: Option<Vec<String>>,
    pub revision: u64,
    #[serde(rename = "projectID")]
    pub(in crate::missions) project: String,
    pub(in crate::missions) project_canonical: String,
    pub(in crate::missions) coordinator_session_id: String,
    version: u8,
    template: Template,
    #[serde(default)]
    task_mode: Option<TaskMode>,
    created_at: f64,
    updated_at: f64,
    #[serde(rename = "historyTruncated")]
    _history_truncated: bool,
    bodies: HashMap<String, BodyDescriptor>,
    #[serde(flatten)]
    extra: HashMap<String, Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditConfiguration {
    pub title: Option<String>,
    #[serde(rename = "parentID")]
    pub parent_id: Option<String>,
    pub status: String,
    pub in_progress: bool,
    #[serde(default)]
    pub has_enabled_rule: bool,
    pub launch: Option<CalendarLaunch>,
}

impl Header {
    pub fn edit_configuration(&self) -> Option<EditConfiguration> {
        serde_json::from_value(self.extra.get("edit")?.clone()).ok()
    }

    pub fn autonomy(&self) -> Option<(&str, u64, u64)> {
        let state = self.extra.get("autonomy")?;
        Some((
            state["phase"].as_str()?,
            state["turns"].as_u64()?,
            state["tokens"].as_u64()?,
        ))
    }

    pub fn project_id(&self) -> &str {
        &self.project
    }

    pub fn template(&self) -> Template {
        self.template
    }

    pub fn task_mode(&self) -> Option<TaskMode> {
        self.task_mode
    }

    pub fn body(&self, field: &str) -> Option<&BodyDescriptor> {
        self.bodies.get(field)
    }

    pub fn profiles(&self) -> Option<Profiles> {
        let raw = self.extra.get("profiles")?;
        serde_json::from_value(raw.clone()).ok()
    }

    pub fn project_canonical(&self) -> &str {
        &self.project_canonical
    }

    pub fn coordinator_session_id(&self) -> &str {
        &self.coordinator_session_id
    }

    /// Exact match against an accepted briefing carrying this request ID.
    /// Automatic briefings (`auto:<revision>`) or unrelated request IDs never match.
    pub fn briefing_response_id(&self, request_id: &str) -> Option<&str> {
        if let Some(latest) = self.extra.get("briefing").and_then(Value::as_object)
            && latest.get("requestID").and_then(Value::as_str) == Some(request_id)
            && let Some(id) = latest
                .get("id")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
        {
            return Some(id);
        }
        self.extra
            .get("briefingResponses")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|item| {
                let obj = item.as_object()?;
                (obj.get("requestID").and_then(Value::as_str) == Some(request_id))
                    .then(|| {
                        obj.get("briefingID")
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                    })
                    .flatten()
            })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Collection {
    characters: u64,
    digest: String,
    total: u64,
    array: bool,
    order: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskSource {
    pub page: TaskPage,
    pub pins: Vec<String>,
    pub report_pins: Vec<String>,
    pub version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapHeader {
    pub root: Header,
    pub tasks: TaskSource,
    collections: HashMap<String, Collection>,
    pub(in crate::missions) coordinator: Option<Value>,
    pub control: Option<ControlReceipt>,
}

impl MapHeader {
    pub fn accepts_coordinator_message(&self) -> bool {
        self.root.status == Status::Active
            && matches!(self.root.run_state, None | Some(RunState::Running))
            && self
                .control
                .as_ref()
                .is_none_or(|control| control.pending == 0)
            && self.root.extra.get("controlUnavailable") != Some(&Value::Bool(true))
    }

    pub fn briefing_target(&self) -> BriefingTarget {
        BriefingTarget {
            mission: self.root.id.clone(),
            project: self.root.project.clone(),
            canonical: self.root.project_canonical.clone(),
            coordinator: self.root.coordinator_session_id.clone(),
        }
    }
}

impl Backend {
    pub fn mission_header(&self, project: &str, mission: &str) -> Result<DetailRead<MapHeader>> {
        let read = PageRead::selected(
            self,
            project,
            Source::Mission,
            mission,
            json!({"source":"mission","missionID":mission,"header":true}),
        )?;
        let id = mission.to_owned();
        Ok(DetailRead {
            read,
            decode: Box::new(move |page| header(page, &id)),
        })
    }
}

fn header(page: Verified, mission: &str) -> Result<MapHeader> {
    let map: MapHeader = decode_row(&page)?;
    let root = &map.root;
    let tasks = &map.tasks;
    if root.version != 1
        || root.id != mission
        || root.project != page.project
        || Some(root.revision) != page.revision
        || !panel_id(&root.coordinator_session_id)
        || root.stop_pending
            && (root.status != Status::Active
                || root.run_state != Some(RunState::Paused)
                || root.graceful_pause == Some(true))
        || root.running_task_session_ids.as_ref().is_some_and(|ids| {
            root.graceful_pause != Some(true)
                || !pins_valid(ids, 128)
                || ids.iter().any(|id| {
                    id == "global"
                        || id == &root.coordinator_session_id
                        || !crate::history::valid_id(id)
                })
        })
        || !(1..=20_000).contains(&units(&root.project_canonical))
        || units(&root.excerpt) > 1004
        || root.title.as_ref().is_some_and(|title| units(title) > 60)
        || !root.created_at.is_finite()
        || !root.updated_at.is_finite()
        || !valid_bodies(&root.bodies)
        || map
            .control
            .as_ref()
            .is_some_and(|control| !control.valid(root.revision))
        || [
            "objective",
            "notes",
            "summary",
            "actors",
            "tasks",
            "reports",
            "history",
            "frontier",
            "claims",
            "control",
            "actorEvidence",
            "taskPage",
        ]
        .iter()
        .any(|key| root.extra.contains_key(*key))
        || map.coordinator.as_ref().is_some_and(|actor| {
            actor["sessionId"] != root.coordinator_session_id || actor["kind"] != "coordinator"
        })
        || !["actors", "history", "reports"]
            .iter()
            .all(|key| map.collections.get(*key).is_some_and(|d| d.array))
        || map.collections.values().any(|d| {
            d.characters > SAFE
                || d.total > SAFE
                || !digest_id(&d.digest)
                || d.order.as_ref().is_some_and(|order| !digest_id(order))
        })
        || map
            .collections
            .get("reports")
            .is_none_or(|d| d.total != tasks.page.reports)
        || !tasks.page.valid(0, false)
        || !tasks.page.valid_attention(None)
        || !digest_id(&tasks.version)
        || !pins_valid(&tasks.pins, 20)
        || !pins_valid(&tasks.report_pins, 8)
        || tasks.page.end + tasks.pins.len() as u64 > tasks.page.total
    {
        return invalid();
    }
    Ok(map)
}

fn pins_valid(pins: &[String], maximum: usize) -> bool {
    pins.len() <= maximum
        && pins.iter().all(|id| panel_id(id))
        && pins.iter().collect::<HashSet<_>>().len() == pins.len()
}
