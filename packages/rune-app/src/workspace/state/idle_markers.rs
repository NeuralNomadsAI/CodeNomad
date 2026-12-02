//! Unseen session and subagent idle markers (`keepUnseenSubagentIdleStatus`), matching Solid
//! `types/session.ts:getIdleSinceForStatusTransition`, `stores/session-status.ts`, and
//! `stores/session-state.ts:markViewedSessionIdleSeen`.
use super::{Entry, State, Tab, Tx, Ui};
use crate::{Phase, backend::Backend, catalog::Project, settings};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    stream::{SessionActivityHint, SessionActivityKind},
};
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
        message: String,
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
    message: String,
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
    TransientFailure,
}

struct ParentLookup {
    session_id: String,
    reply: Receiver<ParentLookupOutcome>,
    _cancel: Sender<()>,
}

enum ActiveHydrationReply {
    Snapshot(codenomad_client::catalog::ActiveSessions),
    CursorRejected,
    TransientFailure,
}

struct ActiveHydration {
    workspace_id: String,
    generation: u64,
    started_at: u64,
    reply: Receiver<ActiveHydrationReply>,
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
    seen_interrupted: HashMap<String, u64>,
    /// Monotonic observation stamp per session (including untracked Idle and Deleted events)
    /// so an in-flight `/api/session/active` snapshot started earlier cannot resurrect them.
    recent_activity: HashMap<String, u64>,
    /// Directory provenance `(is_form, request_id) -> directory` learned from SSE hints or
    /// `agent.external_request_dirs` so partial directory scans can prune settled requests.
    request_dirs: HashMap<(bool, String), String>,
    pending_parents: VecDeque<String>,
    parent_lookup: Option<ParentLookup>,
    active_hydration: Option<ActiveHydration>,
    active_continuation: Option<ActiveContinuation>,
    active_hydration_workspace: Option<String>,
    active_hydration_needed: bool,
    active_retry_after: Option<f64>,
    active_retry_backoff: f64,
    bound_working: Option<(String, bool)>,
    last_visible: bool,
    watch_generation: u64,
    reconciled_agent_instance: u64,
    reconciled_external_perms_rev: u64,
    reconciled_forms_rev: u64,
    reconciled_own_perms_rev: u64,
    reconciled_own_forms_rev: u64,
    reconciled_external_requests_rev: u64,
    settled_requests: crate::agent::SettledRequests,
}

impl Tracker {
    pub(super) fn mission_working_sessions(&self) -> impl Iterator<Item = &str> {
        self.sessions
            .iter()
            .filter(|(_, marker)| marker.working)
            .map(|(id, _)| id.as_str())
    }

    pub(super) fn mission_pending_sessions(&self) -> impl Iterator<Item = (&str, bool)> {
        self.sessions.iter().filter_map(|(id, marker)| {
            if !marker.pending_permissions.is_empty() {
                Some((id.as_str(), true))
            } else if !marker.pending_forms.is_empty() {
                Some((id.as_str(), false))
            } else {
                None
            }
        })
    }

    pub(crate) fn any_needs_input(&self) -> bool {
        self.sessions.values().any(|marker| {
            !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty()
        })
    }

    pub(super) fn parent_id(&self, session_id: &str) -> Option<&str> {
        self.sessions
            .get(session_id)
            .and_then(|marker| marker.parent_id.as_deref())
    }

    pub(super) fn children_of(&self, parent_id: &str) -> Vec<String> {
        self.sessions
            .iter()
            .filter_map(|(id, marker)| {
                (marker.parent_id.as_deref() == Some(parent_id)).then(|| id.clone())
            })
            .collect()
    }

    pub(super) fn hydrate_seen_interrupted(
        &mut self,
        saved: &std::collections::BTreeMap<String, u64>,
    ) {
        for (id, &boundary) in saved {
            self.seen_interrupted.entry(id.clone()).or_insert(boundary);
        }
    }

    fn record_recent_activity(&mut self, session_id: &str, observed: u64) {
        const MAX_RECENT_ACTIVITY: usize = MAX_TRACKED_SESSIONS * 2;
        if let Some(slot) = self.recent_activity.get_mut(session_id) {
            *slot = (*slot).max(observed);
            return;
        }
        if self.recent_activity.len() >= MAX_RECENT_ACTIVITY
            && let Some((oldest, oldest_stamp)) = self
                .recent_activity
                .iter()
                .min_by_key(|(_, stamp)| **stamp)
                .map(|(id, stamp)| (id.clone(), *stamp))
        {
            // Never evict a stamp newer than an in-flight `/api/session/active` read or
            // continuation without fencing it first, or a stale snapshot could resurrect an
            // idle/deleted session.
            let invalidates_active = self
                .active_hydration
                .as_ref()
                .is_some_and(|h| oldest_stamp > h.started_at)
                || self
                    .active_continuation
                    .as_ref()
                    .is_some_and(|c| oldest_stamp > c.started_at);
            if invalidates_active {
                self.active_hydration = None;
                self.active_continuation = None;
                self.active_hydration_needed = true;
            }
            self.recent_activity.remove(&oldest);
        }
        self.recent_activity.insert(session_id.to_owned(), observed);
    }

    pub(super) fn clear(&mut self) {
        self.sessions.clear();
        self.seen_interrupted.clear();
        self.recent_activity.clear();
        self.request_dirs.clear();
        self.pending_parents.clear();
        self.parent_lookup = None;
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_workspace = None;
        self.active_hydration_needed = false;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        self.bound_working = None;
        self.last_visible = false;
        self.reconciled_agent_instance = 0;
        self.reconciled_external_perms_rev = 0;
        self.reconciled_forms_rev = 0;
        self.reconciled_own_perms_rev = 0;
        self.reconciled_own_forms_rev = 0;
        self.reconciled_external_requests_rev = 0;
    }

    pub(super) fn remove(&mut self, session_id: &str) {
        self.record_recent_activity(session_id, codenomad_client::stream::pending_observation());
        self.sessions.remove(session_id);
        self.seen_interrupted.remove(session_id);
        self.pending_parents.retain(|id| id != session_id);
        if self
            .parent_lookup
            .as_ref()
            .is_some_and(|lookup| lookup.session_id == session_id)
        {
            self.parent_lookup = None;
        }
    }

    pub(super) fn is_working(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .is_some_and(|marker| marker.working)
    }

    pub(super) fn any_working(&self) -> bool {
        self.sessions.values().any(|marker| marker.working)
    }

    pub(super) fn observe_moved(&mut self, session_id: &str) {
        self.remove(session_id);
        // Cancel any pre-move in-flight hydration/continuation so its stale complete reply
        // cannot clear `active_hydration_needed` before a post-move refresh runs.
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
    }

    pub(super) fn observe_bound_working(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        stamp_fresh: bool,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        let was_working = self
            .sessions
            .get(session_id)
            .is_some_and(|entry| entry.working);
        let observed =
            (stamp_fresh && !was_working).then(codenomad_client::stream::pending_observation);
        if let Some(obs) = observed {
            self.record_recent_activity(session_id, obs);
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        if let Some(obs) = observed {
            entry.activity_observed = obs;
        }
        entry.working = true;
        entry.interrupted = false;
        entry.idle_since = None;
        self.seen_interrupted.remove(session_id);
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
    }

    pub(super) fn observe_working(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        entry.working = true;
        entry.compacting = false;
        entry.interrupted = false;
        entry.idle_since = None;
        entry.retry = None;
        entry.activity_observed = obs;
        self.seen_interrupted.remove(session_id);
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
    }

    pub(super) fn observe_compacting(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        entry.working = true;
        entry.compacting = true;
        entry.interrupted = false;
        entry.idle_since = None;
        entry.retry = None;
        entry.activity_observed = obs;
        self.seen_interrupted.remove(session_id);
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
    }

    pub(super) fn observe_interrupted(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        entry.working = false;
        entry.compacting = false;
        entry.interrupted = true;
        entry.idle_since = None;
        entry.retry = None;
        entry.activity_observed = obs;
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
    }

    pub(super) fn observe_retrying(
        &mut self,
        session_id: &str,
        next_at: f64,
        attempt: u32,
        message: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        entry.working = true;
        entry.compacting = false;
        entry.interrupted = false;
        entry.idle_since = None;
        entry.activity_observed = obs;
        let (last_seconds, _) = retry_seconds_and_wake(next_at, now);
        entry.retry = Some(RetryMarker {
            next_at,
            attempt,
            message,
            last_seconds,
            recovering: false,
        });
        self.seen_interrupted.remove(session_id);
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
    }

    pub(crate) fn observe_permission_asked(
        &mut self,
        session_id: &str,
        request_id: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        self.add_pending(
            false,
            session_id,
            request_id,
            known_parent,
            now,
            keep_unseen_subagent_idle_status,
        );
    }

    pub(crate) fn record_request_dir(&mut self, form: bool, request_id: &str, dir: &str) {
        let key = (form, request_id.to_owned());
        if self.request_dirs.len() < 4096 || self.request_dirs.contains_key(&key) {
            self.request_dirs.insert(key, dir.to_owned());
        }
    }

    fn add_pending(
        &mut self,
        form: bool,
        session_id: &str,
        request_id: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen: bool,
    ) {
        if self.settled_requests.contains(form, &request_id) {
            return;
        }
        if !self.ensure_capacity(session_id, now, keep_unseen) {
            return;
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        let pending = if form {
            &mut entry.pending_forms
        } else {
            &mut entry.pending_permissions
        };
        if pending.len() < 128 {
            pending.entry(request_id).or_insert(0);
        }
        entry.idle_since = None;
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
    }

    pub(super) fn observe_permission_replied(&mut self, session_id: &str, request_id: &str) {
        self.settled_requests.record(false, request_id);
        self.request_dirs.remove(&(false, request_id.to_owned()));
        if let Some(entry) = self.sessions.get_mut(session_id) {
            entry.pending_permissions.remove(request_id);
        }
    }

    pub(crate) fn observe_form_created(
        &mut self,
        session_id: &str,
        form_id: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        self.add_pending(
            true,
            session_id,
            form_id,
            known_parent,
            now,
            keep_unseen_subagent_idle_status,
        );
    }

    pub(super) fn observe_form_resolved(&mut self, session_id: &str, form_id: &str) {
        self.settled_requests.record(true, form_id);
        self.request_dirs.remove(&(true, form_id.to_owned()));
        if let Some(entry) = self.sessions.get_mut(session_id) {
            entry.pending_forms.remove(form_id);
        }
    }

    pub(crate) fn stamp_pending_hint(
        &mut self,
        form: bool,
        session_id: &str,
        request_id: &str,
        observed: u64,
    ) {
        if let Some(marker) = self.sessions.get_mut(session_id) {
            let pending = if form {
                &mut marker.pending_forms
            } else {
                &mut marker.pending_permissions
            };
            if let Some(stamp) = pending.get_mut(request_id) {
                *stamp = observed;
            }
        }
    }

    pub(super) fn observe_idle(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        now: f64,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        let Some(entry) = self.sessions.get_mut(session_id) else {
            // Sessions that start idle never receive an unseen idle marker.
            return;
        };
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        entry.retry = None;
        entry.activity_observed = obs;
        if entry.working {
            entry.working = false;
            entry.compacting = false;
            entry.idle_since = Some(now);
            if !entry.parent_known {
                self.queue_parent_lookup(session_id);
            }
        }
    }

    pub(super) fn clear_badge(&mut self, session_id: &str) -> bool {
        let Some(marker) = self.sessions.get_mut(session_id) else {
            return false;
        };
        let mut changed = false;
        if marker.interrupted {
            marker.interrupted = false;
            changed = true;
        }
        if !marker.working && marker.retry.is_none() && marker.idle_since.is_some() {
            marker.idle_since = None;
            changed = true;
        }
        changed
    }

    pub(crate) fn row_status(
        &self,
        session_id: &str,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) -> Option<SessionRowStatus> {
        let marker = self.sessions.get(session_id)?;
        if !marker.pending_permissions.is_empty() {
            return Some(SessionRowStatus::NeedsPermission);
        }
        if !marker.pending_forms.is_empty() {
            return Some(SessionRowStatus::NeedsInput);
        }
        if marker.interrupted {
            return Some(SessionRowStatus::Interrupted);
        }
        if let Some(retry) = &marker.retry {
            let (seconds, _) = retry_seconds_and_wake(retry.next_at, now);
            return Some(SessionRowStatus::Retrying {
                seconds,
                attempt: retry.attempt,
                message: retry.message.clone(),
            });
        }
        if marker.working {
            return Some(if marker.compacting {
                SessionRowStatus::Compacting
            } else {
                SessionRowStatus::Working
            });
        }
        let idle_since = marker.idle_since?;
        if marker.parent_known
            && marker.parent_id.is_some()
            && !keep_unseen_subagent_idle_status
            && idle_since + IDLE_STATUS_VISIBILITY_SECS <= now
        {
            return None;
        }
        Some(SessionRowStatus::Idle)
    }

    pub(super) fn poll_retry_deadlines(&mut self, now: f64) -> (bool, Option<f64>) {
        let mut changed = false;
        let mut earliest: Option<f64> = None;
        let mut prune = Vec::new();
        for (id, marker) in &mut self.sessions {
            let Some(retry) = &mut marker.retry else {
                continue;
            };
            if retry.recovering && now >= retry.next_at {
                marker.retry = None;
                changed = true;
                if !marker.working
                    && marker.idle_since.is_none()
                    && !marker.interrupted
                    && marker.pending_permissions.is_empty()
                    && marker.pending_forms.is_empty()
                {
                    prune.push(id.clone());
                }
                continue;
            }
            let (seconds, wake) = retry_seconds_and_wake(retry.next_at, now);
            if retry.last_seconds != seconds {
                retry.last_seconds = seconds;
                changed = true;
            }
            if let Some(deadline) = wake.or_else(|| retry.recovering.then_some(retry.next_at)) {
                earliest = Some(earliest.map_or(deadline, |prev| prev.min(deadline)));
            }
        }
        for id in prune {
            self.sessions.remove(&id);
        }
        (changed, earliest)
    }

    pub(crate) fn reconcile_agent_pending(
        &mut self,
        agent: &crate::agent::Ui,
        now: f64,
        keep_unseen: bool,
    ) -> bool {
        let mut changed = false;
        let own_session = agent.session_id();
        let new_agent = self.reconciled_agent_instance != agent.instance_id;
        if new_agent {
            self.reconciled_agent_instance = agent.instance_id;
            self.reconciled_external_perms_rev = 0;
            self.reconciled_forms_rev = 0;
            self.reconciled_own_perms_rev = 0;
            self.reconciled_own_forms_rev = 0;
            self.reconciled_external_requests_rev = 0;
        }

        let permissions_changed = agent.own_permissions_rev != self.reconciled_own_perms_rev;
        let forms_changed = agent.own_forms_rev != self.reconciled_own_forms_rev;
        let external_changed = agent.external_requests_rev != self.reconciled_external_requests_rev;
        self.reconciled_own_perms_rev = agent.own_permissions_rev;
        self.reconciled_own_forms_rev = agent.own_forms_rev;
        self.reconciled_external_requests_rev = agent.external_requests_rev;
        // Consume additions once per read, even while the snapshot is parked in a cached tab.
        if new_agent || permissions_changed || forms_changed || external_changed {
            for p in &agent.permissions {
                let sid = p.target_session(own_session);
                if let Some(dir) = agent.external_request_dirs.get(&p.id) {
                    self.record_request_dir(false, &p.id, dir);
                }
                if !sid.is_empty()
                    && !self.settled_requests.contains(false, &p.id)
                    && !self
                        .sessions
                        .get(sid)
                        .is_some_and(|m| m.pending_permissions.contains_key(p.id.as_str()))
                {
                    self.observe_permission_asked(sid, p.id.clone(), None, now, keep_unseen);
                    changed = true;
                }
            }
            for (sid, ids) in &agent.external_permission_ids {
                if sid.is_empty() || sid == own_session {
                    continue;
                }
                for pid in ids {
                    if let Some(dir) = agent.external_request_dirs.get(pid) {
                        self.record_request_dir(false, pid, dir);
                    }
                    if !self.settled_requests.contains(false, pid)
                        && !self
                            .sessions
                            .get(sid.as_str())
                            .is_some_and(|m| m.pending_permissions.contains_key(pid.as_str()))
                    {
                        self.observe_permission_asked(sid, pid.clone(), None, now, keep_unseen);
                        changed = true;
                    }
                }
            }
        }
        if new_agent || forms_changed || external_changed {
            for f in &agent.forms {
                if matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                    continue;
                }
                let sid = f.owner.session_id(own_session);
                if let Some(dir) = agent.external_request_dirs.get(&f.id) {
                    self.record_request_dir(true, &f.id, dir);
                }
                if !sid.is_empty()
                    && !self.settled_requests.contains(true, &f.id)
                    && !self
                        .sessions
                        .get(sid)
                        .is_some_and(|m| m.pending_forms.contains_key(f.id.as_str()))
                {
                    self.observe_form_created(sid, f.id.clone(), None, now, keep_unseen);
                    changed = true;
                }
            }
            for (sid, ids) in &agent.external_form_ids {
                if sid.is_empty() || sid == own_session {
                    continue;
                }
                for fid in ids {
                    if let Some(dir) = agent.external_request_dirs.get(fid) {
                        self.record_request_dir(true, fid, dir);
                    }
                    if !self.settled_requests.contains(true, fid)
                        && !self
                            .sessions
                            .get(sid.as_str())
                            .is_some_and(|m| m.pending_forms.contains_key(fid.as_str()))
                    {
                        self.observe_form_created(sid, fid.clone(), None, now, keep_unseen);
                        changed = true;
                    }
                }
            }
        }

        // Session-scoped authoritative pruning for the active session's own requests.
        if !own_session.is_empty() && agent.own_permissions_rev != 0 && permissions_changed {
            let expected: HashSet<&str> = agent
                .permissions
                .iter()
                .filter(|p| p.target_session(own_session) == own_session)
                .map(|p| p.id.as_str())
                .collect();
            if let Some(marker) = self.sessions.get_mut(own_session) {
                let before = marker.pending_permissions.len();
                marker.pending_permissions.retain(|id, observed| {
                    *observed > agent.own_permissions_rev || expected.contains(id.as_str())
                });
                if marker.pending_permissions.len() != before {
                    changed = true;
                }
            }
        }
        if !own_session.is_empty() && agent.own_forms_rev != 0 && forms_changed {
            let expected: HashSet<&str> = agent
                .forms
                .iter()
                .filter(|f| matches!(f.owner, crate::agent_api::FormOwner::Session))
                .map(|f| f.id.as_str())
                .collect();
            if let Some(marker) = self.sessions.get_mut(own_session) {
                let before = marker.pending_forms.len();
                marker.pending_forms.retain(|id, observed| {
                    *observed > agent.own_forms_rev || expected.contains(id.as_str())
                });
                if marker.pending_forms.len() != before {
                    changed = true;
                }
            }
        }

        // Workspace-wide authoritative pruning for non-active sessions when a complete scan arrives.
        if agent.external_permissions_complete_rev != 0
            && agent.external_permissions_complete_rev != self.reconciled_external_perms_rev
        {
            self.reconciled_external_perms_rev = agent.external_permissions_complete_rev;
            let mut by_session: HashMap<&str, HashSet<&str>> = HashMap::new();
            if agent.external_permission_ids_known {
                for (sid, ids) in &agent.external_permission_ids {
                    if !sid.is_empty() && sid != own_session {
                        let entry = by_session.entry(sid.as_str()).or_default();
                        for pid in ids {
                            entry.insert(pid.as_str());
                        }
                    }
                }
            } else {
                for p in &agent.permissions {
                    let sid = p.target_session(own_session);
                    if !sid.is_empty() && sid != own_session {
                        by_session.entry(sid).or_default().insert(p.id.as_str());
                    }
                }
            }
            for (sid, marker) in &mut self.sessions {
                if sid == own_session {
                    continue;
                }
                let expected = by_session.get(sid.as_str());
                let before = marker.pending_permissions.len();
                marker.pending_permissions.retain(|id, observed| {
                    *observed > agent.external_permissions_complete_rev
                        || expected.is_some_and(|set| set.contains(id.as_str()))
                });
                if marker.pending_permissions.len() != before {
                    changed = true;
                }
            }
        } else if (new_agent || external_changed) && !agent.external_perms_dir_coverage.is_empty() {
            // Partial authoritative pruning: when specific directories scanned clean (even while
            // another worktree keeps failing), retire settled external permissions from those
            // covered directories while preserving newer events and uncovered directories.
            let mut by_session: HashMap<&str, HashSet<&str>> = HashMap::new();
            if agent.external_permission_ids_known {
                for (sid, ids) in &agent.external_permission_ids {
                    if !sid.is_empty() && sid != own_session {
                        let entry = by_session.entry(sid.as_str()).or_default();
                        for pid in ids {
                            entry.insert(pid.as_str());
                        }
                    }
                }
            } else {
                for p in &agent.permissions {
                    let sid = p.target_session(own_session);
                    if !sid.is_empty() && sid != own_session {
                        by_session.entry(sid).or_default().insert(p.id.as_str());
                    }
                }
            }
            let request_dirs = &self.request_dirs;
            for (sid, marker) in &mut self.sessions {
                if sid == own_session || marker.pending_permissions.is_empty() {
                    continue;
                }
                let expected = by_session.get(sid.as_str());
                let before = marker.pending_permissions.len();
                marker.pending_permissions.retain(|id, observed| {
                    if expected.is_some_and(|set| set.contains(id.as_str())) {
                        return true;
                    }
                    let dir = request_dirs
                        .get(&(false, id.clone()))
                        .or_else(|| agent.external_request_dirs.get(id));
                    let covered = dir.is_some_and(|dir| {
                        agent
                            .external_perms_dir_coverage
                            .iter()
                            .any(|(cov_dir, cov_obs)| {
                                codenomad_client::same_server_path(cov_dir, dir)
                                    && *cov_obs >= *observed
                            })
                    });
                    !covered
                });
                if marker.pending_permissions.len() != before {
                    changed = true;
                }
            }
        }
        if agent.forms_complete_rev != 0 && agent.forms_complete_rev != self.reconciled_forms_rev {
            self.reconciled_forms_rev = agent.forms_complete_rev;
            let mut by_session: HashMap<&str, HashSet<&str>> = HashMap::new();
            if agent.external_form_ids_known {
                for (sid, ids) in &agent.external_form_ids {
                    if !sid.is_empty() && sid != own_session {
                        let entry = by_session.entry(sid.as_str()).or_default();
                        for fid in ids {
                            entry.insert(fid.as_str());
                        }
                    }
                }
            } else {
                for f in &agent.forms {
                    if matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                        continue;
                    }
                    let sid = f.owner.session_id(own_session);
                    if !sid.is_empty() && sid != own_session {
                        by_session.entry(sid).or_default().insert(f.id.as_str());
                    }
                }
            }
            for (sid, marker) in &mut self.sessions {
                if sid == own_session {
                    continue;
                }
                let expected = by_session.get(sid.as_str());
                let before = marker.pending_forms.len();
                marker.pending_forms.retain(|id, observed| {
                    *observed > agent.forms_complete_rev
                        || expected.is_some_and(|set| set.contains(id.as_str()))
                });
                if marker.pending_forms.len() != before {
                    changed = true;
                }
            }
        } else if (new_agent || external_changed)
            && (!agent.forms_dir_coverage.is_empty() || !agent.forms_session_coverage.is_empty())
        {
            // Partial authoritative pruning for covered directories and targeted owner sessions.
            let mut by_session: HashMap<&str, HashSet<&str>> = HashMap::new();
            if agent.external_form_ids_known {
                for (sid, ids) in &agent.external_form_ids {
                    if !sid.is_empty() && sid != own_session {
                        let entry = by_session.entry(sid.as_str()).or_default();
                        for fid in ids {
                            entry.insert(fid.as_str());
                        }
                    }
                }
            } else {
                for f in &agent.forms {
                    if matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                        continue;
                    }
                    let sid = f.owner.session_id(own_session);
                    if !sid.is_empty() && sid != own_session {
                        by_session.entry(sid).or_default().insert(f.id.as_str());
                    }
                }
            }
            let request_dirs = &self.request_dirs;
            for (sid, marker) in &mut self.sessions {
                if sid == own_session || marker.pending_forms.is_empty() {
                    continue;
                }
                let expected = by_session.get(sid.as_str());
                let session_cov = agent.forms_session_coverage.get(sid.as_str()).copied();
                let before = marker.pending_forms.len();
                marker.pending_forms.retain(|id, observed| {
                    if expected.is_some_and(|set| set.contains(id.as_str())) {
                        return true;
                    }
                    if session_cov.is_some_and(|cov_obs| cov_obs >= *observed) {
                        return false;
                    }
                    let dir = request_dirs
                        .get(&(true, id.clone()))
                        .or_else(|| agent.external_request_dirs.get(id));
                    let covered = dir.is_some_and(|dir| {
                        agent.forms_dir_coverage.iter().any(|(cov_dir, cov_obs)| {
                            codenomad_client::same_server_path(cov_dir, dir)
                                && *cov_obs >= *observed
                        })
                    });
                    !covered
                });
                if marker.pending_forms.len() != before {
                    changed = true;
                }
            }
        }
        if changed {
            let sessions = &self.sessions;
            self.request_dirs.retain(|(is_form, id), _| {
                sessions.values().any(|m| {
                    if *is_form {
                        m.pending_forms.contains_key(id.as_str())
                    } else {
                        m.pending_permissions.contains_key(id.as_str())
                    }
                })
            });
        }
        changed
    }

    pub(super) fn mark_viewed(
        &mut self,
        session_id: &str,
        keep_unseen_subagent_idle_status: bool,
        known_root: bool,
    ) {
        let viewed_is_root = self
            .sessions
            .get(session_id)
            .map(|marker| marker.parent_known && marker.parent_id.is_none())
            .unwrap_or(known_root);
        if let Some(marker) = self.sessions.get_mut(session_id)
            && !marker.working
        {
            marker.idle_since = None;
        }
        if viewed_is_root && !keep_unseen_subagent_idle_status {
            let descendants = self.descendant_ids(session_id);
            for child_id in descendants {
                if let Some(marker) = self.sessions.get_mut(&child_id)
                    && !marker.working
                {
                    marker.idle_since = None;
                }
            }
        }
    }

    /// Evaluates Solid `getInstanceStatusPresentation` idle eligibility and wake deadline.
    pub(super) fn idle_presentation(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) -> (bool, Option<f64>) {
        let mut last_deadline: Option<f64> = None;
        for marker in self.sessions.values() {
            if !marker.parent_known || marker.working {
                continue;
            }
            let Some(idle_since) = marker.idle_since else {
                continue;
            };
            if marker.parent_id.is_some() && !keep_unseen_subagent_idle_status {
                let deadline = idle_since + IDLE_STATUS_VISIBILITY_SECS;
                if deadline > now {
                    last_deadline = Some(last_deadline.map_or(deadline, |prev| prev.max(deadline)));
                }
            } else {
                // Indefinite idle marker (root session or kept subagent): no expiry wake needed.
                return (true, None);
            }
        }
        (last_deadline.is_some(), last_deadline)
    }

    pub(super) fn tab_idle_visible(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) -> bool {
        self.idle_presentation(now, keep_unseen_subagent_idle_status)
            .0
    }

    fn descendant_ids(&self, root_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for (id, marker) in &self.sessions {
            if id == root_id || !marker.parent_known || marker.parent_id.is_none() {
                continue;
            }
            let mut cursor = marker.parent_id.as_deref();
            let mut visited = HashSet::new();
            visited.insert(id.as_str());
            while let Some(parent) = cursor {
                if parent == root_id {
                    out.push(id.clone());
                    break;
                }
                if !visited.insert(parent) {
                    break;
                }
                cursor = self
                    .sessions
                    .get(parent)
                    .and_then(|next| next.parent_id.as_deref());
            }
        }
        out
    }

    fn refill_pending_parents(&mut self, now: f64) -> Option<f64> {
        let mut earliest_retry: Option<f64> = None;
        if self.pending_parents.len() >= MAX_PENDING_PARENTS {
            return None;
        }
        let in_flight = self
            .parent_lookup
            .as_ref()
            .map(|lookup| lookup.session_id.as_str());
        let mut ready_retries: Vec<String> = Vec::new();
        // Pass 1: strictly prioritize never-attempted deferred sessions ahead of retries so
        // persistently failing retries can never starve unresolved entries beyond the queue cap.
        for (id, marker) in &self.sessions {
            if marker.parent_known
                || !(marker.working
                    || marker.idle_since.is_some()
                    || marker.interrupted
                    || marker.has_live_activity())
            {
                continue;
            }
            if in_flight == Some(id.as_str())
                || self.pending_parents.iter().any(|queued| queued == id)
            {
                continue;
            }
            if let Some(retry_at) = marker.parent_retry_after {
                if now < retry_at {
                    earliest_retry =
                        Some(earliest_retry.map_or(retry_at, |prev| prev.min(retry_at)));
                } else {
                    ready_retries.push(id.clone());
                }
                continue;
            }
            let insert_pos = self
                .pending_parents
                .iter()
                .position(|queued| {
                    self.sessions
                        .get(queued)
                        .is_some_and(|m| m.parent_retry_after.is_some())
                })
                .unwrap_or(self.pending_parents.len());
            self.pending_parents.insert(insert_pos, id.clone());
            if self.pending_parents.len() >= MAX_PENDING_PARENTS {
                return earliest_retry;
            }
        }
        // Pass 2: admit ready retries only into slots left free after never-attempted entries.
        for id in ready_retries {
            if self.pending_parents.len() >= MAX_PENDING_PARENTS {
                break;
            }
            self.pending_parents.push_back(id);
        }
        earliest_retry
    }

    fn queue_parent_lookup(&mut self, session_id: &str) {
        if self
            .parent_lookup
            .as_ref()
            .is_some_and(|lookup| lookup.session_id == session_id)
            || self.pending_parents.iter().any(|id| id == session_id)
        {
            return;
        }
        let is_retry = self
            .sessions
            .get(session_id)
            .is_some_and(|marker| marker.parent_retry_after.is_some());
        if is_retry {
            if self.pending_parents.len() < MAX_PENDING_PARENTS {
                self.pending_parents.push_back(session_id.to_owned());
            }
            return;
        }
        // Never-attempted sessions jump ahead of queued retries so a saturated retry backlog
        // cannot delay fresh parent lookups.
        if self.pending_parents.len() >= MAX_PENDING_PARENTS {
            if let Some(retry_pos) = self.pending_parents.iter().rposition(|id| {
                self.sessions
                    .get(id)
                    .is_some_and(|marker| marker.parent_retry_after.is_some())
            }) {
                self.pending_parents.remove(retry_pos);
            } else {
                self.pending_parents.pop_front();
            }
        }
        let insert_pos = self
            .pending_parents
            .iter()
            .position(|id| {
                self.sessions
                    .get(id)
                    .is_some_and(|marker| marker.parent_retry_after.is_some())
            })
            .unwrap_or(self.pending_parents.len());
        self.pending_parents
            .insert(insert_pos, session_id.to_owned());
    }

    fn ensure_capacity(
        &mut self,
        incoming: &str,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) -> bool {
        if self.sessions.contains_key(incoming) || self.sessions.len() < MAX_TRACKED_SESSIONS {
            return true;
        }
        let victim = self
            .sessions
            .iter()
            .find(|(_, m)| !m.has_live_activity() && m.idle_since.is_none())
            .map(|(id, _)| id.clone())
            .or_else(|| {
                self.sessions
                    .iter()
                    .find(|(_, m)| {
                        !m.has_live_activity()
                            && m.parent_known
                            && m.parent_id.is_some()
                            && !keep_unseen_subagent_idle_status
                            && m.idle_since
                                .is_some_and(|t| t + IDLE_STATUS_VISIBILITY_SECS <= now)
                    })
                    .map(|(id, _)| id.clone())
            })
            .or_else(|| {
                self.sessions
                    .iter()
                    .filter(|(_, m)| !m.has_live_activity())
                    .min_by(|(_, a), (_, b)| {
                        a.idle_since
                            .unwrap_or(f64::INFINITY)
                            .total_cmp(&b.idle_since.unwrap_or(f64::INFINITY))
                    })
                    .map(|(id, _)| id.clone())
            });
        if let Some(id) = victim {
            self.sessions.remove(&id);
            true
        } else {
            false
        }
    }

    fn schedule_reconnect_hydration(&mut self) {
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        for marker in self.sessions.values_mut() {
            if let Some(retry) = &mut marker.retry {
                // A reconnect cannot recover the retry payload from the active-session list.
                retry.recovering = true;
            }
        }
    }

    fn reset_working_on_reconnect(&mut self) {
        self.parent_lookup = None;
        self.pending_parents.clear();
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        let mut requeue = Vec::new();
        for (id, marker) in &mut self.sessions {
            marker.working = false;
            marker.compacting = false;
            if let Some(retry) = &mut marker.retry {
                // A reconnect cannot recover the retry payload from the active-session list.
                retry.recovering = true;
            }
            if marker.idle_since.is_some() && !marker.parent_known {
                requeue.push(id.clone());
            }
        }
        for id in requeue {
            self.queue_parent_lookup(&id);
        }
    }

    pub(super) fn apply_active_snapshot(
        &mut self,
        snapshot: &codenomad_client::catalog::ActiveSessions,
        started_at: u64,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
        mut resolve_parent: impl FnMut(&str) -> Option<Option<String>>,
    ) -> bool {
        let mut changed = false;
        // Reconcile confirmed absences before inserting new IDs so a full-capacity replacement
        // snapshot frees space from stale markers instead of rejecting the incoming active set.
        if snapshot.complete {
            let mut prune = Vec::new();
            for (id, marker) in &mut self.sessions {
                if snapshot.ids.contains(id)
                    || self
                        .recent_activity
                        .get(id)
                        .is_some_and(|&obs| obs > started_at)
                    || marker.activity_observed > started_at
                    || !marker.working
                {
                    continue;
                }
                marker.working = false;
                marker.compacting = false;
                changed = true;
                if marker.idle_since.is_none()
                    && !marker.interrupted
                    && marker.retry.is_none()
                    && marker.pending_permissions.is_empty()
                    && marker.pending_forms.is_empty()
                {
                    prune.push(id.clone());
                }
            }
            for id in prune {
                self.sessions.remove(&id);
            }
        }
        for id in &snapshot.ids {
            if self
                .recent_activity
                .get(id)
                .is_some_and(|&obs| obs > started_at)
                || self
                    .sessions
                    .get(id)
                    .is_some_and(|m| m.activity_observed > started_at)
            {
                continue;
            }
            if !self.ensure_capacity(id, now, keep_unseen_subagent_idle_status) {
                continue;
            }
            let known_parent = (!self.sessions.get(id).is_some_and(|m| m.parent_known))
                .then(|| resolve_parent(id))
                .flatten();
            let entry = self.sessions.entry(id.clone()).or_default();
            if let Some(parent) = known_parent {
                entry.parent_id = parent;
                entry.parent_known = true;
            }
            if !entry.working || entry.interrupted || entry.idle_since.is_some() {
                changed = true;
            }
            entry.working = true;
            entry.interrupted = false;
            entry.idle_since = None;
            self.seen_interrupted.remove(id);
            if !entry.parent_known {
                self.queue_parent_lookup(id);
            }
        }
        changed
    }

    fn apply_parent_outcome(
        &mut self,
        session_id: &str,
        outcome: ParentLookupOutcome,
        now: f64,
    ) -> Option<f64> {
        match outcome {
            ParentLookupOutcome::Resolved(parent_id) => {
                if let Some(marker) = self.sessions.get_mut(session_id) {
                    marker.parent_id = parent_id;
                    marker.parent_known = true;
                    marker.parent_retry_after = None;
                    marker.parent_retry_backoff = 0.0;
                }
                None
            }
            ParentLookupOutcome::ConfirmedAbsent => {
                // Fence any in-flight `/api/session/active` snapshot started before confirmed
                // absence so a departed/foreign session cannot be resurrected.
                self.record_recent_activity(
                    session_id,
                    codenomad_client::stream::pending_observation(),
                );
                self.sessions.remove(session_id);
                self.pending_parents.retain(|id| id != session_id);
                None
            }
            ParentLookupOutcome::TransientFailure => {
                // Preserve confirmed Working/Compacting markers on transient parent-read failure
                // and back off ONLY this session so other unresolved sessions are never starved.
                let marker = self.sessions.get_mut(session_id)?;
                let next_backoff = if marker.parent_retry_backoff <= 0.0 {
                    ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                } else {
                    (marker.parent_retry_backoff * 2.0).min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                };
                marker.parent_retry_backoff = next_backoff;
                let retry_at = now + next_backoff;
                marker.parent_retry_after = Some(retry_at);
                Some(retry_at)
            }
        }
    }
}

fn entry_knows_root(entry: &Entry, active: bool, s: &State, session_id: &str) -> bool {
    if active {
        s.screen.launcher().is_some_and(|l| {
            l.listed_sessions.contains(session_id)
                || l.linked.rows.iter().any(|row| row.id == session_id)
        })
    } else {
        entry.listed_sessions.contains(session_id)
            || entry.linked.rows.iter().any(|row| row.id == session_id)
    }
}

fn spawn_active_hydration(
    s: &State,
    backend: Backend,
    project: Project,
    generation: u64,
    after: Option<String>,
    started_at: u64,
) -> ActiveHydration {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let workspace_id = project.id.clone();
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            Some(
                match backend
                    .active_sessions_from(&project, after.as_deref())
                    .await
                {
                    Ok(active) => ActiveHydrationReply::Snapshot(active),
                    Err(err) if err.is::<codenomad_client::catalog::ActiveCursorRejected>() => {
                        ActiveHydrationReply::CursorRejected
                    }
                    Err(_) => ActiveHydrationReply::TransientFailure,
                },
            )
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(reply) = result {
            let _ = out.try_send(reply);
            wake();
        }
    });
    ActiveHydration {
        workspace_id,
        generation,
        started_at,
        reply,
        _cancel: cancel,
    }
}

fn spawn_parent_lookup(
    s: &State,
    backend: Backend,
    project: Project,
    session_id: String,
) -> ParentLookup {
    let (out, reply) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    let reads = s.reads.clone();
    let wake = s.wake.clone();
    let sid = session_id.clone();
    crate::platform::spawn(async move {
        let work = async {
            let _permit = reads.background(&cancelled).await?;
            Some(match backend.session_parent(&project, &sid).await {
                Ok(Some(parent)) => ParentLookupOutcome::Resolved(parent),
                Ok(None) => ParentLookupOutcome::ConfirmedAbsent,
                Err(_) => ParentLookupOutcome::TransientFailure,
            })
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(outcome) = result {
            let _ = out.try_send(outcome);
            wake();
        }
    });
    ParentLookup {
        session_id,
        reply,
        _cancel: cancel,
    }
}

fn observe_bound_tab(entry: &mut Entry, active: bool, s: &State, now: f64, keep_unseen: bool) {
    let Tab::Workspace(saved) = &entry.saved else {
        return;
    };
    let Some(session_id) = saved.active_session_id.as_deref() else {
        entry.idle_markers.bound_working = None;
        return;
    };
    let working = if active {
        !s.screen.is_launcher()
            && (s.phase == Phase::Streaming
                || s.agent.as_ref().is_some_and(|a| a.online && a.running))
    } else {
        entry
            .cache
            .as_ref()
            .is_some_and(super::super::cache::Cache::is_session_working)
    };
    let previous = entry
        .idle_markers
        .bound_working
        .as_ref()
        .filter(|(id, _)| id == session_id)
        .map(|(_, prev)| *prev);
    entry.idle_markers.bound_working = Some((session_id.to_owned(), working));
    let known_parent = entry_knows_root(entry, active, s, session_id).then_some(None);
    if working && previous != Some(true) {
        entry.idle_markers.observe_bound_working(
            session_id,
            known_parent,
            active,
            now,
            keep_unseen,
        );
    } else if !working && previous == Some(true) {
        entry
            .idle_markers
            .observe_idle(session_id, known_parent, now);
    }
}

fn apply_hints(
    ui: &mut Ui,
    s: &mut State,
    generation: u64,
    hints: VecDeque<SessionActivityHint>,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let mut catalogue_changed = false;
    let mut seen_changed = false;
    let mut activity_changed = false;
    let active = ui.active;
    let activity_overflowed = hints
        .iter()
        .any(|h| matches!(h.kind, SessionActivityKind::ActivityOverflow));
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        if entry.idle_markers.watch_generation != generation || activity_overflowed {
            entry.idle_markers.watch_generation = generation;
            entry.idle_markers.schedule_reconnect_hydration();
            activity_changed = true;
        }
        let Some(ws_id) = entry
            .project
            .as_ref()
            .map(|p| p.id.as_str())
            .or(match &entry.saved {
                Tab::Workspace(w) => w.workspace_id.as_deref(),
                Tab::Blank | Tab::SideCar(_) => None,
            })
        else {
            continue;
        };
        let ws_id = ws_id.to_owned();
        for hint in hints.iter().filter(|h| h.workspace == ws_id) {
            activity_changed = true;
            let known_parent =
                entry_knows_root(entry, index == active, s, &hint.session).then_some(None);
            match hint.kind {
                SessionActivityKind::Working => {
                    entry.idle_markers.observe_working(
                        &hint.session,
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if let Some(conn) = s.screen.launcher().and_then(|l| l.connection.as_ref()) {
                        conn.client
                            .set_session_interrupted_boundary(&ws_id, &hint.session, None);
                    }
                }
                SessionActivityKind::Compacting => {
                    entry.idle_markers.observe_compacting(
                        &hint.session,
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if let Some(conn) = s.screen.launcher().and_then(|l| l.connection.as_ref()) {
                        conn.client
                            .set_session_interrupted_boundary(&ws_id, &hint.session, None);
                    }
                }
                SessionActivityKind::Interrupted => {
                    entry.idle_markers.observe_interrupted(
                        &hint.session,
                        known_parent,
                        now,
                        keep_unseen,
                    );
                }
                SessionActivityKind::Idle => {
                    entry
                        .idle_markers
                        .observe_idle(&hint.session, known_parent, now);
                }
                SessionActivityKind::PermissionAsked(ref request_id) => {
                    entry.idle_markers.observe_permission_asked(
                        &hint.session,
                        request_id.clone(),
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Some(dir) = hint.directory.as_deref() {
                        entry
                            .idle_markers
                            .record_request_dir(false, request_id, dir);
                    }
                    entry.idle_markers.stamp_pending_hint(
                        false,
                        &hint.session,
                        request_id,
                        hint.observed,
                    );
                }
                SessionActivityKind::PermissionReplied(ref request_id) => {
                    entry
                        .idle_markers
                        .observe_permission_replied(&hint.session, request_id);
                }
                SessionActivityKind::FormCreated(ref form_id) => {
                    entry.idle_markers.observe_form_created(
                        &hint.session,
                        form_id.clone(),
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Some(dir) = hint.directory.as_deref() {
                        entry.idle_markers.record_request_dir(true, form_id, dir);
                    }
                    entry.idle_markers.stamp_pending_hint(
                        true,
                        &hint.session,
                        form_id,
                        hint.observed,
                    );
                }
                SessionActivityKind::FormResolved(ref form_id) => {
                    entry
                        .idle_markers
                        .observe_form_resolved(&hint.session, form_id);
                }
                SessionActivityKind::Retrying {
                    next_ms,
                    attempt,
                    ref message,
                } => {
                    let wall_now_ms = crate::launcher::recent::now_epoch_ms();
                    let remaining_secs = if next_ms > wall_now_ms {
                        ((next_ms - wall_now_ms) as f64 / 1000.0).min(MAX_RETRY_REMAINING_SECS)
                    } else {
                        0.0
                    };
                    entry.idle_markers.observe_retrying(
                        &hint.session,
                        now + remaining_secs,
                        attempt,
                        message.clone(),
                        known_parent,
                        now,
                        keep_unseen,
                    );
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    if let Some(conn) = s.screen.launcher().and_then(|l| l.connection.as_ref()) {
                        conn.client
                            .set_session_interrupted_boundary(&ws_id, &hint.session, None);
                    }
                }
                SessionActivityKind::Deleted => {
                    entry.idle_markers.remove(&hint.session);
                    if let Tab::Workspace(w) = &mut entry.saved
                        && w.view.seen_interruptions.remove(&hint.session).is_some()
                    {
                        seen_changed = true;
                    }
                    s.session_snapshots.remove_session(&ws_id, &hint.session);
                    s.saved_form_drafts.remove_session(&ws_id, &hint.session);
                    if let Some(l) = s.screen.launcher_mut() {
                        if l.project.as_ref().is_some_and(|p| p.id == ws_id) {
                            l.search_results.forget_session(&hint.session);
                            l.sessions.retain(|row| row.id != hint.session);
                            l.linked.rows.retain(|row| row.id != hint.session);
                            l.listed_sessions.remove(&hint.session);
                            catalogue_changed = true;
                        }
                        if let Some(conn) = &l.connection {
                            conn.client
                                .remove_session_archived_flag(&ws_id, &hint.session);
                            conn.client.remove_session_node(&ws_id, &hint.session);
                        }
                    }
                }
                SessionActivityKind::Moved => {
                    entry.idle_markers.observe_moved(&hint.session);
                    activity_changed = true;
                    if let Some(l) = s.screen.launcher_mut()
                        && l.project.as_ref().is_some_and(|p| p.id == ws_id)
                    {
                        l.search_results.invalidate_catalogue();
                        catalogue_changed = true;
                    }
                }
                SessionActivityKind::Archived | SessionActivityKind::Unarchived => {
                    let archived = matches!(hint.kind, SessionActivityKind::Archived);
                    if let Some(conn) = s.screen.launcher().and_then(|l| l.connection.as_ref()) {
                        conn.client
                            .set_session_archived_flag(&ws_id, &hint.session, archived);
                        catalogue_changed = true;
                    }
                    if s.screen
                        .launcher()
                        .is_some_and(|l| l.project.as_ref().is_some_and(|p| p.id == ws_id))
                    {
                        crate::shell::session_actions::archive_changed(s, &hint.session, archived);
                    }
                }
                SessionActivityKind::Reconnect | SessionActivityKind::ActivityOverflow => {
                    entry.idle_markers.schedule_reconnect_hydration();
                }
                SessionActivityKind::ResetWorkspace => {
                    entry.idle_markers.reset_working_on_reconnect();
                }
            }
        }
    }
    if seen_changed {
        ui.changed();
    }
    catalogue_changed || activity_changed
}

fn native_interrupted_boundary(s: &State, entry: &Entry, session_id: &str) -> Option<u64> {
    let l = s.screen.launcher()?;
    let conn = l.connection.as_ref()?;
    let project = entry.project.as_ref().or(l.project.as_ref())?;
    conn.session_interrupted_boundary(project, session_id)
}

fn session_has_blocking_activity(s: &State, session_id: &str) -> bool {
    if let Some(agent) = s.agent.as_ref()
        && (agent.has_session_permission(session_id) || agent.has_session_form(session_id))
    {
        return true;
    }
    s.workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .and_then(|entry| entry.idle_markers.sessions.get(session_id))
        .is_some_and(|m| !m.pending_permissions.is_empty() || !m.pending_forms.is_empty())
}

pub(crate) fn session_parent_id(s: &State, session_id: &str) -> Option<String> {
    let ui = s.workspace.as_ref()?;
    let entry = ui.entries.get(ui.active)?;
    entry.idle_markers.parent_id(session_id).map(str::to_owned)
}

pub(crate) fn session_children_ids(s: &State, parent_id: &str) -> Vec<String> {
    let Some(ui) = s.workspace.as_ref() else {
        return Vec::new();
    };
    let Some(entry) = ui.entries.get(ui.active) else {
        return Vec::new();
    };
    entry.idle_markers.children_of(parent_id)
}

pub(crate) fn session_badge_state(s: &State, session_id: &str) -> Option<SessionRowStatus> {
    let active_tab = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active).map(|entry| (ui, entry)));
    let status = active_tab.and_then(|(ui, entry)| {
        entry.idle_markers.row_status(
            session_id,
            ui.clock,
            settings::keep_unseen_subagent_idle_status(s),
        )
    });
    if status == Some(SessionRowStatus::NeedsPermission)
        || s.agent
            .as_ref()
            .is_some_and(|a| a.has_session_permission(session_id))
    {
        return Some(SessionRowStatus::NeedsPermission);
    }
    if s.agent
        .as_ref()
        .is_some_and(|a| a.has_session_form(session_id))
    {
        return Some(SessionRowStatus::NeedsInput);
    }
    if let Some(status) = status {
        if status == SessionRowStatus::Interrupted && session_has_blocking_activity(s, session_id) {
            return None;
        }
        return Some(status);
    }
    let (_, entry) = active_tab?;
    if !session_has_blocking_activity(s, session_id)
        && let Some(boundary) = native_interrupted_boundary(s, entry, session_id)
        && entry
            .idle_markers
            .seen_interrupted
            .get(session_id)
            .is_none_or(|&seen| boundary > seen)
    {
        return Some(SessionRowStatus::Interrupted);
    }
    None
}

pub(crate) fn clear_session_badge(s: &mut State, session_id: &str) -> bool {
    let boundary = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.entries.get(ui.active))
        .and_then(|entry| native_interrupted_boundary(s, entry, session_id));
    let Some(ui) = &mut s.workspace else {
        return false;
    };
    let Some(entry) = ui.entries.get_mut(ui.active) else {
        return false;
    };
    let mut changed = entry.idle_markers.clear_badge(session_id);
    let mut persisted_changed = false;
    if let Some(boundary) = boundary
        && entry
            .idle_markers
            .seen_interrupted
            .get(session_id)
            .is_none_or(|&seen| boundary > seen)
    {
        entry
            .idle_markers
            .seen_interrupted
            .insert(session_id.to_owned(), boundary);
        if let Tab::Workspace(w) = &mut entry.saved {
            w.view
                .seen_interruptions
                .insert(session_id.to_owned(), boundary);
            crate::workspace::trim_seen_interruptions(&mut w.view.seen_interruptions);
            persisted_changed = true;
        }
        changed = true;
    }
    if persisted_changed {
        ui.changed();
    }
    changed
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn fixture_session_marker(
    s: &mut State,
    session_id: &str,
    parent_id: Option<&str>,
    status: SessionRowStatus,
) {
    let keep = settings::keep_unseen_subagent_idle_status(s);
    let Some(ui) = &mut s.workspace else {
        return;
    };
    let Some(entry) = ui.entries.get_mut(ui.active) else {
        return;
    };
    let now = ui.clock;
    match status {
        SessionRowStatus::NeedsPermission => {
            let id = format!("fixture-perm-{session_id}");
            entry.idle_markers.observe_permission_asked(
                session_id,
                id.clone(),
                Some(parent_id),
                now,
                keep,
            );
            entry.idle_markers.stamp_pending_hint(
                false,
                session_id,
                &id,
                codenomad_client::stream::pending_observation(),
            );
        }
        SessionRowStatus::NeedsInput => {
            let id = format!("fixture-form-{session_id}");
            entry.idle_markers.observe_form_created(
                session_id,
                id.clone(),
                Some(parent_id),
                now,
                keep,
            );
            entry.idle_markers.stamp_pending_hint(
                true,
                session_id,
                &id,
                codenomad_client::stream::pending_observation(),
            );
        }
        SessionRowStatus::Retrying {
            seconds,
            attempt,
            message,
        } => {
            entry.idle_markers.observe_retrying(
                session_id,
                now + seconds as f64,
                attempt,
                message,
                Some(parent_id),
                now,
                keep,
            );
        }
        SessionRowStatus::Working => {
            entry
                .idle_markers
                .observe_working(session_id, Some(parent_id), now, keep);
        }
        SessionRowStatus::Compacting => {
            entry
                .idle_markers
                .observe_compacting(session_id, Some(parent_id), now, keep);
        }
        SessionRowStatus::Interrupted => {
            entry
                .idle_markers
                .observe_interrupted(session_id, Some(parent_id), now, keep);
        }
        SessionRowStatus::Idle => {
            entry
                .idle_markers
                .observe_working(session_id, Some(parent_id), now, keep);
            entry
                .idle_markers
                .observe_idle(session_id, Some(parent_id), now);
        }
    }
}

pub(super) fn poll(s: &mut State, ui: &mut Ui, now: f64, tx: &mut Tx) -> bool {
    let keep_unseen = settings::keep_unseen_subagent_idle_status(s);
    let mut changed = false;
    if let Some((generation, hints)) = s
        .screen
        .launcher()
        .and_then(|l| l.catalogue_watch.as_ref())
        .map(|watch| watch.take_session_activity())
    {
        changed |= apply_hints(ui, s, generation, hints, now, keep_unseen);
    }
    let active_index = ui.active;
    let window_focused = s.notifications.main_window_focused();
    let has_pending_interruption = s.agent.as_ref().is_some_and(|a| {
        a.has_own_permissions() || a.has_own_forms() || (!a.dock_collapsed && !a.ids().is_empty())
    });
    let viewing_chat = window_focused && !s.screen.is_launcher() && !has_pending_interruption;
    let shared_conn = s.screen.launcher().and_then(|l| l.connection.clone());
    let auth_required = s
        .screen
        .launcher()
        .is_some_and(|l| l.authentication_required);

    for index in 0..ui.entries.len() {
        let is_active = index == active_index;
        observe_bound_tab(&mut ui.entries[index], is_active, s, now, keep_unseen);
        if is_active {
            if let Some(agent) = s.agent.as_ref() {
                changed |=
                    ui.entries[index]
                        .idle_markers
                        .reconcile_agent_pending(agent, now, keep_unseen);
            }
        } else {
            let entry = &mut ui.entries[index];
            if let Some(agent) = entry
                .cache
                .as_ref()
                .and_then(super::super::cache::Cache::agent)
            {
                changed |= entry
                    .idle_markers
                    .reconcile_agent_pending(agent, now, keep_unseen);
            }
        }
        let (retry_changed, retry_deadline) =
            ui.entries[index].idle_markers.poll_retry_deadlines(now);
        changed |= retry_changed;
        if is_active && let Some(deadline) = retry_deadline {
            tx.wake_at(deadline);
        }

        let entry_backend = ui.entries[index]
            .binding
            .clone()
            .or_else(|| shared_conn.clone());
        let entry_project = ui.entries[index].project.clone();

        // Drain `/api/session/active` hydration and launch initial/reconnect hydration when needed.
        if let Some(hydration) = ui.entries[index].idle_markers.active_hydration.take() {
            match hydration.reply.try_recv() {
                Ok(ActiveHydrationReply::Snapshot(snapshot)) => {
                    let still_current = entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && ui.entries[index].idle_markers.watch_generation == hydration.generation;
                    if still_current {
                        let prior_continuation =
                            ui.entries[index].idle_markers.active_continuation.take();
                        let next_steps = prior_continuation
                            .as_ref()
                            .map_or(1, |c| c.steps.saturating_add(1));
                        let continue_cursor = snapshot
                            .next_cursor
                            .as_ref()
                            .filter(|_| next_steps <= MAX_ACTIVE_CONTINUATIONS)
                            .cloned();
                        let applied_snapshot = if let Some(cursor) = continue_cursor {
                            let mut merged_ids = prior_continuation
                                .as_ref()
                                .map_or_else(HashSet::new, |c| c.ids.clone());
                            let mut merged_unresolved = prior_continuation
                                .as_ref()
                                .is_some_and(|c| c.had_unresolved)
                                || snapshot.had_unresolved;
                            for id in &snapshot.ids {
                                if !merged_ids.contains(id)
                                    && merged_ids.len() >= MAX_TRACKED_SESSIONS
                                {
                                    merged_unresolved = true;
                                    break;
                                }
                                merged_ids.insert(id.clone());
                            }
                            ui.entries[index].idle_markers.active_continuation =
                                Some(ActiveContinuation {
                                    started_at: hydration.started_at,
                                    ids: merged_ids,
                                    had_unresolved: merged_unresolved,
                                    next_cursor: cursor,
                                    steps: next_steps,
                                    retries: 0,
                                });
                            codenomad_client::catalog::ActiveSessions {
                                ids: snapshot.ids,
                                complete: false,
                                next_cursor: snapshot.next_cursor,
                                had_unresolved: merged_unresolved,
                            }
                        } else if let Some(mut cont) = prior_continuation {
                            for id in snapshot.ids {
                                if !cont.ids.contains(&id) && cont.ids.len() >= MAX_TRACKED_SESSIONS
                                {
                                    cont.had_unresolved = true;
                                    break;
                                }
                                cont.ids.insert(id);
                            }
                            let merged_unresolved = cont.had_unresolved || snapshot.had_unresolved;
                            let merged_complete = snapshot.next_cursor.is_none()
                                && snapshot.complete
                                && !merged_unresolved;
                            codenomad_client::catalog::ActiveSessions {
                                ids: cont.ids,
                                complete: merged_complete,
                                next_cursor: None,
                                had_unresolved: merged_unresolved,
                            }
                        } else {
                            snapshot
                        };
                        let mut roots = HashSet::new();
                        for id in &applied_snapshot.ids {
                            if entry_knows_root(&ui.entries[index], is_active, s, id) {
                                roots.insert(id.clone());
                            }
                        }
                        let proj_ref = entry_project.as_ref();
                        let conn_ref = entry_backend.as_ref();
                        let entry = &mut ui.entries[index];
                        changed |= entry.idle_markers.apply_active_snapshot(
                            &applied_snapshot,
                            hydration.started_at,
                            now,
                            keep_unseen,
                            |sid| {
                                if roots.contains(sid) {
                                    Some(None)
                                } else if let (Some(conn), Some(proj)) = (conn_ref, proj_ref) {
                                    conn.session_parent_id(proj, sid).map(Some)
                                } else {
                                    None
                                }
                            },
                        );
                        entry.idle_markers.active_hydration_workspace =
                            Some(hydration.workspace_id);
                        if applied_snapshot.complete {
                            entry.idle_markers.active_hydration_needed = false;
                            entry.idle_markers.active_retry_after = None;
                            entry.idle_markers.active_retry_backoff = 0.0;
                        } else if entry.idle_markers.active_continuation.is_some() {
                            // Forward cursor progress: continue promptly without backoff.
                            entry.idle_markers.active_hydration_needed = true;
                            entry.idle_markers.active_retry_after = None;
                            entry.idle_markers.active_retry_backoff = 0.0;
                        } else {
                            entry.idle_markers.active_hydration_needed = true;
                            let next_backoff = if entry.idle_markers.active_retry_backoff <= 0.0 {
                                ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                            } else {
                                (entry.idle_markers.active_retry_backoff * 2.0)
                                    .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                            };
                            entry.idle_markers.active_retry_backoff = next_backoff;
                            let retry_at = now + next_backoff;
                            entry.idle_markers.active_retry_after = Some(retry_at);
                            tx.wake_at(retry_at);
                        }
                    }
                }
                Ok(ActiveHydrationReply::CursorRejected) => {
                    let tracker = &mut ui.entries[index].idle_markers;
                    if entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && tracker.watch_generation == hydration.generation
                    {
                        tracker.active_continuation = None;
                        tracker.active_hydration_needed = true;
                        let next_backoff = if tracker.active_retry_backoff <= 0.0 {
                            ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                        } else {
                            (tracker.active_retry_backoff * 2.0)
                                .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                        };
                        tracker.active_retry_backoff = next_backoff;
                        let retry_at = now + next_backoff;
                        tracker.active_retry_after = Some(retry_at);
                        tx.wake_at(retry_at);
                    }
                }
                Ok(ActiveHydrationReply::TransientFailure) | Err(TryRecvError::Closed) => {
                    let tracker = &mut ui.entries[index].idle_markers;
                    if entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && tracker.watch_generation == hydration.generation
                    {
                        // Retain an active cursor across bounded transient retries so a single
                        // 503 on a resumed page does not restart from page 1.
                        if let Some(cont) = tracker.active_continuation.as_mut() {
                            if cont.retries < MAX_ACTIVE_CONTINUATION_RETRIES {
                                cont.retries = cont.retries.saturating_add(1);
                            } else {
                                tracker.active_continuation = None;
                            }
                        }
                        tracker.active_hydration_needed = true;
                        let next_backoff = if tracker.active_retry_backoff <= 0.0 {
                            ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS
                        } else {
                            (tracker.active_retry_backoff * 2.0)
                                .min(ACTIVE_HYDRATION_MAX_BACKOFF_SECS)
                        };
                        tracker.active_retry_backoff = next_backoff;
                        let retry_at = now + next_backoff;
                        tracker.active_retry_after = Some(retry_at);
                        tx.wake_at(retry_at);
                    }
                }
                Err(TryRecvError::Empty) => {
                    let still_current = entry_project
                        .as_ref()
                        .is_some_and(|p| p.id == hydration.workspace_id)
                        && ui.entries[index].idle_markers.watch_generation == hydration.generation;
                    if still_current {
                        ui.entries[index].idle_markers.active_hydration = Some(hydration);
                    }
                }
            }
        }
        if !auth_required
            && let (Some(backend), Some(project)) = (entry_backend.clone(), entry_project.clone())
        {
            let tracker = &mut ui.entries[index].idle_markers;
            if tracker.active_hydration_workspace.as_deref() != Some(project.id.as_str()) {
                tracker.active_hydration_workspace = Some(project.id.clone());
                tracker.active_continuation = None;
                tracker.active_hydration_needed = true;
                tracker.active_retry_after = None;
                tracker.active_retry_backoff = 0.0;
            }
            if tracker.active_hydration.is_none() && tracker.active_hydration_needed {
                let launch = if let Some(retry_at) = tracker.active_retry_after {
                    if now < retry_at {
                        tx.wake_at(retry_at);
                        false
                    } else {
                        tracker.active_retry_after = None;
                        true
                    }
                } else {
                    true
                };
                if launch {
                    let generation = tracker.watch_generation;
                    let (after, started_at) = match &tracker.active_continuation {
                        Some(cont) => (Some(cont.next_cursor.clone()), cont.started_at),
                        None => (None, codenomad_client::stream::pending_observation()),
                    };
                    tracker.active_hydration = Some(spawn_active_hydration(
                        s, backend, project, generation, after, started_at,
                    ));
                }
            }
        }

        // Drain parent lookup completion and launch next queued lookup if needed.
        if let Some(lookup) = ui.entries[index].idle_markers.parent_lookup.take() {
            match lookup.reply.try_recv() {
                Ok(outcome) => {
                    let keep_changed = !matches!(outcome, ParentLookupOutcome::TransientFailure);
                    if let Some(retry_at) = ui.entries[index].idle_markers.apply_parent_outcome(
                        &lookup.session_id,
                        outcome,
                        now,
                    ) {
                        tx.wake_at(retry_at);
                    }
                    changed |= keep_changed;
                }
                Err(TryRecvError::Closed) => {
                    if let Some(retry_at) = ui.entries[index].idle_markers.apply_parent_outcome(
                        &lookup.session_id,
                        ParentLookupOutcome::TransientFailure,
                        now,
                    ) {
                        tx.wake_at(retry_at);
                    }
                }
                Err(TryRecvError::Empty) => {
                    ui.entries[index].idle_markers.parent_lookup = Some(lookup);
                }
            }
        }
        if ui.entries[index].idle_markers.parent_lookup.is_none()
            && let (Some(backend), Some(project)) = (entry_backend, entry_project)
        {
            for _ in 0..2 {
                if let Some(wake) = ui.entries[index].idle_markers.refill_pending_parents(now) {
                    tx.wake_at(wake);
                }
                while let Some(next_id) = ui.entries[index].idle_markers.pending_parents.pop_front()
                {
                    let Some(marker) = ui.entries[index].idle_markers.sessions.get(&next_id) else {
                        continue;
                    };
                    if marker.parent_known {
                        continue;
                    }
                    if let Some(retry_at) = marker.parent_retry_after
                        && now < retry_at
                    {
                        tx.wake_at(retry_at);
                        continue;
                    }
                    ui.entries[index].idle_markers.parent_lookup = Some(spawn_parent_lookup(
                        s,
                        backend.clone(),
                        project.clone(),
                        next_id,
                    ));
                    break;
                }
                if ui.entries[index].idle_markers.parent_lookup.is_some()
                    || !ui.entries[index].idle_markers.pending_parents.is_empty()
                {
                    break;
                }
            }
        }

        if is_active && viewing_chat {
            let active_session = match &ui.entries[index].saved {
                Tab::Workspace(saved) => saved.active_session_id.clone(),
                Tab::Blank | Tab::SideCar(_) => None,
            };
            if let Some(viewed_id) = active_session {
                let known_root = entry_knows_root(&ui.entries[index], true, s, &viewed_id);
                ui.entries[index]
                    .idle_markers
                    .mark_viewed(&viewed_id, keep_unseen, known_root);
            }
        }

        let (visible, wake_deadline) = ui.entries[index]
            .idle_markers
            .idle_presentation(now, keep_unseen);
        if let Some(deadline) = wake_deadline {
            tx.wake_at(deadline);
        }
        if ui.entries[index].idle_markers.last_visible != visible {
            ui.entries[index].idle_markers.last_visible = visible;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{self, Snapshot, Workspace};
    use serde_json::json;

    #[test]
    fn subagent_idle_marker_respects_keep_unseen_preference_and_timeout() {
        let mut tracker = Tracker::default();
        // Starting idle never shows an indicator.
        tracker.observe_idle("ses_root", Some(None), 1.0);
        assert!(!tracker.tab_idle_visible(1.0, true));

        // Subagent finishes work at t = 10.0s.
        tracker.observe_working("ses_child", Some(Some("ses_root")), 9.0, true);
        tracker.observe_idle("ses_child", Some(Some("ses_root")), 10.0);

        // With keepUnseenSubagentIdleStatus = true, marker persists past 5s without wake timer.
        assert_eq!(tracker.idle_presentation(12.0, true), (true, None));
        assert_eq!(tracker.idle_presentation(30.0, true), (true, None));

        // Viewing the parent keeps the unseen subagent marker when keep = true.
        tracker.mark_viewed("ses_root", true, true);
        assert_eq!(tracker.idle_presentation(30.0, true), (true, None));

        // With keepUnseenSubagentIdleStatus = false, marker ages out at t + 5.0s and arms wake_at.
        assert_eq!(tracker.idle_presentation(12.0, false), (true, Some(15.0)));
        assert_eq!(tracker.idle_presentation(15.0, false), (false, None));

        // Viewing the parent clears descendant subagents when keep = false.
        tracker.observe_working("ses_child", Some(Some("ses_root")), 19.0, false);
        tracker.observe_idle("ses_child", Some(Some("ses_root")), 20.0);
        tracker.observe_working("ses_grand", Some(Some("ses_child")), 19.0, false);
        tracker.observe_idle("ses_grand", Some(Some("ses_child")), 20.0);
        tracker.mark_viewed("ses_root", false, true);
        assert_eq!(tracker.idle_presentation(21.0, false), (false, None));

        // Viewing the subagent itself clears its marker even when keep = true.
        tracker.observe_working("ses_child", Some(Some("ses_root")), 24.0, true);
        tracker.observe_idle("ses_child", Some(Some("ses_root")), 25.0);
        tracker.mark_viewed("ses_child", true, false);
        assert_eq!(tracker.idle_presentation(26.0, true), (false, None));
    }

    #[test]
    fn resuming_work_clears_idle_marker_until_next_completion() {
        let mut tracker = Tracker::default();
        tracker.observe_working("ses_child", Some(Some("ses_root")), 0.5, true);
        tracker.observe_idle("ses_child", Some(Some("ses_root")), 1.0);
        assert!(tracker.tab_idle_visible(2.0, true));

        tracker.observe_working("ses_child", Some(Some("ses_root")), 2.5, true);
        assert!(!tracker.tab_idle_visible(3.0, true));
    }

    #[test]
    fn subagent_in_sessions_list_only_is_not_misclassified_as_root() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let ui = workspace::Ui::new();
        if let Some(l) = state.screen.launcher_mut() {
            l.sessions.push(crate::catalog::Session {
                id: "ses_child_opened".into(),
                title: "Child".into(),
            });
            l.listed_sessions.insert("ses_listed_root".into());
        }
        assert!(!entry_knows_root(
            &ui.entries[0],
            true,
            &state,
            "ses_child_opened"
        ));
        assert!(entry_knows_root(
            &ui.entries[0],
            true,
            &state,
            "ses_listed_root"
        ));
    }

    #[test]
    fn tracker_enforces_max_tracked_sessions_cap() {
        let mut tracker = Tracker::default();
        for i in 0..(MAX_TRACKED_SESSIONS + 20) {
            let id = format!("ses_idle_{i}");
            tracker.observe_working(&id, Some(Some("ses_root")), i as f64, false);
            tracker.observe_idle(&id, Some(Some("ses_root")), i as f64 + 1.0);
        }
        assert!(tracker.sessions.len() <= MAX_TRACKED_SESSIONS);

        let mut busy_tracker = Tracker::default();
        for i in 0..(MAX_TRACKED_SESSIONS + 10) {
            busy_tracker.observe_working(&format!("ses_busy_{i}"), Some(None), 1.0, true);
        }
        assert_eq!(busy_tracker.sessions.len(), MAX_TRACKED_SESSIONS);
    }

    #[test]
    fn project_tab_displays_idle_status_for_subagent_and_expires_after_five_seconds_when_disabled()
    {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_root".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0]
            .idle_markers
            .observe_working("ses_child", Some(Some("ses_root")), 9.0, true);
        ui.entries[0]
            .idle_markers
            .observe_idle("ses_child", Some(Some("ses_root")), 10.0);
        state.workspace = Some(ui);
        state.show_chat();
        crate::settings::fixture_config_doc(
            &mut state,
            json!({"settings": {"keepUnseenSubagentIdleStatus": true}}),
        );

        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);
        crate::strings::with_locale("en", || {
            rt.frame(12.0);
            let idle_label = crate::strings::t("instanceTab.status.idle");
            let working_label = crate::strings::t("instanceTab.status.working");
            let has_label = |rt: &rune::Runtime<State>, label: &str| {
                rt.elements()
                    .iter()
                    .any(|el| el.description.as_deref().is_some_and(|d| d.contains(label)))
            };
            assert!(
                has_label(&rt, idle_label),
                "kept subagent idle marker must remain visible on the project tab while viewing parent"
            );

            // While another subagent in the same tab is actively working, Working takes priority over Idle.
            rt.update(|s, _tx| {
                s.workspace.as_mut().unwrap().entries[0]
                    .idle_markers
                    .observe_working("ses_child_2", Some(Some("ses_root")), 12.1, true);
            });
            rt.frame(0.1);
            assert!(has_label(&rt, working_label));
            assert!(!has_label(&rt, idle_label));
            rt.update(|s, _tx| {
                s.workspace.as_mut().unwrap().entries[0]
                    .idle_markers
                    .remove("ses_child_2");
            });

            // Toggle off keepUnseenSubagentIdleStatus while unfocused: tab keeps Idle until 15.0s, arms wake_at(15.0).
            rt.update(|s, _tx| {
                crate::shell::notifications::set_focus_for_test(s, false);
                crate::settings::fixture_config_doc(
                    s,
                    json!({"settings": {"keepUnseenSubagentIdleStatus": false}}),
                );
            });
            rt.frame(0.4); // clock = 12.5
            assert!(has_label(&rt, idle_label));
            let due = rt
                .wake_deadline()
                .expect("expiring subagent idle marker must arm tx.wake_at");
            assert!(
                (due - 15.0).abs() < 1e-6,
                "expected wake at 15.0, got {due}"
            );

            rt.frame(2.6); // clock = 15.1 > 15.0
            assert!(
                !has_label(&rt, idle_label),
                "subagent idle marker must expire after 5 seconds when keepUnseenSubagentIdleStatus is false"
            );
        });
    }

    #[test]
    fn reset_workspace_clears_working_markers_and_moved_removes_stale_marker() {
        let mut tracker = Tracker::default();
        tracker.observe_working("ses_busy", None, 1.0, true);
        assert!(tracker.any_working());
        assert!(!tracker.pending_parents.is_empty());

        tracker.reset_working_on_reconnect();
        assert!(!tracker.any_working());
        assert!(tracker.pending_parents.is_empty());

        tracker.observe_working("ses_moved", Some(Some("ses_root")), 2.0, true);
        tracker.observe_idle("ses_moved", Some(Some("ses_root")), 3.0);
        assert!(tracker.tab_idle_visible(4.0, true));
        tracker.remove("ses_moved");
        assert!(!tracker.tab_idle_visible(4.0, true));
    }

    #[test]
    fn inactive_sessions_track_pending_permissions_forms_and_reconcile_with_agent() {
        let mut tracker = Tracker::default();
        tracker.observe_permission_asked("ses_other", "perm-1".into(), None, 1.0, true);
        assert_eq!(
            tracker.row_status("ses_other", 1.5, true),
            Some(SessionRowStatus::NeedsPermission)
        );
        assert!(tracker.any_needs_input());

        tracker.observe_form_created("ses_other", "form-1".into(), None, 1.5, true);
        assert_eq!(
            tracker.row_status("ses_other", 2.0, true),
            Some(SessionRowStatus::NeedsPermission),
            "permission takes priority over question when both are pending"
        );

        tracker.observe_permission_replied("ses_other", "perm-1");
        assert_eq!(
            tracker.row_status("ses_other", 2.5, true),
            Some(SessionRowStatus::NeedsInput)
        );

        tracker.observe_form_resolved("ses_other", "form-1");
        assert_eq!(tracker.row_status("ses_other", 3.0, true), None);
        assert!(!tracker.any_needs_input());

        // Before a complete workspace scan settles (rev == 0), reconciling is additive only:
        // SSE-observed hints on inactive sessions survive without being clobbered.
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
        agent.mark_pending_known();
        agent.permissions.push(crate::agent_api::Permission {
            id: "perm-ext".into(),
            session_id: "ses_bg_perm".into(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            diff: None,
            tool: None,
            supported: true,
        });
        agent.forms.push(crate::agent_api::Form {
            id: "form-ext".into(),
            owner: crate::agent_api::FormOwner::OtherSession("ses_bg_form".into()),
            title: "Question".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
        });

        tracker.observe_permission_asked("ses_sse_live", "perm-live".into(), None, 3.0, true);
        assert!(tracker.reconcile_agent_pending(&agent, 4.0, true));
        assert_eq!(
            tracker.row_status("ses_bg_perm", 4.0, true),
            Some(SessionRowStatus::NeedsPermission)
        );
        assert_eq!(
            tracker.row_status("ses_bg_form", 4.0, true),
            Some(SessionRowStatus::NeedsInput)
        );
        assert_eq!(
            tracker.row_status("ses_sse_live", 4.0, true),
            Some(SessionRowStatus::NeedsPermission),
            "incomplete or in-flight scan must not wipe real-time SSE hints"
        );

        // Once a brand-new complete workspace scan arrives, stale hints are pruned,
        // and subsequent SSE hints arriving after that revision survive until the next scan.
        agent.external_permissions_complete_rev = 1;
        agent.forms_complete_rev = 1;
        assert!(tracker.reconcile_agent_pending(&agent, 4.5, true));
        assert_eq!(
            tracker.row_status("ses_sse_live", 4.5, true),
            None,
            "new complete scan must prune stale pending hints"
        );
        tracker.observe_permission_asked("ses_sse_after", "perm-after".into(), None, 5.0, true);
        assert!(!tracker.reconcile_agent_pending(&agent, 5.1, true));
        assert_eq!(
            tracker.row_status("ses_sse_after", 5.1, true),
            Some(SessionRowStatus::NeedsPermission),
            "subsequent frames on the same scan revision must preserve new SSE hints"
        );

        // Session-scoped own_permissions_rev / own_forms_rev prune own_session independently
        // even when workspace-wide complete scans have not advanced.
        tracker.observe_permission_asked("ses_active", "perm-own-stale".into(), None, 5.2, true);
        tracker.observe_form_created("ses_active", "form-own-stale".into(), None, 5.2, true);
        agent.own_permissions_rev = 1;
        agent.own_forms_rev = 1;
        assert!(tracker.reconcile_agent_pending(&agent, 5.3, true));
        assert_eq!(
            tracker.row_status("ses_active", 5.3, true),
            None,
            "session-scoped HTTP snapshot must clear stale active-session pending markers"
        );
        assert_eq!(
            tracker.row_status("ses_sse_after", 5.3, true),
            Some(SessionRowStatus::NeedsPermission),
            "session-scoped pruning must leave inactive-session SSE hints intact"
        );

        // Replacing agent::Ui for the same session (e.g. reauthenticate) must reset revision
        // tracking so a fresh rev == 1 snapshot still prunes stale markers.
        tracker.observe_permission_asked("ses_active", "perm-post-reauth".into(), None, 5.4, true);
        let mut reauth_agent =
            crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
        reauth_agent.own_permissions_rev = 1;
        assert!(tracker.reconcile_agent_pending(&reauth_agent, 5.5, true));
        assert_eq!(
            tracker.row_status("ses_active", 5.5, true),
            None,
            "fresh agent::Ui instance for the same session must not collide on rev == 1"
        );

        // Extreme retry timestamps must clamp cleanly without spinning on sub-millisecond wakes.
        let (clamped_secs, clamped_wake) = retry_seconds_and_wake(f64::MAX, 10.0);
        assert!(clamped_secs <= MAX_RETRY_REMAINING_SECS as u64);
        assert!(clamped_wake.is_some_and(|w| w >= 10.05));
    }

    #[test]
    fn active_streaming_session_preserves_retrying_and_wake_lock_ignores_external_interruptions() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        state.phase = crate::Phase::Streaming;
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_root"));
        agent.online = true;
        agent.running = true;
        agent.permissions.push(crate::agent_api::Permission {
            id: "perm-other".into(),
            session_id: "ses_other".into(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            diff: None,
            tool: None,
            supported: true,
        });
        assert!(
            crate::workspace::cache::has_wake_lock_eligible_work(&state.phase, Some(&agent)),
            "external session permission must not release wake lock while active session streams"
        );
        state.agent = Some(agent);

        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_root".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0].idle_markers.observe_retrying(
            "ses_root",
            20.0,
            2,
            "Rate limited".into(),
            Some(None),
            10.0,
            true,
        );
        state.workspace = Some(ui);
        state.show_chat();

        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);
        rt.frame(10.5);

        let status = crate::workspace::session_badge_state(&rt.state, "ses_root");
        assert!(
            matches!(
                status,
                Some(SessionRowStatus::Retrying {
                    seconds,
                    attempt: 2,
                    ..
                }) if seconds >= 9
            ),
            "observe_bound_tab must preserve active session Retrying status across polls: {status:?}"
        );
    }

    #[test]
    fn older_http_read_cannot_remove_a_new_hint_or_resurrect_a_settled_permission() {
        let mut tracker = Tracker::default();
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("ses_active"));
        let observation = codenomad_client::stream::pending_observation;
        agent.external_permissions_complete_rev = observation();
        tracker.observe_permission_asked("ses_other", "perm-live".into(), None, 1.0, true);
        tracker.stamp_pending_hint(false, "ses_other", "perm-live", observation());
        assert!(!tracker.reconcile_agent_pending(&agent, 2.0, true));
        assert_eq!(
            tracker.row_status("ses_other", 2.0, true),
            Some(SessionRowStatus::NeedsPermission)
        );

        agent.external_permissions_complete_rev = observation();
        assert!(tracker.reconcile_agent_pending(&agent, 3.0, true));
        assert_eq!(tracker.row_status("ses_other", 3.0, true), None);

        tracker.observe_permission_replied("ses_other", "perm-settled");
        agent.own_permissions_rev = observation();
        agent.permissions.push(crate::agent_api::Permission {
            id: "perm-settled".into(),
            session_id: "ses_other".into(),
            action: "edit".into(),
            resources: vec![],
            message: String::new(),
            diff: None,
            tool: None,
            supported: true,
        });
        assert!(!tracker.reconcile_agent_pending(&agent, 4.0, true));
        assert_eq!(tracker.row_status("ses_other", 4.0, true), None);
    }

    #[test]
    fn reconnect_retains_the_observed_retry_until_its_deadline() {
        let mut tracker = Tracker::default();
        tracker.observe_retrying("ses_retry", 15.0, 2, "Backoff".into(), None, 10.0, true);
        tracker.reset_working_on_reconnect();
        assert!(matches!(
            tracker.row_status("ses_retry", 12.0, true),
            Some(SessionRowStatus::Retrying {
                seconds: 3,
                attempt: 2,
                ..
            })
        ));
        assert_eq!(tracker.poll_retry_deadlines(14.9).1, Some(15.0));
        assert_eq!(tracker.poll_retry_deadlines(15.0), (true, None));
        assert_eq!(tracker.row_status("ses_retry", 15.0, true), None);
    }

    #[test]
    fn retrying_status_ticks_countdown_via_wake_at_and_clears_on_working_or_idle() {
        let mut tracker = Tracker::default();
        tracker.observe_retrying(
            "ses_retry",
            15.0,
            2,
            "Rate limited".into(),
            None,
            10.0,
            true,
        );
        let status = tracker.row_status("ses_retry", 10.0, true);
        match status {
            Some(SessionRowStatus::Retrying {
                seconds,
                attempt,
                message,
            }) => {
                assert_eq!(seconds, 5);
                assert_eq!(attempt, 2);
                assert_eq!(message, "Rate limited");
            }
            other => panic!("expected Retrying status, got {other:?}"),
        }

        let (_, wake) = tracker.poll_retry_deadlines(10.0);
        assert!(
            wake.is_some_and(|d| d > 10.0 && d <= 12.0),
            "retry countdown must arm a wake deadline for the next second boundary: {wake:?}"
        );

        let (changed, wake_after_expiry) = tracker.poll_retry_deadlines(20.0);
        assert!(changed);
        assert!(wake_after_expiry.is_none());
        assert!(matches!(
            tracker.row_status("ses_retry", 20.0, true),
            Some(SessionRowStatus::Retrying { seconds: 0, .. })
        ));

        tracker.observe_working("ses_retry", Some(None), 21.0, true);
        assert_eq!(
            tracker.row_status("ses_retry", 21.0, true),
            Some(SessionRowStatus::Working)
        );
        tracker.observe_idle("ses_retry", Some(None), 22.0);
        assert_eq!(
            tracker.row_status("ses_retry", 22.0, true),
            Some(SessionRowStatus::Idle)
        );
    }

    #[test]
    fn active_hydration_tracks_298_subsessions_and_restores_working_after_reconnect_with_fencing() {
        let mut tracker = Tracker::default();
        // Simulate M#12 with 298 subsessions: 258 idle + 40 running (previously evicted at 256).
        for i in 0..258 {
            let id = format!("ses_m12_idle_{i}");
            tracker.observe_working(&id, Some(Some("ses_m12")), 1.0, true);
            tracker.observe_idle(&id, Some(Some("ses_m12")), 2.0);
        }
        for i in 0..40 {
            let id = format!("ses_m12_run_{i}");
            tracker.observe_working(&id, Some(Some("ses_m12")), 3.0, true);
        }
        tracker.observe_working("ses_m12", Some(None), 3.0, true);
        tracker.observe_working("ses_android", Some(None), 3.0, true);
        assert_eq!(tracker.sessions.len(), 300);

        // SSE reconnect clears stale working markers and schedules `/api/session/active` hydration.
        tracker.reset_working_on_reconnect();
        assert!(!tracker.any_working());
        assert!(tracker.active_hydration_needed);
        // All 258 idle markers survived without eviction.
        assert_eq!(
            tracker.row_status("ses_m12_idle_0", 4.0, true),
            Some(SessionRowStatus::Idle)
        );

        let started_at = codenomad_client::stream::pending_observation();
        // While `/api/session/active` is in flight, fresher SSE transitions arrive:
        // - `ses_m12_run_0` finishes (goes idle)
        // - `ses_new_sse` starts working
        // - `ses_untracked_idle` (not in `sessions`) finishes with an Idle event
        // - `ses_deleted_live` is deleted (`remove`)
        tracker.observe_working("ses_m12_run_0", Some(Some("ses_m12")), 5.0, true);
        tracker.observe_idle("ses_m12_run_0", Some(Some("ses_m12")), 5.5);
        tracker.observe_working("ses_new_sse", Some(Some("ses_m12")), 5.6, true);
        tracker.observe_idle("ses_untracked_idle", Some(None), 5.7);
        tracker.remove("ses_deleted_live");

        // Snapshot captured at `started_at` still listed `ses_m12_run_0`, `ses_untracked_idle`,
        // and `ses_deleted_live`, and did not yet list `ses_new_sse`.
        let mut active = HashSet::new();
        active.insert("ses_m12".to_owned());
        active.insert("ses_android".to_owned());
        active.insert("ses_untracked_idle".to_owned());
        active.insert("ses_deleted_live".to_owned());
        for i in 0..40 {
            active.insert(format!("ses_m12_run_{i}"));
        }
        let snapshot = codenomad_client::catalog::ActiveSessions {
            ids: active,
            complete: true,
            next_cursor: None,
            had_unresolved: false,
        };
        let changed = tracker.apply_active_snapshot(&snapshot, started_at, 6.0, true, |id| {
            if id == "ses_m12" || id == "ses_android" {
                Some(None)
            } else {
                Some(Some("ses_m12".to_owned()))
            }
        });
        assert!(changed);
        // Hydrated running sessions immediately reflect live OpenCode state.
        assert_eq!(
            tracker.row_status("ses_m12", 6.0, true),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            tracker.row_status("ses_android", 6.0, true),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            tracker.row_status("ses_m12_run_39", 6.0, true),
            Some(SessionRowStatus::Working)
        );
        // Stale HTTP snapshot must NOT clobber newer SSE transitions or resurrect idle/deleted sessions.
        assert_eq!(
            tracker.row_status("ses_m12_run_0", 6.0, true),
            Some(SessionRowStatus::Idle)
        );
        assert_eq!(
            tracker.row_status("ses_new_sse", 6.0, true),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            tracker.row_status("ses_untracked_idle", 6.0, true),
            None,
            "stale snapshot must not resurrect an untracked session that transitioned to Idle"
        );
        assert_eq!(
            tracker.row_status("ses_deleted_live", 6.0, true),
            None,
            "stale snapshot must not resurrect a session that was Deleted while read was in flight"
        );
        // Count of currently working sessions: ses_m12 + ses_android + 39 hydrated + ses_new_sse = 42.
        assert_eq!(tracker.mission_working_sessions().count(), 42);

        // Partial (incomplete) snapshot must NOT clear omitted working or retrying sessions.
        tracker.observe_retrying(
            "ses_retrying_keep",
            30.0,
            2,
            "Backoff".into(),
            Some(None),
            6.5,
            true,
        );
        let partial_started = codenomad_client::stream::pending_observation();
        let partial = codenomad_client::catalog::ActiveSessions {
            ids: HashSet::from(["ses_android".to_owned()]),
            complete: false,
            next_cursor: None,
            had_unresolved: true,
        };
        tracker.apply_active_snapshot(&partial, partial_started, 7.0, true, |_| Some(None));
        assert_eq!(
            tracker.row_status("ses_m12", 7.0, true),
            Some(SessionRowStatus::Working),
            "partial active snapshot must not mark omitted sessions idle"
        );
        assert!(matches!(
            tracker.row_status("ses_retrying_keep", 7.0, true),
            Some(SessionRowStatus::Retrying { .. })
        ));
    }

    #[test]
    fn reconnect_preserves_compacting_and_full_capacity_replacement_retires_before_insert_and_refills_parents()
     {
        let mut tracker = Tracker::default();
        tracker.observe_compacting("ses_compact", Some(None), 1.0, true);
        tracker.observe_working("ses_worker", Some(None), 1.0, true);

        // SSE reconnect schedules hydration without prematurely clearing Working or Compacting.
        tracker.schedule_reconnect_hydration();
        assert!(tracker.active_hydration_needed);
        assert_eq!(
            tracker.row_status("ses_compact", 2.0, true),
            Some(SessionRowStatus::Compacting)
        );
        assert_eq!(
            tracker.row_status("ses_worker", 2.0, true),
            Some(SessionRowStatus::Working)
        );

        // An incomplete snapshot listing only `ses_compact` preserves both `Compacting` and `ses_worker`.
        let t1 = codenomad_client::stream::pending_observation();
        let partial = codenomad_client::catalog::ActiveSessions {
            ids: HashSet::from(["ses_compact".to_owned()]),
            complete: false,
            next_cursor: None,
            had_unresolved: true,
        };
        tracker.apply_active_snapshot(&partial, t1, 3.0, true, |_| Some(None));
        assert_eq!(
            tracker.row_status("ses_compact", 3.0, true),
            Some(SessionRowStatus::Compacting),
            "confirming active status must preserve Compacting"
        );
        assert_eq!(
            tracker.row_status("ses_worker", 3.0, true),
            Some(SessionRowStatus::Working),
            "incomplete snapshot must not drop preserved Working marker"
        );

        // A complete snapshot confirms `ses_compact` stays Compacting and retires `ses_worker`.
        let t2 = codenomad_client::stream::pending_observation();
        let complete = codenomad_client::catalog::ActiveSessions {
            ids: HashSet::from(["ses_compact".to_owned()]),
            complete: true,
            next_cursor: None,
            had_unresolved: false,
        };
        tracker.apply_active_snapshot(&complete, t2, 4.0, true, |_| Some(None));
        assert_eq!(
            tracker.row_status("ses_compact", 4.0, true),
            Some(SessionRowStatus::Compacting)
        );
        assert_eq!(tracker.row_status("ses_worker", 4.0, true), None);

        // Full-capacity replacement: fill to MAX_TRACKED_SESSIONS live markers, then replace with new IDs.
        let mut cap_tracker = Tracker::default();
        for i in 0..MAX_TRACKED_SESSIONS {
            cap_tracker.observe_working(&format!("ses_old_{i}"), None, 1.0, true);
        }
        assert_eq!(cap_tracker.sessions.len(), MAX_TRACKED_SESSIONS);
        assert_eq!(cap_tracker.pending_parents.len(), MAX_PENDING_PARENTS);
        // Draining pending_parents and refilling must surface unresolved markers dropped at cap.
        cap_tracker.pending_parents.clear();
        cap_tracker.refill_pending_parents(2.0);
        assert_eq!(cap_tracker.pending_parents.len(), MAX_PENDING_PARENTS);

        let t_replace = codenomad_client::stream::pending_observation();
        let replacement = codenomad_client::catalog::ActiveSessions {
            ids: (0..10).map(|i| format!("ses_new_{i}")).collect(),
            complete: true,
            next_cursor: None,
            had_unresolved: false,
        };
        assert!(
            cap_tracker.apply_active_snapshot(&replacement, t_replace, 5.0, true, |_| Some(None))
        );
        assert_eq!(cap_tracker.sessions.len(), 10);
        for i in 0..10 {
            assert_eq!(
                cap_tracker.row_status(&format!("ses_new_{i}"), 5.0, true),
                Some(SessionRowStatus::Working),
                "complete replacement snapshot must retire stale markers before inserting new IDs"
            );
        }

        // Transient parent lookup failure must preserve confirmed Working activity and schedule retry,
        // whereas ConfirmedAbsent removes the marker.
        let mut parent_tracker = Tracker::default();
        parent_tracker.observe_working("ses_transient", None, 1.0, true);
        let retry_at = parent_tracker.apply_parent_outcome(
            "ses_transient",
            ParentLookupOutcome::TransientFailure,
            2.0,
        );
        assert!(retry_at.is_some());
        assert_eq!(
            parent_tracker.row_status("ses_transient", 2.0, true),
            Some(SessionRowStatus::Working),
            "transient parent lookup failure must not discard confirmed Working marker"
        );
        parent_tracker.apply_parent_outcome(
            "ses_transient",
            ParentLookupOutcome::ConfirmedAbsent,
            3.0,
        );
        assert_eq!(parent_tracker.row_status("ses_transient", 3.0, true), None);

        // Evicting a recent_activity stamp newer than an in-flight hydration must invalidate hydration.
        let mut evict_tracker = Tracker::default();
        let (_tx, rx) = bounded(1);
        let (cancel, _cancelled) = bounded(1);
        evict_tracker.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            generation: 1,
            started_at: 1,
            reply: rx,
            _cancel: cancel,
        });
        for i in 0..=(MAX_TRACKED_SESSIONS * 2) {
            evict_tracker.record_recent_activity(&format!("ses_ev_{i}"), 10 + i as u64);
        }
        assert!(
            evict_tracker.active_hydration.is_none() && evict_tracker.active_hydration_needed,
            "evicting a recent_activity stamp newer than in-flight hydration must invalidate it"
        );
    }

    #[test]
    fn poll_hydrates_active_sessions_on_initial_load_and_after_stream_reconnect() {
        use std::io::{Read, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
            mpsc,
        };
        use std::time::{Duration, Instant};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let phase2 = Arc::new(AtomicBool::new(false));
        let phase2_srv = phase2.clone();
        let active_calls = Arc::new(AtomicUsize::new(0));
        let calls_srv = active_calls.clone();
        let (sse_connected_tx, sse_connected_rx) = mpsc::channel::<()>();
        let (sse_release_tx, sse_release_rx) = mpsc::channel::<()>();
        let sse_release_rx = Arc::new(std::sync::Mutex::new(sse_release_rx));
        let server = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                if first.starts_with("GET /api/events ") || first.starts_with("GET /api/events?") {
                    let release_rx = sse_release_rx.clone();
                    let connected_tx = sse_connected_tx.clone();
                    let stop_sse = stop_srv.clone();
                    std::thread::spawn(move || {
                        let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
                        let _ = stream.write_all(headers.as_bytes());
                        let _ = stream.write_all(
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"connected\",\"generation\":1}\n\n",
                        );
                        let _ = stream.flush();
                        let _ = connected_tx.send(());
                        if release_rx
                            .lock()
                            .unwrap()
                            .recv_timeout(Duration::from_secs(5))
                            .is_ok()
                        {
                            // Emit disconnect -> reconnect with the same generation to exercise the
                            // reconnect ResetWorkspace transition through CatalogueWatch.
                            let _ = stream.write_all(
                                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"disconnected\",\"generation\":1}\n\n",
                            );
                            let _ = stream.write_all(
                                b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"ws1\",\"status\":\"connected\",\"generation\":1}\n\n",
                            );
                            let _ = stream.flush();
                        }
                        while !stop_sse.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    });
                    continue;
                }
                let active_req =
                    first.starts_with("GET /workspaces/ws1/instance/api/session/active");
                let (status, body) = if active_req {
                    calls_srv.fetch_add(1, Ordering::SeqCst);
                    if !phase2_srv.load(Ordering::SeqCst) {
                        (
                            "200 OK",
                            json!({"paginated": true, "data": {"ses_android": {}, "ses_m12": {}}})
                                .to_string(),
                        )
                    } else {
                        (
                            "200 OK",
                            json!({"paginated": true, "data": {"ses_android": {}}}).to_string(),
                        )
                    }
                } else {
                    ("404 Not Found", r#"{"error":"unexpected"}"#.to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let (watch, watch_task) =
            codenomad_client::stream::CatalogueWatch::new(backend.clone(), state.wake.clone());
        crate::platform::spawn(watch_task);
        if let Some(l) = state.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.catalogue_watch = Some(watch);
            l.listed_sessions.insert("ses_android".into());
            l.listed_sessions.insert("ses_m12".into());
        }
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_other".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0].project = Some(project);
        ui.entries[0].binding = Some(backend);
        state.workspace = Some(ui);

        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);

        // Phase 1: wait for initial SSE connection and initial `/api/session/active` hydration.
        sse_connected_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("CatalogueWatch must open /api/events stream");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut clock = 1.0;
        while Instant::now() < deadline {
            rt.frame(clock);
            clock += 0.01;
            let settled = rt.state.workspace.as_ref().is_some_and(|ws| {
                ws.entries[0].idle_markers.watch_generation > 0
                    && !ws.entries[0].idle_markers.active_hydration_needed
                    && ws.entries[0].idle_markers.active_hydration.is_none()
            });
            if settled
                && crate::workspace::session_badge_state(&rt.state, "ses_android")
                    == Some(SessionRowStatus::Working)
                && crate::workspace::session_badge_state(&rt.state, "ses_m12")
                    == Some(SessionRowStatus::Working)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_android"),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_m12"),
            Some(SessionRowStatus::Working)
        );
        let calls_before_reconnect = active_calls.load(Ordering::SeqCst);
        assert!(calls_before_reconnect >= 1);

        // Phase 2: drive `instance.eventStatus` disconnect -> reconnect through `CatalogueWatch`.
        phase2.store(true, Ordering::SeqCst);
        sse_release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.frame(clock);
            clock += 0.01;
            if active_calls.load(Ordering::SeqCst) > calls_before_reconnect
                && crate::workspace::session_badge_state(&rt.state, "ses_android")
                    == Some(SessionRowStatus::Working)
                && crate::workspace::session_badge_state(&rt.state, "ses_m12").is_none()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            active_calls.load(Ordering::SeqCst) > calls_before_reconnect,
            "reconnect must trigger a fresh /api/session/active read"
        );
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_android"),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_m12"),
            None,
            "session no longer active after reconnect must not remain Working"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = server.join();
    }

    #[test]
    fn reconnect_expired_retry_after_confirmed_absence_does_not_become_permanent_working() {
        let mut tracker = Tracker::default();
        tracker.observe_retrying(
            "ses_retry_done",
            15.0,
            2,
            "Rate limited".into(),
            Some(None),
            10.0,
            true,
        );
        assert!(matches!(
            tracker.row_status("ses_retry_done", 10.0, true),
            Some(SessionRowStatus::Retrying { .. })
        ));

        // Reconnect marks the retry as recovering while preserving working/retry until hydration.
        tracker.schedule_reconnect_hydration();
        assert!(matches!(
            tracker.row_status("ses_retry_done", 11.0, true),
            Some(SessionRowStatus::Retrying { .. })
        ));

        // Complete hydration finishes before the retry expires and proves `ses_retry_done` is
        // no longer active. Retry display stays until expiry, then clears instead of becoming Working.
        let started = codenomad_client::stream::pending_observation();
        let complete_empty = codenomad_client::catalog::ActiveSessions {
            ids: HashSet::new(),
            complete: true,
            next_cursor: None,
            had_unresolved: false,
        };
        tracker.apply_active_snapshot(&complete_empty, started, 12.0, true, |_| Some(None));
        assert!(
            matches!(
                tracker.row_status("ses_retry_done", 12.0, true),
                Some(SessionRowStatus::Retrying { .. })
            ),
            "retry display must remain intact until its timer expires"
        );
        let (changed, _) = tracker.poll_retry_deadlines(16.0);
        assert!(changed);
        assert_eq!(
            tracker.row_status("ses_retry_done", 16.0, true),
            None,
            "expired retry after confirmed absence must clear cleanly instead of becoming a permanent Working badge"
        );
    }

    #[test]
    fn active_hydration_retains_continuation_cursor_across_calls_until_tail_completes() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{
                Arc,
                atomic::{AtomicBool, AtomicUsize, Ordering},
            },
            time::{Duration, Instant},
        };

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let page2_attempts = Arc::new(AtomicUsize::new(0));
        let page2_srv = page2_attempts.clone();
        let page1_calls = Arc::new(AtomicUsize::new(0));
        let page1_srv = page1_calls.clone();

        let server = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let (status, body) = if first
                    .starts_with("GET /workspaces/ws1/instance/api/session/active?paginated=1 ")
                {
                    page1_srv.fetch_add(1, Ordering::SeqCst);
                    (
                        "200 OK",
                        json!({"paginated": true, "data": {"ses_head": {}}, "nextCursor": "cur_tail"}).to_string(),
                    )
                } else if first.starts_with(
                    "GET /workspaces/ws1/instance/api/session/active?paginated=1&after=cur_tail ",
                ) {
                    let n = page2_srv.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        // First attempt on page 2 fails transiently so client returns page 1 + cursor.
                        (
                            "503 Service Unavailable",
                            json!({"error": "slow"}).to_string(),
                        )
                    } else {
                        (
                            "200 OK",
                            json!({"paginated": true, "data": {"ses_tail": {}}}).to_string(),
                        )
                    }
                } else {
                    ("404 Not Found", json!({"error": "unexpected"}).to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        if let Some(l) = state.screen.launcher_mut() {
            l.connection = Some(backend.clone());
            l.project = Some(project.clone());
            l.listed_sessions.insert("ses_head".into());
            l.listed_sessions.insert("ses_tail".into());
        }
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_other".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0].project = Some(project);
        ui.entries[0].binding = Some(backend);
        ui.entries[0]
            .idle_markers
            .observe_working("ses_stale", Some(None), 0.5, true);
        state.workspace = Some(ui);
        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);
        let mut clock = 1.0;
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.frame(clock);
            clock += 0.01;
            let settled = rt.state.workspace.as_ref().is_some_and(|ws| {
                !ws.entries[0].idle_markers.active_hydration_needed
                    && ws.entries[0].idle_markers.active_hydration.is_none()
                    && ws.entries[0].idle_markers.active_continuation.is_none()
            });
            if settled {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            page1_calls.load(Ordering::SeqCst),
            1,
            "client must continue from retained cursor instead of restarting page 1"
        );
        assert_eq!(page2_attempts.load(Ordering::SeqCst), 2);
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_head"),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_tail"),
            Some(SessionRowStatus::Working)
        );
        assert_eq!(
            crate::workspace::session_badge_state(&rt.state, "ses_stale"),
            None,
            "completed multi-call continuation must retire stale marker while keeping page 1 + page 2"
        );

        stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(addr);
        let _ = server.join();
    }

    #[test]
    fn intermediate_continuation_cap_overflow_preserves_omitted_working_markers() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_other".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0].project = Some(project);
        // Existing live marker that was omitted because the intermediate page exceeded cap.
        ui.entries[0]
            .idle_markers
            .observe_working("ses_omitted_live", Some(None), 0.5, true);

        let started_at = codenomad_client::stream::pending_observation();
        let (tx1, rx1) = bounded(1);
        let (cancel1, _c1) = bounded(1);
        let overflow_ids: HashSet<String> = (0..=MAX_TRACKED_SESSIONS)
            .map(|i| format!("ses_cap_{i}"))
            .collect();
        tx1.try_send(ActiveHydrationReply::Snapshot(
            codenomad_client::catalog::ActiveSessions {
                ids: overflow_ids,
                complete: false,
                next_cursor: Some("cur_final".into()),
                had_unresolved: false,
            },
        ))
        .unwrap();
        ui.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            generation: ui.entries[0].idle_markers.watch_generation,
            started_at,
            reply: rx1,
            _cancel: cancel1,
        });

        state.workspace = Some(ui);
        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);
        rt.frame(1.0);

        {
            let ws = rt.state.workspace.as_mut().unwrap();
            let cont = ws.entries[0]
                .idle_markers
                .active_continuation
                .as_ref()
                .expect("continuation must be retained with overflow flagged");
            assert!(
                cont.had_unresolved,
                "intermediate page exceeding MAX_TRACKED_SESSIONS must set had_unresolved"
            );
            // Deliver an empty final page; merged snapshot must remain incomplete.
            let (tx2, rx2) = bounded(1);
            let (cancel2, _c2) = bounded(1);
            tx2.try_send(ActiveHydrationReply::Snapshot(
                codenomad_client::catalog::ActiveSessions {
                    ids: HashSet::new(),
                    complete: true,
                    next_cursor: None,
                    had_unresolved: false,
                },
            ))
            .unwrap();
            ws.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
                workspace_id: "ws1".into(),
                generation: ws.entries[0].idle_markers.watch_generation,
                started_at,
                reply: rx2,
                _cancel: cancel2,
            });
        }
        rt.frame(1.5);

        let ws = rt.state.workspace.as_ref().unwrap();
        assert!(
            ws.entries[0].idle_markers.active_hydration_needed,
            "overflowed continuation must not mark hydration complete"
        );
        assert_eq!(
            ws.entries[0]
                .idle_markers
                .row_status("ses_omitted_live", 1.5, true),
            Some(SessionRowStatus::Working),
            "empty final page after cap overflow must not clear pre-existing Working marker"
        );
    }

    #[test]
    fn parked_tab_stale_streaming_cache_does_not_restore_working_after_reconciliation() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        state.phase = Phase::Streaming;
        let stale_cache = crate::workspace::state::Cache::take(&mut state);
        assert!(stale_cache.is_session_working());

        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![
                Tab::Workspace(Workspace {
                    backend_id: None,
                    server_id: None,
                    folder: "/repo-parked".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 0,
                    workspace_id: Some("ws_parked".into()),
                    active_session_id: Some("ses_parked".into()),
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                Tab::Workspace(Workspace {
                    backend_id: None,
                    server_id: None,
                    folder: "/repo-active".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 0,
                    workspace_id: Some("ws_active".into()),
                    active_session_id: Some("ses_active".into()),
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
            ],
            active: Some(1),
        });
        ui.fixture_ready();
        ui.entries[0].cache = Some(stale_cache);

        // First poll observes the parked tab's initial Streaming cache without stamping fresh fence.
        observe_bound_tab(&mut ui.entries[0], false, &state, 1.0, true);
        assert_eq!(
            ui.entries[0]
                .idle_markers
                .row_status("ses_parked", 1.0, true),
            Some(SessionRowStatus::Working)
        );

        // Complete empty `/api/session/active` clears the stale Working badge.
        let started_at = codenomad_client::stream::pending_observation();
        let complete_empty = codenomad_client::catalog::ActiveSessions {
            ids: HashSet::new(),
            complete: true,
            next_cursor: None,
            had_unresolved: false,
        };
        ui.entries[0].idle_markers.apply_active_snapshot(
            &complete_empty,
            started_at,
            2.0,
            true,
            |_| Some(None),
        );
        assert_eq!(
            ui.entries[0]
                .idle_markers
                .row_status("ses_parked", 2.0, true),
            None,
            "complete active reconciliation must clear stale parked Working badge"
        );

        // Subsequent polls with the unchanged stale cache (even after reconnect/reset) must NOT
        // restore Working.
        observe_bound_tab(&mut ui.entries[0], false, &state, 3.0, true);
        assert_eq!(
            ui.entries[0]
                .idle_markers
                .row_status("ses_parked", 3.0, true),
            None,
            "unchanged parked Streaming cache must not restore Working after reconciliation"
        );
        ui.entries[0].idle_markers.reset_working_on_reconnect();
        observe_bound_tab(&mut ui.entries[0], false, &state, 4.0, true);
        assert_eq!(
            ui.entries[0]
                .idle_markers
                .row_status("ses_parked", 4.0, true),
            None,
            "reset_working_on_reconnect must not let stale parked cache restore Working"
        );
    }

    #[test]
    fn moved_and_confirmed_absent_fence_inflight_active_snapshot() {
        let mut tracker = Tracker::default();
        tracker.observe_working("ses_moved", Some(None), 1.0, true);
        tracker.observe_working("ses_absent", None, 1.0, true);

        // Start `/api/session/active` before the move and confirmed-absence observations.
        let started_before = codenomad_client::stream::pending_observation();
        tracker.observe_moved("ses_moved");
        assert!(tracker.active_hydration_needed);
        tracker.apply_parent_outcome("ses_absent", ParentLookupOutcome::ConfirmedAbsent, 2.0);
        assert_eq!(tracker.row_status("ses_moved", 2.0, true), None);
        assert_eq!(tracker.row_status("ses_absent", 2.0, true), None);

        // Late snapshot started before the move/absence arrives listing both sessions.
        let late_snapshot = codenomad_client::catalog::ActiveSessions {
            ids: HashSet::from(["ses_moved".to_owned(), "ses_absent".to_owned()]),
            complete: true,
            next_cursor: None,
            had_unresolved: false,
        };
        tracker.apply_active_snapshot(&late_snapshot, started_before, 3.0, true, |_| Some(None));
        assert_eq!(
            tracker.row_status("ses_moved", 3.0, true),
            None,
            "in-flight snapshot started before session move must not resurrect departed marker"
        );
        assert_eq!(
            tracker.row_status("ses_absent", 3.0, true),
            None,
            "in-flight snapshot started before ConfirmedAbsent must not resurrect foreign marker"
        );
    }

    #[test]
    fn per_session_parent_backoff_does_not_starve_deferred_unresolved_sessions() {
        let mut tracker = Tracker::default();
        for i in 0..(MAX_PENDING_PARENTS + 8) {
            tracker.observe_working(&format!("ses_p_{i}"), None, 1.0, true);
        }
        assert_eq!(tracker.pending_parents.len(), MAX_PENDING_PARENTS);
        let initially_queued: HashSet<String> = tracker.pending_parents.iter().cloned().collect();
        let deferred_ids: HashSet<String> = tracker
            .sessions
            .keys()
            .filter(|id| !initially_queued.contains(*id))
            .cloned()
            .collect();
        assert_eq!(deferred_ids.len(), 8);

        // Pop the first queued ID and fail it transiently; only that ID enters backoff.
        let failing_id = tracker.pending_parents.pop_front().unwrap();
        let retry_at = tracker
            .apply_parent_outcome(&failing_id, ParentLookupOutcome::TransientFailure, 2.0)
            .unwrap();
        assert!(
            !tracker.pending_parents.iter().any(|id| id == &failing_id),
            "failing session must not be immediately re-queued ahead of healthy sessions"
        );

        // Even AFTER `failing_id`'s retry backoff expires, refilling the single open slot must
        // strictly prioritize an exact never-attempted deferred ID over the ready retry.
        let _ = tracker.refill_pending_parents(retry_at + 1.0);
        assert_eq!(tracker.pending_parents.len(), MAX_PENDING_PARENTS);
        assert!(
            !tracker.pending_parents.iter().any(|id| id == &failing_id),
            "ready retry must not take an open slot ahead of never-attempted deferred sessions"
        );
        assert!(
            tracker
                .pending_parents
                .iter()
                .any(|id| deferred_ids.contains(id)),
            "an exact never-attempted deferred session beyond cap must be admitted without starvation"
        );

        // Once all other unresolved sessions settle, refill reports the backed-off session's
        // retry deadline while cooling and re-admits it when that deadline arrives.
        tracker.pending_parents.clear();
        for (id, marker) in &mut tracker.sessions {
            if id != &failing_id {
                marker.parent_known = true;
            }
        }
        assert_eq!(tracker.refill_pending_parents(2.0), Some(retry_at));
        assert!(tracker.pending_parents.is_empty());
        assert_eq!(tracker.refill_pending_parents(retry_at), None);
        assert_eq!(tracker.pending_parents.len(), 1);
        assert_eq!(tracker.pending_parents[0], failing_id);

        // Fresh arrival behind an already-queued backlog of ready retries must jump to the front
        // of `pending_parents` instead of waiting behind hundreds of retries.
        let mut backlog = Tracker::default();
        for i in 0..MAX_PENDING_PARENTS {
            let id = format!("ses_retry_{i}");
            backlog.observe_working(&id, None, 1.0, true);
            backlog.apply_parent_outcome(&id, ParentLookupOutcome::TransientFailure, 1.0);
        }
        backlog.pending_parents.clear();
        let _ = backlog.refill_pending_parents(10.0);
        assert_eq!(backlog.pending_parents.len(), MAX_PENDING_PARENTS);
        backlog.observe_working("ses_fresh_arrival", None, 11.0, true);
        assert_eq!(backlog.pending_parents.len(), MAX_PENDING_PARENTS);
        assert_eq!(
            backlog.pending_parents.front().map(String::as_str),
            Some("ses_fresh_arrival"),
            "fresh session must jump ahead of already-queued retries"
        );
    }

    #[test]
    fn move_during_inflight_active_hydration_cancels_stale_read_and_refreshes() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_other".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0].project = Some(project);
        let generation = ui.entries[0].idle_markers.watch_generation;

        // A pre-move `/api/session/active` read is already in flight and completes empty.
        let started_before = codenomad_client::stream::pending_observation();
        let (stale_tx, stale_rx) = bounded(1);
        let (cancel, _c) = bounded(1);
        stale_tx
            .try_send(ActiveHydrationReply::Snapshot(
                codenomad_client::catalog::ActiveSessions {
                    ids: HashSet::new(),
                    complete: true,
                    next_cursor: None,
                    had_unresolved: false,
                },
            ))
            .unwrap();
        ui.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            generation,
            started_at: started_before,
            reply: stale_rx,
            _cancel: cancel,
        });

        // A session moves into the workspace BEFORE the stale read is drained in `poll()`.
        ui.entries[0].idle_markers.observe_moved("ses_moved_in");
        assert!(
            ui.entries[0].idle_markers.active_hydration.is_none(),
            "observe_moved must cancel any pre-move in-flight hydration"
        );
        assert!(ui.entries[0].idle_markers.active_hydration_needed);

        state.workspace = Some(ui);
        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);
        rt.frame(1.0);

        // Stale read cannot have cleared `active_hydration_needed`.
        {
            let ws = rt.state.workspace.as_mut().unwrap();
            assert!(
                ws.entries[0].idle_markers.active_hydration_needed,
                "pre-move reply must not clear active_hydration_needed after observe_moved"
            );
            // A fresh post-move hydration discovers the moved-in session and restores Working.
            let started_after = codenomad_client::stream::pending_observation();
            let (fresh_tx, fresh_rx) = bounded(1);
            let (cancel2, _c2) = bounded(1);
            fresh_tx
                .try_send(ActiveHydrationReply::Snapshot(
                    codenomad_client::catalog::ActiveSessions {
                        ids: HashSet::from(["ses_moved_in".to_owned()]),
                        complete: true,
                        next_cursor: None,
                        had_unresolved: false,
                    },
                ))
                .unwrap();
            ws.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
                workspace_id: "ws1".into(),
                generation,
                started_at: started_after,
                reply: fresh_rx,
                _cancel: cancel2,
            });
        }
        rt.frame(1.5);
        let ws = rt.state.workspace.as_ref().unwrap();
        assert!(!ws.entries[0].idle_markers.active_hydration_needed);
        assert_eq!(
            ws.entries[0]
                .idle_markers
                .row_status("ses_moved_in", 1.5, true),
            Some(SessionRowStatus::Working),
            "post-move hydration must discover and display the moved-in session"
        );
    }

    #[test]
    fn continuation_retains_cursor_on_transient_failure_and_resets_on_cursor_rejected() {
        let mut state = crate::init();
        crate::gallery::shell::fixture(&mut state);
        let project = Project {
            id: "ws1".into(),
            path: "/repo".into(),
            temporary: false,
        };
        let mut ui = workspace::Ui::new();
        ui.fixture_hydrate(Snapshot {
            revision: 1,
            saved_at: 1,
            panel_widths: [None; 2],
            file_wrap: None,
            tabs: vec![Tab::Workspace(Workspace {
                backend_id: None,
                server_id: None,
                folder: "/repo".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws1".into()),
                active_session_id: Some("ses_other".into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            })],
            active: Some(0),
        });
        ui.fixture_ready();
        ui.entries[0].project = Some(project);
        let generation = ui.entries[0].idle_markers.watch_generation;
        ui.entries[0].idle_markers.active_continuation = Some(ActiveContinuation {
            started_at: 10,
            ids: HashSet::from(["ses_head".to_owned()]),
            had_unresolved: false,
            next_cursor: "cur_keep".into(),
            steps: 1,
            retries: 0,
        });

        let (tx1, rx1) = bounded(1);
        let (cancel1, _c1) = bounded(1);
        tx1.try_send(ActiveHydrationReply::TransientFailure)
            .unwrap();
        ui.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
            workspace_id: "ws1".into(),
            generation,
            started_at: 10,
            reply: rx1,
            _cancel: cancel1,
        });

        state.workspace = Some(ui);
        let mut rt = rune::Runtime::new(
            state,
            |s, cx| crate::workspace::strip(s, cx.touch_controls(), false),
            (800.0, 80.0),
            rune::Env::new(false, 1.0),
        );
        rt.poll = Some(workspace::poll);
        rt.frame(1.0);

        {
            let ws = rt.state.workspace.as_mut().unwrap();
            let cont = ws.entries[0]
                .idle_markers
                .active_continuation
                .as_ref()
                .expect("transient failure must retain active continuation cursor");
            assert_eq!(cont.next_cursor, "cur_keep");
            assert_eq!(cont.retries, 1);

            // Explicit cursor rejection (HTTP 400) must clear the cursor and restart from page 1.
            let (tx2, rx2) = bounded(1);
            let (cancel2, _c2) = bounded(1);
            tx2.try_send(ActiveHydrationReply::CursorRejected).unwrap();
            ws.entries[0].idle_markers.active_hydration = Some(ActiveHydration {
                workspace_id: "ws1".into(),
                generation,
                started_at: 10,
                reply: rx2,
                _cancel: cancel2,
            });
        }
        rt.frame(2.0);

        let ws = rt.state.workspace.as_ref().unwrap();
        assert!(
            ws.entries[0].idle_markers.active_continuation.is_none(),
            "CursorRejected must drop the invalid cursor so hydration restarts from page 1"
        );
        assert!(ws.entries[0].idle_markers.active_hydration_needed);
    }
}
