//! Native Missions v3 client types and HTTP helpers (`/api/workspaces/{id}/missions/v3*`).
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(20);
const MUTATE_TIMEOUT: Duration = Duration::from_secs(45);
const RESPONSE_MAX: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MissionV3Status {
    Draft,
    Running,
    Idle,
    Paused,
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MissionNodeV3Status {
    Pending,
    Ready,
    Running,
    Blocked,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MissionControlV3Action {
    Start,
    Pause,
    Resume,
    Stop,
    Delete,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum MissionNodeV3 {
    Task {
        id: String,
        key: String,
        title: String,
        brief: String,
        role: String,
        status: MissionNodeV3Status,
        #[serde(rename = "blockedBy", default)]
        blocked_by: Vec<String>,
        #[serde(rename = "sessionID", default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(rename = "createdAt")]
        created_at: u64,
        #[serde(rename = "updatedAt")]
        updated_at: u64,
    },
    Mission {
        id: String,
        key: String,
        title: String,
        brief: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        status: MissionNodeV3Status,
        #[serde(rename = "blockedBy", default)]
        blocked_by: Vec<String>,
        #[serde(rename = "childMissionID")]
        child_mission_id: String,
        #[serde(rename = "sessionID", default, skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(rename = "createdAt")]
        created_at: u64,
        #[serde(rename = "updatedAt")]
        updated_at: u64,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MissionTriggerV3 {
    Cron {
        cron: String,
        tz: String,
    },
    Every {
        every: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
    At {
        at: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tz: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionScheduleV3 {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub enabled: bool,
    pub trigger: MissionTriggerV3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(
        rename = "automationID",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub automation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tick_at: Option<u64>,
    #[serde(rename = "lastRunID", default, skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionRunV3 {
    pub id: String,
    pub trigger: String,
    #[serde(
        rename = "scheduleID",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub schedule_id: Option<String>,
    pub status: String,
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionReportV3 {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_key: Option<String>,
    #[serde(rename = "sessionID")]
    pub session_id: String,
    pub outcome: String,
    pub summary: String,
    #[serde(default)]
    pub evidence: Vec<String>,
    #[serde(default)]
    pub next: Vec<String>,
    pub created_at: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionDocV3 {
    pub version: u8,
    pub id: String,
    #[serde(rename = "projectID")]
    pub project_id: String,
    pub project_canonical: String,
    #[serde(rename = "parentID")]
    pub parent_id: Option<String>,
    #[serde(rename = "rootID")]
    pub root_id: String,
    pub title: String,
    pub objective: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub template: String,
    pub status: MissionV3Status,
    #[serde(rename = "sessionID", default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub auto_report: bool,
    #[serde(default)]
    pub nodes: Vec<MissionNodeV3>,
    #[serde(default)]
    pub schedules: Vec<MissionScheduleV3>,
    #[serde(default)]
    pub runs: Vec<MissionRunV3>,
    #[serde(default)]
    pub reports: Vec<MissionReportV3>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub revision: u64,
    pub created_at: u64,
    pub updated_at: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissionTreeRollupV3 {
    #[serde(rename = "missionID")]
    pub mission_id: String,
    pub total_missions: u64,
    pub active_missions: u64,
    pub idle_missions: u64,
    pub paused_missions: u64,
    pub completed_missions: u64,
    pub failed_missions: u64,
    pub total_tasks: u64,
    pub running_tasks: u64,
    pub blocked_tasks: u64,
    pub completed_tasks: u64,
    pub failed_tasks: u64,
    pub scheduled_count: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MissionListItemV3 {
    pub mission: MissionDocV3,
    pub rollup: MissionTreeRollupV3,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MissionListResponseV3 {
    pub missions: Vec<MissionListItemV3>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct MissionTreeResponseV3 {
    pub mission: MissionDocV3,
    pub tree: Vec<MissionDocV3>,
    pub rollup: MissionTreeRollupV3,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMissionV3Request {
    #[serde(rename = "parentID", skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub title: String,
    pub objective: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedules: Option<Vec<MissionScheduleV3>>,
    #[serde(rename = "sessionID", skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMissionV3Request {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub objective: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedules: Option<Vec<MissionScheduleV3>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ControlMissionV3Response {
    #[serde(rename = "affectedIDs")]
    pub affected_ids: Vec<String>,
    #[serde(default)]
    pub mission: Option<MissionDocV3>,
}

fn v3_url(backend: &Backend, workspace_id: &str, tail: &[&str]) -> Result<reqwest::Url> {
    if !valid_id(workspace_id) {
        return Err("invalid workspace id".into());
    }
    let mut url = reqwest::Url::parse(&backend.base)?.join("api/workspaces/")?;
    url.path_segments_mut()
        .map_err(|_| "invalid Mission backend URL")?
        .pop_if_empty()
        .extend([workspace_id, "missions", "v3"])
        .extend(tail.iter().copied());
    Ok(url)
}

async fn decode_response<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let response = response.error_for_status()?;
    let value = read_json_limited(response, RESPONSE_MAX).await?;
    Ok(serde_json::from_value(value)?)
}

pub async fn list_missions_v3(
    backend: &Backend,
    workspace_id: &str,
) -> Result<MissionListResponseV3> {
    let url = v3_url(backend, workspace_id, &[])?;
    let response = backend.client.get(url).timeout(READ_TIMEOUT).send().await?;
    decode_response(response).await
}

pub async fn get_mission_v3(
    backend: &Backend,
    workspace_id: &str,
    mission_id: &str,
) -> Result<MissionTreeResponseV3> {
    if !valid_id(mission_id) {
        return Err("invalid mission id".into());
    }
    let url = v3_url(backend, workspace_id, &[mission_id])?;
    let response = backend.client.get(url).timeout(READ_TIMEOUT).send().await?;
    decode_response(response).await
}

pub async fn create_mission_v3(
    backend: &Backend,
    workspace_id: &str,
    body: &CreateMissionV3Request,
) -> Result<MissionDocV3> {
    let url = v3_url(backend, workspace_id, &[])?;
    let response = backend
        .client
        .post(url)
        .timeout(MUTATE_TIMEOUT)
        .json(body)
        .send()
        .await?;
    decode_response(response).await
}

pub async fn update_mission_v3(
    backend: &Backend,
    workspace_id: &str,
    mission_id: &str,
    body: &UpdateMissionV3Request,
) -> Result<MissionDocV3> {
    if !valid_id(mission_id) {
        return Err("invalid mission id".into());
    }
    let url = v3_url(backend, workspace_id, &[mission_id])?;
    let response = backend
        .client
        .patch(url)
        .timeout(MUTATE_TIMEOUT)
        .json(body)
        .send()
        .await?;
    decode_response(response).await
}

pub async fn control_mission_v3(
    backend: &Backend,
    workspace_id: &str,
    mission_id: &str,
    action: MissionControlV3Action,
    delete_sessions: Option<bool>,
) -> Result<ControlMissionV3Response> {
    if !valid_id(mission_id) {
        return Err("invalid mission id".into());
    }
    let url = v3_url(backend, workspace_id, &[mission_id, "control"])?;
    let mut payload = serde_json::json!({ "action": action });
    if let Some(ds) = delete_sessions {
        payload["deleteSessions"] = serde_json::json!(ds);
    }
    let response = backend
        .client
        .post(url)
        .timeout(MUTATE_TIMEOUT)
        .json(&payload)
        .send()
        .await?;
    decode_response(response).await
}

pub async fn delete_mission_v3(
    backend: &Backend,
    workspace_id: &str,
    mission_id: &str,
    delete_sessions: bool,
) -> Result<ControlMissionV3Response> {
    if !valid_id(mission_id) {
        return Err("invalid mission id".into());
    }
    let mut url = v3_url(backend, workspace_id, &[mission_id])?;
    if delete_sessions {
        url.query_pairs_mut().append_pair("deleteSessions", "true");
    }
    let response = backend
        .client
        .delete(url)
        .timeout(MUTATE_TIMEOUT)
        .send()
        .await?;
    decode_response(response).await
}
