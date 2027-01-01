use crate::model::{PauseReason, Running, Turn};
use sha2::{Digest, Sha256};

/// Turns in a row without a started or settled attempt before the Mission pauses.
const STALLED: i64 = 5;

/// Quiet time (ms) a holding background job can sit after the coordinator stopped and the newest
/// holding job started before the engine wakes the coordinator to inspect it.
pub const STUCK_JOB_WAIT: i64 = 15 * 60_000;

/// Waits before each new turn after a failed one, in milliseconds: a provider can be down for a while.
const RETRIES: [i64; 4] = [60_000, 4 * 60_000, 16 * 60_000, 64 * 60_000];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Succeeded,
    Failed,
    Interrupted,
}

/// The latest `idle` message of a coordinator conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub id: String,
    pub ending: Ending,
    pub at: i64,
}

/// What the server read from OpenCode, in field order: work moves from jobs to the inbox to activity, then to a new
/// stop, so work that escapes one read shows in a later one.
#[derive(Clone, Debug, Default)]
pub struct Observed {
    pub stop: Option<Stop>,
    /// Background jobs of the session and its descendants, without the commands left running from before the opening.
    pub jobs: usize,
    /// True when any holding job's conversation (or subagent conversation) is active in OpenCode.
    pub jobs_active: bool,
    /// Most recent start timestamp (ms) among the holding jobs, if known.
    pub latest_job_started: Option<i64>,
    pub inbox: usize,
    pub active: bool,
    pub stop_again: Option<Stop>,
    pub now: i64,
}

impl Observed {
    /// The agent stopped, and nothing is left to start it again.
    pub fn at_rest(&self) -> bool {
        !self.active && self.jobs == 0 && self.inbox == 0 && self.stop == self.stop_again
    }

    /// Holding background jobs exist, none of their conversations are active, and enough quiet
    /// time has elapsed since both the coordinator stopped and the newest holding job started.
    pub fn jobs_quiet_past(&self, wait: i64) -> bool {
        if self.jobs == 0 || self.jobs_active {
            return false;
        }
        let Some(stop) = &self.stop else {
            return false;
        };
        let since = self
            .latest_job_started
            .map_or(stop.at, |started| stop.at.max(started));
        self.now.saturating_sub(since) >= wait
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Wait,
    Pause(PauseReason),
    /// Prepare the turn owed for this stop, or take the one already prepared, and send it.
    Continue,
}

/// Decides the next move of a running Mission. `turn` is what the store holds for the observed stop. One prepared for
/// this stop overrides the rest: the user resumed from it.
pub fn next_move(turn: Option<&Turn>, run: &Running, seen: &Observed) -> Move {
    let Some(stop) = &seen.stop else {
        return Move::Wait;
    };
    let answered = turn.is_some_and(|turn| turn.sent.is_some());
    // How the work of another Mission ended tells nothing about this one.
    let ending = match run.own {
        true => stop.ending,
        false => Ending::Succeeded,
    };
    let jobs_holding = seen.jobs > 0 && !seen.jobs_quiet_past(STUCK_JOB_WAIT);
    if answered || seen.active || seen.stop != seen.stop_again {
        Move::Wait
    } else if ending == Ending::Interrupted && turn.is_none() {
        Move::Pause(PauseReason::Interrupted)
    } else if seen.inbox > 0 || jobs_holding {
        Move::Wait
    } else if turn.is_some() {
        Move::Continue
    } else if ending == Ending::Failed {
        match RETRIES.get(run.failures as usize) {
            Some(wait) if seen.now - stop.at >= *wait => Move::Continue,
            Some(_) => Move::Wait,
            None => Move::Pause(PauseReason::Failed),
        }
    } else if run.waits {
        Move::Wait
    } else if run.unattended && run.blocked_only {
        Move::Pause(PauseReason::WaitingInput)
    } else if run.stalled >= STALLED {
        Move::Pause(PauseReason::Stalled)
    } else {
        Move::Continue
    }
}

/// What the coordinator reads when it is continued.
pub fn continue_text(stalled: i64) -> &'static str {
    if stalled >= 2 {
        "No step advanced. Change strategy, record concrete results, or end the Mission as failed, naming what is missing."
    } else {
        "Read the Mission, then continue from its current plan. Record the result of each step, and end the Mission when it is done."
    }
}

/// What the coordinator reads when quiet background jobs outlast `STUCK_JOB_WAIT`.
pub fn stuck_jobs_text(stalled: i64, jobs: &str) -> String {
    let lead = format!(
        "Background jobs have been quiet past the wait window: {jobs}. \
         Check whether each is hung (for example waiting on stdin or a stalled network call) or genuinely still working. \
         Cancel stuck jobs or mark long-running servers persistent, then record progress, continue the plan, or end the Mission."
    );
    if stalled >= 2 {
        format!("{lead}\n{}", continue_text(stalled))
    } else {
        lead
    }
}

/// Derived from the observed stop: whoever sees the same stop, before or after a crash, sends the same message.
pub(crate) fn message_id(pass: &str, stop: &str) -> String {
    format!("msg_{}", digest(&format!("{pass}:{stop}")))
}

/// Deterministic OpenCode message ID for a user-supplied resume prompt fallback.
pub fn resume_message_id(pass: &str, stop: Option<&str>, text: &str) -> String {
    format!(
        "msg_{}",
        digest(&format!("resume:{pass}:{}:{text}", stop.unwrap_or("")))
    )
}

/// The conversation created for a pass. OpenCode returns the existing one when asked for the same ID again.
pub fn session_id(pass: &str) -> String {
    format!("ses_{}", digest(pass))
}

fn digest(text: &str) -> String {
    let digest = Sha256::digest(text);
    digest
        .iter()
        .take(13)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
