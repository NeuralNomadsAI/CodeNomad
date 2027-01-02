use super::SeqCst;
use crate::transport::WorkspaceEvent;
use std::{collections::HashSet, sync::atomic::AtomicU64};

mod activity;
mod observe;
mod queue;
mod signals;
#[cfg(test)]
mod tests;
mod watch;

pub(super) use signals::Signals;
pub use watch::CatalogueWatch;

/// Orders pending-queue reads against native hints received on a separate lane.
pub fn pending_observation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, SeqCst)
}

pub struct AttentionHint {
    pub workspace: String,
    pub session: String,
    pub event: WorkspaceEvent,
}

/// A turn the server restarts at `at` (wall-clock milliseconds), when its quota has reset.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct QuotaWait {
    pub at: u64,
    pub integration: String,
}

/// Every such turn, by conversation.
type QuotaWaits = std::collections::HashMap<String, QuotaWait>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetryDetails {
    pub next_ms: u64,
    pub assistant_id: Option<String>,
    pub message: String,
    pub quota: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionActivityKind {
    Working,
    Compacting,
    Idle,
    Interrupted,
    PermissionAsked(String),
    PermissionReplied(String),
    FormCreated(String),
    FormResolved(String),
    Retrying {
        attempt: u32,
        details: RetryDetails,
    },
    RootCreated {
        title: String,
        updated: u64,
        created: u64,
    },
    Forked,
    ChildCreated {
        parent_id: String,
        title: String,
        updated: u64,
        created: u64,
    },
    Renamed(String),
    Deleted,
    Moved,
    Archived,
    Unarchived,
    Reconnect {
        connected: bool,
    },
    ActivityOverflow,
    ResetWorkspace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionActivityHint {
    pub workspace: String,
    /// Empty for workspace signals and forms without a session owner.
    pub session: String,
    pub kind: SessionActivityKind,
    pub observed: u64,
    pub directory: Option<String>,
    /// Native event timestamp (epoch ms) for activity-advancing events.
    pub updated: Option<u64>,
}

#[derive(Default)]
pub enum CatalogueChanges {
    #[default]
    None,
    Workspaces(HashSet<String>),
    All,
}

#[derive(Default)]
pub enum ProviderMoves {
    #[default]
    None,
    Sessions(Vec<(String, String)>),
    All,
}

#[derive(Default)]
pub enum SessionCatalogueChanges {
    #[default]
    None,
    Sessions(HashSet<(String, String)>),
    All,
}
