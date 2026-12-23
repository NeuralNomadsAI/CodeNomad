use crate::model::Turn;
use sha2::{Digest, Sha256};

/// The latest `idle` message of a coordinator conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stop {
    pub id: String,
    pub interrupted: bool,
}

/// What the server read from OpenCode, in field order: work moves from jobs to the inbox to activity, then to a new
/// stop, so work that escapes one read shows in a later one.
#[derive(Clone, Debug, Default)]
pub struct Observed {
    pub stop: Option<Stop>,
    /// Background jobs of the session and its descendants.
    pub jobs: usize,
    pub inbox: usize,
    pub active: bool,
    pub stop_again: Option<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Wait,
    /// The user interrupted the agent: only they resume it.
    Pause,
    /// Prepare the turn owed for this stop, or take the one already prepared, and send it.
    Continue,
}

/// Decides the next move of a running Mission. `turn` is what the store holds for the observed stop.
pub fn next_move(turn: Option<&Turn>, seen: &Observed) -> Move {
    let Some(stop) = &seen.stop else {
        return Move::Wait;
    };
    let answered = turn.is_some_and(|turn| turn.sent.is_some());
    if answered || seen.active || seen.stop != seen.stop_again {
        Move::Wait
    } else if stop.interrupted && turn.is_none() {
        Move::Pause
    } else if seen.jobs > 0 || seen.inbox > 0 {
        Move::Wait
    } else {
        Move::Continue
    }
}

/// Derived from the observed stop: whoever sees the same stop, before or after a crash, sends the same message.
pub(crate) fn message_id(pass: &str, stop: &str) -> String {
    let digest = Sha256::digest(format!("{pass}:{stop}"));
    let hex: String = digest
        .iter()
        .take(13)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("msg_{hex}")
}
