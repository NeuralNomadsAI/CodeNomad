//! Editing a prompt automation: only what changed is sent, with the values the edit started from so the
//! server can refuse to write over a change made meanwhile.

use super::{AutomationAction, AutomationTrigger, SessionAutomation, parse_automation};
use crate::{backend::Backend, backend::read_json, history::valid_id};
use serde_json::{Map, Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleKind {
    At,
    Every,
    Cron,
}

impl ScheduleKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::At => "at",
            Self::Every => "every",
            Self::Cron => "cron",
        }
    }
}

/// The editable fields of a prompt automation, as text fields hold them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationDraft {
    pub name: String,
    pub kind: ScheduleKind,
    pub schedule: String,
    pub prompt: String,
    /// Empty when it never expires.
    pub expires: String,
}

impl SessionAutomation {
    /// What an edit starts from; `None` when only the agent may change it.
    pub fn draft(&self) -> Option<AutomationDraft> {
        let AutomationAction::Prompt { prompt, .. } = &self.action else {
            return None;
        };
        let (kind, schedule) = match &self.trigger {
            AutomationTrigger::At { at, .. } => (ScheduleKind::At, at),
            AutomationTrigger::Every { every, .. } => (ScheduleKind::Every, every),
            AutomationTrigger::Cron { cron, .. } => (ScheduleKind::Cron, cron),
            AutomationTrigger::Event { .. } => return None,
        };
        self.editable.then(|| AutomationDraft {
            name: self.name.clone(),
            kind,
            schedule: schedule.clone(),
            prompt: prompt.clone(),
            expires: self.expires_local.clone().unwrap_or_default(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum EditOutcome {
    Saved(Option<Box<SessionAutomation>>),
    /// It changed since the edit started; nothing was written.
    Changed,
    Failed {
        message: Option<String>,
        upstream: bool,
    },
}

const FAILED: EditOutcome = EditOutcome::Failed {
    message: None,
    upstream: false,
};

fn body(before: &SessionAutomation, after: &AutomationDraft) -> Option<Value> {
    let from = before.draft()?;
    let schedule =
        |draft: &AutomationDraft| json!({ "type": draft.kind.as_str(), "value": draft.schedule });
    let mut body = Map::new();
    body.insert(
        "base".into(),
        json!({
            "name": from.name,
            "schedule": schedule(&from),
            "prompt": from.prompt,
            "expires": before.expires,
        }),
    );
    if after.name != from.name {
        body.insert("name".into(), json!(after.name));
    }
    if (after.kind, &after.schedule) != (from.kind, &from.schedule) {
        body.insert("schedule".into(), schedule(after));
    }
    if after.prompt != from.prompt {
        body.insert("prompt".into(), json!(after.prompt));
    }
    if after.expires != from.expires {
        body.insert("expires".into(), json!(after.expires));
    }
    Some(Value::Object(body))
}

/// Saves `after` over `before`, the automation as the edit found it.
pub async fn edit(
    backend: &Backend,
    workspace: &str,
    session: &str,
    before: &SessionAutomation,
    after: &AutomationDraft,
) -> EditOutcome {
    let Some(body) = body(before, after) else {
        return FAILED;
    };
    if !valid_id(workspace) || !valid_id(session) || !super::valid_automation_id(&before.id) {
        return FAILED;
    }
    let request = backend
        .client
        .patch(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{}",
            backend.base, before.id
        ))
        .header(reqwest::header::CACHE_CONTROL, "no-store")
        .json(&body);
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(super::MUTATION_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return FAILED;
    };
    let success = response.status().is_success();
    let Ok(reply) = read_json(response).await else {
        return FAILED;
    };
    if reply["code"] == "changed" {
        return EditOutcome::Changed;
    }
    if !success || reply["status"] != "ok" {
        return EditOutcome::Failed {
            message: reply["error"].as_str().map(str::to_owned),
            upstream: reply["upstream"].as_bool().unwrap_or(false),
        };
    }
    let updated = reply
        .get("automation")
        .and_then(parse_automation)
        .filter(|item| item.id == before.id);
    EditOutcome::Saved(updated.map(Box::new))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_the_starting_values_and_only_what_changed() {
        let before = parse_automation(&json!({
            "id": "aut_1", "name": "Watch", "status": "active", "tz": "Europe/Paris", "runCount": 0,
            "trigger": { "type": "every", "every": "5 minutes" }, "editable": true,
            "action": { "type": "prompt", "prompt": "Check" },
            "expires": 1_800_000_000_000.0, "expiresLocal": "2027-01-15T09:00",
            "createdAt": 1.0, "updatedAt": 1.0
        }))
        .unwrap();
        let mut after = before.draft().unwrap();
        after.kind = ScheduleKind::Cron;
        after.schedule = "0 9 * * *".into();
        assert_eq!(
            body(&before, &after).unwrap(),
            json!({
                "base": { "name": "Watch", "schedule": { "type": "every", "value": "5 minutes" },
                    "prompt": "Check", "expires": 1_800_000_000_000.0 },
                "schedule": { "type": "cron", "value": "0 9 * * *" }
            })
        );
        let mut shell = before;
        shell.action = AutomationAction::Shell {
            command: "ls".into(),
        };
        assert_eq!(shell.draft(), None);
    }
}
