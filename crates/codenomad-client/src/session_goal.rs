//! Status reads the scoped goal snapshot and sends fixed actions through the composer relay.
pub use crate::prompt_command::CommandError;
use crate::{backend::Backend, prompt::PromptError};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

pub const CAPABILITY: &str = "session-goals";
pub(crate) const CHANGED_EVENT: &str = "rpc.opencode.goal.changed";
const MAX_REPLY: usize = 512 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum GoalStatus {
    Active,
    Paused,
    Complete,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub id: String,
    pub objective: String,
    pub reason: Option<String>,
    pub status: GoalStatus,
    pub rounds: f64,
    pub max_rounds: f64,
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Snapshot {
    Goal(Option<Goal>),
    Unsupported,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Pause,
    Resume,
    Clear,
}

pub fn valid_session(id: &str) -> bool {
    (4..=512).contains(&id.len())
        && id.starts_with("ses")
        && !id.starts_with("ses_cn_schedule_")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Backend {
    /// Dropping the future cancels the HTTP read and body stream.
    pub async fn session_goal(&self) -> Snapshot {
        if self.client.server_identity_mismatch()
            || !crate::history::valid_id(&self.workspace)
            || !valid_session(&self.session)
        {
            return Snapshot::Unavailable;
        }
        let request = self
            .client
            .get(format!(
                "{}api/workspaces/{}/sessions/{}/goal",
                self.base, self.workspace, self.session
            ))
            .timeout(READ_TIMEOUT);
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        let Ok(response) = request.send().await else {
            return Snapshot::Unavailable;
        };
        if !response.status().is_success() {
            return Snapshot::Unavailable;
        }
        match crate::backend::read_json_limited(response, MAX_REPLY).await {
            Ok(value) => snapshot(&value),
            Err(_) => Snapshot::Unavailable,
        }
    }

    /// A command receipt only confirms dispatch. Reconcile through the snapshot or SSE.
    pub async fn session_goal_command(&self, action: Action) -> Result<(), CommandError> {
        if !valid_session(&self.session) {
            return Err(PromptError::Rejected.into());
        }
        let text = match action {
            Action::Pause => "pause",
            Action::Resume => "resume",
            Action::Clear => "clear",
        };
        self.command("goal", text, true).await
    }
}

fn snapshot(value: &Value) -> Snapshot {
    match value["status"].as_str() {
        Some("unsupported") => Snapshot::Unsupported,
        Some("goal") => goal_snapshot(value.get("goal")),
        _ => Snapshot::Unavailable,
    }
}

pub(crate) fn goal_snapshot(raw: Option<&Value>) -> Snapshot {
    match raw {
        Some(Value::Null) => Snapshot::Goal(None),
        Some(raw) => {
            if raw.get("reason").is_some_and(|reason| !reason.is_string()) {
                return Snapshot::Unavailable;
            }
            let Ok(goal) = serde_json::from_value::<Goal>(raw.clone()) else {
                return Snapshot::Unavailable;
            };
            if goal.id.is_empty()
                || goal.id.encode_utf16().nth(256).is_some()
                || goal.objective.encode_utf16().nth(64 * 1024).is_some()
                || goal
                    .reason
                    .as_ref()
                    .is_some_and(|s| s.encode_utf16().nth(16 * 1024).is_some())
                || [goal.rounds, goal.max_rounds]
                    .iter()
                    .any(|n| !(0.0..=9_007_199_254_740_991.0).contains(n) || n.fract() != 0.0)
            {
                return Snapshot::Unavailable;
            }
            Snapshot::Goal(Some(goal))
        }
        None => Snapshot::Unavailable,
    }
}
