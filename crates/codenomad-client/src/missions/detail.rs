//! One Mission as the panel shows it: its header, its steps and their latest results.
mod map;

use super::{
    BodyDescriptor, CalendarLaunch, ControlReceipt, Profiles, RunState, Status, TaskMode, Template,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;

pub struct MissionMap {
    pub header: MapHeader,
    /// Every step, in plan order.
    pub tasks: Vec<Task>,
    /// At most three per step: the current one and the latest others.
    pub reports: Vec<Report>,
    /// The latest change of the Mission or of a step.
    pub through: f64,
}

#[derive(Debug, Deserialize)]
pub struct MapHeader {
    pub root: Header,
    #[serde(default)]
    pub control: Option<ControlReceipt>,
    /// Where the coordinator's conversation lives.
    #[serde(default)]
    pub(super) directory: Option<String>,
}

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
    /// The Mission's own last change.
    #[serde(default)]
    pub updated_at: u64,
    #[serde(rename = "projectID")]
    pub(super) project: String,
    pub(super) project_canonical: String,
    pub(super) coordinator_session_id: String,
    template: Template,
    task_mode: Option<TaskMode>,
    #[serde(default)]
    bodies: HashMap<String, BodyDescriptor>,
    profiles: Option<Value>,
    #[serde(default)]
    profile_choices: Option<Value>,
    #[serde(default)]
    coordinator_dedicated: bool,
    #[serde(default)]
    coordinator_sync_pending: bool,
    #[serde(default)]
    has_recorded_session: bool,
    autonomy: Option<Autonomy>,
    edit: Option<EditConfiguration>,
}

#[derive(Debug, Deserialize)]
struct Autonomy {
    phase: String,
    turns: u64,
    tokens: u64,
}

#[derive(Clone, Debug, Deserialize)]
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
        self.edit.clone()
    }

    pub fn autonomy(&self) -> Option<(&str, u64, u64)> {
        let state = self.autonomy.as_ref()?;
        Some((&state.phase, state.turns, state.tokens))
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

    /// The length of a text that the text read can answer.
    pub fn body(&self, field: &str) -> Option<&BodyDescriptor> {
        self.bodies.get(field)
    }

    pub fn profiles(&self) -> Option<Profiles> {
        serde_json::from_value(self.profiles.clone()?).ok()
    }

    pub fn profile_choices(&self) -> Option<crate::settings::missions::ProfileChoices> {
        let mut choices = crate::settings::missions::parse_profile_choices_unfiltered(
            self.profile_choices.as_ref()?,
        )?;
        let allowed = self.template.allowed_roles();
        choices
            .roles
            .retain(|role, _| allowed.contains(&role.as_str()));
        Some(choices)
    }

    pub fn coordinator_dedicated(&self) -> bool {
        self.coordinator_dedicated
    }

    pub fn coordinator_sync_pending(&self) -> bool {
        self.coordinator_sync_pending
    }

    pub fn has_recorded_session(&self) -> bool {
        self.has_recorded_session
    }

    pub fn project_canonical(&self) -> &str {
        &self.project_canonical
    }

    pub fn coordinator_session_id(&self) -> &str {
        &self.coordinator_session_id
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Blocked,
    Ready,
    Dispatching,
    Completed,
    NeedsInput,
    Failed,
    Withdrawn,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub key: String,
    pub title: String,
    pub status: TaskStatus,
    pub blocked_by: Vec<String>,
    pub order: u64,
    pub report_count: u64,
    role: String,
    updated_at: u64,
    dependents: u64,
    outstanding_execution: bool,
    report: Option<Report>,
    actor_session_id: Option<String>,
    #[serde(rename = "childMissionID")]
    child_mission_id: Option<String>,
    kind: Option<String>,
    #[serde(default)]
    bodies: HashMap<String, BodyDescriptor>,
}

impl Task {
    pub fn updated_at(&self) -> u64 {
        self.updated_at
    }

    pub fn actor_session_id(&self) -> Option<&str> {
        self.actor_session_id.as_deref()
    }

    pub fn child_mission_id(&self) -> Option<&str> {
        self.child_mission_id.as_deref()
    }

    pub fn is_sub_mission(&self) -> bool {
        self.kind.as_deref() == Some("mission") || self.child_mission_id.is_some()
    }

    pub fn role(&self) -> &str {
        &self.role
    }

    pub fn body(&self, field: &str) -> Option<&BodyDescriptor> {
        self.bodies.get(field)
    }

    /// The latest result that is not late.
    pub fn report(&self) -> Option<&Report> {
        self.report.as_ref()
    }

    pub fn dependents(&self) -> u64 {
        self.dependents
    }

    pub fn outstanding_execution(&self) -> bool {
        self.outstanding_execution
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub id: String,
    pub task_key: String,
    pub session_id: String,
    pub outcome: ReportOutcome,
    pub created_at: u64,
    #[serde(default)]
    late: bool,
    excerpt: Option<String>,
    #[serde(default)]
    bodies: HashMap<String, BodyDescriptor>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ReportOutcome {
    Progress,
    Completed,
    Blocked,
    Failed,
}

impl Report {
    pub fn body(&self, field: &str) -> Option<BodyDescriptor> {
        self.bodies.get(field).cloned()
    }

    pub fn excerpt(&self) -> Option<&str> {
        self.excerpt.as_deref()
    }

    pub fn is_late(&self) -> bool {
        self.late
    }
}

/// What a Mission row needs of a step.
#[derive(Debug)]
pub struct TaskMark {
    pub id: String,
    pub key: String,
    pub status: TaskStatus,
    pub updated_at: f64,
    pub actor_session_id: Option<String>,
}

impl TaskMark {
    pub fn live(&self) -> bool {
        !matches!(
            self.status,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Withdrawn
        )
    }
}
