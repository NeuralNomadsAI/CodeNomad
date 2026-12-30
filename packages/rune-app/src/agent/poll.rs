use super::{Job, PermissionRecovery, Result, Ui, view};
#[cfg(test)]
use crate::agent_api::{FormsSnapshot, Snapshot};
use crate::agent_forms;

impl Ui {
    pub fn refresh(&mut self, catalog: bool) {
        self.refresh_session(catalog);
        self.refresh_permissions();
        self.refresh_forms();
    }
    pub(crate) fn refresh_session(&mut self, catalog: bool) {
        if self.scope_missing {
            return;
        }
        if self.reading || self.busy {
            self.trailing = Some(self.trailing.unwrap_or(false) || catalog);
            return;
        }
        match self
            .handle
            .jobs
            .try_send(Job::Read(catalog, self.model_generation))
        {
            Ok(()) => self.reading = true,
            Err(error) if error.is_full() => {
                self.trailing = Some(self.trailing.unwrap_or(false) || catalog);
            }
            Err(_) => {}
        }
    }

    #[cfg(test)]
    fn snapshot(&mut self, mut s: Snapshot, generation: u64) {
        let permissions = s.permissions.take();
        let forms = s.forms.take().map(FormsSnapshot::complete);
        self.apply_session(s, generation);
        self.apply_permissions(permissions);
        self.apply_forms(forms, None);
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if self.marker_refresh_pending() {
            let external = self.forms_lane.marker_refresh.take();
            let own = self.session_marker_refresh.take();
            let permissions = self.permissions_lane.marker_refresh.take();
            if self.online && !self.scope_missing {
                self.forms_lane.trailing |= external && !self.forms_lane.reading;
                self.session_forms_trailing |= own && !self.session_forms_reading;
                self.permissions_lane.trailing |= permissions && !self.permissions_lane.reading;
            }
        }
        loop {
            let result = self.handle.results.try_recv().ok().or_else(|| {
                let catalog = self.reused_catalog_results.as_ref()?;
                // This mailbox belonged to the departed session. Only directory-scoped replies
                // may cross the switch; old permission, form and model selections are discarded.
                while let Ok(result) = catalog.try_recv() {
                    if matches!(
                        result,
                        Result::Catalog(..) | Result::AgentCatalog(..) | Result::ProviderNames(..)
                    ) {
                        return Some(result);
                    }
                }
                None
            });
            let Some(result) = result else { break };
            match result {
                #[cfg(test)]
                Result::Read(s, catalog, generation) => {
                    self.reading = false;
                    self.permissions_lane.reading = false;
                    self.forms_lane.reading = false;
                    self.session_error |= !s.session_known;
                    self.permissions_lane.error |= s.permissions.is_none();
                    self.forms_lane.error |= s.forms.is_none();
                    self.catalog_error |= catalog && s.models.is_none();
                    self.sync_error();
                    self.snapshot(s, generation)
                }
                Result::Session(s, catalog_dir, catalog, generation) => {
                    self.reading = false;
                    if !self.scope_missing {
                        let session_known = s.session_known;
                        // A plain read settles its own failure (a session just created, the
                        // service still loading plugins); action errors stay in session_error.
                        self.session_read_failed = !session_known;
                        self.sync_error();
                        self.apply_session(s, generation);
                        self.sync_catalog_scope(session_known, catalog_dir, catalog);
                    }
                }
                Result::PermissionRead(permissions, generation) => {
                    self.permissions_lane.reading = false;
                    if !self.scope_missing && generation == self.permissions_lane.generation {
                        if permissions.is_some() && self.reconcile_permission_session.is_none() {
                            self.permissions_lane.reconciling = false;
                        }
                        self.permissions_lane.settle_read(permissions.is_some());
                        self.sync_error();
                        self.apply_permissions_with_settled(permissions, None);
                    }
                }
                Result::PermissionOwnerRead(
                    target_session,
                    own_permissions,
                    target_permissions,
                    generation,
                ) => {
                    self.permissions_lane.reading = false;
                    if !self.scope_missing && generation == self.permissions_lane.generation {
                        let own_ok = own_permissions.is_some();
                        self.permissions_lane.settle_read(own_ok);
                        self.apply_permissions_with_settled(own_permissions, None);
                        let confirmed =
                            self.reconcile_permission_session
                                .as_ref()
                                .is_some_and(|owner| {
                                    owner.session == target_session && owner.confirmed
                                });
                        self.reconcile_owner_read(target_session, target_permissions, confirmed);
                        self.permissions_lane.error = !own_ok || self.permissions_lane.reconciling;
                        self.sync_error();
                    }
                }
                Result::PermissionDetail(id, generation, request_id, detail) => {
                    self.apply_permission_detail(id, generation, request_id, detail);
                }
                Result::SessionForms(session_forms, generation) => {
                    self.session_forms_reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        self.forms_lane.known = session_forms.is_some();
                        self.sync_pending_known();
                        self.forms_lane.settle_read(session_forms.is_some());
                        self.sync_error();
                        if let Some(mut fresh_session) = session_forms {
                            if self.reconcile_form_owner.is_none() {
                                self.forms_lane.reconciling = false;
                                self.confirmed_forms_generation = self.forms_lane.generation;
                            }
                            let current_requests =
                                !std::mem::take(&mut self.forms_lane.hint_during_job);
                            fresh_session.retain(|f| !self.settled_requests.contains(true, &f.id));
                            let mut seen: std::collections::HashSet<String> =
                                fresh_session.iter().map(|f| f.id.clone()).collect();
                            self.drafts.retain(|(id, _), draft| {
                                !matches!(
                                    draft.owner.as_ref(),
                                    crate::agent_api::FormOwner::Session
                                ) || seen.contains(id)
                            });
                            for existing in &self.forms {
                                if fresh_session.len() >= 128 {
                                    break;
                                }
                                if !matches!(existing.owner, crate::agent_api::FormOwner::Session)
                                    && !self.settled_requests.contains(true, &existing.id)
                                    && seen.insert(existing.id.clone())
                                {
                                    fresh_session.push(existing.clone());
                                }
                            }
                            if self.online {
                                self.attention.observe_kind(
                                    1,
                                    fresh_session
                                        .iter()
                                        .filter(|f| {
                                            matches!(f.owner, crate::agent_api::FormOwner::Session)
                                        })
                                        .map(|f| f.id.clone()),
                                    current_requests,
                                );
                            }
                            self.forms = fresh_session;
                            agent_forms::seed_with_coverage(&self.forms, &mut self.drafts, false);
                            self.own_forms_rev = if self.session_forms_started == 0 {
                                codenomad_client::stream::pending_observation()
                            } else {
                                self.session_forms_started
                            };
                            self.reconcile_selected();
                            self.reconcile_mission_question(
                                true,
                                current_requests && self.forms_lane.known,
                            );
                        }
                    }
                }
                Result::GlobalForms(mut snapshot, generation) => {
                    self.forms_lane.reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        if snapshot.external_permissions_known
                            && self.forms_lane.started < self.permission_owner_rev
                        {
                            // A newer owner read superseded only the scan's permissions.
                            snapshot.external_permissions_known = false;
                            snapshot
                                .external_item_directories
                                .retain(|(id, _)| snapshot.forms.iter().any(|form| form.id == *id));
                            self.forms_lane.trailing = true;
                        }
                        if self.reconcile_form_owner.is_some()
                            && self.snapshot_covers_reconcile_form(&snapshot)
                        {
                            self.reconcile_form_owner = None;
                            self.forms_lane.reconciling = false;
                            if self.forms_lane.known && !self.session_forms_reading {
                                self.confirmed_forms_generation = self.forms_lane.generation;
                            }
                            self.sync_error();
                        }
                        self.apply_forms_with_authority(Some(snapshot), None, false);
                    }
                }
                Result::FormOwnerDeparture {
                    session,
                    generation,
                    mutation,
                } => {
                    if mutation {
                        self.forms_mutation_reading = false;
                    } else {
                        self.forms_lane.reading = false;
                    }
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        self.form_owner_departed(session);
                    }
                }
                Result::FormOwnerReconcile(forms, generation) => {
                    self.forms_lane.reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        if let Some(ref snapshot) = forms
                            && self.snapshot_covers_reconcile_form(snapshot)
                        {
                            self.reconcile_form_owner = None;
                            self.forms_lane.reconciling = false;
                            self.forms_lane.settle_read(true);
                            self.forms_lane.trailing = true;
                        } else {
                            self.forms_lane.error = true;
                        }
                        self.sync_error();
                        if forms.is_some() {
                            self.apply_forms(forms, None);
                        }
                    }
                }
                #[cfg(test)]
                Result::Forms(forms, generation) => {
                    // `forms_lane.reading` exclusively owns the background `handle.forms` worker,
                    // so every `Result::Forms` releases it even when superseded mid-reconciliation.
                    self.forms_lane.reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        if let Some(ref snapshot) = forms
                            && self.snapshot_covers_reconcile_form(snapshot)
                        {
                            self.reconcile_form_owner = None;
                            self.forms_lane.reconciling = false;
                        }
                        self.forms_lane.error |= forms.is_none();
                        self.sync_error();
                        self.apply_forms(forms, None);
                    }
                }
                Result::Catalog(models, directory, generation) => {
                    self.catalog_reading = false;
                    if !self.scope_missing
                        && generation == self.catalog_generation
                        && self.catalog_directory.as_deref() == Some(directory.as_str())
                    {
                        self.catalog_error = models.is_none();
                        self.sync_error();
                        if let Some(models) = models {
                            self.models = models;
                            self.models_directory = Some(directory);
                            self.catalog_retry_attempts = 0;
                            self.catalog_retry_at = None;
                            if self.picker {
                                self.request_providers();
                            }
                        }
                    }
                }
                Result::AgentCatalog(agents, directory, generation) => {
                    self.agents_reading = false;
                    if !self.scope_missing
                        && generation == self.catalog_generation
                        && self.catalog_directory.as_deref() == Some(directory.as_str())
                    {
                        if let Some(agents) = agents {
                            self.agents = agents;
                            self.agents_directory = Some(directory);
                            self.agents_eager_done = true;
                            self.agents_eager_failed = false;
                            self.agents_eager_retry_at = None;
                        } else {
                            // Transient read failure: reopen eager fetch for bounded deferred retry.
                            self.agents_eager_done = false;
                            self.agents_eager_failed = true;
                            self.agents_eager_retry_at = None;
                        }
                    }
                }
                Result::ProviderNames(names, directory, _generation) => {
                    self.providers_reading = false;
                    if !self.scope_missing
                        && self.catalog_directory.as_deref() == Some(directory.as_str())
                        && !names.is_empty()
                    {
                        self.provider_names = names;
                        self.providers_directory = Some(directory);
                    }
                }
                Result::Act(ok, s, catalog_dir, generation) => {
                    self.busy = false;
                    if !ok {
                        self.model_pick = false;
                    }
                    if !self.scope_missing {
                        let session_known = s.session_known;
                        self.session_error = !ok || !session_known;
                        self.sync_error();
                        self.apply_session(s, generation);
                        self.sync_catalog_scope(session_known, catalog_dir, false);
                    }
                }
                Result::PermissionReply(ok, external, own_permissions, generation) => {
                    self.permissions_lane.busy = false;
                    let acted_id = self.pending_permission_mutation_id.take();
                    if self.scope_missing {
                        self.permissions_lane.reconciling = false;
                        self.reconcile_permission_session = None;
                    } else {
                        let fresh = generation == self.permissions_lane.generation;
                        if !ok {
                            let target_id = external
                                .as_ref()
                                .map(|(id, _, _)| id.as_str())
                                .or(acted_id.as_deref());
                            self.invalidate_permission_detail(target_id);
                        }
                        if let Some((ext_id, target_session, target_permissions)) = external {
                            let settled_external = ok.then_some(ext_id.as_str());
                            let own_ok = own_permissions.is_some();
                            let target_ok = target_permissions.is_some();
                            self.permissions_lane.error = !ok || (fresh && !target_ok);
                            if fresh {
                                self.permissions_lane.settle_read(own_ok);
                                self.apply_permissions_with_settled(
                                    own_permissions,
                                    settled_external,
                                );
                                self.reconcile_owner_read(target_session, target_permissions, ok);
                            } else {
                                if let Some(id) = settled_external {
                                    self.forget_pending_request(false, id);
                                }
                                self.permissions_lane.reconciling = true;
                                self.permissions_lane.trailing = true;
                                self.reconcile_permission_session = Some(PermissionRecovery {
                                    session: target_session,
                                    confirmed: ok,
                                });
                            }
                            self.sync_error();
                            self.refresh_forms();
                        } else {
                            // A stream settlement during the mutation owns the locked
                            // dock row until its trailing read. Otherwise settle it now.
                            if ok
                                && let Some(id) = acted_id.as_deref()
                                && !self.settled_requests.contains(false, id)
                            {
                                self.forget_pending_request(false, id);
                            }
                            self.permissions_lane.error =
                                !ok || (fresh && own_permissions.is_none());
                            if fresh && own_permissions.is_some() {
                                self.permissions_lane.settle_read(true);
                            }
                            self.sync_error();
                            if fresh {
                                self.permissions_lane.reconciling = own_permissions.is_none();
                                if own_permissions.is_some() {
                                    self.reconcile_permission_session = None;
                                }
                                self.apply_permissions_with_settled(own_permissions, None);
                            } else {
                                self.permissions_lane.reconciling = true;
                                self.permissions_lane.trailing = true;
                            }
                        }
                    }
                }
                #[cfg(test)]
                Result::ActForm(outcome, settled_id, forms, generation) => {
                    self.handle_act_form_outcome(outcome, generation, false);
                    self.handle_act_form_snapshot(forms, settled_id.as_deref(), generation);
                }
                Result::ActFormOutcome(outcome, generation) => {
                    self.handle_act_form_outcome(outcome, generation, true);
                }
                Result::ActFormSnapshot(forms, generation) => {
                    self.handle_act_form_snapshot(forms, None, generation);
                }
                Result::Stop(ok) => {
                    self.stopping = false;
                    if !self.scope_missing {
                        self.stop_error = !ok;
                        self.sync_error();
                        self.refresh(false)
                    }
                }
                Result::VerifiedIdle(idle, inactive) => {
                    if !self.scope_missing {
                        self.attention
                            .confirm_idle(idle, inactive && self.online && !self.running);
                    }
                }
            }
            changed = true;
        }
        if !self.scope_missing {
            if !self.reading && !self.busy {
                if let Some(catalog) = self.trailing.take() {
                    self.refresh_session(catalog)
                } else if let Some((id, directory)) = self.attention.verify_idle() {
                    if let Err(error) = self.handle.jobs.try_send(Job::VerifyIdle(id, directory))
                        && error.is_full()
                        && let Job::VerifyIdle(id, _) = error.into_inner()
                    {
                        self.attention.requeue_verify_idle(&id);
                    }
                }
            }
            if !self.permissions_lane.reading
                && !self.permissions_lane.busy
                && std::mem::take(&mut self.permissions_lane.trailing)
            {
                self.dispatch_permissions_read(self.permissions_lane.generation);
            }
            if !self.session_forms_reading
                && !self.forms_lane.busy
                && !self.forms_mutation_reading
                && std::mem::take(&mut self.session_forms_trailing)
            {
                self.dispatch_session_forms_read(self.forms_lane.generation);
            }
            if !self.forms_lane.reading
                && !self.forms_lane.busy
                && !self.forms_mutation_reading
                && std::mem::take(&mut self.forms_lane.trailing)
            {
                self.dispatch_forms_read(self.forms_lane.generation);
            }
            if !self.catalog_reading
                && let Some(directory) = self.catalog_trailing.take()
            {
                self.dispatch_catalog_read(directory, self.catalog_generation);
            }
        }
        for draft in self.drafts.values_mut() {
            changed |= rune_theme_codenomad::form_controls::clamp_form_text_edit(&mut draft.edit);
            changed |= rune_theme_codenomad::form_controls::clamp_form_text_edit(&mut draft.custom);
        }
        for reason in self.reasons.values_mut() {
            changed |= rune_theme_codenomad::form_controls::clamp_text_edit_utf16(
                reason,
                view::PERMISSION_REJECT_REASON_MAX_LENGTH,
            );
        }
        self.request_permission_detail();
        changed
    }
}
