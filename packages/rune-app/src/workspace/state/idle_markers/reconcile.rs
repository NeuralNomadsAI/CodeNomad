use super::super::{
    Entry,
    catalogue::families::{exact_key, path_strictly_within, path_within_or_equal},
};
use super::Tracker;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

// Directory scans and targeted owner reads can complete in either order.
// Consume each source independently, before the next change to the dock's ID set.
#[derive(Default)]
pub(super) struct CoverageCursor {
    directories: u64,
    owners: u64,
    departures: u64,
}

fn new_stamps<'a, K: 'a>(
    seen: &mut u64,
    entries: impl Iterator<Item = (&'a K, &'a u64)>,
) -> impl Iterator<Item = (&'a K, u64)> {
    let before = *seen;
    entries.filter_map(move |(key, &stamp)| {
        *seen = (*seen).max(stamp);
        (stamp > before).then_some((key, stamp))
    })
}

// A scan is evidence even on a newly opened tab with no previous markers.
// Only exact session/directory coverage may be used outside the reading tab.
#[derive(Default)]
pub(super) struct PendingRead {
    form: bool,
    excluded: String,
    complete: Option<u64>,
    sessions: HashMap<String, u64>,
    directories: HashMap<(bool, String), u64>,
    present: HashMap<String, HashSet<String>>,
    // A departure coalesced with an earlier scan may already have removed its IDs.
    departed: HashMap<String, u64>,
}

impl PendingRead {
    fn directory_stamp(&self, dir: &str) -> Option<u64> {
        self.directories.get(&exact_key(dir)?).copied()
    }

    fn include(&mut self, sid: &str, id: &str) {
        self.present
            .entry(sid.into())
            .or_default()
            .insert(id.into());
    }

    fn coverage(&self, sid: &str, id: &str, directory: Option<&str>, local: bool) -> Option<u64> {
        if self.present.get(sid).is_some_and(|ids| ids.contains(id)) {
            return None;
        }
        let session = self.sessions.get(sid).copied();
        if !sid.is_empty() && sid == self.excluded {
            return session;
        }
        session
            .max(match directory {
                Some(dir) => self.directory_stamp(dir),
                None if local => self.complete,
                None => None,
            })
            .filter(|at| self.departed.get(sid).is_none_or(|left| at > left))
    }
}

// Empty queues need only the newest stamp per scope. Keep two of the 32
// slots for those summaries; reads with exceptions keep their shared ID sets.
#[derive(Default)]
pub(super) struct ReadHistory {
    empty: [PendingRead; 2],
    reads: VecDeque<Arc<PendingRead>>,
    expired: [u64; 2],
}

impl ReadHistory {
    fn remember(&mut self, read: &Arc<PendingRead>) -> u64 {
        const MAX_READS: usize = 32;
        self.reads.push_back(Arc::clone(read));
        if self.reads.len() + self.empty.len() <= MAX_READS {
            return 0;
        }
        if let Some(index) = self.reads.iter().position(|old| {
            let summary = &self.empty[old.form as usize];
            old.present.is_empty()
                && old.departed.is_empty()
                && (old.excluded.is_empty() || old.directories.is_empty())
                && summary.sessions.len()
                    + summary.directories.len()
                    + old.sessions.len()
                    + old.directories.len()
                    <= super::MAX_TRACKED_SESSIONS
        }) {
            let old = self.reads.remove(index).unwrap();
            let summary = &mut self.empty[old.form as usize];
            for (key, stamp) in &old.sessions {
                let at = summary.sessions.entry(key.clone()).or_default();
                *at = (*at).max(*stamp);
            }
            for (key, stamp) in &old.directories {
                let at = summary.directories.entry(key.clone()).or_default();
                *at = (*at).max(*stamp);
            }
            return 0;
        }
        // Never accept a first delivery that could contradict discarded evidence.
        let old = self.reads.pop_front().unwrap();
        let latest = old
            .sessions
            .values()
            .chain(old.directories.values())
            .copied()
            .max()
            .unwrap_or_default();
        let floor = &mut self.expired[old.form as usize];
        *floor = (*floor).max(latest);
        latest
    }
}

// A restored child can close before the parent's worktree inventory arrives.
// Only retain the request identity and placement, never a visible session marker.
pub(super) struct DeferredRequest {
    pub(super) server: String,
    project: Option<String>,
    parent_root: (bool, String),
    unverified_root: Option<(bool, String)>,
    pub(super) session: String,
    directory: String,
    pub(super) observed: u64,
}

pub(super) fn publish_deferred(
    target: &mut Entry,
    server: &str,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let (Some(project), Some(root)) = (
        target.project.as_ref(),
        target.project_root().and_then(exact_key),
    ) else {
        return false;
    };
    let dirs = target
        .owned_directories
        .as_ref()
        .filter(|(id, _)| project.id == *id);
    let nested = |key: &(bool, String)| {
        path_strictly_within(key, &root)
            || dirs.is_some_and(|(_, paths)| paths.iter().any(|d| path_strictly_within(key, d)))
    };
    let tracker = &mut target.idle_markers;
    let mut changed = false;
    for ((form, id), request) in std::mem::take(&mut tracker.deferred_requests) {
        if request.server != server
            || request.parent_root != root
            || request.project.as_ref().is_some_and(|id| *id != project.id)
        {
            continue;
        }
        if request.unverified_root.as_ref().is_none_or(nested)
            && exact_key(&request.directory).as_ref().is_some_and(nested)
        {
            changed |= tracker.inherit(
                form,
                &request.session,
                &id,
                (&request.directory, request.observed),
                now,
                keep_unseen,
            );
        } else if dirs.is_none() {
            tracker.deferred_requests.insert((form, id), request);
        }
    }
    changed
}

pub(super) fn share_with_parent(
    source: &Entry,
    target: &mut Entry,
    server: &str,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let (Some(root), Some(child)) = (
        target.project_root().and_then(exact_key),
        source.project_root().and_then(exact_key),
    ) else {
        return false;
    };
    if child == root {
        return false;
    }
    let owned = target
        .owned_directories
        .as_ref()
        .filter(|(id, _)| target.project.as_ref().is_some_and(|p| p.id == *id));
    let nested = |path: &(bool, String)| {
        path_strictly_within(path, &root)
            || owned.is_some_and(|(_, dirs)| dirs.iter().any(|d| path_strictly_within(path, d)))
    };
    let child_owned = source.current_owned_directories();
    let related = nested(&child) || child_owned.is_some_and(|dirs| dirs.iter().any(nested));
    let awaiting_inventory = owned.is_none() || target.catalogue.request.is_some();
    if !related && !awaiting_inventory {
        return false;
    }
    let tracker = &source.idle_markers;
    let mut changed = false;
    let mut share = |form: bool, sid: &str, id: &str, dir: &str, observed: u64, placed: bool| {
        let Some(key) = exact_key(dir) else { return };
        let under_child = path_within_or_equal(&key, &child)
            || child_owned.is_some_and(|dirs| dirs.iter().any(|d| path_within_or_equal(&key, d)));
        // A scoped pending read or verified session placement can precede
        // the child's independent worktree fetch.
        if !under_child && (child_owned.is_some() || !placed) {
            return;
        }
        if target.project.is_some() && related && nested(&key) {
            changed |=
                target
                    .idle_markers
                    .inherit(form, sid, id, (dir, observed), now, keep_unseen);
        } else if awaiting_inventory
            && !target.idle_markers.settled_requests.contains(form, id)
            && !target
                .idle_markers
                .superseded(form, sid, id, Some(dir), observed)
        {
            let deferred = &mut target.idle_markers.deferred_requests;
            let request = (form, id.to_owned());
            if deferred
                .get(&request)
                .map_or(deferred.len() < super::MAX_TRACKED_SESSIONS, |previous| {
                    previous.observed < observed
                })
            {
                deferred.insert(
                    request,
                    DeferredRequest {
                        server: server.into(),
                        project: target.project.as_ref().map(|p| p.id.clone()),
                        parent_root: root.clone(),
                        unverified_root: (!related).then(|| child.clone()),
                        session: sid.into(),
                        directory: dir.to_owned(),
                        observed,
                    },
                );
            }
        }
    };
    for (id, (dir, observed)) in &tracker.global_forms {
        share(true, "", id, dir, *observed, true);
    }
    for (sid, marker) in &tracker.sessions {
        if marker.pending_forms.is_empty() && marker.pending_permissions.is_empty() {
            continue;
        }
        let placement = source
            .binding
            .as_ref()
            .zip(source.project.as_ref())
            .and_then(|(backend, project)| {
                // A restored binding is verified independently of the first catalogue page.
                backend
                    .session_directory
                    .as_ref()
                    .filter(|_| backend.workspace == project.id && backend.session == *sid)
                    .cloned()
                    .or_else(|| backend.client.session_directory(&project.id, sid))
            });
        for (form, requests) in [
            (true, &marker.pending_forms),
            (false, &marker.pending_permissions),
        ] {
            for (id, &observed) in requests {
                let request_dir = tracker.request_dirs.get(&(form, id.clone()));
                let Some(dir) = request_dir
                    .or(marker.directory.as_ref())
                    .or(placement.as_ref())
                else {
                    continue;
                };
                let placed = request_dir.is_some() || placement.as_ref() == Some(dir);
                share(form, sid, id, dir, observed, placed);
            }
        }
    }
    changed
}

impl Tracker {
    // An unbound restore slot may retain only provisional evidence. It must not
    // acquire another server's markers, queue coverage or settlement history.
    pub(super) fn prune_deferred(
        &mut self,
        server: &str,
        retired: &[(bool, String)],
        reads: &[Arc<PendingRead>],
    ) {
        self.deferred_requests.retain(|(form, id), request| {
            request.server != server
                || !(retired.iter().any(|(kind, key)| kind == form && key == id)
                    || reads.iter().any(|read| {
                        read.form == *form
                            && read
                                .coverage(&request.session, id, Some(&request.directory), false)
                                .is_some_and(|stamp| stamp >= request.observed)
                    }))
        });
    }

    fn inherit(
        &mut self,
        form: bool,
        sid: &str,
        id: &str,
        (dir, observed): (&str, u64),
        now: f64,
        keep_unseen: bool,
    ) -> bool {
        if self.removed_since(sid, observed) {
            return false;
        }
        let new_marker = !self.sessions.contains_key(sid);
        let changed =
            self.reconcile_request(form, sid, id, (Some(dir), observed), now, keep_unseen);
        if let Some(marker) = self.sessions.get_mut(sid)
            && (if form {
                &marker.pending_forms
            } else {
                &marker.pending_permissions
            })
            .contains_key(id)
        {
            marker.inherited_pending = true;
            marker.relay_only |= new_marker;
        }
        changed
    }

    fn publish_read(&mut self, read: PendingRead) -> bool {
        let read = Arc::new(read);
        let changed = self.apply_coverage(&read, true);
        if !read.directories.is_empty() || !read.sessions.is_empty() {
            self.pending_reads.push(read);
        }
        changed
    }

    pub(super) fn publish_deleted_queues(&mut self, session: &str, started_at: u64) {
        for form in [false, true] {
            self.publish_read(PendingRead {
                form,
                sessions: HashMap::from([(session.to_owned(), started_at)]),
                ..Default::default()
            });
        }
    }

    // Keep exact, dated evidence even when a competing read has yet to deliver its first
    // row. The same bounded snapshots are shared by all occurrences of the server.
    pub(super) fn superseded(
        &self,
        form: bool,
        sid: &str,
        id: &str,
        directory: Option<&str>,
        observed: u64,
    ) -> bool {
        let dir = directory.or_else(|| self.sessions.get(sid)?.directory.as_deref());
        self.recent_reads.empty[form as usize]
            .coverage(sid, id, dir, false)
            .is_some_and(|at| at >= observed)
            || self.recent_reads.reads.iter().rev().any(|read| {
                read.form == form
                    && read
                        .coverage(sid, id, dir, false)
                        .is_some_and(|at| at >= observed)
            })
    }

    pub(super) fn invalidate_pending_before(&mut self, stamp: u64) {
        if self
            .pending_hydration
            .as_ref()
            .is_some_and(|h| h.started_at < stamp)
        {
            self.pending_hydration = None;
            self.pending_hydration_needed = true;
        }
    }

    pub(super) fn apply_coverage(&mut self, read: &Arc<PendingRead>, local: bool) -> bool {
        self.deferred_requests.retain(|(form, id), request| {
            *form != read.form
                || read
                    .coverage(&request.session, id, Some(&request.directory), false)
                    .is_none_or(|stamp| stamp < request.observed)
        });
        if !read.directories.is_empty() || !read.sessions.is_empty() {
            let expired = self.recent_reads.remember(read);
            self.invalidate_pending_before(expired);
        }
        let mut changed = false;
        if read.form {
            let before = self.global_forms.len();
            self.global_forms.retain(|id, (dir, stamp)| {
                read.coverage("", id, Some(dir), local)
                    .is_none_or(|at| at < *stamp)
            });
            changed = before != self.global_forms.len();
        }
        for (sid, marker) in &mut self.sessions {
            let pending = if read.form {
                &mut marker.pending_forms
            } else {
                &mut marker.pending_permissions
            };
            pending.retain(|id, observed| {
                let key = (read.form, id.clone());
                let dir = self.request_dirs.get(&key).or(marker.directory.as_ref());
                if read
                    .coverage(sid, id, dir.map(String::as_str), local)
                    .is_none_or(|at| at < *observed)
                {
                    return true;
                }
                self.request_dirs.remove(&key);
                changed = true;
                false
            });
        }
        if changed {
            self.bump_status_version();
        }
        changed
    }

    pub(super) fn retire_request(&mut self, form: bool, id: &str) -> bool {
        self.settled_requests.record(form, id);
        self.deferred_requests.remove(&(form, id.into()));
        let mut removed = form && self.global_forms.remove(id).is_some();
        for marker in self.sessions.values_mut() {
            let pending = if form {
                &mut marker.pending_forms
            } else {
                &mut marker.pending_permissions
            };
            removed |= pending.remove(id).is_some();
        }
        if removed {
            self.request_dirs.remove(&(form, id.to_owned()));
            self.bump_status_version();
        }
        removed
    }

    pub(super) fn reconcile_request(
        &mut self,
        form: bool,
        sid: &str,
        id: &str,
        (directory, started_at): (Option<&str>, u64),
        now: f64,
        keep_unseen: bool,
    ) -> bool {
        if self.settled_requests.contains(form, id)
            || self.superseded(form, sid, id, directory, started_at)
        {
            return false;
        }
        if sid.is_empty() {
            let Some(dir) = directory.filter(|d| form && !d.is_empty()) else {
                return false;
            };
            if self.global_forms.get(id).map_or(
                self.global_forms.len() >= super::MAX_TRACKED_SESSIONS,
                |(_, stamp)| *stamp >= started_at,
            ) {
                return false;
            }
            self.global_forms
                .insert(id.into(), (dir.into(), started_at));
            self.pending_changed = true;
            self.bump_status_version();
            return true;
        }
        let observed = self
            .sessions
            .get(sid)
            .and_then(|marker| {
                if form {
                    marker.pending_forms.get(id)
                } else {
                    marker.pending_permissions.get(id)
                }
            })
            .copied();
        let before = self.status_version();
        if observed.is_none() {
            self.add_pending(form, sid, id.to_owned(), None, now, keep_unseen);
        }
        // A later partial scan uses this directory to decide which requests it can retire.
        if observed.is_none_or(|stamp| stamp <= started_at) {
            self.stamp_pending_hint(form, sid, id, started_at);
            if let Some(dir) = directory {
                self.record_request_dir(form, id, dir);
                self.set_directory_at(sid, dir, started_at);
            }
        }
        self.status_version() != before
    }

    // Called only after the tracker found no visible input. Once a row has been
    // reconciled, an older dock copy must not override a peer's newer read.
    pub(in crate::workspace::state) fn needs_cached_input(&self, agent: &crate::agent::Ui) -> bool {
        use crate::agent_api::FormOwner;
        if self.reconciled_agent_instance != agent.instance_id {
            return true;
        }
        let missing_owner = agent.session_id().is_empty();
        (agent.has_own_permissions()
            && (missing_owner
                || self.reconciled_own_perms_rev == 0
                || self.reconciled_own_perms_rev != agent.own_permission_observation()))
            || agent.forms.iter().any(|f| match &f.owner {
                FormOwner::Session => {
                    missing_owner
                        || self.reconciled_own_forms_rev == 0
                        || self.reconciled_own_forms_rev != agent.own_forms_rev
                }
                FormOwner::Global(Some(_)) => agent
                    .external_observation(true, "", &f.id)
                    .is_none_or(|(_, rev)| rev > self.reconciled_external_requests_rev),
                FormOwner::Global(None) => true,
                FormOwner::OtherSession(_) => false,
            })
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
            self.reconciled_settlements = 0;
            self.reconciled_external_perms_rev = 0;
            self.reconciled_forms_rev = 0;
            self.reconciled_own_perms_rev = 0;
            self.reconciled_own_forms_rev = 0;
            self.reconciled_external_requests_rev = 0;
            self.reconciled_coverage = Default::default();
        }

        // A confirmed answer or cancellation can arrive before (or without) the stream event.
        let mut seen = self.reconciled_settlements;
        for (form, id) in agent.settlements_since(&mut seen) {
            changed |= self.retire_request(form, id);
            self.retired_requests.push((form, id.into()));
        }
        self.reconciled_settlements = seen;
        let permissions_changed =
            agent.own_permission_observation() != self.reconciled_own_perms_rev;
        let forms_changed = agent.own_forms_rev != self.reconciled_own_forms_rev;
        let external_changed =
            new_agent || agent.external_requests_rev != self.reconciled_external_requests_rev;
        let complete_perms = agent.external_permissions_complete_rev != 0
            && agent.external_permissions_complete_rev != self.reconciled_external_perms_rev;
        let complete_forms =
            agent.forms_complete_rev != 0 && agent.forms_complete_rev != self.reconciled_forms_rev;
        let previous_external = self.reconciled_external_requests_rev;
        self.reconciled_own_perms_rev = agent.own_permission_observation();
        self.reconciled_own_forms_rev = agent.own_forms_rev;
        self.reconciled_external_requests_rev = agent.external_requests_rev;
        self.reconciled_external_perms_rev = agent.external_permissions_complete_rev;
        self.reconciled_forms_rev = agent.forms_complete_rev;

        for form in [false, true] {
            let (own_changed, own_rev, complete, complete_rev, coverage, indexed, ids) = if form {
                (
                    forms_changed,
                    agent.own_forms_rev,
                    complete_forms,
                    agent.forms_complete_rev,
                    &agent.forms_dir_coverage,
                    agent.external_form_ids_known,
                    &agent.external_form_ids,
                )
            } else {
                (
                    permissions_changed,
                    agent.own_permissions_rev,
                    complete_perms,
                    agent.external_permissions_complete_rev,
                    &agent.external_perms_dir_coverage,
                    agent.external_permission_ids_known,
                    &agent.external_permission_ids,
                )
            };
            if !own_changed && !external_changed && !complete {
                continue;
            }
            let mut read = PendingRead {
                form,
                excluded: own_session.to_owned(),
                complete: complete.then_some(complete_rev),
                ..Default::default()
            };
            if external_changed || complete {
                let cursor = &mut self.reconciled_coverage[form as usize];
                read.directories.extend(
                    new_stamps(
                        &mut cursor.directories,
                        coverage.iter().map(|(dir, at)| (dir, at)),
                    )
                    .filter_map(|(dir, at)| Some((exact_key(dir)?, at))),
                );
                let owners = if form {
                    agent.forms_session_coverage.as_ref()
                } else {
                    agent.permission_owner_coverage()
                };
                read.sessions.extend(
                    new_stamps(&mut cursor.owners, owners.iter())
                        .map(|(sid, at)| (sid.clone(), at)),
                );
                // A placement refusal retires local rows and fences late replies,
                // but provides no evidence about the queue on another occurrence.
                let departures = agent.request_departures(form);
                let sessions: HashMap<_, _> = new_stamps(&mut cursor.departures, departures.iter())
                    .map(|(sid, at)| (sid.clone(), at))
                    .collect();
                if !sessions.is_empty() {
                    read.departed.clone_from(&sessions);
                    let local = Arc::new(PendingRead {
                        form,
                        sessions,
                        ..Default::default()
                    });
                    changed |= self.apply_coverage(&local, true);
                }
            }
            if own_changed && own_rev != 0 && !own_session.is_empty() {
                read.sessions.insert(own_session.into(), own_rev);
            }
            // External ID sets are captured before the dock's display limit.
            let mut include = |sid: &str, id: &str| {
                if sid.is_empty() && !form {
                    return;
                }
                read.include(sid, id);
                let dir = agent.external_request_dirs.get(id).map(String::as_str);
                let own = !sid.is_empty() && sid == own_session;
                if own && !new_agent && !own_changed {
                    return;
                }
                let observed = if own && !form {
                    agent.own_permission_observation()
                } else if own {
                    own_rev
                } else if let Some((at, revision)) = agent.external_observation(form, sid, id) {
                    // Retained IDs describe the agent's cache. Publish each observation
                    // once, even after unrelated reads displace a peer's absence proof.
                    if revision <= previous_external {
                        return;
                    }
                    at
                } else {
                    dir.and_then(|d| read.directory_stamp(d))
                        .unwrap_or(complete_rev)
                        .max(if form {
                            agent
                                .forms_session_coverage
                                .get(sid)
                                .copied()
                                .unwrap_or_default()
                        } else {
                            0
                        })
                };
                // A worker can finish after the tracker has discarded newer evidence.
                // Reject only the stale delivery, never an already-live parent transfer.
                if observed >= self.recent_reads.expired[form as usize] {
                    changed |=
                        self.reconcile_request(form, sid, id, (dir, observed), now, keep_unseen);
                } else if !self.settled_requests.contains(form, id)
                    && !self.superseded(form, sid, id, dir, observed)
                {
                    agent.retry_marker_read(form, own);
                }
            };
            if form {
                for f in &agent.forms {
                    if !matches!(f.owner, crate::agent_api::FormOwner::Global(_)) {
                        let sid = f.owner.session_id(own_session);
                        if sid == own_session || (!indexed && (external_changed || complete)) {
                            include(sid, &f.id);
                        }
                    }
                }
            } else {
                for p in &agent.permissions {
                    let sid = p.target_session(own_session);
                    if sid == own_session || (!indexed && (external_changed || complete)) {
                        include(sid, &p.id);
                    }
                }
            }
            for (sid, requests) in ids {
                if (external_changed || complete) && (sid.is_empty() || sid != own_session) {
                    for id in requests {
                        include(sid, id);
                    }
                }
            }
            changed |= self.publish_read(read);
        }
        changed
    }

    fn removed_since(&self, sid: &str, started_at: u64) -> bool {
        !self.sessions.contains_key(sid)
            && self
                .recent_activity
                .get(sid)
                .is_some_and(|&obs| obs > started_at)
    }

    pub(in crate::workspace::state) fn apply_pending_snapshot(
        &mut self,
        snapshot: &crate::agent_api::FormsSnapshot,
        started_at: u64,
        now: f64,
        keep_unseen: bool,
    ) -> bool {
        let mut changed = false;
        let item_dirs: HashMap<&str, &str> = snapshot
            .external_item_directories
            .iter()
            .map(|(id, dir)| (id.as_str(), dir.as_str()))
            .collect();
        for form in [false, true] {
            if started_at < self.recent_reads.expired[form as usize] {
                continue;
            }
            let authoritative = form || snapshot.external_permissions_known;
            let complete = if form {
                snapshot.global_complete
            } else {
                snapshot.external_permissions_complete
            };
            let mut read = PendingRead {
                form,
                complete: (authoritative && complete).then_some(started_at),
                ..Default::default()
            };
            if authoritative {
                read.directories.extend(
                    snapshot
                        .scanned_global_directories
                        .iter()
                        .filter_map(|dir| Some((exact_key(dir)?, started_at))),
                );
            }
            if form {
                read.sessions.extend(
                    snapshot
                        .scanned_other_sessions
                        .iter()
                        .map(|sid| (sid.clone(), started_at)),
                );
            }
            let mut include = |sid: &str, id: &str, location: Option<&str>| {
                if (sid.is_empty() && location.is_none()) || self.removed_since(sid, started_at) {
                    return;
                }
                read.include(sid, id);
                let dir = location.or_else(|| item_dirs.get(id).copied());
                changed |=
                    self.reconcile_request(form, sid, id, (dir, started_at), now, keep_unseen);
            };
            if form {
                for f in &snapshot.forms {
                    use crate::agent_api::FormOwner;
                    match &f.owner {
                        FormOwner::OtherSession(sid) => include(sid, &f.id, None),
                        FormOwner::Global(Some(loc)) => include("", &f.id, Some(&loc.directory)),
                        _ => {}
                    }
                }
            } else {
                for p in &snapshot.external_permissions {
                    include(&p.session_id, &p.id, None);
                }
            }
            changed |= self.publish_read(read);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::Tracker;
    use crate::agent_api::{Form, FormOwner, FormsSnapshot};
    use codenomad_client::{bounded, stream::pending_observation};

    #[test]
    fn a_settled_relay_is_not_a_viewed_completion() {
        let mut parent = Tracker::default();
        let mut child = Tracker::default();
        child.observe_working("s", Some(None), 1., false);
        parent.inherit(
            true,
            "s",
            "q",
            ("/parent/sub", pending_observation()),
            2.,
            false,
        );
        assert_eq!(
            Tracker::icon_status([&parent, &child].into_iter()).waiting,
            1
        );
        parent.retire_request(true, "q");
        child.observe_idle("s", Some(None), 3.);
        parent.observe_idle("s", Some(None), 3.);
        assert_eq!(
            Tracker::icon_status([&parent, &child].into_iter()).finished,
            1
        );
        parent.mark_viewed("s", false, true);
        assert_eq!(
            Tracker::icon_status([&parent, &child].into_iter()).finished,
            0
        );
    }

    #[test]
    fn coalesced_departure_excludes_only_its_owner_from_the_earlier_scan() {
        let mut tracker = Tracker::default();
        let mut scan = super::PendingRead::default();
        let dir = "/parent/sub";
        for id in ["moved", "settled"] {
            tracker.observe_permission_asked(id, id.into(), None, 1., false);
            tracker.record_request_dir(false, id, dir);
        }
        let key = super::exact_key(dir).unwrap();
        scan.directories.insert(key.clone(), pending_observation());
        scan.departed.insert("moved".into(), pending_observation());
        tracker.apply_coverage(&std::sync::Arc::new(scan), false);
        assert!(tracker.has_pending_input_for("moved"));
        assert!(!tracker.has_pending_input_for("settled"));
        let mut fresh = super::PendingRead::default();
        fresh.directories.insert(key, pending_observation());
        tracker.apply_coverage(&std::sync::Arc::new(fresh), false);
        assert!(!tracker.any_needs_input());
    }

    #[test]
    fn discarded_coverage_cancels_an_older_hydration_and_requests_a_fresh_one() {
        let mut tracker = Tracker::default();
        let ((out, reply), (_cancel, _hold)) = (bounded(1), bounded(1));
        tracker.pending_hydration = Some(super::super::PendingHydration {
            workspace_id: "w".into(),
            backend: None,
            generation: 0,
            started_at: pending_observation(),
            reply,
            _cancel,
        });
        for i in 0..40 {
            let mut read = super::PendingRead {
                form: true,
                ..Default::default()
            };
            read.sessions
                .insert(format!("session-{i}"), pending_observation());
            read.include("other", "still-live");
            tracker.apply_coverage(&std::sync::Arc::new(read), false);
        }
        assert!(out.try_send(FormsSnapshot::complete(vec![])).is_err());
        assert!(tracker.pending_hydration_needed);
    }

    #[test]
    fn a_first_reply_cannot_revive_input_after_coverage_history_turns_over() {
        let mut tracker = Tracker::default();
        let start = pending_observation();
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.scanned_global_directories.push("/repo/sub".into());
        tracker.apply_pending_snapshot(&scan, pending_observation(), 1., false);
        let mut late = scan.clone();
        late.forms.push(Form {
            id: "q".into(),
            title: "Q".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
            owner: FormOwner::Global(Some(crate::agent_api::FormLocation {
                directory: "/repo/sub".into(),
                workspace_id: None,
            })),
        });
        for i in 0..256 {
            scan.scanned_global_directories = vec![format!("/other/{i}")];
            tracker.apply_pending_snapshot(&scan, pending_observation(), 2., false);
        }
        tracker.apply_pending_snapshot(&late, start, 3., false);
        assert!(!tracker.any_needs_input());
        tracker.apply_pending_snapshot(&late, pending_observation(), 4., false);
        assert!(tracker.any_needs_input());
        assert!(tracker.sessions.is_empty());
    }

    #[test]
    fn a_covered_global_form_cannot_fall_back_to_the_parked_dock() {
        let mut tracker = Tracker::default();
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
        agent.test_apply_forms(vec![Form {
            id: "q".into(),
            title: "Q".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
            owner: FormOwner::Global(Some(crate::agent_api::FormLocation {
                directory: "/repo/sub".into(),
                workspace_id: None,
            })),
        }]);
        assert!(tracker.needs_cached_input(&agent));
        tracker.reconcile_agent_pending(&agent, 1., false);
        assert!(tracker.any_needs_input());
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.scanned_global_directories.push("/repo".into());
        tracker.apply_pending_snapshot(&scan, pending_observation(), 2., false);
        assert!(tracker.any_needs_input());
        scan.scanned_global_directories.push("/repo/sub".into());
        tracker.apply_pending_snapshot(&scan, pending_observation(), 3., false);
        assert!(!tracker.any_needs_input());
        assert!(!tracker.needs_cached_input(&agent));
    }

    #[test]
    fn a_partial_refresh_cannot_republish_a_retired_agent_observation() {
        let mut tracker = Tracker::default();
        let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.scanned_global_directories.push("/repo".into());
        agent.test_apply_forms(vec![Form {
            id: "q".into(),
            title: "Q".into(),
            owner: FormOwner::OtherSession("other".into()),
            fields: vec![],
            tool: None,
            infer_websearch: false,
        }]);
        agent
            .external_request_dirs
            .insert("q".into(), "/repo".into());
        tracker.reconcile_agent_pending(&agent, 1., false);
        assert!(tracker.has_pending_input_for("other"));
        tracker.apply_pending_snapshot(&scan, pending_observation(), 2., false);
        for i in 0..40 {
            scan.scanned_global_directories = vec![format!("/other/{i}")];
            tracker.apply_pending_snapshot(&scan, pending_observation(), 3., false);
        }
        // An unrelated agent revision retains the existing cached ID and its observation.
        agent.external_requests_rev += 1;
        tracker.reconcile_agent_pending(&agent, 4., false);
        assert!(!tracker.has_pending_input_for("other"));
    }

    #[test]
    fn older_form_placement_cannot_redirect_partial_coverage() {
        for cached in [true, false] {
            let mut tracker = Tracker::default();
            let old = pending_observation();
            tracker.observe_form_created("other", "q".into(), None, 1.0, false);
            tracker.stamp_pending_hint(true, "other", "q", pending_observation());
            tracker.record_request_dir(true, "q", "/new");
            let form = Form {
                id: "q".into(),
                owner: FormOwner::OtherSession("other".into()),
                title: "Q".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
            };
            if cached {
                let mut agent =
                    crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
                agent.forms.push(form);
                agent
                    .external_request_dirs
                    .insert("q".into(), "/old".into());
                agent.forms_complete_rev = old;
                tracker.reconcile_agent_pending(&agent, 2.0, false);
            } else {
                let mut stale = FormsSnapshot::complete(vec![form]);
                stale
                    .external_item_directories
                    .push(("q".into(), "/old".into()));
                tracker.apply_pending_snapshot(&stale, old, 2.0, false);
            }
            let mut scan = FormsSnapshot::complete(vec![]);
            scan.global_complete = false;
            for (dir, pending) in [("/old", true), ("/new", false)] {
                scan.scanned_global_directories = vec![dir.into()];
                tracker.apply_pending_snapshot(&scan, pending_observation(), 3.0, false);
                assert_eq!(
                    tracker.has_pending_input_for("other"),
                    pending,
                    "cached={cached} dir={dir}"
                );
            }
        }
    }

    #[test]
    fn complete_parent_scan_cannot_retire_requests_from_a_closed_subfolder() {
        let mut tracker = Tracker::default();
        for (id, dir) in [("root", "/parent"), ("sub", "/parent/sub")] {
            tracker.observe_permission_asked(id, format!("p{id}"), None, 1.0, false);
            tracker.observe_form_created(id, format!("q{id}"), None, 1.0, false);
            tracker.record_request_dir(false, &format!("p{id}"), dir);
            tracker.record_request_dir(true, &format!("q{id}"), dir);
        }
        tracker.schedule_reconnect_hydration();
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.scanned_global_directories.push("/parent".into());
        scan.external_permissions_known = true;
        scan.external_permissions_complete = true;
        tracker.apply_pending_snapshot(&scan, pending_observation(), 2.0, false);
        assert!(!tracker.has_pending_input_for("root"));
        assert_eq!(
            tracker.row_status("sub", 2.0, false),
            Some(super::super::SessionRowStatus::NeedsPermission)
        );
        tracker.observe_permission_replied("sub", "psub");
        assert!(tracker.has_pending_input_for("sub"));
        tracker.observe_form_resolved("sub", "qsub");
        assert!(!tracker.has_pending_input_for("sub"));
    }

    #[test]
    fn locationless_requests_use_session_placement_before_complete_scan() {
        let mut tracker = Tracker::default();
        tracker.observe_working("other", Some(None), 1.0, false);
        tracker.set_directory("other", "/parent/sub".into());
        tracker.observe_form_created("other", "q".into(), None, 1.0, false);
        tracker.observe_permission_asked("other", "p".into(), None, 1.0, false);
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.external_permissions_known = true;
        scan.external_permissions_complete = true;
        scan.scanned_global_directories.push("/parent".into());
        tracker.apply_pending_snapshot(&scan, pending_observation(), 2.0, false);
        assert_eq!(
            tracker.row_status("other", 2.0, false),
            Some(super::super::SessionRowStatus::NeedsPermission)
        );
        tracker.observe_permission_replied("other", "p");
        assert!(tracker.has_pending_input_for("other"));
        scan.scanned_global_directories.push("/parent/sub".into());
        tracker.apply_pending_snapshot(&scan, pending_observation(), 3.0, false);
        assert!(!tracker.has_pending_input_for("other"));
    }
}
