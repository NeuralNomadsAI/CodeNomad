use super::super::catalogue::families::{exact_key, path_strictly_within, path_within_or_equal};
use super::{
    IDLE_STATUS_VISIBILITY_SECS, MAX_TRACKED_SESSIONS, RetryMarker, SessionRowStatus, TabScope,
    Tracker, retry_seconds_and_wake,
};
use std::collections::HashSet;

fn matching_depth(
    target: Option<&(bool, String)>,
    root: Option<&(bool, String)>,
    owned: Option<&HashSet<(bool, String)>>,
) -> Option<usize> {
    let target = target?;
    root.into_iter()
        .chain(owned.into_iter().flatten())
        .filter(|dir| path_within_or_equal(target, dir))
        .map(|dir| dir.1.len())
        .max()
}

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

    pub(in crate::workspace::state) fn has_foreign_directory_marker(
        &self,
        project_root: Option<&(bool, String)>,
        backend: Option<&crate::backend::Backend>,
        project_id: Option<&str>,
    ) -> bool {
        self.global_forms.values().any(|(dir, _)| {
            exact_key(dir)
                .as_ref()
                .is_some_and(|key| project_root != Some(key))
        }) || self.sessions.iter().any(|(id, marker)| {
            let dir = marker.directory.as_deref().and_then(exact_key).or_else(|| {
                backend
                    .zip(project_id)
                    .and_then(|(b, pid)| b.client.session_directory(pid, id))
                    .as_deref()
                    .and_then(exact_key)
            });
            dir.as_ref().is_some_and(|key| project_root != Some(key))
        })
    }

    pub(super) fn session_in_tab_scope(
        &self,
        session_id: &str,
        scope: &TabScope<'_>,
        for_needs_input: bool,
    ) -> bool {
        let mut chain_ids: Vec<String> = Vec::new();
        let mut chain_dirs: Vec<(bool, String)> = Vec::new();
        let mut visited: HashSet<String> = HashSet::new();
        let mut cur = session_id.to_owned();
        while visited.insert(cur.clone()) {
            if scope.active_session == Some(cur.as_str())
                || scope.listed_sessions.contains(cur.as_str())
                || scope.linked_rows.iter().any(|row| row.id == cur)
            {
                return true;
            }
            chain_ids.push(cur.clone());
            let marker = self.sessions.get(cur.as_str());
            let dir_key = marker
                .and_then(|m| m.directory.as_deref())
                .and_then(exact_key)
                .or_else(|| {
                    scope
                        .backend
                        .zip(scope.project_id)
                        .and_then(|(b, pid)| b.client.session_directory(pid, &cur))
                        .as_deref()
                        .and_then(exact_key)
                });
            if let Some(dir) = dir_key {
                if scope
                    .owned_directories
                    .is_some_and(|owned| owned.contains(&dir))
                    || scope.project_root.as_ref() == Some(&dir)
                {
                    return true;
                }
                chain_dirs.push(dir);
            }
            let next_parent = marker.and_then(|m| m.parent_id.clone()).or_else(|| {
                scope
                    .backend
                    .zip(scope.project_id)
                    .and_then(|(b, pid)| b.client.session_parent_id(pid, &cur))
            });
            let Some(parent_id) = next_parent else {
                break;
            };
            cur = parent_id;
        }
        // A linked checkout can make two tabs nested in each other. Defer only toward a
        // closer root for this family. Without comparable placement, use the opened roots.
        let target = chain_dirs.last();
        let own_depth = if scope.nested_live_tabs.is_empty() {
            None
        } else {
            matching_depth(target, scope.project_root.as_ref(), scope.owned_directories)
        };
        if scope.nested_live_tabs.iter().any(|nested| {
            let depth = matching_depth(
                target,
                nested.project_root.as_ref(),
                nested.owned_directories,
            );
            let closer = if depth.is_none() && own_depth.is_none() {
                nested
                    .project_root
                    .as_ref()
                    .zip(scope.project_root.as_ref())
                    .is_some_and(|(child, parent)| path_strictly_within(child, parent))
            } else {
                depth > own_depth
            };
            if !closer {
                return false;
            }
            if for_needs_input {
                chain_ids.iter().any(|id| {
                    nested.tracker.has_pending_input_for(id)
                        || (nested.active_has_own_input
                            && nested.active_session == Some(id.as_str()))
                })
            } else {
                chain_ids.iter().any(|id| {
                    nested.active_session == Some(id.as_str()) || nested.tracker.tracks(id)
                })
            }
        }) {
            return false;
        }
        if for_needs_input {
            return true;
        }
        let Some(target_dir) = chain_dirs.last() else {
            return true;
        };
        if scope
            .nested_open_tabs
            .iter()
            .any(|nested| path_within_or_equal(target_dir, nested))
        {
            return false;
        }
        scope.owned_directories.is_none()
    }

    pub(in crate::workspace::state) fn any_needs_input_in_scope(
        &self,
        scope: &TabScope<'_>,
    ) -> bool {
        self.global_forms.iter().any(|(id, (dir, _))| {
            let key = exact_key(dir);
            let depth = matching_depth(
                key.as_ref(),
                scope.project_root.as_ref(),
                scope.owned_directories,
            );
            !scope.nested_live_tabs.iter().any(|tab| {
                tab.tracker.global_forms.contains_key(id)
                    && matching_depth(
                        key.as_ref(),
                        tab.project_root.as_ref(),
                        tab.owned_directories,
                    ) > depth
            })
        }) || self.sessions.iter().any(|(id, marker)| {
            (!marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty())
                && self.session_in_tab_scope(id, scope, true)
        })
    }

    pub(in crate::workspace::state) fn any_working_in_scope(&self, scope: &TabScope<'_>) -> bool {
        self.sessions
            .iter()
            .any(|(id, marker)| marker.working && self.session_in_tab_scope(id, scope, false))
    }

    #[cfg(test)]
    pub(crate) fn any_needs_input(&self) -> bool {
        !self.global_forms.is_empty()
            || self.sessions.values().any(|marker| {
                !marker.pending_permissions.is_empty() || !marker.pending_forms.is_empty()
            })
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

    pub(in crate::workspace::state) fn observe_moved(&mut self, session_id: &str) {
        self.remove(session_id);
        // Cancel any pre-move in-flight hydration/continuation so its stale complete reply
        // cannot clear `active_hydration_needed` before a post-move refresh runs.
        self.active_hydration = None;
        self.active_continuation = None;
        self.active_hydration_needed = true;
        self.active_retry_after = None;
        self.active_retry_backoff = 0.0;
    }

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
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        let (last_seconds, _) = retry_seconds_and_wake(next_at, now);
        let retry_changed = entry.retry.as_ref().is_none_or(|prev| {
            prev.attempt != attempt
                || prev.last_seconds != last_seconds
                || prev.message != message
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
            message,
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

    pub(super) fn add_pending(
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
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if entry.pending_forms.is_empty() && entry.pending_permissions.is_empty() {
            entry.inherited_pending = false;
        }
        let pending = if form {
            &mut entry.pending_forms
        } else {
            &mut entry.pending_permissions
        };
        // The visible page (128) can be disjoint from previously observed pending IDs.
        const MAX_PENDING_IDS: usize = 1024;
        let inserted = pending.len() < MAX_PENDING_IDS && !pending.contains_key(&request_id);
        if inserted {
            pending.insert(request_id, 0);
            self.pending_changed = true;
        }
        let cleared_idle = entry.idle_since.take().is_some();
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
        if inserted || cleared_idle {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_permission_replied(
        &mut self,
        session_id: &str,
        request_id: &str,
    ) {
        self.retired_requests.push((false, request_id.into()));
        self.settled_requests.record(false, request_id);
        self.deferred_requests.remove(&(false, request_id.into()));
        self.request_dirs.remove(&(false, request_id.to_owned()));
        if let Some(entry) = self.sessions.get_mut(session_id)
            && entry.pending_permissions.remove(request_id).is_some()
        {
            self.bump_status_version();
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

    pub(in crate::workspace::state) fn observe_form_resolved(
        &mut self,
        session_id: &str,
        form_id: &str,
    ) {
        self.retired_requests.push((true, form_id.into()));
        self.settled_requests.record(true, form_id);
        self.deferred_requests.remove(&(true, form_id.into()));
        self.request_dirs.remove(&(true, form_id.to_owned()));
        if let Some(entry) = self.sessions.get_mut(session_id)
            && entry.pending_forms.remove(form_id).is_some()
        {
            self.bump_status_version();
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
            if let Some(stamp) = pending.get_mut(request_id)
                && observed > *stamp
            {
                *stamp = observed;
                self.pending_changed = true;
            }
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

#[cfg(test)]
mod parent_index_tests {
    use super::*;

    #[test]
    fn children_index_tracks_add_reparent_remove_and_clear() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.parent_version(), 0);
        tracker.observe_working("child-1", Some(Some("root-a")), 1.0, true);
        tracker.observe_working("child-2", Some(Some("root-a")), 1.0, true);
        let v1 = tracker.parent_version();
        assert!(v1 >= 2);
        let mut kids = tracker.children_of("root-a");
        kids.sort();
        assert_eq!(kids, vec!["child-1", "child-2"]);

        // No-op repeat keeps version unchanged.
        tracker.observe_working("child-1", Some(Some("root-a")), 2.0, true);
        assert_eq!(tracker.parent_version(), v1);

        // Reparenting updates both old and new parent lists and bumps version.
        tracker.observe_working("child-2", Some(Some("root-b")), 3.0, true);
        assert!(tracker.parent_version() > v1);
        assert_eq!(tracker.children_of("root-a"), vec!["child-1"]);
        assert_eq!(tracker.children_of("root-b"), vec!["child-2"]);

        // Removing a child removes it from the index and bumps version.
        let v2 = tracker.parent_version();
        tracker.remove("child-1");
        assert!(tracker.parent_version() > v2);
        assert!(tracker.children_of("root-a").is_empty());

        // Clear drops remaining edges and bumps version.
        let v3 = tracker.parent_version();
        tracker.clear();
        assert!(tracker.parent_version() > v3);
        assert!(tracker.children_of("root-b").is_empty());
    }

    #[test]
    fn descendant_ids_traverses_multi_level_bfs_and_handles_cycles() {
        let mut tracker = Tracker::default();
        tracker.set_known_parent("c1", Some("root".into()));
        tracker.set_known_parent("c2", Some("root".into()));
        tracker.set_known_parent("gc1", Some("c1".into()));
        tracker.set_known_parent("gc2", Some("c2".into()));
        tracker.set_known_parent("ggc1", Some("gc1".into()));

        let ids = tracker.descendant_ids("root");
        // BFS visits depth 1 before depth 2 before depth 3, never including root itself.
        assert_eq!(ids, vec!["c1", "c2", "gc1", "gc2", "ggc1"]);

        // Introduce a cycle (`root` -> `c1` -> `gc1` -> `ggc1` -> `root`, plus `c2` -> `c1`)
        // directly in the adjacency index and verify BFS terminates without duplicates.
        tracker
            .children_by_parent
            .entry("ggc1".into())
            .or_default()
            .push("root".into());
        tracker
            .children_by_parent
            .entry("c2".into())
            .or_default()
            .push("c1".into());
        let cyclic = tracker.descendant_ids("root");
        assert_eq!(cyclic, vec!["c1", "c2", "gc1", "gc2", "ggc1"]);
    }

    #[test]
    fn confirmed_absent_removes_marker_and_bumps_status_version() {
        let mut tracker = Tracker::default();
        tracker.observe_working("ses_gone", None, 1.0, true);
        let before = tracker.status_version();
        tracker.apply_parent_outcome(
            "ses_gone",
            super::super::ParentLookupOutcome::ConfirmedAbsent,
            2.0,
        );
        assert!(
            tracker.status_version() > before,
            "ConfirmedAbsent removing a live marker must bump status_version"
        );
        assert!(!tracker.is_working("ses_gone"));

        // Confirming an already-absent session is a no-op on status_version.
        let after = tracker.status_version();
        tracker.apply_parent_outcome(
            "ses_gone",
            super::super::ParentLookupOutcome::ConfirmedAbsent,
            3.0,
        );
        assert_eq!(tracker.status_version(), after);
    }

    #[test]
    fn status_version_only_bumps_when_visual_status_changes() {
        let mut tracker = Tracker::default();

        // First observe_working transitions into Working -> bumps.
        tracker.observe_working("ses_bg", Some(None), 1.0, true);
        let v_working = tracker.status_version();
        assert_eq!(v_working, 1);

        // Repeated session.step.started / observe_working while already Working -> no bump.
        tracker.observe_working("ses_bg", Some(None), 2.0, true);
        tracker.observe_bound_working("ses_bg", Some(None), true, 3.0, true);
        assert_eq!(
            tracker.status_version(),
            v_working,
            "redundant working updates must not invalidate ProjectionCache via status_version"
        );

        // Transition Working -> Compacting -> bumps, repeat Compacting -> no bump.
        tracker.observe_compacting("ses_bg", Some(None), 4.0, true);
        let v_compacting = tracker.status_version();
        assert!(v_compacting > v_working);
        tracker.observe_compacting("ses_bg", Some(None), 5.0, true);
        assert_eq!(tracker.status_version(), v_compacting);

        // Transition Compacting -> Working -> bumps.
        tracker.observe_working("ses_bg", Some(None), 6.0, true);
        let v_working2 = tracker.status_version();
        assert!(v_working2 > v_compacting);

        // Transition Working -> Retrying -> bumps; identical retry -> no bump; new attempt -> bumps.
        tracker.observe_retrying(
            "ses_bg",
            20.0,
            1,
            "rate limit".into(),
            Some(None),
            10.0,
            true,
        );
        let v_retry1 = tracker.status_version();
        assert!(v_retry1 > v_working2);
        tracker.observe_retrying(
            "ses_bg",
            20.0,
            1,
            "rate limit".into(),
            Some(None),
            10.0,
            true,
        );
        assert_eq!(tracker.status_version(), v_retry1);
        tracker.observe_retrying(
            "ses_bg",
            30.0,
            2,
            "rate limit".into(),
            Some(None),
            10.0,
            true,
        );
        let v_retry2 = tracker.status_version();
        assert!(v_retry2 > v_retry1);

        // Transition Retrying -> Interrupted -> bumps; repeat Interrupted -> no bump.
        tracker.observe_interrupted("ses_bg", Some(None), 11.0, true);
        let v_interrupted = tracker.status_version();
        assert!(v_interrupted > v_retry2);
        tracker.observe_interrupted("ses_bg", Some(None), 12.0, true);
        assert_eq!(tracker.status_version(), v_interrupted);

        // Pending permission insert -> bumps; duplicate permission ID -> no bump.
        tracker.observe_permission_asked("ses_bg", "perm-1".into(), Some(None), 13.0, true);
        let v_perm = tracker.status_version();
        assert!(v_perm > v_interrupted);
        tracker.observe_permission_asked("ses_bg", "perm-1".into(), Some(None), 14.0, true);
        assert_eq!(tracker.status_version(), v_perm);

        // Removing an untracked session does not bump status_version.
        tracker.remove("ses_never_tracked");
        assert_eq!(tracker.status_version(), v_perm);
    }

    #[test]
    fn nested_subproject_activity_stays_out_of_parent_tab_scope() {
        let mut tracker = Tracker::default();
        tracker.observe_working("ses_sub", Some(None), 1.0, true);
        tracker.set_directory("ses_sub", "/parent/sub-repo".into());
        tracker.observe_permission_asked("ses_sub", "perm-sub".into(), Some(None), 1.5, true);

        let listed = HashSet::new();
        let mut live_nested = Tracker::default();
        live_nested.observe_working("ses_sub", Some(None), 1.0, true);
        let nested_open_without_perm = TabScope {
            project_root: exact_key("/parent"),
            owned_directories: None,
            nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
            nested_live_tabs: vec![super::super::NestedLiveTab {
                project_root: exact_key("/parent/sub-repo"),
                owned_directories: None,
                tracker: &live_nested,
                active_session: None,
                active_has_own_input: false,
            }],
            listed_sessions: &listed,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        // Working is suppressed on the parent, but pending input stays visible until the live
        // nested tab itself surfaces it so permissions are never lost across the tab strip.
        assert!(!tracker.any_working_in_scope(&nested_open_without_perm));
        assert!(tracker.any_needs_input_in_scope(&nested_open_without_perm));

        live_nested.observe_permission_asked("ses_sub", "perm-sub".into(), Some(None), 1.5, true);
        let nested_open = TabScope {
            project_root: exact_key("/parent"),
            owned_directories: None,
            nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
            nested_live_tabs: vec![super::super::NestedLiveTab {
                project_root: exact_key("/parent/sub-repo"),
                owned_directories: None,
                tracker: &live_nested,
                active_session: None,
                active_has_own_input: false,
            }],
            listed_sessions: &listed,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        assert!(!tracker.any_working_in_scope(&nested_open));
        assert!(!tracker.any_needs_input_in_scope(&nested_open));

        // A live nested tab suppresses WSL/service-directory sessions even before owned_directories loads,
        // and suppresses permissions only once the nested tab itself holds pending input.
        let mut wsl_parent = Tracker::default();
        wsl_parent.observe_working("ses_wsl", Some(None), 1.0, true);
        wsl_parent.set_directory("ses_wsl", "/mnt/d/parent/sub-repo".into());
        wsl_parent.observe_permission_asked("ses_wsl", "perm-wsl".into(), Some(None), 1.5, true);
        let mut wsl_nested = Tracker::default();
        wsl_nested.observe_working("ses_wsl", Some(None), 1.0, true);
        let wsl_scope_no_perm = TabScope {
            project_root: exact_key(r"D:\parent"),
            owned_directories: None,
            nested_open_tabs: vec![exact_key(r"D:\parent\sub-repo").unwrap()],
            nested_live_tabs: vec![super::super::NestedLiveTab {
                project_root: exact_key(r"D:\parent\sub-repo"),
                owned_directories: None,
                tracker: &wsl_nested,
                active_session: None,
                active_has_own_input: false,
            }],
            listed_sessions: &listed,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        assert!(!wsl_parent.any_working_in_scope(&wsl_scope_no_perm));
        assert!(wsl_parent.any_needs_input_in_scope(&wsl_scope_no_perm));

        wsl_nested.observe_permission_asked("ses_wsl", "perm-wsl".into(), Some(None), 1.5, true);
        let wsl_scope_with_perm = TabScope {
            project_root: exact_key(r"D:\parent"),
            owned_directories: None,
            nested_open_tabs: vec![exact_key(r"D:\parent\sub-repo").unwrap()],
            nested_live_tabs: vec![super::super::NestedLiveTab {
                project_root: exact_key(r"D:\parent\sub-repo"),
                owned_directories: None,
                tracker: &wsl_nested,
                active_session: None,
                active_has_own_input: false,
            }],
            listed_sessions: &listed,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        assert!(!wsl_parent.any_working_in_scope(&wsl_scope_with_perm));
        assert!(!wsl_parent.any_needs_input_in_scope(&wsl_scope_with_perm));

        // An unopened/stopped nested tab must not suppress permissions on the parent tab.
        let nested_unopened = TabScope {
            project_root: exact_key("/parent"),
            owned_directories: None,
            nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
            nested_live_tabs: Vec::new(),
            listed_sessions: &listed,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        assert!(!tracker.any_working_in_scope(&nested_unopened));
        assert!(tracker.any_needs_input_in_scope(&nested_unopened));

        // When no nested tab is open and exact owned directories are loaded, working/idle stay
        // suppressed on the parent tab while pending permissions remain visible so nothing is lost.
        let owned: HashSet<_> = [
            exact_key("/parent").unwrap(),
            exact_key("/parent/.codenomad/worktrees/wt1").unwrap(),
        ]
        .into_iter()
        .collect();
        let no_nested_tab = TabScope {
            project_root: exact_key("/parent"),
            owned_directories: Some(&owned),
            nested_open_tabs: Vec::new(),
            nested_live_tabs: Vec::new(),
            listed_sessions: &listed,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        assert!(!tracker.any_working_in_scope(&no_nested_tab));
        assert!(tracker.any_needs_input_in_scope(&no_nested_tab));

        // A session in a registered worktree of the parent stays in scope.
        tracker.observe_working("ses_wt", Some(None), 2.0, true);
        tracker.set_directory("ses_wt", "/parent/.codenomad/worktrees/wt1".into());
        assert!(tracker.any_working_in_scope(&no_nested_tab));

        // A child spawned under a parent-owned root stays in scope even if it runs in a subfolder.
        let mut child_tracker = Tracker::default();
        child_tracker.observe_working("ses_child", Some(Some("ses_root")), 3.0, true);
        child_tracker.set_directory("ses_child", "/parent/sub-repo".into());
        let mut child_nested = Tracker::default();
        child_nested.observe_working("ses_child", Some(Some("ses_root")), 3.0, true);
        let listed_root: HashSet<String> = ["ses_root".into()].into_iter().collect();
        let with_root = TabScope {
            project_root: exact_key("/parent"),
            owned_directories: Some(&owned),
            nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
            nested_live_tabs: vec![super::super::NestedLiveTab {
                project_root: exact_key("/parent/sub-repo"),
                owned_directories: None,
                tracker: &child_nested,
                active_session: None,
                active_has_own_input: false,
            }],
            listed_sessions: &listed_root,
            linked_rows: &[],
            active_session: None,
            backend: None,
            project_id: None,
        };
        assert!(child_tracker.any_working_in_scope(&with_root));
    }
}
