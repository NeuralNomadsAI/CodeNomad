use super::{
    ACTIVE_HYDRATION_INITIAL_BACKOFF_SECS, ACTIVE_HYDRATION_MAX_BACKOFF_SECS,
    IDLE_STATUS_VISIBILITY_SECS, MAX_PENDING_PARENTS, MAX_TRACKED_SESSIONS, ParentLookupOutcome,
    Tracker,
};
use std::collections::HashSet;

/// Conversation status the app icon shows when **Show conversation status** is on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SessionStatus {
    /// Conversations waiting for an answer.
    pub waiting: u32,
    /// Top-level conversations finished and not yet viewed.
    pub finished: u32,
    pub busy: bool,
}

impl Tracker {
    pub(in crate::workspace::state) fn mark_viewed(
        &mut self,
        session_id: &str,
        keep_unseen_subagent_idle_status: bool,
        known_root: bool,
    ) -> bool {
        let viewed_is_root = self
            .sessions
            .get(session_id)
            .map(|marker| marker.parent_known && marker.parent_id.is_none())
            .unwrap_or(known_root);
        let mut cleared = false;
        if let Some(marker) = self.sessions.get_mut(session_id)
            && !marker.working
        {
            marker.relay_only = false;
            cleared |= marker.idle_since.take().is_some();
        }
        if viewed_is_root && !keep_unseen_subagent_idle_status {
            let descendants = self.descendant_ids(session_id);
            for child_id in descendants {
                if let Some(marker) = self.sessions.get_mut(&child_id)
                    && !marker.working
                {
                    cleared |= marker.idle_since.take().is_some();
                }
            }
        }
        if cleared {
            self.bump_status_version();
        }
        cleared
    }

    #[cfg(test)]
    pub(in crate::workspace::state) fn idle_presentation(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) -> (bool, Option<f64>) {
        self.idle_presentation_for(now, keep_unseen_subagent_idle_status, |_| true)
    }

    pub(in crate::workspace::state) fn tracks(&self, session_id: &str) -> bool {
        self.sessions.contains_key(session_id)
    }

    /// The app icon's session status over every tab: conversations waiting for an answer,
    /// top-level ones finished and not yet viewed, and whether any works. Tabs on the same
    /// attested server share sessions, so each counts once, and finished only while no tab on
    /// that server has seen it; distinct or unattested servers stay isolated.
    pub(in crate::workspace::state) fn icon_status_by_scope<'a>(
        trackers: impl Iterator<Item = (Option<&'a str>, &'a str, &'a Tracker)>,
    ) -> SessionStatus {
        #[derive(Clone, Copy, Hash, PartialEq, Eq)]
        enum Scope<'a> {
            Server(&'a str),
            Tab(&'a str),
        }
        // (waiting in any tab of scope, finished in every tab of scope that tracks it)
        let mut sessions = std::collections::HashMap::<(Scope<'a>, &'a str), (bool, bool)>::new();
        let mut status = SessionStatus::default();
        for (server, tab_key, tracker) in trackers {
            let scope = match server {
                Some(id) => Scope::Server(id),
                None => Scope::Tab(tab_key),
            };
            for (id, marker) in &tracker.sessions {
                if marker.relay_only && !marker.has_live_activity() && !marker.interrupted {
                    continue;
                }
                let waiting =
                    !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty();
                status.busy |= !waiting && (marker.working || marker.retry.is_some());
                let finished = !waiting
                    && !marker.working
                    && marker.retry.is_none()
                    && marker.idle_since.is_some()
                    && marker.parent_known
                    && marker.parent_id.is_none();
                let entry = sessions
                    .entry((scope, id.as_str()))
                    .or_insert((false, true));
                entry.0 |= waiting;
                entry.1 &= finished;
            }
        }
        for (waiting, finished) in sessions.into_values() {
            if waiting {
                status.waiting += 1;
            } else if finished {
                status.finished += 1;
            }
        }
        status
    }

    #[cfg(test)]
    pub(in crate::workspace::state) fn icon_status<'a>(
        trackers: impl Iterator<Item = &'a Tracker>,
    ) -> SessionStatus {
        Self::icon_status_by_scope(trackers.map(|tracker| (Some("same"), "", tracker)))
    }

    #[cfg(test)]
    pub(in crate::workspace::state) fn tab_idle_visible(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) -> bool {
        self.idle_presentation(now, keep_unseen_subagent_idle_status)
            .0
    }

    pub(in crate::workspace::state) fn idle_presentation_in_scope(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
        scope: &super::TabScope<'_>,
    ) -> (bool, Option<f64>) {
        self.idle_presentation_for(now, keep_unseen_subagent_idle_status, |id| {
            self.session_in_tab_scope(id, scope, false)
        })
    }

    // A persistent tab badge can coexist with expiring subagent rows.
    fn idle_presentation_for(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
        in_scope: impl Fn(&str) -> bool,
    ) -> (bool, Option<f64>) {
        let mut persistent = false;
        let mut earliest: Option<f64> = None;
        for (id, marker) in &self.sessions {
            if !marker.parent_known || marker.working {
                continue;
            }
            let Some(idle_since) = marker.idle_since else {
                continue;
            };
            if !in_scope(id) {
                continue;
            }
            if marker.parent_id.is_some() && !keep_unseen_subagent_idle_status {
                let deadline = idle_since + IDLE_STATUS_VISIBILITY_SECS;
                if deadline > now {
                    earliest = Some(earliest.map_or(deadline, |prev| prev.min(deadline)));
                }
            } else {
                persistent = true;
            }
        }
        (persistent || earliest.is_some(), earliest)
    }

    pub(in crate::workspace::state) fn tab_idle_visible_in_scope(
        &self,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
        scope: &super::TabScope<'_>,
    ) -> bool {
        self.idle_presentation_in_scope(now, keep_unseen_subagent_idle_status, scope)
            .0
    }

    pub(super) fn descendant_ids(&self, root_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut visited = HashSet::from([root_id]);
        let mut queue = std::collections::VecDeque::from([root_id]);
        while let Some(parent) = queue.pop_front() {
            if let Some(children) = self.children_by_parent.get(parent) {
                for child in children {
                    if visited.insert(child.as_str()) {
                        out.push(child.clone());
                        queue.push_back(child.as_str());
                    }
                }
            }
        }
        out
    }

    pub(super) fn refill_pending_parents(&mut self, now: f64) -> Option<f64> {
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
            if !marker.needs_parent_lookup() {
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

    pub(super) fn queue_parent_lookup(&mut self, session_id: &str) {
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

    pub(super) fn ensure_capacity(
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
            self.remove_session_marker(&id);
            true
        } else {
            false
        }
    }

    pub(super) fn has_newer_observation(&self, session_id: &str, started_at: u64) -> bool {
        self.recent_activity
            .get(session_id)
            .is_some_and(|&obs| obs > started_at)
            || self.sessions.get(session_id).is_some_and(|marker| {
                marker.activity_observed > started_at
                    || marker.directory_observed > started_at
                    || marker
                        .pending_forms
                        .values()
                        .chain(marker.pending_permissions.values())
                        .any(|&observed| observed > started_at)
            })
    }

    pub(in crate::workspace::state) fn observe_moved(&mut self, session_id: &str) {
        self.remove(session_id);
        // Cancel pre-move in-flight active and pending hydrations so stale complete replies
        // cannot clear hydration flags or apply pre-move coverage after a move.
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        self.pending_hydration = None;
        self.pending_hydration_needed = true;
        self.pending_retry_after = None;
        self.pending_retry_backoff = 0.0;
    }

    pub(super) fn prune_deferred_moved(&mut self, server: &str, moved: &[(&str, u64)]) {
        self.deferred_requests.retain(|_, request| {
            request.server != server
                || !moved
                    .iter()
                    .any(|(sid, observed)| request.session == *sid && request.observed <= *observed)
        });
    }

    pub(super) fn prune_moved_inherited(&mut self, session_id: &str, observed: u64) -> bool {
        self.deferred_requests
            .retain(|_, request| !(request.session == session_id && request.observed <= observed));
        let request_dirs = &mut self.request_dirs;
        let Some(marker) = self.sessions.get_mut(session_id) else {
            return false;
        };
        if !marker.inherited_pending {
            return false;
        }
        let mut removed = false;
        for (form, pending) in [
            (true, &mut marker.pending_forms),
            (false, &mut marker.pending_permissions),
        ] {
            pending.retain(|id, stamp| {
                if *stamp <= observed {
                    request_dirs.remove(&(form, id.clone()));
                    removed = true;
                    false
                } else {
                    true
                }
            });
        }
        let empty =
            !marker.has_live_activity() && marker.idle_since.is_none() && !marker.interrupted;
        if empty {
            self.remove_session_marker(session_id);
        } else if removed {
            self.bump_status_version();
        }
        removed
    }

    pub(super) fn schedule_reconnect_hydration(&mut self) {
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        self.pending_hydration = None;
        self.pending_hydration_needed = true;
        self.pending_retry_after = None;
        self.pending_retry_backoff = 0.0;
        for marker in self.sessions.values_mut() {
            if let Some(retry) = &mut marker.retry {
                // A reconnect cannot recover the retry payload from the active-session list.
                retry.recovering = true;
            }
        }
    }

    pub(super) fn reset_working_on_reconnect(&mut self) {
        self.parent_lookup = None;
        self.pending_parents.clear();
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        self.pending_hydration = None;
        self.pending_hydration_needed = true;
        self.pending_retry_after = None;
        self.pending_retry_backoff = 0.0;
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
        self.bump_status_version();
    }

    pub(in crate::workspace::state) fn apply_active_snapshot(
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
                self.remove_session_marker(&id);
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
            if let Some(parent) = known_parent {
                self.set_known_parent(id, parent);
            }
            let entry = self.sessions.entry(id.clone()).or_default();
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
        if changed {
            self.bump_status_version();
        }
        changed
    }

    pub(super) fn apply_parent_outcome(
        &mut self,
        session_id: &str,
        outcome: ParentLookupOutcome,
        now: f64,
    ) -> Option<f64> {
        self.apply_parent_outcome_at(
            session_id,
            outcome,
            codenomad_client::stream::pending_observation(),
            now,
        )
    }

    pub(super) fn apply_parent_outcome_at(
        &mut self,
        session_id: &str,
        outcome: ParentLookupOutcome,
        observed: u64,
        now: f64,
    ) -> Option<f64> {
        match outcome {
            ParentLookupOutcome::Resolved(parent_id) => {
                if self.sessions.contains_key(session_id) {
                    self.set_known_parent(session_id, parent_id);
                    if let Some(marker) = self.sessions.get_mut(session_id) {
                        marker.parent_retry_after = None;
                        marker.parent_retry_backoff = 0.0;
                    }
                }
                None
            }
            ParentLookupOutcome::ConfirmedAbsent | ParentLookupOutcome::LocatedElsewhere => {
                // Fence any in-flight `/api/session/active` snapshot started before this lookup
                // without stamping past newer post-move reads started while the lookup ran.
                self.record_recent_activity(session_id, observed);
                // Event routing serves descendants that a point lookup cannot bind.
                // Stop querying this placement, but keep both queues until settled.
                if matches!(outcome, ParentLookupOutcome::LocatedElsewhere)
                    && let Some(marker) = self.sessions.get_mut(session_id)
                    && (!marker.pending_forms.is_empty() || !marker.pending_permissions.is_empty())
                {
                    marker.inherited_pending = true;
                    marker.working = false;
                    marker.compacting = false;
                    marker.interrupted = false;
                    marker.idle_since = None;
                    marker.retry = None;
                    self.bump_status_version();
                } else {
                    self.remove_session_marker(session_id);
                }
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
