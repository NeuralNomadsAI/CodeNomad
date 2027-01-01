//! `missions/v3/{mission}/map` read, and what the panel derives from its facts.
use super::{
    Autonomy, EditConfiguration, Header, MapHeader, MissionMap, PlanNote, Report, ReportOutcome,
    Task, TaskStatus,
};
use crate::{
    backend::{Backend, read_json_typed_limited},
    history::{Result, valid_id},
    missions::{
        BodyDescriptor, CalendarLaunch, ControlReceipt, ExecutionProfile, ModelRef, TaskMode,
        Template,
        directory::{DEADLINE, JS_MAX, TRANSFERS, invalid, panel_id},
        summaries::{coordinator, state, title, truncate_utf16},
    },
    runtime::timeout,
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
struct Answer {
    #[serde(rename = "projectID")]
    project_id: String,
    directory: String,
    mission: Mission,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mission {
    id: String,
    #[serde(rename = "parentID")]
    parent_id: Option<String>,
    title: Option<String>,
    excerpt: String,
    status: String,
    scheduled: bool,
    open: bool,
    last_outcome: Option<String>,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    revision: u64,
    updated_at: f64,
    template: Option<Value>,
    profiles: Option<Value>,
    #[serde(default)]
    profile_choices: Option<Value>,
    #[serde(default)]
    coordinator_dedicated: bool,
    #[serde(default)]
    coordinator_sync_pending: bool,
    #[serde(default)]
    schedules: Vec<Value>,
    launch: Option<CalendarLaunch>,
    control: Option<Value>,
    autonomy: Option<Value>,
    #[serde(default)]
    stop_pending: bool,
    #[serde(default)]
    unattended: bool,
    #[serde(default)]
    waiting_input: bool,
    graceful_pause: Option<bool>,
    project_canonical: Option<String>,
    #[serde(default)]
    texts: HashMap<String, u64>,
    #[serde(default)]
    plan_note: Option<Value>,
    plan: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    id: Option<String>,
    key: Option<String>,
    kind: Option<String>,
    title: Option<String>,
    role: Option<String>,
    status: Option<String>,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    #[serde(rename = "childMissionID")]
    child_mission_id: Option<String>,
    #[serde(default)]
    blocked_by: Vec<String>,
    created_at: Option<u64>,
    updated_at: Option<u64>,
    #[serde(default)]
    stage: Option<String>,
    #[serde(default)]
    round: Option<u32>,
    #[serde(default)]
    plan: Option<u64>,
    #[serde(default)]
    retired: bool,
    #[serde(default)]
    verdict: Option<String>,
    #[serde(default, rename = "attemptID")]
    attempt_id: Option<String>,
    #[serde(default)]
    attempt_number: Option<u64>,
    #[serde(default)]
    attempt_state: Option<Value>,
    #[serde(default)]
    attempt_plan: Option<u64>,
    #[serde(default)]
    effect: Option<String>,
    #[serde(default)]
    profile: Option<Value>,
    #[serde(default)]
    profile_frozen: bool,
    #[serde(default)]
    assignment_state: Option<Value>,
    #[serde(default)]
    texts: HashMap<String, u64>,
    #[serde(default)]
    results: Vec<Outcome>,
}

/// One result of a step, the oldest first.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Outcome {
    id: String,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    outcome: ReportOutcome,
    #[serde(default)]
    late: bool,
    created_at: u64,
    excerpt: String,
    #[serde(default)]
    attempt_number: Option<u64>,
    #[serde(default)]
    attempt_state: Option<Value>,
    #[serde(default)]
    verdict: Option<String>,
    #[serde(default)]
    effect: Option<String>,
    #[serde(default)]
    plan: Option<u64>,
    #[serde(default)]
    profile: Option<Value>,
    #[serde(default)]
    profile_frozen: bool,
    #[serde(default)]
    assignment_state: Option<Value>,
    #[serde(default)]
    texts: HashMap<String, u64>,
}

impl Backend {
    /// A Mission, its steps and their latest results.
    pub fn mission_map(
        &self,
        project: &str,
        mission: &str,
    ) -> impl Future<Output = Result<MissionMap>> + use<> {
        let backend = self.clone();
        let (project, mission) = (project.to_owned(), mission.to_owned());
        async move {
            timeout(DEADLINE, backend.read_map(&project, &mission))
                .await
                .ok_or("Mission read timed out")?
        }
    }

    async fn read_map(&self, project: &str, mission: &str) -> Result<MissionMap> {
        if !valid_id(&self.workspace) || !panel_id(project) || !panel_id(mission) {
            return Err("invalid Mission directory selector".into());
        }
        let mut url = Url::parse(&self.base)?.join("api/workspaces/")?;
        url.path_segments_mut()
            .map_err(|_| "invalid Mission backend URL")?
            .pop_if_empty()
            .extend([self.workspace.as_str(), "missions", "v3", mission, "map"]);
        let response = self.client.get(url).send().await?;
        let answer = read_json_typed_limited(response.error_for_status()?, TRANSFERS).await?;
        decode(answer, project, mission)
    }
}

fn decode(answer: Answer, project: &str, id: &str) -> Result<MissionMap> {
    let mission = answer.mission;
    if answer.project_id != project || mission.id != id || mission.revision > JS_MAX {
        return invalid();
    }
    let through = mission
        .plan
        .iter()
        .filter_map(|step| step.updated_at)
        .fold(mission.updated_at, |through, at| through.max(at as f64));
    let has_recorded_session = mission
        .session_id
        .as_deref()
        .is_some_and(|session| !session.is_empty());
    let coordinator = coordinator(mission.session_id.clone(), id);
    let (tasks, reports) = steps(mission.plan, &coordinator)?;
    let (status, run_state) = state(
        &mission.status,
        mission.scheduled,
        mission.open,
        mission.last_outcome.as_deref(),
    );
    let paused = mission.status == "paused";
    let stop_pending = paused && mission.stop_pending;
    let graceful = paused && !stop_pending && mission.graceful_pause == Some(true);
    let workers = graceful.then(|| running_workers(&tasks, &coordinator));
    let canonical = mission.project_canonical.as_deref().unwrap_or_default();
    // A receipt without a request settles nothing.
    let control = mission
        .control
        .filter(|receipt| receipt["requestID"].is_string())
        .map(serde_json::from_value::<ControlReceipt>)
        .transpose()?;
    if control
        .as_ref()
        .is_some_and(|receipt| !receipt.valid(mission.revision))
    {
        return invalid();
    }
    // The form is withheld while a stop is still pending.
    let edit = (!stop_pending).then(|| EditConfiguration {
        title: mission.title.clone(),
        parent_id: mission.parent_id,
        status: mission.status.clone(),
        in_progress: mission.open,
        has_enabled_rule: mission.schedules.iter().any(|rule| rule["enabled"] == true),
        unattended: mission.unattended,
        launch: mission.launch,
    });
    let autonomy = mission
        .autonomy
        .filter(|_| mission.status == "running" || paused)
        .and_then(|state| serde_json::from_value::<Autonomy>(state).ok());
    let root = Header {
        id: mission.id,
        title: title(mission.title.as_deref()),
        excerpt: mission.excerpt,
        status,
        run_state: Some(run_state),
        graceful_pause: graceful.then_some(true),
        stop_pending,
        running_task_session_ids: workers,
        revision: mission.revision,
        updated_at: mission.updated_at as u64,
        project: answer.project_id,
        project_canonical: if canonical.is_empty() {
            "/".into()
        } else {
            truncate_utf16(canonical, 20_000)
        },
        coordinator_session_id: coordinator,
        template: mission
            .template
            .and_then(|raw| serde_json::from_value(raw).ok())
            .unwrap_or(Template::Custom),
        task_mode: Some(TaskMode::Native),
        bodies: bodies(mission.texts),
        profiles: mission.profiles,
        profile_choices: mission.profile_choices,
        coordinator_dedicated: mission.coordinator_dedicated,
        coordinator_sync_pending: mission.coordinator_sync_pending,
        has_recorded_session,
        unattended: mission.unattended,
        waiting_input: mission.waiting_input,
        open_pass: mission.open,
        autonomy,
        edit,
        plan_note: parse_plan_note(mission.plan_note),
    };
    Ok(MissionMap {
        header: MapHeader {
            root,
            control,
            directory: Some(answer.directory),
        },
        tasks,
        reports,
        through,
    })
}

fn steps(plan: Vec<Step>, coordinator: &str) -> Result<(Vec<Task>, Vec<Report>)> {
    let active_total = plan.iter().filter(|step| !step.retired).count() as u64;
    let mut dependents: HashMap<String, u64> = HashMap::new();
    for key in plan
        .iter()
        .filter(|step| !step.retired)
        .flat_map(|step| &step.blocked_by)
    {
        *dependents.entry(key.clone()).or_default() += 1;
    }
    let mut tasks = Vec::with_capacity(plan.len());
    let mut reports = Vec::new();
    let (mut ids, mut keys) = (HashSet::new(), HashSet::new());
    for (order, step) in plan.into_iter().enumerate() {
        let id = step
            .id
            .filter(|id| panel_id(id))
            .unwrap_or_else(|| format!("node-{order}"));
        let key = step.key.unwrap_or_else(|| id.clone());
        if !ids.insert(id.clone()) || !keys.insert(key.clone()) {
            return invalid();
        }
        let status = task_status(step.status.as_deref());
        let created_at = step.created_at.unwrap_or(0).min(JS_MAX);
        let updated_at = step.updated_at.unwrap_or(created_at).min(JS_MAX);
        let report_count = step.results.len() as u64;
        let current = step.results.iter().rposition(|result| !result.late);
        // The current result always stays, with the two latest others, or the three latest.
        let mut others = if current.is_some() { 2 } else { 3 };
        let mut report = None;
        for (index, result) in step.results.into_iter().enumerate().rev() {
            if Some(index) != current {
                if others == 0 {
                    continue;
                }
                others -= 1;
            }
            let kept = Report {
                id: result.id,
                task_key: key.clone(),
                session_id: result
                    .session_id
                    .filter(|id| panel_id(id))
                    .unwrap_or_else(|| coordinator.to_owned()),
                outcome: result.outcome,
                created_at: result.created_at.min(JS_MAX),
                late: result.late,
                excerpt: Some(result.excerpt),
                bodies: bodies(result.texts),
                attempt_number: result.attempt_number.map(|n| n.min(JS_MAX)),
                attempt_state: parse_typed(result.attempt_state),
                verdict: parse_label(result.verdict),
                effect: parse_label(result.effect),
                plan: result.plan.map(|n| n.min(JS_MAX)),
                profile: parse_profile(result.profile),
                profile_frozen: result.profile_frozen,
                assignment_state: parse_typed(result.assignment_state),
            };
            if Some(index) == current {
                report = Some(kept.clone());
            }
            reports.push(kept);
        }
        tasks.push(Task {
            title: truncate_utf16(
                step.title
                    .as_deref()
                    .filter(|title| !title.is_empty())
                    .unwrap_or(&key),
                240,
            ),
            status,
            blocked_by: step.blocked_by.into_iter().take(24).collect(),
            order: order as u64,
            report_count,
            role: step
                .role
                .filter(|role| panel_id(role))
                .unwrap_or_else(|| "worker".into()),
            updated_at,
            dependents: dependents.get(&key).copied().unwrap_or(0).min(active_total),
            outstanding_execution: !step.retired && status == TaskStatus::Dispatching,
            report,
            actor_session_id: step.session_id.filter(|id| panel_id(id)),
            child_mission_id: step.child_mission_id.filter(|id| panel_id(id)),
            kind: step.kind.or_else(|| Some("task".into())),
            bodies: bodies(step.texts),
            stage: parse_label(step.stage),
            round: step.round.unwrap_or(1),
            plan: step.plan.map(|n| n.min(JS_MAX)),
            retired: step.retired,
            verdict: parse_label(step.verdict),
            attempt_id: step.attempt_id.filter(|id| panel_id(id)),
            attempt_number: step.attempt_number.map(|n| n.min(JS_MAX)),
            attempt_state: parse_typed(step.attempt_state),
            attempt_plan: step.attempt_plan.map(|n| n.min(JS_MAX)),
            effect: parse_label(step.effect),
            profile: parse_profile(step.profile),
            profile_frozen: step.profile_frozen,
            assignment_state: parse_typed(step.assignment_state),
            id,
            key,
        });
    }
    Ok((tasks, reports))
}

/// Conversations whose activity tells whether a gracefully paused Mission still works.
fn running_workers(tasks: &[Task], coordinator: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    tasks
        .iter()
        .filter(|task| {
            task.kind.as_deref() == Some("task")
                && !task.retired
                && task.status == TaskStatus::Dispatching
        })
        .filter_map(Task::actor_session_id)
        .filter(|&id| id != "global" && id != coordinator && valid_id(id) && seen.insert(id))
        .take(128)
        .map(str::to_owned)
        .collect()
}

fn task_status(raw: Option<&str>) -> TaskStatus {
    match raw.unwrap_or("ready") {
        "pending" => TaskStatus::Blocked,
        "running" => TaskStatus::Dispatching,
        "blocked" => TaskStatus::NeedsInput,
        "completed" => TaskStatus::Completed,
        "failed" => TaskStatus::Failed,
        "cancelled" => TaskStatus::Withdrawn,
        _ => TaskStatus::Ready,
    }
}

fn bodies(texts: HashMap<String, u64>) -> HashMap<String, BodyDescriptor> {
    texts
        .into_iter()
        .map(|(field, characters)| (field, BodyDescriptor { characters }))
        .collect()
}

fn parse_plan_note(raw: Option<Value>) -> Option<PlanNote> {
    let mut note: PlanNote = serde_json::from_value(raw?).ok()?;
    let reason = note.reason.trim();
    if reason.is_empty() {
        return None;
    }
    note.plan = note.plan.min(JS_MAX);
    note.at = note.at.min(JS_MAX);
    note.reason = truncate_utf16(reason, 1000);
    Some(note)
}

fn parse_label(raw: Option<String>) -> Option<String> {
    let trimmed = raw?.trim().to_owned();
    (!trimmed.is_empty()).then(|| truncate_utf16(&trimmed, 240))
}

fn parse_typed<T: serde::de::DeserializeOwned>(raw: Option<Value>) -> Option<T> {
    raw.and_then(|value| serde_json::from_value(value).ok())
}

#[derive(Deserialize)]
struct WireModel {
    #[serde(rename = "providerID")]
    provider_id: String,
    id: String,
    #[serde(default)]
    variant: Option<String>,
}

#[derive(Deserialize)]
struct WireProfile {
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    model: Option<Value>,
}

fn parse_profile(raw: Option<Value>) -> Option<ExecutionProfile> {
    let wire: WireProfile = serde_json::from_value(raw?).ok()?;
    let agent = parse_label(wire.agent);
    let model = wire
        .model
        .and_then(|value| serde_json::from_value::<WireModel>(value).ok())
        .and_then(|m| {
            let provider_id = parse_label(Some(m.provider_id))?;
            let id = parse_label(Some(m.id))?;
            let variant = parse_label(m.variant);
            Some(ModelRef {
                provider_id,
                id,
                variant,
            })
        });
    (agent.is_some() || model.is_some()).then_some(ExecutionProfile { agent, model })
}

#[cfg(test)]
mod tests;
