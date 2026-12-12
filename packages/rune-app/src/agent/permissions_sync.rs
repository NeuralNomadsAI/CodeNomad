use super::{PendingJob, Ui, permission_diff};
use crate::agent_api::{Permission, PermissionDiff};
use rune::edit::TextEdit;

impl Ui {
    pub(super) fn dispatch_permissions_read(&mut self, generation: u64) {
        let started = codenomad_client::stream::pending_observation();
        let job = match &self.reconcile_permission_session {
            Some(target_session) => PendingJob::ReadSession(target_session.clone(), generation),
            None => PendingJob::Read(generation),
        };
        match self.handle.permissions.try_send(job) {
            Ok(()) => {
                self.permissions_lane.reading = true;
                if generation == self.permissions_lane.generation {
                    self.permissions_lane.trailing = false;
                }
                self.permissions_lane.started = started;
                self.permissions_lane.hint_during_job = false;
            }
            Err(error) if error.is_full() => {
                self.permissions_lane.trailing = true;
            }
            Err(_) => {}
        }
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
        let complete = self.permissions_lane.known && self.external_permissions_complete;
        self.reasons.retain(|k, edit| {
            self.permissions.iter().any(|p| p.id == *k) || (!complete && !edit.text.is_empty())
        });
        for p in &self.permissions {
            self.reasons
                .entry(p.id.clone())
                .or_insert_with(|| TextEdit::new(""));
        }
    }

    pub(super) fn apply_permissions(&mut self, permissions: Option<Vec<Permission>>) {
        self.apply_permissions_with_settled(permissions, None);
    }

    pub(super) fn apply_permissions_with_settled(
        &mut self,
        permissions: Option<Vec<Permission>>,
        settled_external_id: Option<&str>,
    ) {
        if let Some(id) = settled_external_id {
            self.forget_pending_request(false, id);
        }
        let current_requests = !std::mem::take(&mut self.permissions_lane.hint_during_job);
        self.permissions_lane.known = permissions.is_some();
        self.sync_pending_known();
        if let Some(mut own_permissions) = permissions {
            own_permissions.retain(|p| !self.settled_requests.contains(false, &p.id));
            self.own_permissions_rev = self.permissions_lane.observation();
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
            for existing in &self.permissions {
                if !self.is_own_permission(existing) && seen.insert(existing.id.clone()) {
                    combined.push(existing.clone());
                }
            }
            for existing in &self.permissions {
                if self.is_own_permission(existing) && !combined.iter().any(|p| p.id == existing.id)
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

    pub(super) fn apply_external_session_permissions(
        &mut self,
        target_session: &str,
        target_permissions: Vec<Permission>,
        settled_external_id: Option<&str>,
    ) {
        if let Some(id) = settled_external_id {
            self.forget_pending_request(false, id);
        }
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
        if self.external_permission_ids_known {
            let target_ids: std::collections::HashSet<String> = combined
                .iter()
                .filter(|p| !self.is_own_permission(p) && p.session_id == target_session)
                .map(|p| p.id.clone())
                .collect();
            if target_ids.is_empty() {
                self.external_permission_ids.remove(target_session);
            } else {
                self.external_permission_ids
                    .insert(target_session.to_owned(), target_ids);
            }
        }
        if let Some(loaded_id) = &self.permission_detail_loaded
            && !combined.iter().any(|p| p.id == *loaded_id)
        {
            self.permission_detail_loaded = None;
        }
        self.permission_detail_failed = None;
        self.permissions = combined;
        self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
        self.sync_permission_aux_state();
        self.reconcile_selected();
    }

    pub(super) fn request_permission_detail(&mut self) {
        if self.permissions_locked()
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
