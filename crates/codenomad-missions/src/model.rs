use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    /// The coordinator conversation.
    pub session: Option<String>,
    pub status: Status,
    /// Current plan revision; 0 before the first step.
    pub plan: i64,
    pub created: i64,
    pub updated: i64,
}

#[derive(Clone, Debug, Default)]
pub struct NewMission {
    pub project: String,
    pub parent: Option<String>,
    pub title: String,
    pub objective: String,
    pub notes: String,
    pub playbook: String,
    pub session: Option<String>,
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
    /// Why the pass is paused.
    pub paused: Option<PauseReason>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// The user paused the Mission.
    User,
    /// The agent was interrupted: only the user resumes it.
    Interrupted,
    /// The agent's last turn failed.
    Failed,
    /// Several turns in a row started and settled nothing.
    Stalled,
    /// The coordinator conversation no longer exists.
    Gone,
}

/// A running Mission and the conversation that drives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub mission: String,
    pub pass: String,
    pub session: String,
    /// Turns sent since the pass last started or settled an attempt, or was resumed.
    pub stalled: i64,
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
