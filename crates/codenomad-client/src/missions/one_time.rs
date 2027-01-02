//! One-time Mission HTTP contracts: create, creation receipt reconciliation,
//! configure, delete (with `deleteManagedSessions`), and
//! user preferences snapshot (`missionDeleteSessions`, `missionProfileDefaults`).
mod client;
mod settle;
#[cfg(test)]
mod tests;

pub(crate) use settle::{
    parse_preferences_snapshot, parse_session_selection, settle_create, settle_creation_receipt,
    settle_delete, settle_update,
};

use super::{
    Profiles, TaskMode, Template,
    directory::panel_id,
    lifecycle::{LifecycleTarget, request_id, request_id_valid},
};
use crate::{
    history::Result,
    settings::missions::{MissionProfileDefault, ProfileChoices},
};
use serde::Serialize;
use serde_json::Value;

const MAX_REVISION: u64 = (1 << 53) - 1;
pub const MISSION_OBJECTIVE_MAX: usize = 20_000;
pub const MISSION_NOTES_MAX: usize = 20_000;
pub const MISSION_TITLE_MAX: usize = 60;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMissionRequest {
    pub request_id: String,
    pub objective: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub template: Template,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Profiles>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_choices: Option<ProfileChoices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_mode: Option<TaskMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(rename = "parentID", skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unattended: Option<bool>,
}

impl CreateMissionRequest {
    pub fn validate(&self) -> Result<()> {
        if !request_id_valid(&self.request_id) {
            return Err("invalid Mission creation request ID".into());
        }
        if self.parent_id.as_deref().is_some_and(|id| !panel_id(id)) {
            return Err("invalid Mission parent ID".into());
        }
        if self.directory.as_deref().is_some_and(|directory| {
            !crate::within_utf16_units(directory, 4096) || !crate::absolute_server_path(directory)
        }) {
            return Err("invalid Mission creation directory".into());
        }
        let objective = self.objective.trim();
        if objective.is_empty() || !crate::within_utf16_units(objective, MISSION_OBJECTIVE_MAX) {
            return Err("invalid Mission objective".into());
        }
        if let Some(title) = &self.title {
            let trimmed = title.trim();
            let len = trimmed.chars().count();
            if len == 0 || len > MISSION_TITLE_MAX || trimmed.contains(['\r', '\n']) {
                return Err("invalid Mission title".into());
            }
        }
        if let Some(notes) = &self.notes
            && notes.chars().count() > MISSION_NOTES_MAX
        {
            return Err("invalid Mission notes".into());
        }
        if let Some(profiles) = &self.profiles {
            profiles.validate_for_template(self.template)?;
        }
        if self.template == Template::Compare {
            let roles = self.profiles.as_ref().and_then(|p| p.roles.as_ref());
            let a = roles
                .and_then(|r| r.get("model-a"))
                .and_then(|p| p.model.as_ref());
            let b = roles
                .and_then(|r| r.get("model-b"))
                .and_then(|p| p.model.as_ref());
            match (a, b) {
                (Some(a), Some(b)) if a.same_model(b) => {
                    return Err("compare-models-identical".into());
                }
                (Some(_), Some(_)) => {}
                _ => return Err("compare-models-required".into()),
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CreatedMission {
    pub id: String,
    pub revision: u64,
    pub fresh: bool,
    pub lifecycle_target: Option<LifecycleTarget>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateMissionOutcome {
    Created(CreatedMission),
    Rejected { code: Option<String> },
    AuthExpired,
    Uncertain,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreationReceipt {
    Created(CreatedMission),
    Rejected,
    Unknown,
    AuthExpired,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMissionRequest {
    pub request_id: String,
    pub expected_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<Template>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profiles: Option<Profiles>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_choices: Option<ProfileChoices>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_coordinator: Option<super::ExecutionProfile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_resolved_coordinator: Option<super::ExecutionProfile>,
    // Omit unchanged links and criteria; explicit null detaches or unschedules.
    #[serde(rename = "parentID", skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<Option<super::LaunchPolicy>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unattended: Option<bool>,
    pub objective: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl UpdateMissionRequest {
    pub fn new(expected_revision: u64, objective: String, notes: Option<String>) -> Result<Self> {
        let req = Self {
            request_id: request_id()?,
            expected_revision,
            title: None,
            template: None,
            profiles: None,
            profile_choices: None,
            expected_coordinator: None,
            expected_resolved_coordinator: None,
            parent_id: None,
            launch: None,
            schedule_enabled: None,
            unattended: None,
            objective,
            notes,
        };
        req.validate()?;
        Ok(req)
    }

    pub fn validate(&self) -> Result<()> {
        if !request_id_valid(&self.request_id)
            || !(1..=MAX_REVISION).contains(&self.expected_revision)
        {
            return Err("invalid Mission update identity".into());
        }
        if self.title.as_deref().is_some_and(|s| {
            s.trim().is_empty() || !crate::within_utf16_units(s, 160) || s.contains(['\r', '\n'])
        }) || self
            .parent_id
            .as_ref()
            .and_then(Option::as_deref)
            .is_some_and(|id| !panel_id(id))
        {
            return Err("invalid Mission title or parent".into());
        }
        if let Some(Some(launch)) = &self.launch {
            launch.validate()?;
        }
        if let (Some(profiles), Some(template)) = (&self.profiles, self.template) {
            profiles.validate_for_template(template)?;
        }
        let objective = self.objective.trim();
        if objective.is_empty() || !crate::within_utf16_units(objective, MISSION_OBJECTIVE_MAX) {
            return Err("invalid Mission objective".into());
        }
        if let Some(notes) = &self.notes
            && notes.chars().count() > MISSION_NOTES_MAX
        {
            return Err("invalid Mission notes".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UpdateMissionOutcome {
    Saved { revision: u64 },
    Conflict,
    RequestConflict,
    ProfilesStale,
    SessionSelectionStale,
    Forbidden,
    AuthExpired,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteMissionRequest {
    pub request_id: String,
    pub expected_revision: u64,
    pub delete_managed_sessions: bool,
}

impl DeleteMissionRequest {
    pub fn new(expected_revision: u64, delete_managed_sessions: bool) -> Result<Self> {
        let req = Self {
            request_id: request_id()?,
            expected_revision,
            delete_managed_sessions,
        };
        req.validate()?;
        Ok(req)
    }

    pub fn validate(&self) -> Result<()> {
        if !request_id_valid(&self.request_id)
            || !(1..=MAX_REVISION).contains(&self.expected_revision)
        {
            return Err("invalid Mission delete identity".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeleteMissionOutcome {
    Deleted,
    PendingCleanup,
    /// `cleanup-pending` before the deletion is confirmed: retry the same request.
    RetryPending,
    RevisionConflict,
    RequestConflict,
    ControlPending,
    Forbidden,
    Missing,
    AuthExpired,
    Unconfirmed,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MissionPreferencesSnapshot {
    pub delete_managed_sessions: bool,
    pub defaults: Vec<MissionProfileDefault>,
    pub defaults_valid: bool,
}

impl MissionPreferencesSnapshot {
    pub fn from_ui_config(body: &Value) -> Self {
        parse_preferences_snapshot(body)
    }
}
