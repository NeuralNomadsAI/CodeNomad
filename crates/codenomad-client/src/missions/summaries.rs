//! The Missions list of a project, answered whole by `missions/v3/summaries`.
use super::{
    directory::{
        DEADLINE, DirectoryChanged, Held, JS_MAX, ServerOutdated, TRANSFERS, invalid, panel_id,
    },
    model::{DirectoryPage, RunState, Status, Summary},
};
use crate::{
    backend::{Backend, read_json_limited, read_json_typed_limited},
    history::{Result, valid_id},
    runtime::{Instant, sleep},
};
use reqwest::{StatusCode, Url};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "projectID")]
    project_id: String,
    missions: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: String,
    #[serde(rename = "parentID")]
    parent_id: Option<String>,
    title: Option<String>,
    excerpt: String,
    status: String,
    scheduled: bool,
    open: bool,
    last_outcome: Option<String>,
    passes: u64,
    steps: u64,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    revision: u64,
    updated_at: f64,
    #[serde(default)]
    waiting_input: bool,
}

impl Backend {
    /// Every Mission of the project, the newest first.
    pub fn mission_summaries(&self) -> impl Future<Output = Result<DirectoryPage>> + use<> {
        // The deadline also covers the wait for a read permit.
        let (backend, started) = (self.clone(), Instant::now());
        async move {
            let remaining = DEADLINE
                .checked_sub(started.elapsed())
                .ok_or("Mission read timed out")?;
            futures_lite::future::race(backend.read_summaries(), async {
                sleep(remaining).await;
                Err("Mission read timed out".into())
            })
            .await
        }
    }

    async fn read_summaries(&self) -> Result<DirectoryPage> {
        if !valid_id(&self.workspace) {
            return Err("invalid Mission directory selector".into());
        }
        let mut url = Url::parse(&self.base)?.join("api/workspaces/")?;
        url.path_segments_mut()
            .map_err(|_| "invalid Mission backend URL")?
            .pop_if_empty()
            .extend([self.workspace.as_str(), "missions", "v3", "summaries"]);
        let response = self.client.get(url).send().await?;
        // The Missions kept changing while the server read them.
        if response.status() == StatusCode::CONFLICT {
            return Err(DirectoryChanged.into());
        }
        // An older server has no such route. Directly, it takes "summaries" for a Mission it
        // cannot find; relayed to a paired server device, its route catalog refuses the path.
        if response.status() == StatusCode::NOT_FOUND {
            let body: Value = read_json_limited(response, 8 * 1024)
                .await
                .unwrap_or_default();
            if body["code"] == "mission-not-found" || body["error"] == "Not found" {
                return Err(ServerOutdated.into());
            }
            return Err("Mission list unavailable".into());
        }
        if response.status() == StatusCode::SERVICE_UNAVAILABLE {
            let body: Value = read_json_limited(response, 8 * 1024)
                .await
                .unwrap_or_default();
            let Some(reason) = body["error"].as_str() else {
                return Err("Mission list unavailable".into());
            };
            return Err(Held {
                older: body["code"] == "older-codenomad-running",
                reason: reason.to_owned(),
            }
            .into());
        }
        decode(read_json_typed_limited(response.error_for_status()?, TRANSFERS).await?)
    }
}

fn decode(answer: Answer) -> Result<DirectoryPage> {
    let mut ids = HashSet::new();
    if !panel_id(&answer.project_id)
        || !answer
            .missions
            .iter()
            .all(|row| panel_id(&row.id) && ids.insert(row.id.as_str()))
    {
        return invalid();
    }
    Ok(DirectoryPage {
        project_id: answer.project_id,
        rows: answer.missions.into_iter().map(summary).collect(),
    })
}

/// What the panel shows of a Mission, derived from the facts of its row.
fn summary(row: Row) -> Summary {
    let (status, run_state) = state(
        &row.status,
        row.scheduled,
        row.open,
        row.last_outcome.as_deref(),
    );
    let passes = row.passes.min(JS_MAX);
    let coordinator = coordinator(row.session_id, &row.id);
    Summary {
        parent_id: row.parent_id.filter(|id| panel_id(id)),
        title: title(row.title.as_deref()),
        objective: row.excerpt,
        status,
        run_state: Some(run_state),
        coordinator_session_id: coordinator,
        updated_at: row.updated_at,
        revision: row.revision.min(JS_MAX),
        finish_sequence: (status == Status::Completed && passes > 0).then_some(passes),
        task_count: Some(row.steps),
        waiting_input: row.waiting_input,
        id: row.id,
    }
}

/// The status and run state the panel shows, from the engine's status.
pub(super) fn state(
    status: &str,
    scheduled: bool,
    open: bool,
    last_outcome: Option<&str>,
) -> (Status, RunState) {
    use RunState::{Paused, Prepared, Running};
    use Status::{Active, Completed, Failed, Stopped};
    match status {
        "draft" => (Active, Prepared),
        "running" => (Active, Running),
        "paused" if !scheduled || open => (Active, Paused),
        // Between two passes, the latest ended one tells.
        "idle" | "paused" => match last_outcome {
            Some("failed") => (Failed, Running),
            Some("stopped") => (Stopped, Running),
            Some(_) => (Completed, Running),
            None => (Active, Prepared),
        },
        "stopped" => (Stopped, RunState::Stopped),
        "completed" => (Completed, Running),
        "failed" => (Failed, Running),
        _ => (Active, Running),
    }
}

pub(super) fn title(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|title| !title.is_empty())
        .map(|title| truncate_utf16(title, 60))
}

/// The Mission's conversation, or a placeholder until it has one.
pub(super) fn coordinator(session: Option<String>, mission: &str) -> String {
    session
        .filter(|id| panel_id(id))
        .unwrap_or_else(|| truncate_utf16(&format!("pending:{mission}"), 240))
}

pub(super) fn truncate_utf16(text: &str, units: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= units
        })
        .collect()
}

#[cfg(test)]
mod tests;
