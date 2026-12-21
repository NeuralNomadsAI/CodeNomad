use super::super::{
    IDLE_STATUS_VISIBILITY_SECS, RetryMarker, SessionRowStatus, Tracker, retry_seconds_and_wake,
};

impl Tracker {
    pub(in crate::workspace::state) fn observe_bound_working(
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
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if let Some(obs) = observed {
            entry.activity_observed = obs;
        }
        let changed = !entry.working || entry.interrupted || entry.idle_since.is_some();
        entry.working = true;
        entry.interrupted = false;
        entry.idle_since = None;
        self.seen_interrupted.remove(session_id);
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
        if changed {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_working(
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
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        let changed = !entry.working
            || entry.compacting
            || entry.interrupted
            || entry.idle_since.is_some()
            || entry.retry.is_some();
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
        if changed {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_compacting(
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
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        let changed = !entry.working
            || !entry.compacting
            || entry.interrupted
            || entry.idle_since.is_some()
            || entry.retry.is_some();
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
        if changed {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_interrupted(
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
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        let changed = entry.working
            || entry.compacting
            || !entry.interrupted
            || entry.idle_since.is_some()
            || entry.retry.is_some();
        entry.working = false;
        entry.compacting = false;
        entry.interrupted = true;
        entry.idle_since = None;
        entry.retry = None;
        entry.activity_observed = obs;
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
        if changed {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_retrying(
        &mut self,
        session_id: &str,
        next_at: f64,
        attempt: u32,
        details: codenomad_client::stream::RetryDetails,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        if !self.ensure_capacity(session_id, now, keep_unseen_subagent_idle_status) {
            return;
        }
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        let (last_seconds, _) = retry_seconds_and_wake(next_at, now);
        let retry_changed = entry.retry.as_ref().is_none_or(|prev| {
            prev.attempt != attempt
                || prev.last_seconds != last_seconds
                || prev.details != details
                || prev.recovering
                || prev.next_at.to_bits() != next_at.to_bits()
        });
        let changed = !entry.working
            || entry.compacting
            || entry.interrupted
            || entry.idle_since.is_some()
            || retry_changed;
        entry.working = true;
        entry.compacting = false;
        entry.interrupted = false;
        entry.idle_since = None;
        entry.activity_observed = obs;
        entry.retry = Some(RetryMarker {
            next_at,
            attempt,
            details,
            last_seconds,
            recovering: false,
        });
        self.seen_interrupted.remove(session_id);
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
        if changed {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_idle(
        &mut self,
        session_id: &str,
        known_parent: Option<Option<&str>>,
        now: f64,
    ) {
        let obs = codenomad_client::stream::pending_observation();
        self.record_recent_activity(session_id, obs);
        if !self.sessions.contains_key(session_id) {
            // Sessions that start idle never receive an unseen idle marker.
            return;
        }
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let Some(entry) = self.sessions.get_mut(session_id) else {
            return;
        };
        let had_retry = entry.retry.take().is_some();
        entry.activity_observed = obs;
        if entry.working {
            entry.relay_only = false;
            entry.working = false;
            entry.compacting = false;
            entry.idle_since = Some(now);
            if !entry.parent_known {
                self.queue_parent_lookup(session_id);
            }
            self.bump_status_version();
        } else if had_retry {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn clear_badge(&mut self, session_id: &str) -> bool {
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
        if changed {
            self.bump_status_version();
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
                details: retry.details.clone(),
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

    pub(in crate::workspace::state) fn poll_retry_deadlines(
        &mut self,
        now: f64,
    ) -> (bool, Option<f64>) {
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
            self.remove_session_marker(&id);
        }
        if changed {
            self.bump_status_version();
        }
        (changed, earliest)
    }
}
