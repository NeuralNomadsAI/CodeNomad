//! What a coordinator can do to the Mission its conversation drives, and the tools that describe it.
use crate::{
    choices::{ProfileDefaults, role_execution},
    model::*,
    playbook::{assignment, ids},
    store::*,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// One tool call: `tool` is its name, `arguments` its input.
#[derive(Debug, Deserialize)]
#[serde(tag = "tool", content = "arguments", rename_all = "snake_case")]
pub enum Action {
    Read {
        #[serde(default)]
        step: Option<String>,
    },
    Plan {
        #[serde(default)]
        set: Vec<StepChange>,
        #[serde(default)]
        retire: Vec<String>,
    },
    Start {
        step: String,
        #[serde(default)]
        session: Option<String>,
        #[serde(default)]
        effect: Option<String>,
    },
    Report {
        step: String,
        state: AttemptState,
        #[serde(default)]
        verdict: Option<String>,
        summary: String,
        #[serde(default)]
        evidence: Vec<String>,
        #[serde(default)]
        artifact: Option<Value>,
    },
    Finish {
        outcome: Ended,
        summary: String,
    },
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Completed,
    Failed,
}

/// A new step, or the fields to change in an existing one.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepChange {
    key: String,
    title: Option<String>,
    blocked_by: Option<Vec<String>>,
    stage: Option<String>,
    round: Option<u32>,
    role: Option<String>,
    brief: Option<String>,
    playbook: Option<String>,
    profiles: Option<Value>,
}

impl StepChange {
    /// The step, what changes in the sub-Mission that does it, and its raw partial profiles patch.
    fn apply(self, current: Option<&Step>) -> Result<(Step, Option<Edit>, Option<Value>)> {
        let sub_mission = match current {
            Some(step) => matches!(step.kind, StepKind::Mission { .. }),
            None => self.playbook.is_some(),
        };
        if sub_mission && self.role.is_some()
            || !sub_mission && (self.playbook.is_some() || self.profiles.is_some())
        {
            return Err(Error::Conflict(format!(
                "Step {} has either a role, or a playbook when a sub-Mission does it. To switch, retire it and add another one",
                self.key
            )));
        }
        let raw_profiles = sub_mission.then_some(self.profiles).flatten();
        let part = sub_mission.then(|| Edit {
            title: self.title.clone(),
            objective: self.brief.clone(),
            playbook: self.playbook.clone(),
            ..Default::default()
        });
        let missing = |field| {
            Error::Conflict(format!(
                "New step {} needs a title, a brief, and a role or a playbook: {field} is missing",
                self.key
            ))
        };
        let kind = match current.map(|step| &step.kind) {
            Some(child @ StepKind::Mission { .. }) => child.clone(),
            None if sub_mission && self.brief.is_none() => return Err(missing("brief")),
            // Creating it gives the ID.
            None if sub_mission => StepKind::Mission { id: String::new() },
            Some(StepKind::Task { role, brief }) => StepKind::Task {
                role: self.role.unwrap_or_else(|| role.clone()),
                brief: self.brief.unwrap_or_else(|| brief.clone()),
            },
            None => StepKind::Task {
                role: self.role.ok_or_else(|| missing("role"))?,
                brief: self.brief.ok_or_else(|| missing("brief"))?,
            },
        };
        let step = Step {
            title: match (self.title, current) {
                (Some(title), _) => title,
                (None, Some(step)) => step.title.clone(),
                (None, None) => return Err(missing("title")),
            },
            blocked_by: self
                .blocked_by
                .or_else(|| current.map(|step| step.blocked_by.clone()))
                .unwrap_or_default(),
            stage: self
                .stage
                .or_else(|| current.and_then(|step| step.stage.clone())),
            round: self
                .round
                .or_else(|| current.map(|step| step.round))
                .unwrap_or(1),
            key: self.key,
            kind,
        };
        Ok((step, part, raw_profiles))
    }
}

/// Runs one tool call of the conversation `session`, for the Mission it coordinates.
pub fn act(store: &mut Store, session: &str, action: Action, now: i64) -> Result<Value> {
    act_with_defaults(store, session, action, &ProfileDefaults::default(), now)
}

/// Runs one tool call of `session` using `defaults` when creating sub-Missions in `plan`.
pub fn act_with_defaults(
    store: &mut Store,
    session: &str,
    action: Action,
    defaults: &ProfileDefaults,
    now: i64,
) -> Result<Value> {
    let (mission, pass) = store.coordinated(session)?;
    // The user can still talk to a paused agent, to correct the plan or end the Mission.
    if mission.status != Status::Running && matches!(action, Action::Start { .. }) {
        return Err(Error::Conflict(
            "The Mission is paused: start no work until the user resumes it".into(),
        ));
    }
    match action {
        Action::Read { step: None } => view(store, &mission.id, &pass),
        Action::Read { step: Some(step) } => {
            let attempts = store.attempts(&pass.id)?;
            let attempts: Vec<_> = attempts
                .iter()
                .filter(|a| a.step == step)
                .map(told)
                .collect();
            Ok(json!({ "step": step, "attempts": attempts }))
        }
        Action::Plan { set, retire } => {
            let mut keys = HashSet::new();
            if let Some(twice) = set.iter().find(|change| !keys.insert(&change.key)) {
                return Err(Error::Conflict(format!("Step {} is set twice", twice.key)));
            }
            let plan = store.plan(&mission.id, mission.plan)?;
            let set = set
                .into_iter()
                .map(|change| {
                    let current = plan.iter().find(|step| step.key == change.key);
                    change.apply(current)
                })
                .collect::<Result<Vec<_>>>()?;
            store.change_parts_with_defaults(&mission.id, set, &retire, defaults, now)?;
            view(store, &mission.id, &pass)
        }
        Action::Start {
            step,
            session,
            effect,
        } => {
            let named = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
            let (session, effect) = (named(session), named(effect));
            let plan = store.plan(&mission.id, mission.plan)?;
            let planned = plan
                .iter()
                .find(|planned| planned.key == step)
                .ok_or_else(|| Error::NotFound(format!("Step {step}")))?;
            let attempts = store.live_attempts(&mission.id, &pass)?;
            let latest = latest(&attempts);
            // The agent lost the answer, or now knows the conversation: it is the same attempt.
            let running = latest.get(step.as_str()).filter(|a| {
                a.state == AttemptState::Running && (effect.is_none() || a.effect == effect)
            });
            let attempt = if let Some(attempt) = running {
                match session
                    .as_ref()
                    .filter(|_| !matches!(planned.kind, StepKind::Mission { .. }))
                {
                    Some(session) => store.link_session(attempt.id, session)?,
                    None => (*attempt).clone(),
                }
            } else {
                let waiting = waiting(planned, &latest);
                if !waiting.is_empty() {
                    return Err(Error::Conflict(format!(
                        "Step {step} waits for {}. Finish them, or change its blocked_by",
                        waiting.join(", ")
                    )));
                }
                match &planned.kind {
                    StepKind::Mission { id } => store.start_child(&pass.id, &step, id, now)?,
                    StepKind::Task { .. } => store.start_attempt(
                        &pass.id,
                        &step,
                        session.as_deref(),
                        effect.as_deref(),
                        now,
                    )?,
                }
            };
            let mut answer = told(&attempt);
            answer["already_started"] = json!(running.is_some());
            answer["assignment"] = json!(assignment(&mission, planned));
            if let StepKind::Task { role, .. } = &planned.kind {
                let exec = match store.attempt_profile(attempt.id)? {
                    Some(exec) => exec,
                    None => role_execution(&mission, role),
                };
                if !exec.is_empty() {
                    answer["profile"] = json!(exec);
                }
            }
            Ok(answer)
        }
        Action::Report {
            step,
            state,
            verdict,
            summary,
            evidence,
            artifact,
        } => {
            let attempts = store.live_attempts(&mission.id, &pass)?;
            let attempt = match latest(&attempts).get(step.as_str()) {
                Some(attempt) if !attempt.state.is_final() => attempt.id,
                Some(attempt) => {
                    return Err(Error::Conflict(format!(
                        "Attempt {} of step {step} is already {}: start a new one to do it again",
                        attempt.number,
                        name(&attempt.state)
                    )));
                }
                None => return Err(Error::Conflict(format!("Step {step} was not started"))),
            };
            let settlement = Settlement {
                state,
                verdict,
                summary,
                evidence: json!(evidence),
                artifact,
            };
            Ok(told(&store.settle(attempt, &settlement, now)?))
        }
        Action::Finish { outcome, summary } => {
            let (outcome, status) = match outcome {
                Ended::Completed => {
                    let open = unresolved(store, &mission, &pass)?;
                    if !open.is_empty() {
                        return Err(Error::Conflict(format!(
                            "Still open: {}. Report or retire them, or finish as failed",
                            open.join(", ")
                        )));
                    }
                    (PassOutcome::Completed, Status::Completed)
                }
                Ended::Failed => (PassOutcome::Failed, Status::Failed),
            };
            store.close_pass(&pass.id, outcome, &summary, status, now)?;
            let status = store.mission(&mission.id)?.status;
            Ok(json!({ "mission": mission.id, "status": name(&status) }))
        }
    }
}

/// Steps without a final result in this pass, and open attempts, including at retired steps.
fn unresolved(store: &Store, mission: &Mission, pass: &Pass) -> Result<Vec<String>> {
    let attempts = store.live_attempts(&mission.id, pass)?;
    let latest = latest(&attempts);
    let plan = store.plan(&mission.id, mission.plan)?;
    let mut open = Vec::new();
    for step in plan {
        if !latest.contains_key(step.key.as_str()) && !store.on_its_own(&step)? {
            open.push(step.key);
        }
    }
    open.extend(
        attempts
            .iter()
            .filter(|a| !a.state.is_final())
            .map(|a| a.step.clone()),
    );
    Ok(open)
}

fn view(store: &Store, mission: &str, pass: &Pass) -> Result<Value> {
    let mission = store.mission(mission)?;
    let attempts = store.live_attempts(&mission.id, pass)?;
    let latest = latest(&attempts);
    let mut steps = Vec::new();
    for step in store.plan(&mission.id, mission.plan)? {
        let waiting = waiting(&step, &latest);
        let attempt = latest.get(step.key.as_str());
        let state = match attempt {
            Some(attempt) => name(&attempt.state),
            None if store.on_its_own(&step)? => json!("scheduled"),
            None if waiting.is_empty() => json!("ready"),
            None => json!("waiting"),
        };
        let mut told_step = serde_json::to_value(&step)?;
        told_step["state"] = state;
        if let StepKind::Mission { id } = &step.kind
            && let Ok(child) = store.mission(id)
        {
            let paused = store.current_pass(id)?.and_then(|pass| pass.paused);
            told_step["sub_mission"] = json!({
                "status": name(&child.status),
                "paused": paused.map(|reason| name(&reason)),
                "objective": child.objective,
                "playbook": child.playbook,
            });
        }
        if let Some(attempt) = attempt {
            told_step["attempt"] = told(attempt);
        }
        steps.push(told_step);
    }
    Ok(json!({
        "id": mission.id,
        "title": mission.title,
        "objective": mission.objective,
        "notes": mission.notes,
        "status": name(&mission.status),
        "pass": pass.number,
        "steps": steps,
    }))
}

/// The attempt that tells where each step stands. `attempts` are in order.
pub(crate) fn latest(attempts: &[Attempt]) -> HashMap<&str, &Attempt> {
    attempts
        .iter()
        .map(|attempt| (attempt.step.as_str(), attempt))
        .collect()
}

pub(crate) fn waiting<'a>(step: &'a Step, latest: &HashMap<&str, &Attempt>) -> Vec<&'a str> {
    let done = |key: &str| {
        latest
            .get(key)
            .is_some_and(|a| a.state == AttemptState::Succeeded)
    };
    step.blocked_by
        .iter()
        .map(String::as_str)
        .filter(|key| !done(key))
        .collect()
}

fn told(attempt: &Attempt) -> Value {
    json!({
        "step": attempt.step,
        "number": attempt.number,
        "state": name(&attempt.state),
        "session": attempt.session,
        "effect": attempt.effect,
        "verdict": attempt.verdict,
        "summary": attempt.summary,
        "evidence": attempt.evidence,
        "artifact": attempt.artifact,
    })
}

fn name<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or_default()
}

/// The tools in MCP form: name, description and JSON Schema of the arguments.
pub fn tools() -> Value {
    let text = |description: &str| json!({ "type": "string", "description": description });
    let list = |description: &str| json!({ "type": "array", "items": { "type": "string" }, "description": description });
    json!([
        {
            "name": "read",
            "description": "Read the Mission you coordinate: objective, notes, and each step of the plan with its state and latest attempt. Pass a step to read all its attempts in this pass.",
            "inputSchema": { "type": "object", "properties": { "step": text("Key of one step") } }
        },
        {
            "name": "plan",
            "description": "Change the plan: add steps, change the given fields of existing ones, retire steps. All changes apply together or not at all. When work loops, such as fix then review, add new steps for each round with the same stage and the next round number.",
            "inputSchema": { "type": "object", "properties": {
                "set": { "type": "array", "items": { "type": "object", "required": ["key"], "properties": {
                    "key": text("Short stable name. A retired key cannot be used again."),
                    "title": text("Required for a new step"),
                    "role": text("Who does it. A new step needs a role, or a playbook"),
                    "brief": text("What to do and what result is expected. Required for a new step"),
                    "playbook": { "type": "string", "enum": ids(), "description": "Makes the step a sub-Mission with this playbook and its own coordinator" },
                    "profiles": { "type": "object", "description": "Agents and models of a sub-Mission, when they differ from yours: { coordinator, roles: { <role>: … } }, each { agent, model: { providerID, id, variant } }" },
                    "blocked_by": list("Keys of the steps that must succeed first"),
                    "stage": text("Part of the work this step belongs to, such as review"),
                    "round": { "type": "integer", "minimum": 1, "description": "Which time around the loop, from 1" }
                } } },
                "retire": list("Keys of steps that will not be done")
            } }
        },
        {
            "name": "start",
            "description": "Record that work on a step starts, before it does. Returns the assignment to give its subagent, or launches its sub-Mission. Call it again with session once the subagent has a conversation: the attempt stays the same.",
            "inputSchema": { "type": "object", "required": ["step"], "properties": {
                "step": text("Key of the step"),
                "session": text("Conversation of the subagent that does it"),
                "effect": text("Stable name of an action outside this machine that must not happen twice, such as a delivery")
            } }
        },
        {
            "name": "report",
            "description": "Record how the started attempt at a step ended. A sub-Mission records its own result: report its step only to give it up, as cancelled, which stops it.",
            "inputSchema": { "type": "object", "required": ["step", "state", "summary"], "properties": {
                "step": text("Key of the step"),
                "state": { "type": "string", "enum": ["succeeded", "failed", "cancelled", "unconfirmed"],
                    "description": "Whether the work was done, whatever it concluded. unconfirmed: an outside action may have happened; check it, then report again." },
                "verdict": text("What it concluded, such as pass or changes-required"),
                "summary": text("Result in a few sentences"),
                "evidence": list("Proof: commands and their result, links, files"),
                "artifact": { "description": "The structured deliverable, when the role defines one" }
            } }
        },
        {
            "name": "finish",
            "description": "End the Mission. completed requires a final result for every step; failed names what is missing.",
            "inputSchema": { "type": "object", "required": ["outcome", "summary"], "properties": {
                "outcome": { "type": "string", "enum": ["completed", "failed"] },
                "summary": text("What the user should know")
            } }
        }
    ])
}
