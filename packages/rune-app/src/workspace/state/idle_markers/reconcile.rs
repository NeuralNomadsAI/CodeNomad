use super::Tracker;
use std::collections::{HashMap, HashSet};

impl Tracker {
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
                let dir = agent.external_request_dirs.get(&p.id);
                if let Some(dir) = dir {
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
                if !sid.is_empty()
                    && let Some(dir) = dir
                {
                    changed |= self.set_directory(sid, dir.clone());
                }
            }
            for (sid, ids) in &agent.external_permission_ids {
                if sid.is_empty() || sid == own_session {
                    continue;
                }
                for pid in ids {
                    let dir = agent.external_request_dirs.get(pid);
                    if let Some(dir) = dir {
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
                    if let Some(dir) = dir {
                        changed |= self.set_directory(sid, dir.clone());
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
                let dir = agent.external_request_dirs.get(&f.id);
                if let Some(dir) = dir {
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
                if !sid.is_empty()
                    && let Some(dir) = dir
                {
                    changed |= self.set_directory(sid, dir.clone());
                }
            }
            for (sid, ids) in &agent.external_form_ids {
                if sid.is_empty() || sid == own_session {
                    continue;
                }
                for fid in ids {
                    let dir = agent.external_request_dirs.get(fid);
                    if let Some(dir) = dir {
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
                    if let Some(dir) = dir {
                        changed |= self.set_directory(sid, dir.clone());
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
            self.bump_status_version();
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
        let mut expected_perms: HashMap<&str, HashSet<&str>> = HashMap::new();
        for p in &snapshot.external_permissions {
            let sid = p.session_id.as_str();
            if sid.is_empty() {
                continue;
            }
            let dir = item_dirs.get(p.id.as_str()).copied();
            if let Some(dir) = dir {
                self.record_request_dir(false, &p.id, dir);
            }
            expected_perms.entry(sid).or_default().insert(p.id.as_str());
            if !self.settled_requests.contains(false, &p.id)
                && !self
                    .sessions
                    .get(sid)
                    .is_some_and(|m| m.pending_permissions.contains_key(p.id.as_str()))
            {
                self.observe_permission_asked(sid, p.id.clone(), None, now, keep_unseen);
                changed = true;
            }
            if let Some(dir) = dir {
                changed |= self.set_directory(sid, dir.to_owned());
            }
        }
        let mut expected_forms: HashMap<&str, HashSet<&str>> = HashMap::new();
        for f in &snapshot.forms {
            let crate::agent_api::FormOwner::OtherSession(sid) = &f.owner else {
                continue;
            };
            if sid.is_empty() {
                continue;
            }
            let dir = item_dirs.get(f.id.as_str()).copied();
            if let Some(dir) = dir {
                self.record_request_dir(true, &f.id, dir);
            }
            expected_forms
                .entry(sid.as_str())
                .or_default()
                .insert(f.id.as_str());
            if !self.settled_requests.contains(true, &f.id)
                && !self
                    .sessions
                    .get(sid.as_str())
                    .is_some_and(|m| m.pending_forms.contains_key(f.id.as_str()))
            {
                self.observe_form_created(sid, f.id.clone(), None, now, keep_unseen);
                changed = true;
            }
            if let Some(dir) = dir {
                changed |= self.set_directory(sid, dir.to_owned());
            }
        }
        if snapshot.external_permissions_complete {
            for (sid, marker) in &mut self.sessions {
                let expected = expected_perms.get(sid.as_str());
                let before = marker.pending_permissions.len();
                marker.pending_permissions.retain(|id, observed| {
                    *observed > started_at || expected.is_some_and(|set| set.contains(id.as_str()))
                });
                if marker.pending_permissions.len() != before {
                    changed = true;
                }
            }
        }
        if snapshot.global_complete {
            for (sid, marker) in &mut self.sessions {
                let expected = expected_forms.get(sid.as_str());
                let before = marker.pending_forms.len();
                marker.pending_forms.retain(|id, observed| {
                    *observed > started_at || expected.is_some_and(|set| set.contains(id.as_str()))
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
            self.bump_status_version();
        }
        changed
    }
}
