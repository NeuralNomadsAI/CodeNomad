mod observe;
#[cfg(test)]
mod parent_index_tests;
mod pending;
mod scope;

use super::{MAX_TRACKED_SESSIONS, Tracker};

impl Tracker {
    pub(in crate::workspace::state) fn mission_working_sessions(
        &self,
    ) -> impl Iterator<Item = &str> {
        self.sessions
            .iter()
            .filter(|(_, marker)| marker.working)
            .map(|(id, _)| id.as_str())
    }

    pub(in crate::workspace::state) fn mission_pending_sessions(
        &self,
    ) -> impl Iterator<Item = (&str, bool)> {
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

    #[cfg(test)]
    pub(in crate::workspace::state) fn set_directory(
        &mut self,
        session_id: &str,
        directory: String,
    ) -> bool {
        self.set_directory_at(
            session_id,
            &directory,
            codenomad_client::stream::pending_observation(),
        )
    }

    pub(super) fn set_directory_at(
        &mut self,
        session_id: &str,
        directory: &str,
        observed: u64,
    ) -> bool {
        let Some(marker) = self.sessions.get_mut(session_id) else {
            return false;
        };
        if directory.is_empty() || observed < marker.directory_observed {
            return false;
        }
        marker.directory_observed = observed;
        if marker.directory.as_deref() == Some(directory) {
            return false;
        }
        marker.directory = Some(directory.to_owned());
        self.pending_changed |=
            !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty();
        self.bump_status_version();
        true
    }

    pub(in crate::workspace::state) fn invalidate_owned_dirs(&mut self) {
        self.owned_dirs_generation = self.owned_dirs_generation.wrapping_add(1);
        self.owned_dirs_fetch = None;
        self.owned_dirs_retry_after = None;
        self.owned_dirs_retry_backoff = 0.0;
    }

    pub(in crate::workspace::state) fn has_pending_input_for(&self, session_id: &str) -> bool {
        self.sessions.get(session_id).is_some_and(|marker| {
            !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty()
        })
    }

    pub(in crate::workspace::state) fn session_directory(&self, session_id: &str) -> Option<&str> {
        self.sessions
            .get(session_id)
            .and_then(|marker| marker.directory.as_deref())
    }

    pub(in crate::workspace::state) fn parent_id(&self, session_id: &str) -> Option<&str> {
        self.sessions
            .get(session_id)
            .and_then(|marker| marker.parent_id.as_deref())
    }

    pub(in crate::workspace::state) fn children_of(&self, parent_id: &str) -> Vec<String> {
        self.children_by_parent
            .get(parent_id)
            .cloned()
            .unwrap_or_default()
    }

    pub(in crate::workspace::state) fn parent_version(&self) -> u64 {
        self.parent_version
    }

    pub(in crate::workspace::state) fn status_version(&self) -> u64 {
        self.status_version
    }

    pub(super) fn bump_status_version(&mut self) {
        self.status_version = self.status_version.wrapping_add(1);
    }

    pub(in crate::workspace::state) fn has_any_clearable(&self) -> bool {
        self.sessions.values().any(|marker| {
            marker.interrupted
                || (!marker.working && marker.retry.is_none() && marker.idle_since.is_some())
        })
    }

    pub(in crate::workspace::state) fn collect_live_ids<'a>(
        &'a self,
        out: &mut std::collections::HashSet<&'a str>,
    ) {
        for (id, marker) in &self.sessions {
            if marker.compacting || marker.has_live_activity() {
                out.insert(id.as_str());
            }
        }
    }

    pub(in crate::workspace::state) fn collect_pending_input_ids<'a>(
        &'a self,
        out: &mut std::collections::HashSet<&'a str>,
    ) {
        for (id, marker) in &self.sessions {
            if !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty() {
                out.insert(id.as_str());
            }
        }
    }

    pub(super) fn set_known_parent(&mut self, session_id: &str, parent: Option<String>) {
        let prev = self
            .sessions
            .get(session_id)
            .and_then(|marker| marker.parent_id.clone());
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        entry.parent_known = true;
        if prev == parent {
            return;
        }
        if let Some(old_parent) = prev.as_deref()
            && let Some(children) = self.children_by_parent.get_mut(old_parent)
        {
            children.retain(|id| id != session_id);
            if children.is_empty() {
                self.children_by_parent.remove(old_parent);
            }
        }
        if let Some(new_parent) = parent.as_deref() {
            let children = self
                .children_by_parent
                .entry(new_parent.to_owned())
                .or_default();
            if !children.iter().any(|id| id == session_id) {
                children.push(session_id.to_owned());
            }
        }
        entry.parent_id = parent;
        self.parent_version = self.parent_version.wrapping_add(1);
    }

    pub(super) fn remove_session_marker(&mut self, session_id: &str) {
        if let Some(removed) = self.sessions.remove(session_id) {
            for id in removed.pending_forms.keys() {
                self.request_dirs.remove(&(true, id.clone()));
            }
            for id in removed.pending_permissions.keys() {
                self.request_dirs.remove(&(false, id.clone()));
            }
            if let Some(old_parent) = removed.parent_id.as_deref() {
                if let Some(children) = self.children_by_parent.get_mut(old_parent) {
                    children.retain(|id| id != session_id);
                    if children.is_empty() {
                        self.children_by_parent.remove(old_parent);
                    }
                }
                self.parent_version = self.parent_version.wrapping_add(1);
            }
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn hydrate_seen_interrupted(
        &mut self,
        saved: &std::collections::BTreeMap<String, u64>,
    ) {
        for (id, &boundary) in saved {
            self.seen_interrupted.entry(id.clone()).or_insert(boundary);
        }
    }

    pub(super) fn record_recent_activity(&mut self, session_id: &str, observed: u64) {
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
            self.invalidate_pending_before(oldest_stamp);
            self.recent_activity.remove(&oldest);
        }
        self.recent_activity.insert(session_id.to_owned(), observed);
    }

    pub(in crate::workspace::state) fn clear(&mut self) {
        self.sessions.clear();
        self.global_forms.clear();
        if !self.children_by_parent.is_empty() {
            self.children_by_parent.clear();
            self.parent_version = self.parent_version.wrapping_add(1);
        }
        self.seen_interrupted.clear();
        self.recent_activity.clear();
        self.request_dirs.clear();
        self.deferred_requests.clear();
        self.retired_requests.clear();
        self.pending_reads.clear();
        self.recent_reads = Default::default();
        self.pending_changed = false;
        self.settled_requests = Default::default();
        self.pending_parents.clear();
        self.parent_lookup = None;
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_workspace = None;
        self.active_hydration_needed = false;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
        self.pending_hydration = None;
        self.pending_hydration_workspace = None;
        self.pending_hydration_needed = false;
        self.pending_retry_after = None;
        self.pending_retry_backoff = 0.0;
        self.invalidate_owned_dirs();
        self.bound_working = None;
        self.last_visible = false;
        self.reconciled_agent_instance = 0;
        self.reconciled_settlements = 0;
        self.reconciled_external_perms_rev = 0;
        self.reconciled_forms_rev = 0;
        self.reconciled_own_perms_rev = 0;
        self.reconciled_own_forms_rev = 0;
        self.reconciled_external_requests_rev = 0;
        self.reconciled_coverage = Default::default();
        self.bump_status_version();
    }

    pub(in crate::workspace::state) fn remove(&mut self, session_id: &str) {
        self.deferred_requests
            .retain(|_, request| request.session != session_id);
        self.record_recent_activity(session_id, codenomad_client::stream::pending_observation());
        self.remove_session_marker(session_id);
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

    pub(in crate::workspace::state) fn is_working(&self, session_id: &str) -> bool {
        self.sessions
            .get(session_id)
            .is_some_and(|marker| marker.working)
    }

    #[cfg(test)]
    pub(in crate::workspace::state) fn any_working(&self) -> bool {
        self.sessions.values().any(|marker| marker.working)
    }
}
