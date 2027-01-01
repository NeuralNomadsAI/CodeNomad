use super::{
    CreateMissionOutcome, CreateMissionRequest, CreationReceipt, DeleteMissionOutcome,
    DeleteMissionRequest, MissionPreferencesSnapshot, UpdateMissionOutcome, UpdateMissionRequest,
    parse_preferences_snapshot, parse_session_selection, settle_create, settle_creation_receipt,
    settle_delete, settle_update,
};
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
    missions::{ExecutionProfile, directory::panel_id, lifecycle::request_id_valid},
};
use serde_json::Value;
use std::time::Duration;

const MUTATION_TIMEOUT: Duration = Duration::from_secs(90);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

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
        if !panel_id(mission_id) || !crate::within_utf16_units(mission_id, 100) {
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
        if !panel_id(mission_id) || !crate::within_utf16_units(mission_id, 100) {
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

    pub async fn read_session_selection(&self, session_id: &str) -> Result<ExecutionProfile> {
        if !valid_id(&self.workspace) || !panel_id(session_id) {
            return Err("invalid session selector".into());
        }
        let mut url = reqwest::Url::parse(&self.base)?.join("workspaces/")?;
        url.path_segments_mut()
            .map_err(|_| "invalid session backend URL")?
            .pop_if_empty()
            .extend([
                self.workspace.as_str(),
                "instance",
                "api",
                "session",
                session_id,
            ]);
        let response = self
            .client
            .get(url)
            .timeout(READ_TIMEOUT)
            .send()
            .await?
            .error_for_status()?;
        let body = read_json_limited(response, MAX_RESPONSE_BYTES).await?;
        let record = body.get("data").unwrap_or(&body);
        Ok(parse_session_selection(record))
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
