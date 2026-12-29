//! The Mission as the application reads it.
use crate::agent::{latest, waiting};
use crate::model::*;
use crate::store::{Result, Scheduled, Store};
use crate::turn::session_id;
use serde_json::{Value, json};
use std::collections::HashMap;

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
    let mut nodes = Vec::new();
    for step in store.plan(&mission.id, mission.plan)? {
        let times = times
            .get(&step.key)
            .copied()
            .unwrap_or((mission.created, mission.created));
        let mut node = node(&step, &latest, times);
        if let StepKind::Mission { id } = &step.kind
            && let Ok(Some(session)) = store.mission(id).map(|child| child.session)
        {
            node["sessionID"] = json!(session);
        }
        nodes.push(node);
    }
    let coordinator = document["sessionID"].as_str();
    let past = store.past_attempts(&mission.id, &attempts, PAST_RESULTS)?;
    // Views join results to steps by key: one of an earlier launch must not land on the step of this one.
    let past = past.iter().map(|attempt| {
        let mut report = report(attempt, coordinator);
        report["nodeKey"] = json!(format!("att_{}:{}", attempt.id, attempt.step));
        report
    });
    let settled = attempts
        .iter()
        .filter(|attempt| attempt.state != AttemptState::Running)
        .map(|attempt| report(attempt, coordinator));
    let reports: Vec<_> = past.chain(settled).collect();
    document["version"] = json!(3);
    document["rootID"] = json!(store.root(&mission.id)?);
    document["notes"] = json!(mission.notes);
    document["template"] = json!(mission.playbook);
    document["profiles"] = json!(mission.profiles);
    if let Some(choices) = store.profile_choices(&mission.id)? {
        document["profileChoices"] = json!(choices);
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
            },
            "turns": store.sent_turns(&pass.id)?,
        });
        if pass.paused == Some(PauseReason::Graceful) {
            document["gracefulPause"] = json!(true);
        }
    }
    Ok(document)
}

fn node(step: &Step, latest: &HashMap<&str, &Attempt>, (created, updated): (i64, i64)) -> Value {
    let attempt = latest.get(step.key.as_str());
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
        "createdAt": created,
        "updatedAt": updated,
    });
    match &step.kind {
        StepKind::Task { role, brief } => {
            node["kind"] = json!("task");
            node["role"] = json!(role);
            node["brief"] = json!(brief);
        }
        StepKind::Mission { id } => {
            node["kind"] = json!("mission");
            node["childMissionID"] = json!(id);
        }
    }
    if let Some(attempt) = attempt {
        node["updatedAt"] = json!(updated.max(attempt.ended.unwrap_or(attempt.started)));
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

fn report(attempt: &Attempt, coordinator: Option<&str>) -> Value {
    let mut report = json!({
        "id": format!("att_{}", attempt.id),
        "nodeKey": attempt.step,
        "sessionID": attempt.session.as_deref().or(coordinator).unwrap_or_default(),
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
