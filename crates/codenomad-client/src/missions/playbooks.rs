//! Playbook details contract matching `GET /api/missions/playbooks?taskMode=...`.
use super::{TaskMode, Template};
use crate::{
    backend::{Backend, read_json_limited},
    history::Result,
};
use serde::Deserialize;
use std::{collections::BTreeMap, time::Duration};

const PLAYBOOK_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PLAYBOOK_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookDetails {
    pub task_mode: TaskMode,
    #[serde(default)]
    pub playbooks: Vec<PlaybookEntry>,
}

impl PlaybookDetails {
    pub fn find(&self, template: Template) -> Option<&PlaybookEntry> {
        self.playbooks.iter().find(|entry| entry.id == template)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookEntry {
    pub id: Template,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub sequence: Vec<String>,
    pub coordinator: String,
    #[serde(default)]
    pub roles: Vec<PlaybookRole>,
    pub prompts: PlaybookPrompts,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookRole {
    pub id: String,
    pub title: String,
    pub purpose: String,
    #[serde(default)]
    pub instructions: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlaybookPrompts {
    pub coordinator: CoordinatorPrompts,
    #[serde(default)]
    pub roles: BTreeMap<String, RolePrompts>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorPrompts {
    pub once: String,
    pub daily: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RolePrompts {
    pub assignment: String,
    #[serde(default)]
    pub session: Option<String>,
}

impl Backend {
    pub async fn mission_playbooks(&self, task_mode: TaskMode) -> Result<PlaybookDetails> {
        let mode = match task_mode {
            TaskMode::Native => "native",
            TaskMode::Independent => "independent",
        };
        let url = format!("{}api/missions/playbooks", self.base);
        let response = self
            .client
            .get(url)
            .query(&[("taskMode", mode)])
            .timeout(PLAYBOOK_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(format!("Playbooks HTTP {}", response.status()).into());
        }
        let raw = read_json_limited(response, MAX_PLAYBOOK_BYTES).await?;
        let details: PlaybookDetails = serde_json::from_value(raw)?;
        if details.task_mode != task_mode {
            return Err("Playbook taskMode mismatch".into());
        }
        Ok(details)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decodes_native_and_independent_playbook_details() {
        let raw = json!({
            "taskMode": "independent",
            "playbooks": [{
                "id": "compare",
                "title": "Compare two models",
                "summary": "Runs model A and B",
                "sequence": ["Step 1", "Step 2"],
                "coordinator": "Coord guidance",
                "roles": [{
                    "id": "model-a",
                    "title": "Model A",
                    "purpose": "Solve task on model A",
                    "instructions": "Be thorough"
                }],
                "prompts": {
                    "coordinator": { "once": "Once prompt", "daily": "Daily prompt" },
                    "roles": {
                        "model-a": { "assignment": "Assign A", "session": "Session A" }
                    }
                }
            }]
        });
        let details: PlaybookDetails = serde_json::from_value(raw).unwrap();
        assert_eq!(details.task_mode, TaskMode::Independent);
        let compare = details.find(Template::Compare).unwrap();
        assert_eq!(compare.sequence.len(), 2);
        assert_eq!(
            compare.prompts.roles["model-a"].session.as_deref(),
            Some("Session A")
        );
    }
}
