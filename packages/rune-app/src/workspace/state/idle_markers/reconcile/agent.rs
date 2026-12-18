use super::super::super::catalogue::families::exact_key;
use super::super::Tracker;
use super::PendingRead;
use std::collections::HashMap;
use std::sync::Arc;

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

impl Tracker {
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
