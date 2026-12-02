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
const MAX_TRACKED_SESSIONS: usize = 256;
const MAX_PENDING_PARENTS: usize = 64;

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
    working: bool,
    compacting: bool,
    interrupted: bool,
    idle_since: Option<f64>,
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

struct ParentLookup {
    session_id: String,
    reply: Receiver<Option<Option<String>>>,
    _cancel: Sender<()>,
}

#[derive(Default)]
pub(super) struct Tracker {
    sessions: HashMap<String, SessionMarker>,
    seen_interrupted: HashMap<String, u64>,
    pending_parents: VecDeque<String>,
    parent_lookup: Option<ParentLookup>,
    bound_working: Option<(String, bool)>,
    last_visible: bool,
    watch_generation: u64,
    reconciled_agent_instance: u64,
    reconciled_external_perms_rev: u64,
    reconciled_forms_rev: u64,
    reconciled_own_perms_rev: u64,
    reconciled_own_forms_rev: u64,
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

    pub(super) fn any_needs_input(&self) -> bool {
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

    pub(super) fn clear(&mut self) {
        self.sessions.clear();
        self.seen_interrupted.clear();
        self.pending_parents.clear();
        self.parent_lookup = None;
        self.bound_working = None;
        self.last_visible = false;
        self.reconciled_agent_instance = 0;
        self.reconciled_external_perms_rev = 0;
        self.reconciled_forms_rev = 0;
        self.reconciled_own_perms_rev = 0;
        self.reconciled_own_forms_rev = 0;
    }

    pub(super) fn remove(&mut self, session_id: &str) {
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
        if self
            .bound_working
            .as_ref()
            .is_some_and(|(id, _)| id == session_id)
        {
            self.bound_working = None;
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

    pub(super) fn observe_bound_working(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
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

    pub(super) fn observe_permission_asked(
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
        if let Some(entry) = self.sessions.get_mut(session_id) {
            entry.pending_permissions.remove(request_id);
        }
    }

    pub(super) fn observe_form_created(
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
        if let Some(entry) = self.sessions.get_mut(session_id) {
            entry.pending_forms.remove(form_id);
        }
    }

    fn stamp_pending_hint(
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
        let Some(entry) = self.sessions.get_mut(session_id) else {
            // Sessions that start idle never receive an unseen idle marker.
            return;
        };
        if let Some(parent) = known_parent {
            entry.parent_id = parent.map(str::to_owned);
            entry.parent_known = true;
        }
        entry.retry = None;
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

    pub(super) fn row_status(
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
        for marker in self.sessions.values_mut() {
            let Some(retry) = &mut marker.retry else {
                continue;
            };
            if retry.recovering && now >= retry.next_at {
                marker.retry = None;
                changed = true;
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
        (changed, earliest)
    }

    fn reconcile_agent_pending(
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
        }

        let permissions_changed = agent.own_permissions_rev != self.reconciled_own_perms_rev;
        let forms_changed = agent.own_forms_rev != self.reconciled_own_forms_rev;
        self.reconciled_own_perms_rev = agent.own_permissions_rev;
        self.reconciled_own_forms_rev = agent.own_forms_rev;
        // Consume additions once per read, even while the snapshot is parked in a cached tab.
        if new_agent || permissions_changed || forms_changed {
            for p in &agent.permissions {
                let sid = p.target_session(own_session);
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
        }
        if new_agent || forms_changed {
            for f in &agent.forms {
                if matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                    continue;
                }
                let sid = f.owner.session_id(own_session);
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
            for p in &agent.permissions {
                let sid = p.target_session(own_session);
                if !sid.is_empty() && sid != own_session {
                    by_session.entry(sid).or_default().insert(p.id.as_str());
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
        }
        if agent.forms_complete_rev != 0 && agent.forms_complete_rev != self.reconciled_forms_rev {
            self.reconciled_forms_rev = agent.forms_complete_rev;
            let mut by_session: HashMap<&str, HashSet<&str>> = HashMap::new();
            for f in &agent.forms {
                if matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                    continue;
                }
                let sid = f.owner.session_id(own_session);
                if !sid.is_empty() && sid != own_session {
                    by_session.entry(sid).or_default().insert(f.id.as_str());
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

    fn queue_parent_lookup(&mut self, session_id: &str) {
        if self
            .parent_lookup
            .as_ref()
            .is_some_and(|lookup| lookup.session_id == session_id)
            || self.pending_parents.iter().any(|id| id == session_id)
        {
            return;
        }
        if self.pending_parents.len() >= MAX_PENDING_PARENTS {
            self.pending_parents.pop_front();
        }
        self.pending_parents.push_back(session_id.to_owned());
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

    fn reset_working_on_reconnect(&mut self) {
        self.parent_lookup = None;
        self.pending_parents.clear();
        self.bound_working = None;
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

    fn apply_parent(&mut self, session_id: &str, parent: Option<Option<String>>) {
        let Some(marker) = self.sessions.get_mut(session_id) else {
            return;
        };
        if let Some(parent_id) = parent {
            marker.parent_id = parent_id;
            marker.parent_known = true;
        } else {
            // Foreign, deleted or unreadable session must not display a stale marker.
            self.sessions.remove(session_id);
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
            backend.session_parent(&project, &sid).await.ok()
        };
        let result = codenomad_client::runtime::until_closed(&out, work)
            .await
            .flatten();
        if let Some(parent) = result {
            let _ = out.try_send(parent);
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
    if working {
        entry
            .idle_markers
            .observe_bound_working(session_id, known_parent, now, keep_unseen);
    } else if previous == Some(true) {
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
    for (index, entry) in ui.entries.iter_mut().enumerate() {
        if entry.idle_markers.watch_generation != generation {
            entry.idle_markers.watch_generation = generation;
            entry.idle_markers.reset_working_on_reconnect();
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

        // Drain parent lookup completion and launch next queued lookup if needed.
        if let Some(lookup) = ui.entries[index].idle_markers.parent_lookup.take() {
            match lookup.reply.try_recv() {
                Ok(parent) => {
                    ui.entries[index]
                        .idle_markers
                        .apply_parent(&lookup.session_id, parent);
                    changed = true;
                }
                Err(TryRecvError::Closed) => {
                    ui.entries[index]
                        .idle_markers
                        .apply_parent(&lookup.session_id, None);
                }
                Err(TryRecvError::Empty) => {
                    ui.entries[index].idle_markers.parent_lookup = Some(lookup);
                }
            }
        }
        if ui.entries[index].idle_markers.parent_lookup.is_none() {
            let backend = ui.entries[index]
                .binding
                .clone()
                .or_else(|| shared_conn.clone());
            let project = ui.entries[index].project.clone();
            if let (Some(backend), Some(project)) = (backend, project) {
                while let Some(next_id) = ui.entries[index].idle_markers.pending_parents.pop_front()
                {
                    if ui.entries[index]
                        .idle_markers
                        .sessions
                        .get(&next_id)
                        .is_none_or(|m| m.parent_known)
                    {
                        continue;
                    }
                    ui.entries[index].idle_markers.parent_lookup =
                        Some(spawn_parent_lookup(s, backend, project, next_id));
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
}
