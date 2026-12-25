use crate::model::{PauseReason, Running, Turn};
use sha2::{Digest, Sha256};

/// Turns in a row without a started or settled attempt before the Mission pauses.
const STALLED: i64 = 5;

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
    if answered || seen.active || seen.stop != seen.stop_again {
        Move::Wait
    } else if ending == Ending::Interrupted && turn.is_none() {
        Move::Pause(PauseReason::Interrupted)
    } else if seen.jobs > 0 || seen.inbox > 0 {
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

/// Derived from the observed stop: whoever sees the same stop, before or after a crash, sends the same message.
pub(crate) fn message_id(pass: &str, stop: &str) -> String {
    format!("msg_{}", digest(&format!("{pass}:{stop}")))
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
