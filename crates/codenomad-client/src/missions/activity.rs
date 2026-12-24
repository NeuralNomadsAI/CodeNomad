//! What waits in the conversations of a Mission.

/// An exact pending native request, independent of the Mission that displays it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RequestIdentity {
    pub session_id: String,
    pub id: String,
    pub form: bool,
}

#[derive(Clone, Debug)]
pub struct MissionQuestion {
    pub request: RequestIdentity,
    /// Direct coordinator child that asks.
    pub coordinator_child: String,
}

/// What the native session state says about a Mission actor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorState {
    Running,
    Permission,
    Form,
    Unknown,
}
