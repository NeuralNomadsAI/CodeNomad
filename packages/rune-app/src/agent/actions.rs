use super::{Job, PendingDeferredSubmission, PendingJob, Ui, permission_diff};
use crate::{
    agent_api::{Action, Permission, PermissionDiff},
    agent_forms,
};

impl Ui {
    pub(crate) fn descendants_stamp_matches(
        &self,
        active: &str,
        project: Option<&str>,
        children_ver: u64,
        idle_parent_ver: u64,
    ) -> bool {
        self.descendants_stamp.as_ref().is_some_and(
            |(prev_active, prev_project, prev_children, prev_idle)| {
                prev_active == active
                    && prev_project.as_deref() == project
                    && *prev_children == children_ver
                    && *prev_idle == idle_parent_ver
            },
        )
    }

    pub(crate) fn record_descendants_stamp(
        &mut self,
        active: String,
        project: Option<String>,
        children_ver: u64,
        idle_parent_ver: u64,
    ) {
        self.descendants_stamp = Some((active, project, children_ver, idle_parent_ver));
    }

    pub(crate) fn sync_descendants(
        &mut self,
        descendants: std::collections::HashSet<String>,
    ) -> bool {
        if self.descendant_sessions == descendants {
            return false;
        }
        let was_external = !self.selected.is_empty() && self.is_external_request(&self.selected);
        self.descendant_sessions = descendants;
        if !self.selected_explicit {
            if was_external
                && !self.selected.is_empty()
                && !self.is_external_request(&self.selected)
            {
                self.dock_collapsed = false;
            }
            self.reconcile_selected();
        }
        true
    }

    pub(crate) fn set_dock_collapsed(&mut self, collapsed: bool) {
        self.dock_collapsed = collapsed;
        if collapsed {
            self.purge_permission_detail(None, permission_diff::DetailPurge::Guarded);
        }
    }

    pub fn select_request(&mut self, id: String) {
        if self.permissions.iter().any(|p| p.id == id) || self.forms.iter().any(|f| f.id == id) {
            self.mission_question = None;
            self.selected_explicit = true;
            if self.selected != id {
                self.unload_selected_permission_detail();
                self.selected = id;
                self.request_permission_detail();
            }
        }
    }

    pub(crate) fn step_request(&mut self, id: String) {
        let external = self.is_external_request(&id);
        self.select_request(id);
        self.set_dock_collapsed(external);
    }

    pub(crate) fn open_request(&mut self, id: String) {
        self.select_request(id);
        self.set_dock_collapsed(false);
    }

    pub(crate) fn focus_session_request(&mut self, session_id: &str) -> bool {
        let target = self
            .permissions
            .iter()
            .find(|p| p.target_session(self.session_id()) == session_id)
            .map(|p| p.id.clone())
            .or_else(|| {
                self.forms
                    .iter()
                    .find(|f| {
                        !matches!(f.owner, crate::agent_api::FormOwner::Global(_))
                            && f.owner.session_id(self.session_id()) == session_id
                    })
                    .map(|f| f.id.clone())
            });
        if let Some(id) = target {
            self.open_request(id);
            true
        } else {
            false
        }
    }

    pub(crate) fn reveal_mission_question(
        &mut self,
        question: codenomad_client::missions::RequestIdentity,
    ) {
        let form = question.form;
        self.mission_question = Some(Box::new(question));
        self.reconcile_mission_question(form, false);
        if self.mission_question.is_some() {
            if form {
                self.refresh_forms();
            } else {
                self.refresh_permissions();
            }
        }
    }

    pub(super) fn reconcile_mission_question(&mut self, form: bool, authoritative: bool) {
        let Some(question) = self
            .mission_question
            .as_ref()
            .filter(|question| question.form == form)
        else {
            return;
        };
        let pending = if form {
            self.forms.iter().any(|entry| {
                entry.id == question.id
                    && matches!(entry.owner, codenomad_client::agent_api::FormOwner::Session)
            })
        } else {
            self.permissions.iter().any(|entry| entry.id == question.id)
        };
        if pending {
            self.dock_collapsed = false;
            let id = question.id.clone();
            self.select_request(id);
        }
        if pending || authoritative {
            self.mission_question = None;
        }
    }

    pub(super) fn can_reply_permission(&self, permission: &Permission, decision: &str) -> bool {
        if self.awaits_read(false, &permission.id) {
            return false;
        }
        match decision {
            "reject" => self.can_reject_permission(),
            "once" | "always" => {
                !self.permissions_locked()
                    && permission.supported
                    && permission_diff::detail_reviewed(self, permission)
                    && (decision != "always" || permission.can_save)
                    && match &permission.diff {
                        None => true,
                        Some(PermissionDiff::Source { .. }) => self
                            .permission_reviews
                            .get(&permission.id)
                            .is_some_and(permission_diff::Review::can_approve),
                        Some(PermissionDiff::Unavailable | PermissionDiff::Deferred) => false,
                    }
            }
            _ => false,
        }
    }

    pub(super) fn can_reject_permission(&self) -> bool {
        !self.scope_missing
            && self.online
            && !self.permissions_lane.busy
            && !self.permissions_lane.reconciling
    }

    /// Whether a reason for denying can be written, which a reconnection must not interrupt.
    pub(super) fn can_write_reason(&self) -> bool {
        !self.scope_missing && !self.permissions_lane.busy && !self.permissions_lane.reconciling
    }

    /// Marks the requests a reauthentication kept on screen as not read yet.
    pub(super) fn mark_unread(&mut self) {
        let own = |session: &str| session == self.handle.session_id;
        self.unread = self
            .forms
            .iter()
            .filter(|f| match &f.owner {
                crate::agent_api::FormOwner::Session => false,
                crate::agent_api::FormOwner::OtherSession(sid) => !sid.is_empty() && !own(sid),
                // Only what a scan can list again.
                crate::agent_api::FormOwner::Global(at) => {
                    at.as_ref().is_some_and(|at| !at.directory.is_empty())
                }
            })
            .map(|f| ((true, f.id.clone()), false))
            .chain(
                self.permissions
                    .iter()
                    .map(|p| ((false, p.id.clone()), self.is_own_permission(p))),
            )
            .collect();
    }

    /// Kept across a reauthentication and not read since. The conversation's own forms are
    /// covered by their lane's lock.
    pub(super) fn awaits_read(&self, form: bool, id: &str) -> bool {
        let index = if form {
            &self.external_form_ids
        } else {
            &self.external_permission_ids
        };
        match self.unread.get(&(form, id.to_owned())) {
            None => false,
            Some(true) => !self.permissions_lane.known,
            Some(false) => !index.values().any(|ids| ids.contains(id)),
        }
    }

    pub fn reply_permission(&mut self, id: String, decision: &str) -> bool {
        let Some(permission) = self.permissions.iter().find(|p| p.id == id) else {
            return false;
        };
        if !self.can_reply_permission(permission, decision) {
            return false;
        }
        let target_session = (!permission.session_id.is_empty()
            && !self.handle.session_id.is_empty()
            && permission.session_id != self.handle.session_id)
            .then(|| permission.session_id.clone());
        let review = if decision == "reject" {
            None
        } else {
            Some(permission.review())
        };
        let message = if decision == "reject" {
            self.reasons
                .get(&id)
                .map(|v| v.text.clone())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let acted_id = id.clone();
        let action = Action::Permission(id, decision.into(), message, review, target_session);
        let generation = self.permissions_lane.generation.wrapping_add(1);
        let started = codenomad_client::stream::pending_observation();
        let sender = self
            .handle
            .permission_mutations
            .as_ref()
            .unwrap_or(&self.handle.permissions);
        if sender
            .try_send(PendingJob::Act(action, generation))
            .is_err()
        {
            return false;
        }
        self.pending_permission_mutation_id = Some(acted_id.clone());
        self.permissions_lane.generation = generation;
        self.permissions_lane.started = started;
        self.purge_permission_detail(Some(&acted_id), permission_diff::DetailPurge::Guarded);
        self.attention.invalidate_kind(0);
        self.permissions_lane.busy = true;
        self.permissions_lane.hint_during_job = false;
        self.permissions_lane.error = false;
        self.sync_error();
        true
    }
    pub fn answer_form(&mut self, id: &str) {
        self.reconcile_custom_focus();
        if let Some(form) = self.forms.iter().find(|f| f.id == id) {
            if let Ok((answer, deferred)) = agent_forms::answer_with_deferred(form, &self.drafts) {
                let fields = form.fields.clone();
                if !self.forms_locked() {
                    self.pending_field_rejection = None;
                    self.pending_deferred_submission = (!deferred.is_empty()).then(|| {
                        Box::new(PendingDeferredSubmission {
                            form_id: id.to_string(),
                            submitted_fields: fields.clone(),
                            deferred_fields: deferred,
                        })
                    });
                }
                self.act(Action::Answer(
                    id.into(),
                    answer,
                    fields,
                    form.owner.clone(),
                    form.kind,
                ))
            }
        }
    }
    pub fn cancel_form(&mut self, id: String) {
        if let Some(owner) = self
            .forms
            .iter()
            .find(|f| f.id == id)
            .map(|f| f.owner.clone())
        {
            self.pending_deferred_submission = None;
            self.pending_field_rejection = None;
            self.act(Action::Cancel(id, owner));
        }
    }
    pub(super) fn choose_form_option(
        &mut self,
        form_id: &str,
        field_key: &str,
        value: &str,
    ) -> bool {
        if self.forms_mutating() {
            return false;
        }
        self.note_question_interaction(form_id);
        let Some(d) = self
            .drafts
            .get_mut(&(form_id.to_owned(), field_key.to_owned()))
        else {
            return false;
        };
        d.choose_option(value);
        true
    }

    pub(super) fn toggle_multiselect_option(
        &mut self,
        form_id: &str,
        field_key: &str,
        value: &str,
        preserved_custom: bool,
    ) -> bool {
        if self.forms_mutating() {
            return false;
        }
        let toggled = agent_forms::toggle_multiselect_option(
            &self.forms,
            &mut self.drafts,
            &(form_id.to_owned(), field_key.to_owned()),
            value,
            preserved_custom,
        );
        if toggled {
            self.note_question_interaction(form_id);
        }
        toggled
    }

    pub(crate) fn reconcile_custom_focus(&mut self) -> bool {
        agent_forms::reconcile_custom_focus(&self.forms, &mut self.drafts)
    }
    pub(super) fn clear_form_editor_focus(&mut self) {
        for draft in self.drafts.values_mut() {
            draft.edit.focused = false;
            draft.custom.focused = false;
            draft.custom_was_focused = false;
        }
    }

    pub(super) fn dispatch_session_job(&mut self, job: Job) -> bool {
        if self.model_locked() || self.handle.jobs.try_send(job).is_err() {
            return false;
        }
        self.busy = true;
        self.session_error = false;
        self.sync_error();
        true
    }

    pub(super) fn act(&mut self, action: Action) {
        match action {
            Action::Model(_) | Action::Agent(_) | Action::AgentModel(_, _) => {
                self.dispatch_session_job(Job::Act(action, self.model_generation));
            }
            Action::Permission(..) => {}
            Action::Answer(_, _, _, _, _) | Action::Cancel(_, _) => {
                let (Action::Answer(id, ..) | Action::Cancel(id, _)) = &action else {
                    return;
                };
                if self.forms_locked() || self.awaits_read(true, id) {
                    return;
                }
                let (settled_id, owner) = match &action {
                    Action::Answer(id, _, _, owner, _) | Action::Cancel(id, owner) => {
                        (Some(id.clone()), Some(owner.clone()))
                    }
                    _ => (None, None),
                };
                let generation = self.forms_lane.bump();
                let started = codenomad_client::stream::pending_observation();
                let target = self
                    .handle
                    .form_mutations
                    .as_ref()
                    .unwrap_or(&self.handle.forms);
                if target.try_send(PendingJob::Act(action, generation)).is_ok() {
                    self.reset_forms_followup();
                    self.attention.invalidate_kind(1);
                    self.clear_form_editor_focus();
                    self.pending_form_mutation_id = settled_id;
                    self.pending_form_mutation_owner = owner;
                    self.forms_lane.busy = true;
                    self.forms_lane.started = started;
                    self.forms_lane.hint_during_job = false;
                    self.forms_lane.error = false;
                    self.sync_error();
                } else {
                    self.pending_form_mutation_id = None;
                    self.pending_form_mutation_owner = None;
                    self.pending_deferred_submission = None;
                }
            }
        }
    }
    pub fn stop(&mut self) {
        if !self.scope_missing && !self.stopping && self.handle.stop.try_send(()).is_ok() {
            self.stopping = true;
            self.stop_error = false;
            self.sync_error();
        }
    }

    pub(crate) fn notice_request(&mut self, form: bool, id: String) {
        self.attention.request(form, id);
        if form {
            self.forms_lane.hint_during_job |= self.forms_lane.reading || self.forms_lane.busy;
            self.refresh_forms();
        } else {
            self.permissions_lane.hint_during_job |=
                self.permissions_lane.reading || self.permissions_lane.busy;
            self.refresh_permissions();
        }
        if !self.known {
            self.refresh_session(false);
        }
    }

    pub(crate) fn resolve_request(&mut self, form: bool, id: &str) {
        self.attention.resolve_request(form, id);
        self.refresh_settled_request(form, id);
    }

    pub(crate) fn refresh_settled_request(&mut self, form: bool, id: &str) {
        let mutation_pending = if form {
            self.forms_lane.mutation_pending()
        } else {
            self.permissions_lane.mutation_pending()
        };
        if mutation_pending {
            self.settled_requests.record(form, id);
        } else {
            self.forget_pending_request(form, id);
        }
        if form {
            self.refresh_forms();
        } else {
            self.refresh_permissions();
        }
    }

    pub(crate) fn resolve_external_request(&mut self, form: bool, id: &str) {
        self.forget_pending_request(form, id);
        self.refresh_external_requests();
    }

    pub(super) fn forget_pending_request(&mut self, form: bool, id: &str) {
        self.settled_requests.record(form, id);
        if self
            .mission_question
            .as_ref()
            .is_some_and(|question| question.form == form && question.id == id)
        {
            self.mission_question = None;
        }
        let mut removed_any = false;
        self.forget_rendered_request(form, id);
        if form {
            let before = self.forms.len();
            self.forms.retain(|f| f.id != id);
            removed_any |= self.forms.len() != before;
            self.drafts.retain(|(form_id, _), _| form_id != id);
            self.external_form_ids.retain(|_, ids| {
                removed_any |= ids.remove(id);
                !ids.is_empty()
            });
        } else {
            let before = self.permissions.len();
            self.permissions.retain(|p| p.id != id);
            removed_any |= self.permissions.len() != before;
            self.external_permission_ids.retain(|_, ids| {
                removed_any |= ids.remove(id);
                !ids.is_empty()
            });
            self.reasons.remove(id);
            self.permission_reviews.remove(id);
            if self.permission_detail_loaded.as_deref() == Some(id) {
                self.permission_detail_loaded = None;
            }
            if self
                .permission_detail_job
                .as_deref()
                .is_some_and(|job| job.target.id == id)
            {
                self.permission_detail_job = None;
            }
            if self.permission_detail_failed.as_deref() == Some(id) {
                self.permission_detail_failed = None;
            }
        }
        if removed_any {
            self.pending_mutation_rev = self.pending_mutation_rev.wrapping_add(1);
        }
        self.reconcile_selected();
    }

    pub(super) fn reconcile_selected(&mut self) {
        let ids = self.ids();
        if ids.is_empty() {
            self.unload_selected_permission_detail();
            self.set_dock_collapsed(false);
            self.selected_explicit = false;
            self.selected.clear();
            return;
        }
        let own_first = self
            .permissions
            .iter()
            .find(|p| self.is_own_permission(p))
            .map(|p| p.id.clone())
            .or_else(|| {
                self.forms
                    .iter()
                    .find(|f| self.is_own_form(f))
                    .map(|f| f.id.clone())
            });
        let in_scope_first =
            own_first.or_else(|| ids.iter().find(|id| !self.is_external_request(id)).cloned());
        if ids.contains(&self.selected) {
            if self.selected_explicit
                || !self.is_external_request(&self.selected)
                || in_scope_first.is_none()
            {
                return;
            }
        }
        let next = in_scope_first
            .or_else(|| ids.first().cloned())
            .unwrap_or_default();
        self.unload_selected_permission_detail();
        let external = self.is_external_request(&next);
        self.selected_explicit = false;
        self.selected = next;
        self.set_dock_collapsed(external);
        self.request_permission_detail();
    }
}
