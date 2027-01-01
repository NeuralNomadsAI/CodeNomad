//! The Mission as the application reads it.
use crate::agent::{latest, waiting};
use crate::model::*;
use crate::store::{Result, Scheduled, Store};
use crate::turn::session_id;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Older passes and results stay in the record.
const PASSES: usize = 30;
const PAST_RESULTS: usize = 50;

/// What a list shows of a Mission: `document` also reads every step and result, which takes far longer.
pub fn listed(store: &Store, mission: &Mission, canonical: &str) -> Result<Value> {
    let mut listed = header(mission, &store.passes(&mission.id)?, canonical);
    listed["taskCount"] = json!(store.plan_size(&mission.id, mission.plan)?);
    listed["scheduled"] = json!(!store.calendar(&mission.id)?.is_empty());
    Ok(listed)
}

fn header(mission: &Mission, passes: &[Pass], canonical: &str) -> Value {
    let last = passes.last();
    let runs = passes.iter().skip(passes.len().saturating_sub(PASSES));
    let mut header = json!({
        "id": mission.id,
        "projectID": mission.project,
        "projectCanonical": canonical,
        "parentID": mission.parent,
        "title": mission.title,
        "objective": mission.objective,
        "status": mission.status,
        "launches": last.map_or(0, |pass| pass.number),
        "runs": runs.map(run).collect::<Vec<_>>(),
        "revision": mission.revision,
        "updatedAt": mission.updated,
    });
    let open = last.filter(|pass| pass.ended.is_none());
    let coordinator = mission.session.clone();
    if let Some(session) = coordinator.or_else(|| open.map(|pass| session_id(&pass.id))) {
        header["sessionID"] = json!(session);
    }
    if mission.unattended {
        header["unattended"] = json!(true);
    }
    if open.is_some_and(|pass| pass.paused == Some(PauseReason::WaitingInput)) {
        header["waitingInput"] = json!(true);
    }
    header
}

/// `canonical` is the folder of the project, which the record does not hold.
pub fn document(store: &Store, mission: &Mission, canonical: &str) -> Result<Value> {
    let passes = store.passes(&mission.id)?;
    let mut document = header(mission, &passes, canonical);
    let last = passes.last();
    let open = last.filter(|pass| pass.ended.is_none());
    let attempts = match last {
        Some(pass) => store.live_attempts(&mission.id, pass)?,
        None => vec![],
    };
    let latest = latest(&attempts);
    let times = store.step_times(&mission.id)?;
    let assignments = store.attempt_assignments(&mission.id)?;
    let profiles = store.attempt_profiles(&mission.id)?;
    let plan_note = store.plan_note(&mission.id, mission.plan)?;
    let active = store.plan_ordered(&mission.id, mission.plan)?;
    let active_keys: HashSet<&str> = active
        .iter()
        .map(|(_, _, step)| step.key.as_str())
        .collect();
    let retired_keys: HashSet<&str> = latest
        .keys()
        .copied()
        .filter(|key| !active_keys.contains(key))
        .collect();
    let retired = store.retired_steps(&mission.id, &retired_keys, mission.plan)?;
    let mut entries: Vec<(i64, i64, Step, bool)> = active
        .into_iter()
        .map(|(added, plan, step)| (added, plan, step, false))
        .chain(
            retired
                .into_iter()
                .map(|(added, plan, step)| (added, plan, step, true)),
        )
        .collect();
    entries.sort_by_key(|(added, _, _, _)| *added);
    let mut nodes = Vec::new();
    for (_, step_plan, step, is_retired) in entries {
        let times = times
            .get(&step.key)
            .copied()
            .unwrap_or((mission.created, mission.created));
        let mut node = node(
            mission,
            &step,
            step_plan,
            is_retired,
            &latest,
            times,
            &assignments,
            &profiles,
        );
        if let StepKind::Mission { id } = &step.kind
            && let Ok(Some(session)) = store.mission(id).map(|child| child.session)
        {
            node["sessionID"] = json!(session);
        }
        nodes.push(node);
    }
    let coordinator = document["sessionID"].as_str();
    let past = store.past_attempts(&mission.id, &attempts, PAST_RESULTS)?;
    let has_reports = !past.is_empty()
        || attempts
            .iter()
            .any(|attempt| attempt.state != AttemptState::Running);
    let versions = if has_reports {
        store.step_versions(&mission.id)?
    } else {
        HashMap::new()
    };
    // Views join results to steps by key: one of an earlier launch must not land on the step of this one.
    let past = past.iter().map(|attempt| {
        let mut report = report(attempt, coordinator, &assignments, &profiles, &versions);
        report["nodeKey"] = json!(format!("att_{}:{}", attempt.id, attempt.step));
        report
    });
    let settled = attempts
        .iter()
        .filter(|attempt| attempt.state != AttemptState::Running)
        .map(|attempt| report(attempt, coordinator, &assignments, &profiles, &versions));
    let reports: Vec<_> = past.chain(settled).collect();
    document["version"] = json!(3);
    document["rootID"] = json!(store.root(&mission.id)?);
    document["notes"] = json!(mission.notes);
    document["template"] = json!(mission.playbook);
    document["profiles"] = json!(mission.profiles);
    if let Some(choices) = store.profile_choices(&mission.id)? {
        document["profileChoices"] = json!(choices);
    }
    if let Some(note) = plan_note {
        document["planNote"] = json!(note);
    }
    document["coordinatorDedicated"] = json!(store.dedicated_session(&mission.id)?);
    document["coordinatorSyncPending"] = json!(store.coordinator_sync(&mission.id)?.is_some());
    document["autoReport"] = json!(mission.parent.is_some());
    document["nodes"] = json!(nodes);
    let calendar = store.calendar(&mission.id)?;
    document["schedules"] = calendar.iter().map(schedule).collect::<Result<_>>()?;
    document["reports"] = json!(reports);
    document["createdAt"] = json!(mission.created);
    if let Some(summary) = last.and_then(|pass| pass.summary.as_ref()) {
        document["summary"] = json!(summary);
    }
    if let Some(pass) = open {
        document["autonomy"] = json!({
            "phase": match pass.paused {
                None | Some(PauseReason::User | PauseReason::Graceful | PauseReason::Parent) => "working",
                Some(PauseReason::Interrupted) => "interrupted",
                Some(PauseReason::Stalled) => "stalled",
                Some(PauseReason::Failed) => "error",
                Some(PauseReason::WaitingInput) => "waiting_input",
            },
            "turns": store.sent_turns(&pass.id)?,
        });
        if pass.paused == Some(PauseReason::Graceful) {
            document["gracefulPause"] = json!(true);
        }
    }
    Ok(document)
}

#[allow(clippy::too_many_arguments)]
fn node(
    mission: &Mission,
    step: &Step,
    step_plan: i64,
    is_retired: bool,
    latest: &HashMap<&str, &Attempt>,
    (created, updated): (i64, i64),
    assignments: &HashMap<i64, String>,
    profiles: &HashMap<i64, Execution>,
) -> Value {
    let attempt = latest.get(step.key.as_str()).copied();
    let status = match attempt.map(|attempt| attempt.state) {
        Some(AttemptState::Running) => "running",
        // The coordinator has to check what happened.
        Some(AttemptState::Unconfirmed) => "blocked",
        Some(AttemptState::Succeeded) => "completed",
        Some(AttemptState::Failed)
            if attempt.is_some_and(|attempt| attempt.verdict.as_deref() == Some("blocked")) =>
        {
            "blocked"
        }
        Some(AttemptState::Failed) => "failed",
        Some(AttemptState::Cancelled) => "cancelled",
        None if waiting(step, latest).is_empty() => "ready",
        None => "pending",
    };
    let mut node = json!({
        "id": step.key,
        "key": step.key,
        "title": step.title,
        "brief": "",
        "status": status,
        "blockedBy": step.blocked_by,
        "stage": step.stage,
        "round": step.round,
        "plan": step_plan,
        "createdAt": created,
        "updatedAt": updated,
    });
    if is_retired {
        node["retired"] = json!(true);
    }
    match &step.kind {
        StepKind::Task { role, brief } => {
            node["kind"] = json!("task");
            node["role"] = json!(role);
            node["brief"] = json!(brief);
            match attempt {
                Some(attempt) => {
                    match profiles.get(&attempt.id) {
                        Some(exec) => {
                            node["profileFrozen"] = json!(true);
                            if !exec.is_empty() {
                                node["profile"] = json!(exec);
                            }
                        }
                        None => {
                            node["profileFrozen"] = json!(false);
                        }
                    }
                    match assignments.get(&attempt.id) {
                        Some(frozen) => {
                            node["assignment"] = json!(frozen);
                            node["assignmentState"] = json!(if attempt.session.is_some() {
                                "delivered"
                            } else {
                                "prepared"
                            });
                        }
                        None => {
                            node["assignmentState"] = json!("unrecorded");
                        }
                    }
                }
                None => {
                    let exec = crate::choices::role_execution(mission, role);
                    node["profileFrozen"] = json!(false);
                    if !exec.is_empty() {
                        node["profile"] = json!(exec);
                    }
                    if let Some(prompt) = crate::playbook::assignment(mission, step) {
                        node["assignment"] = json!(prompt);
                    }
                    node["assignmentState"] = json!("upcoming");
                }
            }
        }
        StepKind::Mission { id } => {
            node["kind"] = json!("mission");
            node["childMissionID"] = json!(id);
        }
    }
    if let Some(attempt) = attempt {
        node["updatedAt"] = json!(updated.max(attempt.ended.unwrap_or(attempt.started)));
        node["attemptID"] = json!(format!("att_{}", attempt.id));
        node["attemptNumber"] = json!(attempt.number);
        node["attemptState"] = json!(attempt.state);
        node["attemptPlan"] = json!(attempt.plan);
        if let Some(effect) = &attempt.effect {
            node["effect"] = json!(effect);
        }
        if let Some(session) = &attempt.session {
            node["sessionID"] = json!(session);
        }
        if let Some(summary) = &attempt.summary {
            node["summary"] = json!(summary);
        }
        if let Some(verdict) = &attempt.verdict {
            node["verdict"] = json!(verdict);
        }
    }
    node
}

fn step_at_attempt<'a>(
    versions: &'a HashMap<String, Vec<(i64, Step)>>,
    attempt: &Attempt,
) -> Option<&'a Step> {
    let history = versions.get(&attempt.step)?;
    let idx = history.partition_point(|(plan, _)| *plan <= attempt.plan);
    history.get(idx.checked_sub(1)?).map(|(_, step)| step)
}

fn report(
    attempt: &Attempt,
    coordinator: Option<&str>,
    assignments: &HashMap<i64, String>,
    profiles: &HashMap<i64, Execution>,
    versions: &HashMap<String, Vec<(i64, Step)>>,
) -> Value {
    let mut report = json!({
        "id": format!("att_{}", attempt.id),
        "nodeKey": attempt.step,
        "sessionID": attempt.session.as_deref().or(coordinator).unwrap_or_default(),
        "attemptNumber": attempt.number,
        "attemptState": attempt.state,
        "plan": attempt.plan,
        "outcome": match attempt.state {
            AttemptState::Succeeded => "completed",
            AttemptState::Unconfirmed | AttemptState::Running => "blocked",
            AttemptState::Failed | AttemptState::Cancelled => "failed",
        },
        "summary": attempt.summary.as_deref().unwrap_or_default(),
        "evidence": if attempt.evidence.is_array() { attempt.evidence.clone() } else { json!([]) },
        "next": [],
        "createdAt": attempt.ended.unwrap_or(attempt.started),
    });
    if let Some(verdict) = &attempt.verdict {
        report["verdict"] = json!(verdict);
    }
    if let Some(effect) = &attempt.effect {
        report["effect"] = json!(effect);
    }
    let step = step_at_attempt(versions, attempt);
    let is_task = matches!(step.map(|s| &s.kind), Some(StepKind::Task { .. }));
    if is_task {
        match profiles.get(&attempt.id) {
            Some(exec) => {
                report["profileFrozen"] = json!(true);
                if !exec.is_empty() {
                    report["profile"] = json!(exec);
                }
            }
            None => {
                report["profileFrozen"] = json!(false);
            }
        }
        if let Some(StepKind::Task { brief, .. }) = step.map(|s| &s.kind)
            && !brief.is_empty()
        {
            report["brief"] = json!(brief);
        }
        match assignments.get(&attempt.id) {
            Some(frozen) => {
                report["assignment"] = json!(frozen);
                report["assignmentState"] = json!(if attempt.session.is_some() {
                    "delivered"
                } else {
                    "prepared"
                });
            }
            None => {
                report["assignmentState"] = json!("unrecorded");
            }
        }
    }
    if let Some(artifact) = &attempt.artifact {
        report["artifact"] = artifact.clone();
    }
    report
}

/// Only a rule with a launch left has an `automationID`: views read its next launch from it.
fn schedule(rule: &Scheduled) -> Result<Value> {
    let mut schedule = serde_json::to_value(&rule.rule)?;
    if rule.due.is_some() {
        schedule["automationID"] = json!(rule.automation());
    }
    if let Some(last) = rule.last {
        schedule["lastTickAt"] = json!(last);
        schedule["lastOutcome"] = json!(rule.outcome);
    }
    if let Some(pass) = &rule.pass {
        schedule["lastRunID"] = json!(pass);
    }
    Ok(schedule)
}

fn run(pass: &Pass) -> Value {
    let mut run = json!({
        "id": pass.id,
        "trigger": match pass.trigger.kind.as_str() {
            kind @ ("manual" | "parent") => kind,
            _ => "schedule",
        },
        "status": match pass.outcome {
            None => "running",
            Some(PassOutcome::Completed) => "completed",
            Some(PassOutcome::Failed) => "failed",
            Some(PassOutcome::Stopped) => "stopped",
        },
        "startedAt": pass.started,
    });
    if let Some((rule, _)) = pass
        .trigger
        .cause
        .as_deref()
        .and_then(|cause| cause.rsplit_once('@'))
    {
        run["scheduleID"] = json!(rule);
    }
    if let Some(ended) = pass.ended {
        run["endedAt"] = json!(ended);
    }
    if let Some(summary) = &pass.summary {
        run["summary"] = json!(summary);
    }
    run
}
