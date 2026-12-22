//! Unseen session and subagent idle markers (`keepUnseenSubagentIdleStatus`), matching Solid
//! `types/session.ts:getIdleSinceForStatusTransition`, `stores/session-status.ts`, and
//! `stores/session-state.ts:markViewedSessionIdleSeen`.
mod api;
mod authority;
mod hints;
mod hydration;
mod poll;
mod reconcile;
#[cfg(test)]
mod tests;
mod tracker;

pub(crate) use api::{
    active_has_clearable_badges, clear_session_badge, forget_deleted_session_markers,
    icon_session_status, session_badge_state, session_children_ids, session_live_ids,
    session_parent_id, session_pending_input_ids, session_status_version, viewed_session,
};
#[cfg(test)]
pub(crate) use api::{fixture_confirm_session_absent, fixture_session_marker};
pub(super) use authority::{
    flush_before_close, same_backend_authority, same_host_binding, same_server_attachment,
};
pub(crate) use hydration::SessionStatus;
pub(super) use poll::{poll, refresh_idle_presentation, share_pending};

use codenomad_client::{Receiver, Sender};
use std::collections::{HashMap, HashSet, VecDeque};

/// Matches Solid `IDLE_STATUS_VISIBILITY_MS = 5000`.
pub(crate) const IDLE_STATUS_VISIBILITY_SECS: f64 = 5.0;
const MAX_TRACKED_SESSIONS: usize = 4096;
const MAX_PENDING_PARENTS: usize = 512;
const ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS: f64 = 2.0;
const ACTIVE_HYDRATION_MAX_BACKOFF_SECS: f64 = 30.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SessionRowStatus {
    NeedsPermission,
    NeedsInput,
    Retrying {
        seconds: u64,
        attempt: u32,
        details: codenomad_client::stream::RetryDetails,
    },
    Working,
    Compacting,
    Interrupted,
    Idle,
}

#[derive(Clone, Debug)]
struct RetryMarker {
    next_at: f64,
    attempt: u32,
    details: codenomad_client::stream::RetryDetails,
    last_seconds: u64,
    recovering: bool,
}

const MAX_RETRY_REMAINING_SECS: f64 = 365.0 * 86_400.0;

/// Computes remaining retry seconds and next wake deadline, matching Solid `getRetrySeconds`.
pub(crate) fn retry_seconds_and_wake(next_at: f64, now: f64) -> (u64, Option<f64>) {
    if !next_at.is_finite() || !now.is_finite() {
        return (0, None);
    }
    let remaining = (next_at - now).clamp(0.0, MAX_RETRY_REMAINING_SECS);
    let seconds = remaining.round() as u64;
    let clamped_target = now + remaining;
    let wake =
        (seconds > 0).then(|| (clamped_target - (seconds as f64 - 0.5) + 0.001).max(now + 0.05));
    (seconds, wake)
}

#[derive(Clone, Debug, Default)]
struct SessionMarker {
    parent_id: Option<String>,
    parent_known: bool,
    directory: Option<String>,
    directory_observed: u64,
    inherited_pending: bool,
    // A mirrored request alone carries no evidence that a completion was seen.
    relay_only: bool,
    parent_retry_after: Option<f64>,
    parent_retry_backoff: f64,
    working: bool,
    compacting: bool,
    interrupted: bool,
    idle_since: Option<f64>,
    activity_observed: u64,
    pending_permissions: HashMap<String, u64>,
    pending_forms: HashMap<String, u64>,
    retry: Option<RetryMarker>,
}

impl SessionMarker {
    fn needs_parent_lookup(&self) -> bool {
        !self.parent_known
            && (self.working
                || self.retry.is_some()
                || self.idle_since.is_some()
                || self.interrupted
                || (!self.inherited_pending && self.has_live_activity()))
    }

    fn has_live_activity(&self) -> bool {
        self.working
            || self.retry.is_some()
            || !self.pending_permissions.is_empty()
            || !self.pending_forms.is_empty()
    }
}

enum ParentLookupOutcome {
    Resolved(Option<String>),
    ConfirmedAbsent,
    LocatedElsewhere,
    TransientFailure,
}

struct ParentLookupReply {
    outcome: ParentLookupOutcome,
    child: Option<(codenomad_client::http::ChildSession, String)>,
    directory: Option<String>,
}

pub(in crate::workspace::state) struct NestedLiveTab<'a> {
    pub(in crate::workspace::state) project_root: Option<(bool, String)>,
    pub(in crate::workspace::state) owned_directories: Option<&'a HashSet<(bool, String)>>,
    pub(in crate::workspace::state) tracker: &'a Tracker,
    pub(in crate::workspace::state) active_session: Option<&'a str>,
    pub(in crate::workspace::state) active_has_own_input: bool,
}

pub(in crate::workspace::state) struct TabScope<'a> {
    pub(in crate::workspace::state) project_root: Option<(bool, String)>,
    pub(in crate::workspace::state) owned_directories: Option<&'a HashSet<(bool, String)>>,
    pub(in crate::workspace::state) nested_open_tabs: Vec<(bool, String)>,
    pub(in crate::workspace::state) nested_live_tabs: Vec<NestedLiveTab<'a>>,
    pub(in crate::workspace::state) listed_sessions: &'a HashSet<String>,
    pub(in crate::workspace::state) linked_rows: &'a [crate::catalog::Session],
    pub(in crate::workspace::state) active_session: Option<&'a str>,
    pub(in crate::workspace::state) backend: Option<&'a crate::backend::Backend>,
    pub(in crate::workspace::state) project_id: Option<&'a str>,
}

struct OwnedDirectoriesFetch {
    workspace_id: String,
    backend: Option<crate::backend::Backend>,
    generation: u64,
    reply: Receiver<Option<HashSet<(bool, String)>>>,
    _cancel: Sender<()>,
}

struct ParentLookup {
    started_at: u64,
    workspace_id: String,
    backend: crate::backend::Backend,
    session_id: String,
    reply: Receiver<ParentLookupReply>,
    _cancel: Sender<()>,
}

enum ActiveHydrationReply {
    Snapshot(codenomad_client::catalog::ActiveSessions),
    CursorRejected,
    TransientFailure,
}

struct ActiveHydration {
    workspace_id: String,
    backend: Option<crate::backend::Backend>,
    watch_id: u64,
    generation: u64,
    started_at: u64,
    reply: Receiver<ActiveHydrationReply>,
    _cancel: Sender<()>,
}

struct PendingHydration {
    workspace_id: String,
    backend: Option<crate::backend::Backend>,
    watch_id: u64,
    generation: u64,
    started_at: u64,
    reply: Receiver<crate::agent_api::FormsSnapshot>,
    _cancel: Sender<()>,
}

struct ActiveContinuation {
    started_at: u64,
    ids: HashSet<String>,
    had_unresolved: bool,
    next_cursor: String,
    steps: u8,
    retries: u8,
}

const MAX_ACTIVE_CONTINUATIONS: u8 = 16;
const MAX_ACTIVE_CONTINUATION_RETRIES: u8 = 4;

#[derive(Default)]
pub(crate) struct Tracker {
    sessions: HashMap<String, SessionMarker>,
    // Located global forms belong to the tab, never to a session or its parent tree.
    global_forms: HashMap<String, (String, u64)>,
    children_by_parent: HashMap<String, Vec<String>>,
    parent_version: u64,
    status_version: u64,
    seen_interrupted: HashMap<String, u64>,
    /// Monotonic observation stamp per session (including untracked Idle and Deleted events)
    /// so an in-flight `/api/session/active` snapshot started earlier cannot resurrect them.
    recent_activity: HashMap<String, u64>,
    /// Directory provenance `(is_form, request_id) -> directory` learned from SSE hints or
    /// `agent.external_request_dirs` so partial directory scans can prune settled requests.
    request_dirs: HashMap<(bool, String), String>,
    deferred_requests: HashMap<(bool, String), reconcile::DeferredRequest>,
    // Drained once per window poll, after every occurrence has processed its reads.
    retired_requests: Vec<(bool, String)>,
    pending_reads: Vec<std::sync::Arc<reconcile::PendingRead>>,
    recent_reads: reconcile::ReadHistory,
    pending_changed: bool,
    pending_parents: VecDeque<String>,
    parent_lookup: Option<ParentLookup>,
    active_hydration: Option<ActiveHydration>,
    active_continuation: Option<ActiveContinuation>,
    active_hydration_workspace: Option<String>,
    active_hydration_needed: bool,
    active_retry_after: Option<f64>,
    active_retry_backoff: f64,
    pending_hydration: Option<PendingHydration>,
    pending_hydration_workspace: Option<String>,
    pending_hydration_needed: bool,
    pending_retry_after: Option<f64>,
    pending_retry_backoff: f64,
    owned_dirs_fetch: Option<OwnedDirectoriesFetch>,
    owned_dirs_generation: u64,
    owned_dirs_retry_after: Option<f64>,
    owned_dirs_retry_backoff: f64,
    bound_working: Option<(String, bool)>,
    last_visible: bool,
    watch_id: u64,
    watch_generation: u64,
    reconciled_agent_instance: u64,
    reconciled_settlements: u64,
    reconciled_external_perms_rev: u64,
    reconciled_forms_rev: u64,
    reconciled_own_perms_rev: u64,
    reconciled_own_forms_rev: u64,
    reconciled_external_requests_rev: u64,
    reconciled_coverage: [reconcile::CoverageCursor; 2],
    settled_requests: crate::agent::SettledRequests,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
impl Tracker {
    pub(super) fn live_sessions(&self) -> impl Iterator<Item = &str> {
        self.sessions
            .iter()
            .filter(|(_, marker)| marker.has_live_activity())
            .map(|(id, _)| id.as_str())
    }
}
