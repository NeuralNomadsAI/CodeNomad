use super::{PendingJob, PermissionRecovery, Ui, permission_diff};
use crate::agent_api::{Permission, PermissionDiff, PermissionList};
use rune::edit::TextEdit;

#[cfg(test)]
fn complete(rows: Vec<Permission>) -> PermissionList {
    PermissionList {
        rows,
        truncated: false,
    }
}

// Fixtures with explicit vectors describe complete responses.
#[cfg(test)]
#[allow(non_snake_case)]
impl super::Result {
    pub(super) fn ExternalPermissionRead(
        session: String,
        own: Option<PermissionList>,
        target: Option<PermissionList>,
        generation: u64,
    ) -> Self {
        Self::PermissionOwnerRead(session, own, target.map(Ok), generation)
    }

    pub(super) fn PermissionMutation(
        ok: bool,
        external: Option<(String, String, Option<PermissionList>)>,
        own: Option<PermissionList>,
        generation: u64,
    ) -> Self {
        Self::PermissionReply(
            ok,
            external.map(|(id, sid, rows)| (id, sid, rows.map(Ok))),
            own,
            generation,
        )
    }

    pub(super) fn Permissions(rows: Option<Vec<Permission>>, generation: u64) -> Self {
        Self::PermissionRead(rows.map(complete), generation)
    }

    pub(super) fn ExternalSessionPermissions(
        session: String,
        own: Option<Vec<Permission>>,
        target: Option<Vec<Permission>>,
        generation: u64,
    ) -> Self {
        Self::ExternalPermissionRead(session, own.map(complete), target.map(complete), generation)
    }

    pub(super) fn ActPermission(
        ok: bool,
        external: Option<(String, String, Option<Vec<Permission>>)>,
        own: Option<Vec<Permission>>,
        generation: u64,
    ) -> Self {
        let external = external.map(|(id, session, rows)| (id, session, rows.map(complete)));
        Self::PermissionMutation(ok, external, own.map(complete), generation)
    }
}

impl Ui {
    #[cfg(test)]
    pub(crate) fn apply_permissions(&mut self, rows: Option<Vec<Permission>>) {
        self.apply_permissions_with_settled(rows.map(complete), None);
    }

    pub(super) fn dispatch_permissions_read(&mut self, generation: u64) {
        let started = codenomad_client::stream::pending_observation();
        let job = match &self.reconcile_permission_session {
            Some(owner) => PendingJob::ReadSession(owner.session.clone(), generation),
            None => PendingJob::Read(generation),
        };
        if let Err(err) = self.handle.permissions.try_send(job) {
            // A queued diff shares this slot. Its completion wakes the trailing read.
            self.permissions_lane.trailing = err.is_full();
            return;
        }
        if generation == self.permissions_lane.generation {
            self.permissions_lane.trailing = false;
        }
        self.permissions_lane.reading = true;
        self.permissions_lane.started = started;
        self.permissions_lane.hint_during_job = false;
    }

    pub(super) fn invalidate_permission_detail(&mut self, target_id: Option<&str>) {
        let reset_id = match target_id {
            Some(id) => {
                if self.permission_detail_failed.as_deref() == Some(id) {
                    self.permission_detail_failed = None;
                }
                if self
                    .permission_detail_job
                    .as_ref()
                    .is_some_and(|(job_id, _)| job_id == id)
                {
                    self.permission_detail_job = None;
                }
                if self.permission_detail_loaded.as_deref() == Some(id) {
                    self.permission_detail_loaded.take()
                } else {
                    None
                }
            }
            None => {
                self.permission_detail_job = None;
                self.permission_detail_failed = None;
                self.permission_detail_loaded.take()
            }
        };
        if let Some(id) = reset_id
            && let Some(row) = self.permissions.iter_mut().find(|p| p.id == id)
            && matches!(
                row.diff,
                Some(PermissionDiff::Source { .. } | PermissionDiff::Unavailable)
            )
        {
            row.diff = Some(PermissionDiff::Deferred);
            self.permission_reviews.remove(&id);
        }
    }
    pub(crate) fn refresh_permissions(&mut self) {
        if self.scope_missing {
            return;
        }
        let generation = self.permissions_lane.bump();
        self.attention.invalidate_kind(0);
        if self.permissions_lane.reading || self.permissions_lane.busy {
            self.permissions_lane.trailing = true;
            return;
        }
        self.dispatch_permissions_read(generation);
    }

    pub(super) fn sync_permission_aux_state(&mut self) {
        permission_diff::reconcile(&mut self.permission_reviews, &self.permissions);
        let complete = self.permissions_lane.known
            && !self.permissions_lane.truncated
            && self.external_permissions_complete;
        self.reasons.retain(|k, edit| {
            self.permissions.iter().any(|p| p.id == *k)
                || (!edit.text.is_empty()
                    && !self.settled_requests.contains(false, k)
                    && (!complete
                        || self.restored_reason_owners.contains_key(k)
                        || self
                            .external_permission_ids
                            .values()
                            .any(|ids| ids.contains(k))))
        });
        self.restored_reason_owners
            .retain(|id, _| self.reasons.contains_key(id));
        for p in &self.permissions {
            self.reasons
                .entry(p.id.clone())
                .or_insert_with(|| TextEdit::new(""));
        }
    }

    pub(super) fn apply_permissions_with_settled(
        &mut self,
        permissions: Option<PermissionList>,
        settled_id: Option<&str>,
    ) {
        if let Some(id) = settled_id {
            self.forget_pending_request(false, id);
        }
        self.permissions_lane.truncated = permissions.as_ref().is_some_and(|list| list.truncated);
        let current_requests = !std::mem::take(&mut self.permissions_lane.hint_during_job)
            && !self.permissions_lane.truncated;
        self.permissions_lane.known = permissions.is_some();
        self.sync_pending_known();
        if let Some(list) = permissions {
            let mut own_permissions = list.rows;
            own_permissions.retain(|p| !self.settled_requests.contains(false, &p.id));
            self.permissions_lane.positive_rev = self.permissions_lane.observation();
            if list.truncated {
                // Publish additions without giving idle markers permission to prune unseen IDs.
                self.own_permissions_rev = 0;
                self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
            } else {
                self.own_permissions_rev = self.permissions_lane.positive_rev;
            }
            if self.online {
                self.attention.observe_kind(
                    0,
                    own_permissions.iter().map(|p| p.id.clone()),
                    current_requests,
                );
            }
            let mut combined = own_permissions;
            let mut seen: std::collections::HashSet<String> =
                combined.iter().map(|p| p.id.clone()).collect();
            if !list.truncated {
                self.reasons.retain(|id, _| {
                    self.restored_reason_owners
                        .get(id)
                        .is_none_or(|sid| sid != &self.handle.session_id || seen.contains(id))
                });
            }
            for existing in &self.permissions {
                if !self.is_own_permission(existing) && seen.insert(existing.id.clone()) {
                    combined.push(existing.clone());
                }
            }
            for existing in &self.permissions {
                if !list.truncated
                    && self.is_own_permission(existing)
                    && !seen.contains(&existing.id)
                {
                    self.reasons.remove(&existing.id);
                }
            }
            if let Some(loaded_id) = &self.permission_detail_loaded
                && !combined
                    .iter()
                    .any(|p| p.id == *loaded_id && !self.is_own_permission(p))
            {
                self.permission_detail_loaded = None;
            }
            self.permission_detail_failed = None;
            self.permissions = combined;
            self.sync_permission_aux_state();
        }
        self.reconcile_selected();
        self.reconcile_mission_question(false, current_requests && self.permissions_lane.known);
    }

    #[cfg(test)]
    pub(super) fn reconcile_external_permissions(
        &mut self,
        session: String,
        snapshot: Option<PermissionList>,
        confirmed: bool,
    ) {
        self.reconcile_owner_read(session, snapshot.map(Ok), confirmed);
    }

    pub(super) fn reconcile_owner_read(
        &mut self,
        session: String,
        result: super::OwnerRead,
        confirmed: bool,
    ) {
        let local = matches!(result, Some(Err(_)));
        let snapshot = result.map(|read| read.unwrap_or_default());
        // A confirmed reply settles its own ID. Only a complete read can retire siblings.
        let resolved = snapshot
            .as_ref()
            .is_some_and(|list| confirmed || !list.truncated);
        self.permissions_lane.reconciling = !resolved;
        if let Some(list) = snapshot {
            let observed = self.permissions_lane.observation();
            self.permission_owner_rev = observed;
            self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
            if !list.truncated {
                let coverage = if local {
                    &mut self.permissions_lane.local_departures
                } else {
                    self.permissions_lane.local_departures.remove(&session);
                    &mut self.permissions_lane.owner_coverage
                };
                if coverage.len() < 512 || coverage.contains_key(&session) {
                    coverage.insert(session.clone(), observed);
                }
                self.external_permission_ids.remove(&session);
                self.external_observations
                    .retain(|(form, _), (sid, _, _)| *form || sid != &session);
            }
            // A truncated owner read confirms the returned rows, but cannot
            // replace the dock or retire siblings outside the page.
            for row in &list.rows {
                if !self.settled_requests.contains(false, &row.id) {
                    self.external_permission_ids
                        .entry(session.clone())
                        .or_default()
                        .insert(row.id.clone());
                    self.external_observations.insert(
                        (false, row.id.clone()),
                        (session.clone(), observed, self.external_requests_rev),
                    );
                }
            }
            if !list.truncated {
                if !local {
                    self.reasons.retain(|id, _| {
                        self.restored_reason_owners.get(id).is_none_or(|sid| {
                            sid != &session || list.rows.iter().any(|row| &row.id == id)
                        })
                    });
                }
                self.apply_external_session_permissions(&session, list.rows);
            }
        }
        self.reconcile_permission_session =
            (!resolved).then_some(PermissionRecovery { session, confirmed });
    }

    fn apply_external_session_permissions(
        &mut self,
        target_session: &str,
        target_permissions: Vec<Permission>,
    ) {
        let loaded_detail = self.permission_detail_loaded.as_deref().and_then(|id| {
            self.permissions
                .iter()
                .find(|p| {
                    p.id == id
                        && !self.is_own_permission(p)
                        && p.session_id == target_session
                        && p.diff != Some(PermissionDiff::Deferred)
                })
                .cloned()
        });
        let mut combined: Vec<Permission> = self
            .permissions
            .iter()
            .filter(|p| {
                !self.settled_requests.contains(false, &p.id)
                    && (self.is_own_permission(p) || p.session_id != target_session)
            })
            .cloned()
            .collect();
        let mut seen: std::collections::HashSet<String> =
            combined.iter().map(|p| p.id.clone()).collect();
        for mut perm in target_permissions {
            if self.settled_requests.contains(false, &perm.id) {
                continue;
            }
            if let Some(ref loaded) = loaded_detail
                && perm.id == loaded.id
                && perm.diff == Some(PermissionDiff::Deferred)
            {
                perm.diff = loaded.diff.clone();
                perm.supported &= loaded.supported;
            }
            if seen.insert(perm.id.clone()) {
                combined.push(perm);
            }
        }
        for existing in &self.permissions {
            if !self.is_own_permission(existing)
                && existing.session_id == target_session
                && !combined.iter().any(|p| p.id == existing.id)
            {
                self.reasons.remove(&existing.id);
            }
        }
        if let Some(loaded_id) = &self.permission_detail_loaded
            && !combined.iter().any(|p| p.id == *loaded_id)
        {
            self.permission_detail_loaded = None;
        }
        self.permission_detail_failed = None;
        self.permissions = combined;
        self.sync_permission_aux_state();
        self.reconcile_selected();
    }

    pub(super) fn request_permission_detail(&mut self) {
        if self.permissions_locked()
            || self.permissions_lane.trailing
            || self.permission_detail_job.is_some()
            || self.permission_detail_failed.as_deref() == Some(self.selected.as_str())
        {
            return;
        }
        let Some(row) = self.permissions.iter().find(|row| row.id == self.selected) else {
            return;
        };
        if row.diff != Some(PermissionDiff::Deferred) {
            return;
        }
        let generation = self.permissions_lane.generation;
        let id = row.id.clone();
        let target_session = (!self.is_own_permission(row)).then(|| row.session_id.clone());
        if self
            .handle
            .permissions
            .try_send(PendingJob::PermissionDetail(
                target_session,
                id.clone(),
                generation,
            ))
            .is_ok()
        {
            self.permission_detail_job = Some((id, generation));
        }
    }

    pub(super) fn apply_permission_detail(
        &mut self,
        id: String,
        generation: u64,
        detail: Option<Permission>,
    ) {
        if self.permission_detail_job.as_ref() != Some(&(id.clone(), generation)) {
            return;
        }
        self.permission_detail_job = None;
        if !self.permissions_lane.known
            || self.selected != id
            || self.permissions_lane.generation != generation
        {
            return;
        }
        if let Some(row) = self
            .permissions
            .iter_mut()
            .find(|row| row.id == id && row.diff == Some(PermissionDiff::Deferred))
        {
            let Some(mut detail) = detail else {
                self.permission_detail_failed = Some(id);
                return;
            };
            detail.supported &= row.supported;
            if detail.diff == Some(PermissionDiff::Deferred) {
                detail.diff = Some(PermissionDiff::Unavailable);
            }
            *row = detail;
            self.permission_detail_loaded = Some(id);
            permission_diff::reconcile(&mut self.permission_reviews, &self.permissions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent::Handle,
        agent_api::FormsSnapshot,
        workspace::{SessionRowStatus, Tracker},
    };

    fn permission(sid: &str, id: &str) -> Permission {
        Permission {
            id: id.into(),
            session_id: sid.into(),
            action: "read".into(),
            resources: vec![],
            message: String::new(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            tool: None,
            diff: None,
            detail: None,
            review_v2: false,
        }
    }

    #[test]
    fn confirmed_permission_leaves_the_dock_even_when_the_followup_read_fails() {
        let (out, results) = codenomad_client::bounded(1);
        let mut handle = Handle::test_for_session("own");
        handle.results = results;
        let mut agent = Ui::new(handle);
        agent.apply_permissions(Some(vec![
            permission("own", "acted"),
            permission("own", "other"),
        ]));
        agent.pending_permission_mutation_id = Some("acted".into());
        agent.reasons.get_mut("acted").unwrap().insert("denied");
        assert!(
            out.try_send(crate::agent::Result::PermissionReply(
                true,
                None,
                None,
                agent.permissions_lane.generation
            ))
            .is_ok()
        );
        agent.poll();
        assert!(agent.permissions_lane.reconciling);
        assert!(!agent.reasons.contains_key("acted"));
        assert_eq!(agent.permissions.len(), 1);
        assert_eq!(agent.permissions[0].id, "other");
    }

    #[test]
    fn owner_read_dates_additions_and_retires_only_covered_permissions() {
        for (sid, targeted) in [("own", false), ("other", true)] {
            let mut agent = Ui::new(Handle::test_for_session("own"));
            let mut tracker = Tracker::default();
            if targeted {
                let mut scan = FormsSnapshot::complete(vec![]);
                scan.scanned_global_directories.push("/repo".into());
                scan.external_permissions_known = true;
                scan.external_permissions_complete = true;
                scan.external_permissions.push(permission(sid, "old"));
                scan.external_item_directories
                    .push(("old".into(), "/repo".into()));
                agent.apply_forms_with_authority(Some(scan), None, false);
            } else {
                agent.apply_permissions(Some(vec![]));
            }
            tracker.reconcile_agent_pending(&agent, 1., false);
            tracker.observe_permission_asked(sid, "outside".into(), None, 1., false);
            let partial = PermissionList {
                rows: vec![permission(sid, "new")],
                truncated: true,
            };
            if targeted {
                agent.forget_pending_request(false, "old");
                agent.reconcile_external_permissions(sid.into(), Some(partial), true);
            } else {
                agent.apply_permissions_with_settled(Some(partial), None);
            }
            tracker.reconcile_agent_pending(&agent, 2., false);
            agent.resolve_request(false, "outside");
            tracker.reconcile_agent_pending(&agent, 3., false);
            assert_eq!(
                tracker.row_status(sid, 3., false),
                Some(SessionRowStatus::NeedsPermission)
            );
            if targeted {
                agent.reconcile_external_permissions(sid.into(), Some(complete(vec![])), true);
            } else {
                agent.apply_permissions(Some(vec![]));
            }
            tracker.reconcile_agent_pending(&agent, 4., false);
            assert_eq!(tracker.row_status(sid, 4., false), None);
        }
    }

    #[test]
    fn a_departure_retires_only_the_local_view_of_permissions() {
        use codenomad_client::catalog::SessionAbsence;
        let mut agent = Ui::new(Handle::test_for_session("own"));
        let mut tracker = Tracker::default();
        tracker.observe_permission_asked("other", "ask".into(), None, 1., false);
        agent.reconcile_owner_read(
            "other".into(),
            Some(Err(SessionAbsence::LocatedElsewhere)),
            false,
        );
        tracker.reconcile_agent_pending(&agent, 2., false);
        assert_eq!(tracker.row_status("other", 2., false), None);
        assert!(!agent.permission_owner_coverage().contains_key("other"));
    }
}
