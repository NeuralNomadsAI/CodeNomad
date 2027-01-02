use crate::calendar::Rule;
use crate::choices::ProfileChoices;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Draft,
    Running,
    /// Between two launches of a programmed Mission.
    Idle,
    Paused,
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mission {
    pub id: String,
    pub project: String,
    pub parent: Option<String>,
    pub title: String,
    pub objective: String,
    pub notes: String,
    pub playbook: String,
    pub profiles: Profiles,
    /// Where a new coordinator conversation starts. The conversation can move later.
    pub directory: String,
    /// The coordinator conversation. The first launch creates it when the Mission has none.
    pub session: Option<String>,
    pub status: Status,
    /// Pauses on human-input waits instead of stalling silently.
    pub unattended: bool,
    /// Current plan revision; 0 before the first step.
    pub plan: i64,
    pub revision: i64,
    pub created: i64,
    pub updated: i64,
}

/// What the user changes in a Mission. What is absent stays.
#[derive(Clone, Debug, Default)]
pub struct Edit {
    pub title: Option<String>,
    pub objective: Option<String>,
    pub notes: Option<String>,
    pub playbook: Option<String>,
    pub profiles: Option<Profiles>,
    /// `None` leaves saved choices untouched; `Some(None)` removes them.
    pub profile_choices: Option<Option<ProfileChoices>>,
    /// `Some(true)` queues a coordinator sync, `Some(false)` clears it, `None` leaves it unchanged.
    pub sync_coordinator: Option<bool>,
    pub calendar: Option<Vec<Rule>>,
    /// Suspends the calendar, or resumes it.
    pub suspended: Option<bool>,
    /// Makes it a part of another Mission, or of none.
    pub parent: Option<Option<String>>,
    /// Switches unattended mode on or off.
    pub unattended: Option<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct NewMission {
    pub project: String,
    pub parent: Option<String>,
    pub title: String,
    pub objective: String,
    pub notes: String,
    pub playbook: String,
    pub profiles: Profiles,
    pub profile_choices: Option<ProfileChoices>,
    pub directory: String,
    pub session: Option<String>,
    pub calendar: Vec<Rule>,
    pub unattended: bool,
}

/// The agent and model of the coordinator and of each role. What is absent keeps OpenCode's default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profiles {
    #[serde(default)]
    pub coordinator: Execution,
    #[serde(default)]
    pub roles: BTreeMap<String, Execution>,
}

impl Profiles {
    pub fn is_empty(&self) -> bool {
        self.coordinator.is_empty() && self.roles.values().all(Execution::is_empty)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Execution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<Model>,
}

impl Execution {
    pub fn is_empty(&self) -> bool {
        self.agent.is_none() && self.model.is_none()
    }
}

/// In OpenCode's own shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    #[serde(rename = "providerID")]
    pub provider: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKind {
    /// Work a coordinator delegates to a subagent.
    Task { role: String, brief: String },
    /// A linked child Mission.
    Mission { id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub blocked_by: Vec<String>,
    /// The part of the work this step belongs to. Steps that repeat it share its name and differ by `round`.
    #[serde(default)]
    pub stage: Option<String>,
    /// Which time around the loop, from 1. Parallel steps of one round share it.
    #[serde(default = "first_round")]
    pub round: u32,
    #[serde(flatten)]
    pub kind: StepKind,
}

/// What the user changes on an upcoming task step (`pending` or `ready`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepEdit {
    pub title: Option<String>,
    pub brief: Option<String>,
    pub role: Option<String>,
}

/// Optional short reason recorded with one plan revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanNote {
    pub plan: i64,
    pub reason: String,
    pub at: i64,
}

fn first_round() -> u32 {
    1
}

/// Why a pass starts. `cause` names the exact occurrence (a schedule tick, an event), so it launches once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub kind: String,
    pub cause: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassOutcome {
    Completed,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    pub id: String,
    pub mission: String,
    pub number: i64,
    pub trigger: Trigger,
    pub started: i64,
    pub ended: Option<i64>,
    pub outcome: Option<PassOutcome>,
    pub summary: Option<String>,
    /// What the calendar adds to the opening.
    pub note: Option<String>,
    /// Does the whole plan again, whatever earlier passes did.
    pub fresh: bool,
    /// Why the pass is paused.
    pub paused: Option<PauseReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// The user paused the Mission.
    User,
    /// The user paused it and let the work under way finish.
    Graceful,
    /// The Mission it is a part of was paused, and resumes it.
    Parent,
    /// The agent was interrupted: only the user resumes it.
    Interrupted,
    /// The agent's last turn failed.
    Failed,
    /// Several turns in a row started and settled nothing.
    Stalled,
    /// Unattended Mission paused because it awaits a human answer, permission, or unblock.
    WaitingInput,
}

/// A running Mission and the conversation that drives it, once it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub mission: String,
    pub pass: String,
    pub session: Option<String>,
    /// When the opening of this pass was prepared, once the coordinator received it. `sent` can come late, after a lost
    /// answer.
    pub opened: Option<i64>,
    /// Turns sent since the pass last started or settled an attempt, or was resumed.
    pub stalled: i64,
    /// Failed turns in a row that the latest turn already answered, since the same moment.
    pub failures: i64,
    /// Only its sub-Missions can move it on.
    pub waits: bool,
    /// No other Mission gave its conversation a turn since its own.
    pub own: bool,
    /// Pauses as waiting for input instead of stalling silently.
    pub unattended: bool,
    /// At least one active step is blocked/unconfirmed and no active step is ready or running.
    pub blocked_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptState {
    Running,
    /// The effect may have happened: check it before any new attempt.
    Unconfirmed,
    Succeeded,
    /// Like `Cancelled`, states that the effect did not happen.
    Failed,
    Cancelled,
}

impl AttemptState {
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Running | Self::Unconfirmed)
    }
}

/// One execution of one step. Later plan changes and attempts leave it as it was.
#[derive(Clone, Debug, PartialEq)]
pub struct Attempt {
    pub id: i64,
    pub pass: String,
    pub step: String,
    pub number: i64,
    /// Plan revision this attempt followed.
    pub plan: i64,
    pub session: Option<String>,
    /// Identity of the external effect, shared by every attempt at producing it.
    pub effect: Option<String>,
    pub state: AttemptState,
    /// Business conclusion, separate from the technical state: a check can succeed and conclude "changes-required".
    pub verdict: Option<String>,
    pub summary: Option<String>,
    pub evidence: Value,
    /// The structured result its role returns.
    pub artifact: Option<Value>,
    pub started: i64,
    pub ended: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Settlement {
    pub state: AttemptState,
    pub verdict: Option<String>,
    pub summary: String,
    pub evidence: Value,
    pub artifact: Option<Value>,
}

/// The message to send a coordinator that stopped at `stop`.
#[derive(Clone, Copy, Debug)]
pub struct Owed<'a> {
    pub session: &'a str,
    pub stop: &'a str,
    pub text: &'a str,
    /// Failed turns in a row up to this stop.
    pub failures: i64,
}

/// A message owed to a coordinator, saved before it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// Also the OpenCode message ID, derived from the pass and the stop: sending it twice delivers it once.
    pub message: String,
    pub pass: String,
    pub session: String,
    pub text: String,
    pub sent: Option<i64>,
}
