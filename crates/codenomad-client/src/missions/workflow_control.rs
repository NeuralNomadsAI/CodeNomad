//! Targeted `POST missions/v3/{mission}/control` calls carrying an unblock or rerun message.
use super::directory::{JS_MAX, TRANSFERS, panel_id};
use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
    runtime::timeout,
};
use reqwest::{StatusCode, Url};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const MUTATION_TIMEOUT: Duration = Duration::from_secs(90);
pub const MAX_WORKFLOW_CONTROL_MESSAGE_UTF16: usize = 8000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkflowControlAction {
    Start,
    Resume,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowControlRequest {
    pub action: WorkflowControlAction,
    pub expected_revision: u64,
    pub message: String,
}

impl WorkflowControlRequest {
    pub fn validate(&self) -> Result<()> {
        if !(1..=JS_MAX).contains(&self.expected_revision) {
            return Err("invalid Mission control revision".into());
        }
        let trimmed = self.message.trim();
        if trimmed.is_empty()
            || !crate::within_utf16_units(trimmed, MAX_WORKFLOW_CONTROL_MESSAGE_UTF16)
        {
            return Err("invalid Mission control message".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkflowControlOutcome {
    Applied { revision: u64 },
    RevisionConflict,
    Invalid { message: Option<String> },
    MissionNotFound,
    Forbidden,
    AuthExpired,
    Uncertain,
}

fn error_code(body: &Value) -> Option<&str> {
    body.get("code").and_then(Value::as_str)
}

fn error_message(body: &Value) -> Option<String> {
    body.get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn settle_workflow_control(status: StatusCode, body: &Value) -> WorkflowControlOutcome {
    if status == StatusCode::UNAUTHORIZED {
        return WorkflowControlOutcome::AuthExpired;
    }
    if status.is_success() {
        let revision = body
            .get("mission")
            .and_then(|m| m.get("revision"))
            .or_else(|| body.get("revision"))
            .and_then(Value::as_u64)
            .filter(|rev| (1..=JS_MAX).contains(rev));
        return revision
            .map(|revision| WorkflowControlOutcome::Applied { revision })
            .unwrap_or(WorkflowControlOutcome::Uncertain);
    }
    match status {
        StatusCode::FORBIDDEN => WorkflowControlOutcome::Forbidden,
        StatusCode::BAD_REQUEST => WorkflowControlOutcome::Invalid {
            message: error_message(body),
        },
        StatusCode::NOT_FOUND => match error_code(body) {
            Some("mission-not-found") => WorkflowControlOutcome::MissionNotFound,
            _ => WorkflowControlOutcome::Uncertain,
        },
        StatusCode::CONFLICT => match error_code(body) {
            Some("revision-conflict") => WorkflowControlOutcome::RevisionConflict,
            _ => WorkflowControlOutcome::Uncertain,
        },
        _ => WorkflowControlOutcome::Uncertain,
    }
}

impl Backend {
    /// Sends `start` or `resume` with a user-supplied unblock or rerun message through v3 control.
    pub async fn control_mission_with_message(
        &self,
        mission_id: &str,
        request: &WorkflowControlRequest,
    ) -> Result<WorkflowControlOutcome> {
        request.validate()?;
        if !valid_id(&self.workspace) || !panel_id(mission_id) {
            return Err("invalid Mission control target".into());
        }
        let mut url = Url::parse(&self.base)?;
        url.path_segments_mut()
            .map_err(|()| "invalid Mission backend URL")?
            .pop_if_empty()
            .extend([
                "api",
                "workspaces",
                self.workspace.as_str(),
                "missions",
                "v3",
                mission_id,
                "control",
            ]);
        let payload = WorkflowControlRequest {
            action: request.action,
            expected_revision: request.expected_revision,
            message: request.message.trim().to_owned(),
        };
        let settled = timeout(MUTATION_TIMEOUT, async {
            let response = self.client.post(url).json(&payload).send().await.ok()?;
            let status = response.status();
            let body = read_json_limited(response, TRANSFERS)
                .await
                .unwrap_or(Value::Null);
            Some(settle_workflow_control(status, &body))
        })
        .await
        .flatten();
        Ok(settled.unwrap_or(WorkflowControlOutcome::Uncertain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validate_accepts_bounded_messages_and_rejects_empty_or_invalid_inputs() {
        WorkflowControlRequest {
            action: WorkflowControlAction::Resume,
            expected_revision: 4,
            message: "Proceed with option B".into(),
        }
        .validate()
        .unwrap();
        assert!(
            WorkflowControlRequest {
                action: WorkflowControlAction::Start,
                expected_revision: 0,
                message: "Rerun".into(),
            }
            .validate()
            .is_err()
        );
        assert!(
            WorkflowControlRequest {
                action: WorkflowControlAction::Resume,
                expected_revision: 1,
                message: "   ".into(),
            }
            .validate()
            .is_err()
        );
        assert!(
            WorkflowControlRequest {
                action: WorkflowControlAction::Start,
                expected_revision: 1,
                message: "a".repeat(MAX_WORKFLOW_CONTROL_MESSAGE_UTF16 + 1),
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn settle_distinguishes_revision_conflict_from_untyped_409_and_maps_outcomes() {
        assert_eq!(
            settle_workflow_control(StatusCode::OK, &json!({ "mission": { "revision": 8 } })),
            WorkflowControlOutcome::Applied { revision: 8 }
        );
        assert_eq!(
            settle_workflow_control(StatusCode::OK, &json!({})),
            WorkflowControlOutcome::Uncertain
        );
        assert_eq!(
            settle_workflow_control(
                StatusCode::CONFLICT,
                &json!({ "error": "The Mission changed", "code": "revision-conflict" })
            ),
            WorkflowControlOutcome::RevisionConflict
        );
        // verify_fence 409 carries no code and must never be reported as RevisionConflict.
        assert_eq!(
            settle_workflow_control(
                StatusCode::CONFLICT,
                &json!({ "error": "Workspace changed during Mission request" })
            ),
            WorkflowControlOutcome::Uncertain
        );
        assert_eq!(
            settle_workflow_control(StatusCode::UNAUTHORIZED, &json!({})),
            WorkflowControlOutcome::AuthExpired
        );
        assert_eq!(
            settle_workflow_control(StatusCode::FORBIDDEN, &json!({})),
            WorkflowControlOutcome::Forbidden
        );
        assert_eq!(
            settle_workflow_control(StatusCode::BAD_REQUEST, &json!({ "error": "bad message" })),
            WorkflowControlOutcome::Invalid {
                message: Some("bad message".into())
            }
        );
        assert_eq!(
            settle_workflow_control(
                StatusCode::NOT_FOUND,
                &json!({ "code": "mission-not-found" })
            ),
            WorkflowControlOutcome::MissionNotFound
        );
        assert_eq!(
            settle_workflow_control(StatusCode::NOT_FOUND, &json!({})),
            WorkflowControlOutcome::Uncertain
        );
    }
}
