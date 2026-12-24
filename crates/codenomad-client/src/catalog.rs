//! Thin, bounded adapter for CodeNomad workspace and native session contracts.
use crate::{
    backend::Backend,
    history::{Result, valid_id},
};
use serde_json::Value;

mod active;
mod binding;
mod filter;
mod inventory;
mod meta;
mod projects;
mod session_create;
mod sessions;
#[cfg(test)]
mod tests;

pub use active::{ActiveCursorRejected, ActiveSessions};
pub use filter::{FilterCursor, FilterPage};
pub use inventory::{InventoryPage, InventoryScope, Member};
pub use projects::CreationRefused;
pub use session_create::CreateRejected;
use session_create::session_at;

pub(crate) fn require_success(response: reqwest::Response) -> Result<reqwest::Response> {
    // Keep typed HTTP errors (notably 401); reqwest also passes redirects through.
    let response = response.error_for_status()?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()).into());
    }
    Ok(response)
}

pub(crate) async fn read_json(response: reqwest::Response) -> Result<Value> {
    crate::backend::read_json(require_success(response)?).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAbsence {
    NotFound,
    LocatedElsewhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionMissing {
    reason: SessionAbsence,
}

impl SessionMissing {
    pub const fn not_found() -> Self {
        Self {
            reason: SessionAbsence::NotFound,
        }
    }

    pub const fn located_elsewhere() -> Self {
        Self {
            reason: SessionAbsence::LocatedElsewhere,
        }
    }

    pub const fn absence(self) -> SessionAbsence {
        self.reason
    }

    pub const fn is_deleted(self) -> bool {
        matches!(self.reason, SessionAbsence::NotFound)
    }
}

impl std::fmt::Display for SessionMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native session is no longer available in the workspace")
    }
}
impl std::error::Error for SessionMissing {}

/// Whether a read got no answer, as while OpenCode is busy: nothing is known about what was asked.
pub fn unanswered(error: &crate::history::Error) -> bool {
    error.downcast_ref::<reqwest::Error>().is_some_and(|error| {
        error.is_timeout()
            || error.is_request()
            || matches!(
                error.status().map(|status| status.as_u16()),
                Some(408 | 502..=504)
            )
    })
}

#[derive(Debug)]
pub struct LocationUnavailable;
impl std::fmt::Display for LocationUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("worktree location does not belong to workspace")
    }
}
impl std::error::Error for LocationUnavailable {}

#[derive(Clone, Debug)]
pub struct Project {
    pub id: String,
    pub path: String,
    pub temporary: bool,
}
#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
}
pub struct Sessions {
    pub rows: Vec<Session>,
    pub next: Option<String>,
}
