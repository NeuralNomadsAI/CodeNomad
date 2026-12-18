//! Publish root sessions independently; each linked location owns its native cursor.

mod fetch;
mod polling;
#[cfg(test)]
mod tests;

pub(super) use fetch::load;
pub(super) use polling::poll;

pub(crate) use crate::workspace::linked::Linked;
use crate::workspace::linked::{LinkedReply, Location, MAX_BROWSED_SESSIONS, Pages};
