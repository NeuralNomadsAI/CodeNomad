//! Session `/automation` read and mutation client.
//!
//! Consumes:
//! - `GET /api/workspaces/{workspace}/sessions/{session}/automations`
//! - `POST /api/workspaces/{workspace}/sessions/{session}/automations/{id}/pause`
//! - `POST /api/workspaces/{workspace}/sessions/{session}/automations/{id}/resume`
//! - `POST /api/workspaces/{workspace}/sessions/{session}/automations/{id}/run`
//! - `DELETE /api/workspaces/{workspace}/sessions/{session}/automations/{id}`
//! - `PATCH /api/workspaces/{workspace}/sessions/{session}/automations/{id}` (`edit`)

mod edit;
pub use edit::{AutomationDraft, EditOutcome, ScheduleKind, edit};

use crate::{
    backend::{Backend, read_json, read_json_limited},
    history::valid_id,
};
use serde_json::Value;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

const MAX_ITEMS: usize = 512;
const LIST_BYTES: usize = 4 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const READ_TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(not(target_arch = "wasm32"))]
const MUTATION_TIMEOUT: Duration = Duration::from_secs(12);
#[cfg(not(target_arch = "wasm32"))]
const RUN_TIMEOUT: Duration = Duration::from_secs(35);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationStatus {
    Active,
    Paused,
    Done,
}

impl AutomationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Done => "done",
        }
    }

    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Active => "instanceShell.automations.status.active",
            Self::Paused => "instanceShell.automations.status.paused",
            Self::Done => "instanceShell.automations.status.done",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "paused" => Some(Self::Paused),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationOutcome {
    Fired,
    Late,
    Skipped,
    Disabled,
    Failed,
    Expired,
}

impl AutomationOutcome {
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Fired => "instanceShell.automations.outcome.fired",
            Self::Late => "instanceShell.automations.outcome.late",
            Self::Skipped => "instanceShell.automations.outcome.skipped",
            Self::Disabled => "instanceShell.automations.outcome.disabled",
            Self::Failed => "instanceShell.automations.outcome.failed",
            Self::Expired => "instanceShell.automations.outcome.expired",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "fired" => Some(Self::Fired),
            "late" => Some(Self::Late),
            "skipped" => Some(Self::Skipped),
            "disabled" => Some(Self::Disabled),
            "failed" => Some(Self::Failed),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationTrigger {
    At { at: String, tz: Option<String> },
    Every { every: String, tz: Option<String> },
    Cron { cron: String, tz: Option<String> },
    Event { server: String, event: String },
}

impl AutomationTrigger {
    pub fn summary(&self) -> String {
        match self {
            Self::Every { every, .. } => every.clone(),
            Self::Cron { cron, .. } => cron.clone(),
            Self::At { at, .. } => at.clone(),
            Self::Event { server, event } => format!("{server}/{event}"),
        }
    }

    pub fn is_event(&self) -> bool {
        matches!(self, Self::Event { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationAction {
    Prompt {
        prompt: String,
        target_session: Option<String>,
        target_subagent: Option<String>,
        target_model: Option<String>,
    },
    Code {
        code: String,
    },
    Shell {
        command: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionAutomation {
    pub id: String,
    pub name: String,
    pub status: AutomationStatus,
    pub trigger: AutomationTrigger,
    pub tz: String,
    pub action: AutomationAction,
    pub run_count: u64,
    pub next_due_at: Option<f64>,
    pub last_run_at: Option<f64>,
    pub last_outcome: Option<AutomationOutcome>,
    pub last_output: Option<String>,
    pub expires: Option<f64>,
    pub timeout: Option<String>,
    pub state_json: Option<String>,
    /// A run is in progress (OpenCode 2.4.6 and later report it).
    pub running: bool,
    /// The stored definition of a prompt on a timer, shown whole: see [`SessionAutomation::draft`].
    pub revision: Option<String>,
    /// The expiry as a wall-clock time in `tz`.
    pub expires_local: Option<String>,
    pub created_at: f64,
    pub updated_at: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pause,
    Resume,
    Run,
    Delete,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ListOutcome {
    Ok {
        items: Vec<SessionAutomation>,
        can_run_now: bool,
        /// The server and OpenCode offer `edit`.
        can_edit: bool,
    },
    Unsupported,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MutationOutcome {
    Ok(Option<Box<SessionAutomation>>),
    Error {
        message: Option<String>,
        upstream: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeleteDoneOutcome {
    Ok {
        deleted: usize,
        failed: usize,
    },
    Error {
        message: Option<String>,
        upstream: bool,
    },
}

pub fn valid_automation_id(id: &str) -> bool {
    id.strip_prefix("aut_").is_some_and(|rest| {
        (1..=256).contains(&rest.len())
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

pub fn sort_live(items: &mut [SessionAutomation]) {
    items.sort_by(|left, right| {
        let left_failed = u8::from(left.last_outcome != Some(AutomationOutcome::Failed));
        let right_failed = u8::from(right.last_outcome != Some(AutomationOutcome::Failed));
        if left_failed != right_failed {
            return left_failed.cmp(&right_failed);
        }
        let left_paused = u8::from(left.status == AutomationStatus::Paused);
        let right_paused = u8::from(right.status == AutomationStatus::Paused);
        if left_paused != right_paused {
            return left_paused.cmp(&right_paused);
        }
        if left.status == AutomationStatus::Active && right.status == AutomationStatus::Active {
            let left_due = left.next_due_at.unwrap_or(f64::INFINITY);
            let right_due = right.next_due_at.unwrap_or(f64::INFINITY);
            if let Some(ord) = left_due.partial_cmp(&right_due)
                && ord != std::cmp::Ordering::Equal
            {
                return ord;
            }
        }
        right
            .updated_at
            .partial_cmp(&left.updated_at)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
}

pub fn sort_done(items: &mut [SessionAutomation]) {
    items.sort_by(|left, right| {
        let left_at = left.last_run_at.unwrap_or(left.updated_at);
        let right_at = right.last_run_at.unwrap_or(right.updated_at);
        right_at
            .partial_cmp(&left_at)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.id.cmp(&right.id))
    });
}

pub async fn list(backend: &Backend, workspace: &str, session: &str) -> ListOutcome {
    if !valid_id(workspace) || !valid_id(session) || session.starts_with("ses_cn_schedule_") {
        return ListOutcome::Unsupported;
    }
    let url = format!(
        "{}api/workspaces/{workspace}/sessions/{session}/automations",
        backend.base
    );
    let request = backend
        .client
        .get(&url)
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(READ_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return ListOutcome::Unavailable;
    };
    let status = response.status().as_u16();
    if status == 404 || status == 405 {
        return ListOutcome::Unsupported;
    }
    if !(200..300).contains(&status) {
        return ListOutcome::Unavailable;
    }
    let Ok(value) = read_json_limited(response, LIST_BYTES).await else {
        return ListOutcome::Unavailable;
    };
    parse_list_response(&value)
}

async fn mutation_reply(response: reqwest::Response) -> Result<Value, (Option<String>, bool)> {
    let success = response.status().is_success();
    let body = read_json(response).await.map_err(|_| (None, false))?;
    if success && body["status"] == "ok" {
        return Ok(body);
    }
    let message = body["error"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Err((message, body["upstream"].as_bool().unwrap_or(false)))
}

pub async fn mutate(
    backend: &Backend,
    workspace: &str,
    session: &str,
    automation_id: &str,
    action: Action,
) -> MutationOutcome {
    if !valid_id(workspace) || !valid_id(session) || !valid_automation_id(automation_id) {
        return MutationOutcome::Error {
            message: None,
            upstream: false,
        };
    }
    let request = match action {
        Action::Pause => backend.client.post(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}/pause",
            backend.base
        )),
        Action::Resume => backend.client.post(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}/resume",
            backend.base
        )),
        Action::Run => backend.client.post(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}/run",
            backend.base
        )),
        Action::Delete => backend.client.delete(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/{automation_id}",
            backend.base
        )),
    }
    .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(if action == Action::Run {
        RUN_TIMEOUT
    } else {
        MUTATION_TIMEOUT
    });
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return MutationOutcome::Error {
            message: None,
            upstream: false,
        };
    };
    let body = match mutation_reply(response).await {
        Ok(body) => body,
        Err((message, upstream)) => return MutationOutcome::Error { message, upstream },
    };
    let Some(row) = body.get("automation") else {
        return MutationOutcome::Ok(None);
    };
    match parse_automation(row) {
        Some(item) if item.id == automation_id => MutationOutcome::Ok(Some(Box::new(item))),
        _ => MutationOutcome::Error {
            message: None,
            upstream: false,
        },
    }
}

#[cfg(not(target_arch = "wasm32"))]
const BULK_DELETE_TIMEOUT: Duration = Duration::from_secs(35);

pub async fn delete_done(
    backend: &Backend,
    workspace: &str,
    session: &str,
    fallback_ids: &[String],
) -> DeleteDoneOutcome {
    if !valid_id(workspace) || !valid_id(session) || session.starts_with("ses_cn_schedule_") {
        return DeleteDoneOutcome::Error {
            message: None,
            upstream: false,
        };
    }
    let request = backend
        .client
        .delete(format!(
            "{}api/workspaces/{workspace}/sessions/{session}/automations/done",
            backend.base
        ))
        .header(reqwest::header::CACHE_CONTROL, "no-store");
    #[cfg(not(target_arch = "wasm32"))]
    let request = request.timeout(BULK_DELETE_TIMEOUT);
    #[cfg(target_arch = "wasm32")]
    let request = request.fetch_cache_no_store();
    let Ok(response) = request.send().await else {
        return DeleteDoneOutcome::Error {
            message: None,
            upstream: false,
        };
    };
    let status = response.status().as_u16();
    if status == 404 || status == 405 {
        let mut deleted = 0usize;
        let mut failed = 0usize;
        for id in fallback_ids {
            match mutate(backend, workspace, session, id, Action::Delete).await {
                MutationOutcome::Ok(_) => deleted += 1,
                MutationOutcome::Error { .. } => failed += 1,
            }
        }
        return if deleted > 0 || failed == 0 {
            DeleteDoneOutcome::Ok { deleted, failed }
        } else {
            DeleteDoneOutcome::Error {
                message: None,
                upstream: false,
            }
        };
    }
    let body = match mutation_reply(response).await {
        Ok(body) => body,
        Err((message, upstream)) => return DeleteDoneOutcome::Error { message, upstream },
    };
    let count = |key: &str| usize::try_from(body[key].as_u64()?).ok();
    match (count("deleted"), count("failed")) {
        (Some(deleted), Some(failed)) => DeleteDoneOutcome::Ok { deleted, failed },
        _ => DeleteDoneOutcome::Error {
            message: None,
            upstream: false,
        },
    }
}

pub fn parse_list_response(value: &Value) -> ListOutcome {
    match value["status"].as_str() {
        Some("ok") => {
            let Some(rows) = value["automations"].as_array() else {
                return ListOutcome::Unavailable;
            };
            if rows.len() > MAX_ITEMS {
                return ListOutcome::Unavailable;
            }
            let Some(items) = rows
                .iter()
                .map(parse_automation)
                .collect::<Option<Vec<_>>>()
            else {
                return ListOutcome::Unavailable;
            };
            let can_run_now = value["canRunNow"].as_bool().unwrap_or(false);
            let can_edit = value["canEdit"].as_bool().unwrap_or(false);
            ListOutcome::Ok {
                items,
                can_run_now,
                can_edit,
            }
        }
        Some("unsupported") => ListOutcome::Unsupported,
        _ => ListOutcome::Unavailable,
    }
}

pub fn parse_automation(value: &Value) -> Option<SessionAutomation> {
    let id = value["id"].as_str().filter(|id| valid_automation_id(id))?;
    let name = value["name"].as_str()?;
    let status = AutomationStatus::parse(value["status"].as_str()?)?;
    let tz = value["tz"].as_str().unwrap_or_default();
    let run_count = value["runCount"].as_u64().or_else(|| {
        value["runCount"]
            .as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= u64::MAX as f64)
            .map(|n| n.trunc() as u64)
    })?;
    let created_at = value["createdAt"].as_f64().filter(|n| n.is_finite())?;
    let updated_at = value["updatedAt"].as_f64().filter(|n| n.is_finite())?;

    let trig = &value["trigger"];
    let trigger = match trig["type"].as_str()? {
        "at" => AutomationTrigger::At {
            at: trig["at"].as_str()?.to_owned(),
            tz: trig["tz"].as_str().map(str::to_owned),
        },
        "every" => AutomationTrigger::Every {
            every: trig["every"].as_str()?.to_owned(),
            tz: trig["tz"].as_str().map(str::to_owned),
        },
        "cron" => AutomationTrigger::Cron {
            cron: trig["cron"].as_str()?.to_owned(),
            tz: trig["tz"].as_str().map(str::to_owned),
        },
        "event" => AutomationTrigger::Event {
            server: trig["server"].as_str()?.to_owned(),
            event: trig["event"].as_str()?.to_owned(),
        },
        _ => return None,
    };

    let act = &value["action"];
    let action = match act["type"].as_str()? {
        "prompt" => AutomationAction::Prompt {
            prompt: act["prompt"].as_str()?.to_owned(),
            target_session: act["target"]["session"].as_str().map(str::to_owned),
            target_subagent: act["target"]["subagent"].as_str().map(str::to_owned),
            target_model: act["target"]["model"].as_str().map(str::to_owned),
        },
        "code" => AutomationAction::Code {
            code: act["code"].as_str()?.to_owned(),
        },
        "shell" => AutomationAction::Shell {
            command: act["command"].as_str()?.to_owned(),
        },
        _ => return None,
    };

    Some(SessionAutomation {
        id: id.to_owned(),
        name: name.to_owned(),
        status,
        trigger,
        tz: tz.to_owned(),
        action,
        run_count,
        next_due_at: value["nextDueAt"].as_f64().filter(|n| n.is_finite()),
        last_run_at: value["lastRunAt"].as_f64().filter(|n| n.is_finite()),
        last_outcome: value["lastOutcome"]
            .as_str()
            .and_then(AutomationOutcome::parse),
        last_output: value["lastOutput"].as_str().map(str::to_owned),
        expires: value["expires"].as_f64().filter(|n| n.is_finite()),
        timeout: value["timeout"].as_str().map(str::to_owned),
        state_json: value["stateJson"].as_str().map(str::to_owned),
        running: value["running"].as_bool().unwrap_or(false),
        revision: value["revision"].as_str().map(str::to_owned),
        expires_local: value["expiresLocal"].as_str().map(str::to_owned),
        created_at,
        updated_at,
    })
}

#[cfg(test)]
mod tests;
