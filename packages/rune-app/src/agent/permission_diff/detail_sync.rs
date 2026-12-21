use super::{DetailJob, DetailKind, DetailPurge, LoadedDiff, ReviewLoadTarget, reconcile};
use crate::{
    agent::{PendingJob, Ui},
    agent_api::{Permission, PermissionDiff, PermissionReviewDetail},
};

impl Ui {
    pub(in crate::agent) fn can_graft_external_diff(
        loaded: &Permission,
        fresh: &Permission,
    ) -> bool {
        fresh.id == loaded.id
            && fresh.session_id == loaded.session_id
            && loaded.detail.is_none()
            && fresh.detail.is_none()
            && loaded.diff != Some(PermissionDiff::Deferred)
            && fresh.diff == Some(PermissionDiff::Deferred)
            && fresh.action == loaded.action
            && fresh.resources == loaded.resources
            && fresh.save == loaded.save
    }

    pub(in crate::agent) fn is_loading_permission_review(&self, id: &str) -> bool {
        self.permission_detail_job
            .as_deref()
            .is_some_and(|job| job.target.id == id && job.kind == DetailKind::GuardedReview)
    }

    pub(in crate::agent) fn purge_permission_detail(
        &mut self,
        target_id: Option<&str>,
        mode: DetailPurge,
    ) {
        let guarded_only = mode == DetailPurge::Guarded;
        if self.permission_detail_job.as_deref().is_some_and(|job| {
            target_id.is_none_or(|id| job.target.id == id)
                && (!guarded_only || job.kind == DetailKind::GuardedReview)
        }) {
            // Dropping `DetailJob` closes its cancellation sender immediately.
            if let Some(job) = self.permission_detail_job.take() {
                self.forget_rendered_request(false, &job.target.id);
            }
        }
        if let Some(failed_id) = self.permission_detail_failed.as_deref()
            && target_id.is_none_or(|id| failed_id == id)
            && (!guarded_only
                || self
                    .permissions
                    .iter()
                    .find(|p| p.id == failed_id)
                    .is_none_or(|p| p.detail.is_some()))
        {
            self.permission_detail_failed = None;
        }
        let mut changed = false;
        for index in 0..self.permissions.len() {
            let (reset_detail, reset_diff) = {
                let row = &mut self.permissions[index];
                if target_id.is_some_and(|id| row.id != id) {
                    continue;
                }
                let was_loaded = self.permission_detail_loaded.as_deref() == Some(row.id.as_str());
                let (loaded_diff, from_deferred_detail) = self
                    .permission_reviews
                    .get(&row.id)
                    .map_or((LoadedDiff::None, false), |review| {
                        (review.loaded_diff, review.loaded_from_deferred_detail)
                    });
                let reset_detail = matches!(
                    row.detail,
                    Some(
                        PermissionReviewDetail::Automation(_)
                            | PermissionReviewDetail::ArtifactPublish(_)
                    )
                ) || (row.detail == Some(PermissionReviewDetail::Unavailable)
                    && (from_deferred_detail || was_loaded));
                let has_loaded_diff = matches!(
                    row.diff,
                    Some(PermissionDiff::Source { .. } | PermissionDiff::Unavailable)
                );
                let reset_diff = has_loaded_diff && (reset_detail || (!guarded_only && was_loaded));
                if reset_detail {
                    row.detail = Some(PermissionReviewDetail::Deferred);
                    changed = true;
                }
                if reset_diff {
                    row.diff = if reset_detail && loaded_diff != LoadedDiff::FromDeferred {
                        None
                    } else {
                        Some(PermissionDiff::Deferred)
                    };
                    changed = true;
                }
                if was_loaded && (!guarded_only || reset_detail) {
                    self.permission_detail_loaded = None;
                    changed = true;
                }
                if reset_detail || (reset_diff && !guarded_only) {
                    self.permission_reviews.remove(&row.id);
                    changed = true;
                }
                (reset_detail, reset_diff)
            };
            if reset_detail || reset_diff {
                self.forget_rendered_request(false, &self.permissions[index].id);
            }
        }
        if !guarded_only
            && let Some(loaded_id) = self.permission_detail_loaded.as_deref()
            && target_id.is_none_or(|id| loaded_id == id)
        {
            self.permission_detail_loaded = None;
        }
        if changed {
            reconcile(
                &mut self.permission_reviews,
                &self.permissions,
                &self.handle.session_id,
            );
        }
    }

    pub(crate) fn suspend_for_stash(&mut self) {
        self.purge_permission_detail(None, DetailPurge::Guarded);
        self.clear_rendered_request();
    }

    pub(in crate::agent) fn invalidate_permission_detail(&mut self, target_id: Option<&str>) {
        self.purge_permission_detail(target_id, DetailPurge::All);
    }

    pub(in crate::agent) fn unload_selected_permission_detail(&mut self) {
        self.permission_detail_job = None;
        self.permission_detail_failed = None;
        let loaded = self.permission_detail_loaded.clone();
        if let Some(loaded_id) = loaded.as_deref() {
            self.purge_permission_detail(Some(loaded_id), DetailPurge::All);
        }
        if !self.selected.is_empty() && loaded.as_deref() != Some(self.selected.as_str()) {
            let prev = self.selected.clone();
            self.purge_permission_detail(Some(&prev), DetailPurge::Guarded);
        }
    }

    pub(in crate::agent) fn reconcile_permission_detail_tracking(&mut self) {
        if let Some(loaded_id) = self.permission_detail_loaded.as_deref() {
            let keep = self.permissions.iter().any(|p| {
                p.id == loaded_id
                    && (p
                        .diff
                        .as_ref()
                        .is_some_and(|d| *d != PermissionDiff::Deferred)
                        || p.detail
                            .as_ref()
                            .is_some_and(|d| *d != PermissionReviewDetail::Deferred))
            });
            if !keep {
                self.permission_detail_loaded = None;
            }
        }
        let keep_job = self.permission_detail_job.as_deref().is_some_and(|job| {
            job.target.generation == self.permissions_lane.generation
                && self
                    .permissions
                    .iter()
                    .find(|p| p.id == job.target.id)
                    .is_some_and(|row| self.job_matches_row(job, row))
        });
        if !keep_job {
            self.permission_detail_job = None;
        }
    }

    fn job_matches_row(&self, job: &DetailJob, row: &Permission) -> bool {
        job.scope_session == self.session_id()
            && self.is_own_permission(row) == job.target.is_own
            && row.target_session(self.session_id()) == job.target.target_session
            && match job.kind {
                DetailKind::Diff => {
                    row.diff == Some(PermissionDiff::Deferred) && row.detail.is_none()
                }
                DetailKind::GuardedReview => {
                    row.detail == Some(PermissionReviewDetail::Deferred)
                        && row.review_v2
                        && row.review() == job.target.summary
                }
            }
    }

    fn dispatch_permission_detail_job(&mut self, index: usize, kind: DetailKind) -> bool {
        let generation = self.permissions_lane.generation;
        self.permission_detail_seq = self.permission_detail_seq.wrapping_add(1).max(1);
        let request_id = self.permission_detail_seq;
        let row = &self.permissions[index];
        let is_own = self.is_own_permission(row);
        let target_session_opt = (!is_own).then(|| row.session_id.clone());
        let scope_session = self.session_id().to_owned();
        let target = ReviewLoadTarget {
            id: row.id.clone(),
            generation,
            target_session: row.target_session(self.session_id()).to_owned(),
            is_own,
            summary: row.review(),
        };
        let (cancel, cancelled) = codenomad_client::bounded(1);
        if self
            .handle
            .permissions
            .try_send(PendingJob::PermissionDetail {
                target_session: target_session_opt,
                id: target.id.clone(),
                generation,
                request_id,
                cancelled,
            })
            .is_ok()
        {
            self.permission_detail_job = Some(Box::new(DetailJob {
                target,
                request_id,
                kind,
                scope_session,
                _cancel: cancel,
            }));
            true
        } else {
            false
        }
    }

    pub(in crate::agent) fn request_permission_detail(&mut self) {
        if self.permissions_locked()
            || self.permissions_lane.trailing
            || self.permission_detail_job.is_some()
            || self.permission_detail_failed.as_deref() == Some(self.selected.as_str())
        {
            return;
        }
        let Some(index) = self
            .permissions
            .iter()
            .position(|row| row.id == self.selected)
        else {
            return;
        };
        let row = &self.permissions[index];
        if row.diff != Some(PermissionDiff::Deferred) || row.detail.is_some() {
            return;
        }
        self.dispatch_permission_detail_job(index, DetailKind::Diff);
    }

    pub(in crate::agent) fn request_permission_review_detail(
        &mut self,
        target: &ReviewLoadTarget,
    ) -> bool {
        if self.dock_collapsed
            || self.permissions_locked()
            || self.permissions_lane.trailing
            || self.permission_detail_job.is_some()
            || self.permissions_lane.generation != target.generation
            || self.selected != target.id
        {
            return false;
        }
        let Some(index) = self.permissions.iter().position(|row| row.id == target.id) else {
            return false;
        };
        let row = &self.permissions[index];
        if !self.rendered_permission_matches(row)
            || row.detail != Some(PermissionReviewDetail::Deferred)
            || !row.review_v2
            || self.is_own_permission(row) != target.is_own
            || row.target_session(self.session_id()) != target.target_session
            || row.review() != target.summary
        {
            return false;
        }
        if self.permission_detail_failed.as_deref() == Some(target.id.as_str()) {
            self.permission_detail_failed = None;
        }
        if self.dispatch_permission_detail_job(index, DetailKind::GuardedReview) {
            true
        } else {
            self.permission_detail_failed = Some(target.id.clone());
            false
        }
    }

    pub(in crate::agent) fn apply_permission_detail(
        &mut self,
        id: String,
        generation: u64,
        request_id: u64,
        detail: Option<Permission>,
    ) {
        let matches_active = self.permission_detail_job.as_deref().is_some_and(|job| {
            job.target.id == id
                && job.target.generation == generation
                && job.request_id == request_id
        });
        if !matches_active {
            return;
        }
        let Some(job) = self.permission_detail_job.take() else {
            return;
        };
        if self.scope_missing
            || !self.online
            || !self.permissions_lane.known
            || self.selected != id
            || self.permissions_lane.generation != generation
            || self.session_id() != job.scope_session
        {
            return;
        }
        if job.kind == DetailKind::GuardedReview && self.dock_collapsed {
            return;
        }
        let Some(index) = self.permissions.iter().position(|row| row.id == id) else {
            return;
        };
        if !self.job_matches_row(&job, &self.permissions[index]) {
            return;
        }
        let Some(mut detail) = detail else {
            self.permission_detail_failed = Some(id);
            return;
        };
        let detail_is_own = self.is_own_permission(&detail);
        let detail_target = detail.target_session(self.session_id());
        if detail.id != id
            || detail_is_own != job.target.is_own
            || detail_target != job.target.target_session
        {
            self.permission_detail_failed = Some(id);
            return;
        }
        match job.kind {
            DetailKind::Diff => {
                if detail.detail.is_some() {
                    self.permission_detail_failed = Some(id);
                    return;
                }
                let row = &mut self.permissions[index];
                detail.supported &= row.supported;
                if detail.diff == Some(PermissionDiff::Deferred) {
                    detail.diff = Some(PermissionDiff::Unavailable);
                }
                *row = detail;
                self.permission_detail_loaded = Some(id.clone());
                self.permission_reviews.entry(id).or_default().loaded_diff =
                    LoadedDiff::FromDeferred;
                reconcile(
                    &mut self.permission_reviews,
                    &self.permissions,
                    &self.handle.session_id,
                );
            }
            DetailKind::GuardedReview => {
                if detail.action != job.target.summary.action
                    || detail.resources != job.target.summary.resources
                    || detail.save != job.target.summary.save
                {
                    self.permission_detail_failed = Some(id);
                    return;
                }
                let expect_artifact = job.target.summary.action == "artifact_publish";
                let valid_projection = detail.review_v2
                    && match &detail.detail {
                        Some(PermissionReviewDetail::ArtifactPublish(_)) => expect_artifact,
                        Some(PermissionReviewDetail::Automation(_)) => !expect_artifact,
                        _ => false,
                    };
                if !valid_projection {
                    let row = &mut self.permissions[index];
                    row.detail = Some(PermissionReviewDetail::Unavailable);
                    row.supported = false;
                    self.permission_detail_loaded = Some(id.clone());
                    self.permission_reviews
                        .entry(id)
                        .or_default()
                        .loaded_from_deferred_detail = true;
                    reconcile(
                        &mut self.permission_reviews,
                        &self.permissions,
                        &self.handle.session_id,
                    );
                    return;
                }
                let row = &mut self.permissions[index];
                detail.supported &= row.supported;
                if detail.diff == Some(PermissionDiff::Deferred) {
                    detail.diff = Some(PermissionDiff::Unavailable);
                }
                let loaded_diff = match (&row.diff, &detail.diff) {
                    (Some(PermissionDiff::Deferred), Some(_)) => LoadedDiff::FromDeferred,
                    (None, Some(_)) => LoadedDiff::FromAbsent,
                    _ => LoadedDiff::None,
                };
                *row = detail;
                self.permission_detail_loaded = Some(id.clone());
                let entry = self.permission_reviews.entry(id).or_default();
                entry.loaded_from_deferred_detail = true;
                entry.loaded_diff = loaded_diff;
                reconcile(
                    &mut self.permission_reviews,
                    &self.permissions,
                    &self.handle.session_id,
                );
            }
        }
    }
}
