//! One-time Mission HTTP contracts: create, creation receipt reconciliation,
//! configure, delete (with `deleteManagedSessions`), and
//! user preferences snapshot (`missionDeleteSessions`, `missionProfileDefaults`).
use super::{
    Profiles, TaskMode, Template,
    directory::panel_id,
    lifecycle::{LifecycleTarget, request_id, request_id_valid},
};
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
    settings::missions::{
        MissionProfileDefault, normalize_mission_defaults, valid_mission_defaults,
    },
};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

const MUTATION_TIMEOUT: Duration = Duration::from_secs(90);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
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
    pub task_mode: Option<TaskMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(rename = "parentID", skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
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
            directory.encode_utf16().count() > 4096 || !crate::absolute_server_path(directory)
        }) {
            return Err("invalid Mission creation directory".into());
        }
        let objective = self.objective.trim();
        let obj_len = objective.chars().count();
        if obj_len == 0 || obj_len > MISSION_OBJECTIVE_MAX {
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
    // Omit unchanged links and criteria; explicit null detaches or unschedules.
    #[serde(rename = "parentID", skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch: Option<Option<super::LaunchPolicy>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_enabled: Option<bool>,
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
            parent_id: None,
            launch: None,
            schedule_enabled: None,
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
            s.trim().is_empty() || s.encode_utf16().count() > 160 || s.contains(['\r', '\n'])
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
        let len = objective.encode_utf16().count();
        if len == 0 || len > MISSION_OBJECTIVE_MAX {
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

fn parse_created_mission(body: &Value) -> Option<CreatedMission> {
    let mission = body.get("mission")?;
    let id = mission.get("id")?.as_str()?.to_owned();
    if !panel_id(&id) {
        return None;
    }
    let revision = mission.get("revision").and_then(Value::as_u64).unwrap_or(1);
    let fresh = body
        .get("acknowledgement")
        .and_then(Value::as_str)
        .is_none_or(|ack| ack == "fresh");
    let lifecycle_target = (|| {
        let project = mission.get("projectID")?.as_str()?.to_owned();
        let canonical = mission.get("projectCanonical")?.as_str()?.to_owned();
        let coordinator = mission.get("coordinatorSessionId")?.as_str()?.to_owned();
        let coordinator_location =
            mission
                .get("actors")
                .and_then(Value::as_array)
                .and_then(|actors| {
                    actors.iter().find_map(|actor| {
                        if actor.get("kind").and_then(Value::as_str) == Some("coordinator")
                            && actor.get("sessionId").and_then(Value::as_str)
                                == Some(coordinator.as_str())
                        {
                            let loc = actor.get("location")?;
                            Some((
                                loc.get("directory")?.as_str()?.to_owned(),
                                loc.get("workspaceID")
                                    .and_then(Value::as_str)
                                    .map(str::to_owned),
                            ))
                        } else {
                            None
                        }
                    })
                });
        Some(LifecycleTarget {
            mission: id.clone(),
            project,
            canonical,
            coordinator,
            coordinator_location,
        })
    })();
    Some(CreatedMission {
        id,
        revision,
        fresh,
        lifecycle_target,
    })
}

fn workspace_missions_url(backend: &Backend, tail: &[&str]) -> Result<reqwest::Url> {
    if !valid_id(&backend.workspace) {
        return Err("invalid workspace ID".into());
    }
    let mut url = reqwest::Url::parse(&backend.base)?.join("api/workspaces/")?;
    url.path_segments_mut()
        .map_err(|_| "invalid Mission backend URL")?
        .pop_if_empty()
        .extend(
            [backend.workspace.as_str(), "missions"]
                .into_iter()
                .chain(tail.iter().copied()),
        );
    Ok(url)
}

fn error_code(body: &Value) -> Option<String> {
    body.get("code").and_then(Value::as_str).map(str::to_owned)
}

pub(crate) fn settle_create(status: StatusCode, body: &Value) -> CreateMissionOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return CreateMissionOutcome::AuthExpired;
    }
    if status.is_success() {
        return parse_created_mission(body)
            .map(CreateMissionOutcome::Created)
            .unwrap_or(CreateMissionOutcome::Uncertain);
    }
    let code = error_code(body);
    match code.as_deref() {
        Some("creation-uncertain" | "creation-conflict") => CreateMissionOutcome::Uncertain,
        Some(
            "creation-capacity"
            | "creation-unavailable"
            | "creation-worktree-deleting"
            | "compare-models-required"
            | "compare-models-identical"
            | "invalid-input"
            | "request-conflict"
            | "revision-conflict"
            | "forbidden",
        ) => CreateMissionOutcome::Rejected { code },
        _ if matches!(
            status,
            StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
        ) =>
        {
            CreateMissionOutcome::Rejected {
                code: (status == StatusCode::FORBIDDEN).then(|| "forbidden".to_owned()),
            }
        }
        _ => CreateMissionOutcome::Uncertain,
    }
}

pub(crate) fn settle_creation_receipt(
    expected_request_id: &str,
    status: StatusCode,
    body: &Value,
) -> CreationReceipt {
    if status == StatusCode::UNAUTHORIZED {
        return CreationReceipt::AuthExpired;
    }
    if !status.is_success() {
        return CreationReceipt::Unknown;
    }
    if body.get("requestId").and_then(Value::as_str) != Some(expected_request_id) {
        return CreationReceipt::Unknown;
    }
    match body.get("state").and_then(Value::as_str) {
        Some("created") => parse_created_mission(body)
            .map(CreationReceipt::Created)
            .unwrap_or(CreationReceipt::Unknown),
        Some("rejected") => CreationReceipt::Rejected,
        Some("unknown") | _ => CreationReceipt::Unknown,
    }
}

pub(crate) fn settle_update(status: StatusCode, body: &Value) -> UpdateMissionOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return UpdateMissionOutcome::AuthExpired;
    }
    if status.is_success() {
        if let Some(revision) = body
            .get("mission")
            .and_then(|m| m.get("revision"))
            .and_then(Value::as_u64)
        {
            return UpdateMissionOutcome::Saved { revision };
        }
        return UpdateMissionOutcome::Failed;
    }
    match status {
        StatusCode::FORBIDDEN => UpdateMissionOutcome::Forbidden,
        StatusCode::CONFLICT => match error_code(body).as_deref() {
            Some("request-conflict") => UpdateMissionOutcome::RequestConflict,
            _ => UpdateMissionOutcome::Conflict,
        },
        _ => UpdateMissionOutcome::Failed,
    }
}

pub(crate) fn settle_delete(status: StatusCode, body: &Value) -> DeleteMissionOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return DeleteMissionOutcome::AuthExpired;
    }
    if status.is_success() {
        if body.get("deleted").and_then(Value::as_bool) == Some(true) {
            let pending = body
                .get("cleanup")
                .and_then(|c| c.get("pending"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let doc_pending = body
                .get("cleanup")
                .and_then(|c| c.get("documentPending"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return if pending > 0 || doc_pending {
                DeleteMissionOutcome::PendingCleanup
            } else {
                DeleteMissionOutcome::Deleted
            };
        }
        return DeleteMissionOutcome::Unconfirmed;
    }
    match status {
        StatusCode::FORBIDDEN => DeleteMissionOutcome::Forbidden,
        // A 404 without these codes (an unavailable workspace) proves nothing about the Mission.
        StatusCode::NOT_FOUND => match error_code(body).as_deref() {
            Some("mission-not-found" | "mission-deleted") => DeleteMissionOutcome::Missing,
            _ => DeleteMissionOutcome::Unconfirmed,
        },
        StatusCode::CONFLICT => match error_code(body).as_deref() {
            Some("request-conflict") => DeleteMissionOutcome::RequestConflict,
            Some("control-pending") => DeleteMissionOutcome::ControlPending,
            Some("revision-conflict") => DeleteMissionOutcome::RevisionConflict,
            _ => DeleteMissionOutcome::Unconfirmed,
        },
        StatusCode::SERVICE_UNAVAILABLE => match error_code(body).as_deref() {
            Some("control-pending") => DeleteMissionOutcome::ControlPending,
            // `cleanup-pending` can precede the deletion itself: retry the same request.
            Some("cleanup-pending") => DeleteMissionOutcome::RetryPending,
            _ => DeleteMissionOutcome::Unconfirmed,
        },
        _ => DeleteMissionOutcome::Unconfirmed,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UiConfigSettings {
    #[serde(default)]
    mission_delete_sessions: Option<bool>,
    #[serde(default)]
    mission_profile_defaults: Option<Value>,
}

pub(crate) fn parse_preferences_snapshot(body: &Value) -> MissionPreferencesSnapshot {
    let Some(settings) = body.get("settings") else {
        return MissionPreferencesSnapshot {
            delete_managed_sessions: false,
            defaults: Vec::new(),
            defaults_valid: true,
        };
    };
    let parsed: Option<UiConfigSettings> = serde_json::from_value(settings.clone()).ok();
    let delete_managed_sessions = parsed
        .as_ref()
        .and_then(|s| s.mission_delete_sessions)
        .unwrap_or(false);
    let raw_defaults = parsed.and_then(|s| s.mission_profile_defaults);
    let defaults_valid = valid_mission_defaults(raw_defaults.as_ref());
    let defaults = normalize_mission_defaults(raw_defaults.as_ref());
    MissionPreferencesSnapshot {
        delete_managed_sessions,
        defaults,
        defaults_valid,
    }
}

impl Backend {
    pub async fn create_mission(
        &self,
        request: &CreateMissionRequest,
    ) -> Result<CreateMissionOutcome> {
        request.validate()?;
        let url = workspace_missions_url(self, &[])?;
        let response = self
            .client
            .post(url)
            .timeout(MUTATION_TIMEOUT)
            .json(request)
            .send()
            .await;
        let Ok(response) = response else {
            return Ok(CreateMissionOutcome::Uncertain);
        };
        let status = response.status();
        let body = read_json_limited(response, MAX_RESPONSE_BYTES)
            .await
            .unwrap_or(Value::Null);
        Ok(settle_create(status, &body))
    }

    pub async fn mission_creation_receipt(&self, request_id: &str) -> Result<CreationReceipt> {
        if !request_id_valid(request_id) {
            return Err("invalid Mission creation receipt ID".into());
        }
        let url = workspace_missions_url(self, &["creation", request_id])?;
        let response = self.client.get(url).timeout(READ_TIMEOUT).send().await;
        let Ok(response) = response else {
            return Ok(CreationReceipt::Unknown);
        };
        let status = response.status();
        let body = read_json_limited(response, MAX_RESPONSE_BYTES)
            .await
            .unwrap_or(Value::Null);
        Ok(settle_creation_receipt(request_id, status, &body))
    }

    pub async fn update_mission(
        &self,
        mission_id: &str,
        request: &UpdateMissionRequest,
    ) -> Result<UpdateMissionOutcome> {
        request.validate()?;
        if !panel_id(mission_id) || mission_id.encode_utf16().count() > 100 {
            return Err("invalid Mission update target".into());
        }
        let url = workspace_missions_url(self, &[mission_id])?;
        let response = self
            .client
            .patch(url)
            .timeout(MUTATION_TIMEOUT)
            .json(request)
            .send()
            .await;
        let Ok(response) = response else {
            return Ok(UpdateMissionOutcome::Failed);
        };
        let status = response.status();
        let body = read_json_limited(response, MAX_RESPONSE_BYTES)
            .await
            .unwrap_or(Value::Null);
        Ok(settle_update(status, &body))
    }

    pub async fn delete_mission(
        &self,
        mission_id: &str,
        request: &DeleteMissionRequest,
    ) -> Result<DeleteMissionOutcome> {
        request.validate()?;
        if !panel_id(mission_id) || mission_id.encode_utf16().count() > 100 {
            return Err("invalid Mission delete target".into());
        }
        let url = workspace_missions_url(self, &[mission_id])?;
        let response = self
            .client
            .delete(url)
            .timeout(MUTATION_TIMEOUT)
            .json(request)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                // No connection was made: the server never received the request (`never_sent`).
                #[cfg(not(target_arch = "wasm32"))]
                let unsent = error.is_connect();
                #[cfg(target_arch = "wasm32")]
                let unsent = false;
                if unsent {
                    return Err(error.into());
                }
                return Ok(DeleteMissionOutcome::Unconfirmed);
            }
        };
        let status = response.status();
        let body = read_json_limited(response, MAX_RESPONSE_BYTES)
            .await
            .unwrap_or(Value::Null);
        Ok(settle_delete(status, &body))
    }

    pub async fn read_mission_preferences_snapshot(&self) -> Result<MissionPreferencesSnapshot> {
        Ok(parse_preferences_snapshot(
            &self.read_mission_ui_config().await?,
        ))
    }

    pub async fn read_mission_ui_config(&self) -> Result<Value> {
        let url = format!("{}api/storage/config/ui", self.base);
        // `error_for_status` keeps the status, so callers can recognise a 401.
        let response = self
            .client
            .get(url)
            .timeout(READ_TIMEOUT)
            .send()
            .await?
            .error_for_status()?;
        if !response.status().is_success() {
            return Err(format!("UI config HTTP {}", response.status()).into());
        }
        let body = read_json_limited(response, MAX_RESPONSE_BYTES).await?;
        if !body.is_object()
            || body
                .get("settings")
                .is_some_and(|settings| !settings.is_object())
        {
            return Err("invalid Mission UI configuration".into());
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::missions::{ExecutionProfile, ModelRef};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn sample_model(provider: &str, id: &str) -> ExecutionProfile {
        ExecutionProfile {
            agent: None,
            model: Some(ModelRef {
                provider_id: provider.into(),
                id: id.into(),
                variant: None,
            }),
        }
    }

    #[test]
    fn create_request_validates_fields_and_compare_distinct_models() {
        let mut req = CreateMissionRequest {
            request_id: "req-1".into(),
            objective: "Ship feature".into(),
            title: Some("Ship feature".into()),
            notes: Some("Keep it simple".into()),
            template: Template::Custom,
            profiles: None,
            task_mode: Some(TaskMode::Native),
            directory: None,
            parent_id: None,
        };
        req.validate().unwrap();
        let raw_root = serde_json::to_value(&req).unwrap();
        assert!(raw_root.get("parentID").is_none());

        req.parent_id = Some("msn_parent_1".into());
        req.validate().unwrap();
        let raw_child = serde_json::to_value(&req).unwrap();
        assert_eq!(raw_child["parentID"], "msn_parent_1");

        req.parent_id = Some(String::new());
        assert!(req.validate().is_err());
        req.parent_id = None;

        req.objective = "   ".into();
        assert!(req.validate().is_err());
        req.objective = "Ship feature".into();
        req.title = Some("Line 1\nLine 2".into());
        assert!(req.validate().is_err());
        req.title = Some("A".repeat(MISSION_TITLE_MAX + 1));
        assert!(req.validate().is_err());
        req.title = None;

        // Compare requires distinct model-a and model-b.
        req.template = Template::Compare;
        assert!(req.validate().is_err());
        req.profiles = Some(Profiles {
            coordinator: None,
            roles: Some(BTreeMap::from([
                ("model-a".into(), sample_model("anthropic", "claude-opus")),
                ("model-b".into(), sample_model("anthropic", "claude-opus")),
            ])),
        });
        assert!(req.validate().is_err());
        req.profiles = Some(Profiles {
            coordinator: None,
            roles: Some(BTreeMap::from([
                ("model-a".into(), sample_model("anthropic", "claude-opus")),
                ("model-b".into(), sample_model("openai", "gpt-5")),
            ])),
        });
        req.validate().unwrap();
    }

    #[test]
    fn settle_create_update_delete_and_preferences_decode_wire_shapes() {
        let created = settle_create(
            StatusCode::OK,
            &json!({
                "acknowledgement": "fresh",
                "mission": {
                    "id": "msn_123",
                    "revision": 1,
                    "projectID": "prj_1",
                    "projectCanonical": "/repo",
                    "coordinatorSessionId": "ses_coord",
                    "actors": [{
                        "kind": "coordinator",
                        "sessionId": "ses_coord",
                        "location": { "directory": "/repo" }
                    }]
                }
            }),
        );
        let CreateMissionOutcome::Created(c) = created else {
            panic!("expected Created");
        };
        assert_eq!(c.id, "msn_123");
        assert!(c.fresh);
        assert!(c.lifecycle_target.is_some());

        assert_eq!(
            settle_create(
                StatusCode::BAD_REQUEST,
                &json!({"code": "compare-models-identical", "error": "identical"})
            ),
            CreateMissionOutcome::Rejected {
                code: Some("compare-models-identical".into())
            }
        );
        assert_eq!(
            settle_create(
                StatusCode::CONFLICT,
                &json!({"code": "creation-uncertain", "error": "uncertain"})
            ),
            CreateMissionOutcome::Uncertain
        );
        assert_eq!(
            settle_create(
                StatusCode::CONFLICT,
                &json!({"code": "creation-conflict", "error": "conflict"})
            ),
            CreateMissionOutcome::Uncertain
        );
        assert_eq!(
            settle_create(StatusCode::CONFLICT, &json!({})),
            CreateMissionOutcome::Uncertain
        );
        assert_eq!(
            settle_create(
                StatusCode::SERVICE_UNAVAILABLE,
                &json!({"code": "creation-capacity"})
            ),
            CreateMissionOutcome::Rejected {
                code: Some("creation-capacity".into())
            }
        );
        assert_eq!(
            settle_delete(
                StatusCode::SERVICE_UNAVAILABLE,
                &json!({"code": "control-pending"})
            ),
            DeleteMissionOutcome::ControlPending
        );
        assert_eq!(
            settle_delete(StatusCode::CONFLICT, &json!({})),
            DeleteMissionOutcome::Unconfirmed
        );
        assert_eq!(
            settle_update(StatusCode::OK, &json!({"mission": {"revision": 4}})),
            UpdateMissionOutcome::Saved { revision: 4 }
        );
        assert_eq!(
            settle_update(StatusCode::CONFLICT, &json!({"code": "request-conflict"})),
            UpdateMissionOutcome::RequestConflict
        );
        assert_eq!(
            settle_delete(StatusCode::OK, &json!({"deleted": true})),
            DeleteMissionOutcome::Deleted
        );
        assert_eq!(
            settle_delete(
                StatusCode::OK,
                &json!({"deleted": true, "cleanup": {"pending": 2}})
            ),
            DeleteMissionOutcome::PendingCleanup
        );
        assert_eq!(
            settle_delete(StatusCode::CONFLICT, &json!({"code": "control-pending"})),
            DeleteMissionOutcome::ControlPending
        );
        let prefs = parse_preferences_snapshot(&json!({
            "settings": { "missionDeleteSessions": true }
        }));
        assert!(prefs.delete_managed_sessions);
        assert!(prefs.defaults_valid);

        assert_eq!(
            settle_creation_receipt(
                "req-1",
                StatusCode::OK,
                &json!({"requestId": "req-1", "state": "unknown"})
            ),
            CreationReceipt::Unknown
        );
        assert_eq!(
            settle_creation_receipt(
                "req-1",
                StatusCode::OK,
                &json!({"requestId": "req-1", "state": "rejected"})
            ),
            CreationReceipt::Rejected
        );
        assert_eq!(
            settle_creation_receipt(
                "req-1",
                StatusCode::OK,
                &json!({"requestId": "req-other", "state": "rejected"})
            ),
            CreationReceipt::Unknown
        );
        assert!(matches!(
            settle_creation_receipt(
                "req-1",
                StatusCode::OK,
                &json!({
                    "requestId": "req-1",
                    "state": "created",
                    "mission": { "id": "msn_9", "revision": 1 }
                })
            ),
            CreationReceipt::Created(CreatedMission { id, .. }) if id == "msn_9"
        ));
        assert_eq!(
            settle_creation_receipt("req-1", StatusCode::UNAUTHORIZED, &Value::Null),
            CreationReceipt::AuthExpired
        );
    }
}
