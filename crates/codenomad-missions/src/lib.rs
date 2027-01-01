//! Missions engine: what must survive a crash (`store`) and when a stopped agent gets its next turn (`turn`).
//! It knows neither HTTP nor OpenCode: the server observes sessions and delivers the turns prepared here.
//! Contract: `dev-docs/MISSIONS_ENGINE.md`.
mod agent;
mod calendar;
mod choices;
mod document;
mod model;
mod old;
mod playbook;
mod store;
mod turn;

pub use agent::{Action, act, act_with_defaults, tools};
pub use calendar::{Rule, RuleKind, When};
pub use choices::{
    CoordinatorSync, ExecutionChoice, FieldChoice, ModelId, ProfileChoices, ProfileDefaults,
    choices_from_partial_json, merge_partial_coordinator, merge_partial_profiles,
    parse_profile_defaults, partial_touches_roles, resolve_profiles, role_execution,
    validate_choices,
};
pub use document::{document, listed};
pub use model::{
    Attempt, AttemptState, Edit, Execution, Mission, Model, NewMission, Owed, Pass, PassOutcome,
    PauseReason, PlanNote, Profiles, Running, Settlement, Status, Step, StepEdit, StepKind,
    Trigger, Turn,
};
pub use old::Old;
pub use playbook::{check, check_execution, instructions, known_playbook, playbooks};
pub use store::{Error, Look, Removed, Result, Scheduled, Store, TickOutcome};
pub use turn::{
    Ending, Move, Observed, STUCK_JOB_WAIT, Stop, continue_text, next_move, resume_message_id,
    session_id, stuck_jobs_text,
};

#[cfg(test)]
mod tests;
