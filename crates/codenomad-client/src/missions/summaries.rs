//! The Missions list of a project, answered whole by `missions/v3/summaries`.
use super::{
    directory::{DEADLINE, DirectoryChanged, JS_MAX, TRANSFERS, invalid, panel_id},
    model::{DirectoryPage, RunState, Status, Summary},
};
use crate::{
    backend::{Backend, read_json_typed_limited},
    history::{Result, valid_id},
    runtime::{Instant, sleep},
};
use reqwest::{StatusCode, Url};
use serde::Deserialize;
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
    use RunState::{Paused, Prepared, Running};
    use Status::{Active, Completed, Failed, Stopped};
    let (status, run_state) = match row.status.as_str() {
        "draft" => (Active, Prepared),
        "running" => (Active, Running),
        "paused" if !row.scheduled || row.open => (Active, Paused),
        // Between two passes, the latest ended one tells.
        "idle" | "paused" => match row.last_outcome.as_deref() {
            Some("failed") => (Failed, Running),
            Some("stopped") => (Stopped, Running),
            Some(_) => (Completed, Running),
            None => (Active, Prepared),
        },
        "stopped" => (Stopped, RunState::Stopped),
        "completed" => (Completed, Running),
        "failed" => (Failed, Running),
        _ => (Active, Running),
    };
    let passes = row.passes.min(JS_MAX);
    let title = row.title.as_deref().map(str::trim);
    let title = title.filter(|title| !title.is_empty());
    let coordinator = row.session_id.filter(|id| panel_id(id));
    let coordinator =
        coordinator.unwrap_or_else(|| truncate_utf16(&format!("pending:{}", row.id), 240));
    Summary {
        parent_id: row.parent_id.filter(|id| panel_id(id)),
        title: title.map(|title| truncate_utf16(title, 60)),
        objective: row.excerpt,
        status,
        run_state: Some(run_state),
        coordinator_session_id: coordinator,
        updated_at: row.updated_at,
        revision: row.revision.min(JS_MAX),
        finish_sequence: (status == Completed && passes > 0).then_some(passes),
        task_count: Some(row.steps),
        id: row.id,
    }
}

fn truncate_utf16(text: &str, units: usize) -> String {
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
