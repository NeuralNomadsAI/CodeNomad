use super::{PendingJob, Ui, permission_diff};
use crate::agent_api::{Permission, PermissionDiff};
use rune::edit::TextEdit;

impl Ui {
    pub(super) fn dispatch_permissions_read(&mut self, generation: u64) {
        let started = codenomad_client::stream::pending_observation();
        if self
            .handle
            .permissions
            .try_send(PendingJob::Read(generation))
            .is_ok()
        {
            self.permissions_lane.reading = true;
            self.permissions_lane.started = started;
            self.permissions_lane.hint_during_job = false;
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
