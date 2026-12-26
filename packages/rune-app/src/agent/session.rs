#[cfg(any(target_arch = "wasm32", test))]
use super::NEXT_AGENT_INSTANCE_ID;
use super::{CatalogJob, Handle, Job, Ui, worker::start_with_catalog};
#[cfg(test)]
use crate::agent_api::{Form, FormsSnapshot};
use crate::{
    agent_api::{Action, Snapshot},
    backend::Backend,
};
use codenomad_client::{Receiver, bounded};

impl Ui {
    pub(crate) fn mark_offline(&mut self) {
        self.online = false;
        self.permissions_lane.known = false;
        self.forms_lane.known = false;
        self.permission_detail_job = None;
        self.purge_permission_detail(None, super::permission_diff::DetailPurge::Guarded);
        self.sync_pending_known();
    }

    pub(crate) fn is_reading(&self) -> bool {
        self.reading
    }

    #[cfg(test)]
    pub(crate) fn test_refresh_state(&self) -> (bool, bool, u64, u64) {
        (
            self.reading,
            self.trailing.is_some(),
            self.permissions_lane.generation,
            self.forms_lane.generation,
        )
    }

    #[cfg(test)]
    pub(crate) fn test_finish_session_read(&mut self, known: bool, running: bool) {
        self.reading = false;
        self.trailing = None;
        self.known = known;
        self.running = running;
    }

    pub(crate) fn is_scope_missing(&self) -> bool {
        self.scope_missing
    }

    pub(crate) fn mark_scope_missing(&mut self) {
        self.purge_permission_detail(None, super::permission_diff::DetailPurge::All);
        self.permission_reviews.clear();
        self.permission_detail_job = None;
        self.permission_detail_loaded = None;
        self.permission_detail_failed = None;
        self.reconcile_permission_session = None;
        self.pending_permission_mutation_id = None;
        self.model_pick = false;
        self.departed_model_pick = false;
        self.scope_missing = true;
        self.online = false;
        self.known = false;
        self.trailing = None;
        self.catalog_trailing = None;
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        self.session_error = false;
        self.session_read_failed = false;
        self.catalog_error = false;
        self.stop_error = false;
        self.permissions_lane.settle_read(true);
        self.forms_lane.settle_read(true);
        self.permissions_lane.bump();
        self.permissions_lane.known = false;
        self.permissions_lane.reconciling = false;
        self.permissions_lane.trailing = false;
        self.permissions_lane.error = false;
        self.forms_lane.bump();
        self.forms_lane.known = false;
        self.forms_lane.reconciling = false;
        self.forms_lane.trailing = false;
        self.forms_lane.error = false;
        self.session_forms_reading = false;
        self.session_forms_trailing = false;
        self.forms_mutation_reading = false;
        self.pending_form_mutation_id = None;
        self.pending_form_mutation_owner = None;
        self.reconcile_form_owner = None;
        self.reset_forms_followup();
        self.reset_recovery_retries();
        self.pending_deferred_submission = None;
        self.pending_field_rejection = None;
        self.attention.disconnected();
        self.sync_error();
        self.sync_pending_known();
    }

    pub(crate) fn workspace_stopped(&mut self, workspace_id: &str) -> bool {
        if self.handle.workspace_id.as_deref() == Some(workspace_id) {
            self.mark_scope_missing();
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(crate) fn mark_pending_known(&mut self) {
        self.permissions_lane.known = true;
        self.forms_lane.known = true;
        self.sync_pending_known();
    }

    #[cfg(test)]
    pub(crate) fn test_apply_forms(&mut self, forms: Vec<Form>) {
        self.apply_forms(Some(FormsSnapshot::complete(forms)), None);
    }

    #[cfg(test)]
    pub(crate) fn test_mark_ready(&mut self) {
        self.reading = false;
        self.known = true;
        self.online = true;
        self.mark_pending_known();
    }

    // Both renewal paths discard the queues. Keep only the placement needed to
    // reconcile edits, including reasons whose rows will disappear with the dock.
    fn retain_edit_provenance(&mut self) {
        self.drafts.retain(|_, draft| draft.is_dirty());
        self.reasons.retain(|_, edit| !edit.text.is_empty());
        self.restored_reason_owners
            .retain(|id, _| self.reasons.contains_key(id));
        for permission in &self.permissions {
            if self.reasons.contains_key(&permission.id) {
                self.restored_reason_owners.insert(
                    permission.id.clone(),
                    permission.target_session(&self.handle.session_id).into(),
                );
            }
        }
        let fields: std::collections::HashSet<_> = self.drafts.keys().map(|(id, _)| id).collect();
        self.external_request_dirs
            .retain(|id, _| fields.contains(id) || self.reasons.contains_key(id));
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn rebind(&mut self, handle: Handle) {
        self.retain_edit_provenance();
        self.permissions.clear();
        self.forms.clear();
        self.permission_reviews.clear();
        self.permission_detail_job = None;
        self.permission_detail_loaded = None;
        self.permission_detail_failed = None;
        self.reconcile_permission_session = None;
        self.pending_permission_mutation_id = None;
        self.handle = Box::new(handle);
        self.reused_catalog_results = None;
        self.skip_initial_catalog_refresh = false;
        self.models.clear();
        self.agents.clear();
        self.provider_names.clear();
        self.models_directory = None;
        self.agents_directory = None;
        self.providers_directory = None;
        self.current = None;
        self.model_pick = false;
        self.departed_model_pick = false;
        self.current_agent = None;
        self.is_child = false;
        self.directory = None;
        self.reading = false;
        self.catalog_reading = false;
        self.agents_reading = false;
        self.providers_reading = false;
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        self.catalog_directory = None;
        self.permissions_lane.reset();
        self.forms_lane.reset();
        self.settled_requests = Box::default();
        self.external_permissions_complete = false;
        self.permission_owner_rev = 0;
        self.external_permissions_complete_rev = 0;
        self.forms_complete_rev = 0;
        self.own_permissions_rev = 0;
        self.own_forms_rev = 0;
        self.external_requests_rev = 0;
        self.pending_mutation_rev = 0;
        self.external_observations.clear();
        self.session_marker_refresh.set(false);
        self.external_form_ids.clear();
        self.external_form_ids_known = false;
        self.external_permission_ids.clear();
        self.external_permission_ids_known = false;
        self.forms_dir_coverage.clear();
        self.forms_session_coverage.clear();
        self.external_perms_dir_coverage.clear();
        self.instance_id =
            NEXT_AGENT_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.descendant_sessions.clear();
        self.descendants_stamp = None;
        self.selected.clear();
        self.selected_explicit = false;
        self.dock_collapsed = false;
        self.clear_form_editor_focus();
        self.session_forms_reading = false;
        self.session_forms_trailing = false;
        self.session_forms_started = 0;
        self.forms_mutation_reading = false;
        self.pending_form_mutation_id = None;
        self.pending_form_mutation_owner = None;
        self.reconcile_form_owner = None;
        self.pending_deferred_submission = None;
        self.pending_field_rejection = None;
        self.activity_during_job = false;
        self.usage_during_job = false;
        self.trailing = None;
        self.catalog_trailing = None;
        self.busy = false;
        self.stopping = false;
        self.session_error = false;
        self.catalog_error = false;
        self.stop_error = false;
        self.sync_error();
        self.running = false;
        self.known = false;
        self.reset_recovery_retries();
        self.sync_pending_known();
        self.online = false;
        self.scope_missing = false;
        self.refresh(true);
    }
    pub(crate) fn uses_connection(&self, backend: &Backend) -> bool {
        self.handle
            .connection
            .as_ref()
            .is_none_or(|previous| previous.same_connection(&backend.client))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_local_backend(&self) -> Option<bool> {
        self.handle
            .connection
            .as_ref()
            .map(codenomad_client::http::Http::is_local_endpoint)
    }

    /// `same_conversation` keeps the pending requests on screen, with what is being typed in
    /// them, until they are read again; no reply leaves before that read.
    pub(crate) fn reauthenticate(&mut self, handle: Handle, same_conversation: bool) {
        let mut replacement = Self::new(handle);
        if same_conversation {
            replacement.forms = std::mem::take(&mut self.forms);
            replacement.permissions = std::mem::take(&mut self.permissions);
            replacement.selected = std::mem::take(&mut self.selected);
            replacement.dock_collapsed = self.dock_collapsed;
            // An open model picker keeps what is typed and listed until the new read.
            replacement.picker = self.picker;
            replacement.search = std::mem::take(&mut self.search);
            replacement.models = std::mem::take(&mut self.models);
            replacement.agents = std::mem::take(&mut self.agents);
            replacement.provider_names = std::mem::take(&mut self.provider_names);
            replacement.lists_kept = self.catalog_directory.take().or(self.lists_kept.take());
            replacement.mark_unread();
        } else {
            self.retain_edit_provenance();
        }
        replacement.drafts = std::mem::take(&mut self.drafts);
        replacement.reasons = std::mem::take(&mut self.reasons);
        replacement.external_request_dirs = std::mem::take(&mut self.external_request_dirs);
        replacement.restored_reason_owners = std::mem::take(&mut self.restored_reason_owners);
        replacement.settled_requests = std::mem::take(&mut self.settled_requests);
        std::mem::swap(&mut replacement.attention, &mut self.attention);
        *self = replacement;
    }

    pub(crate) fn switch_session(&mut self, backend: Backend, wake: rune::Waker) {
        let handle = start_with_catalog(backend, wake, Some(self.handle.catalog.clone()));
        let mut next = Self::new_session(handle, false);
        next.reused_catalog_results = self
            .reused_catalog_results
            .take()
            .or_else(|| Some(self.handle.results.clone()));
        next.skip_initial_catalog_refresh = true;
        next.models = std::mem::take(&mut self.models);
        next.agents = std::mem::take(&mut self.agents);
        next.provider_names = std::mem::take(&mut self.provider_names);
        next.catalog_directory = self.catalog_directory.take();
        next.models_directory = self.models_directory.take();
        next.agents_directory = self.agents_directory.take();
        next.providers_directory = self.providers_directory.take();
        next.catalog_generation = self.catalog_generation;
        next.catalog_reading = self.catalog_reading;
        next.agents_reading = self.agents_reading;
        next.providers_reading = self.providers_reading;
        next.catalog_trailing = self.catalog_trailing.take();
        next.agents_eager_scope = self.agents_eager_scope.take();
        next.agents_eager_done = self.agents_eager_done;
        next.agents_eager_attempts = self.agents_eager_attempts;
        next.agents_eager_failed = self.agents_eager_failed;
        next.agents_eager_retry_at = self.agents_eager_retry_at.take();
        next.catalog_error = self.catalog_error;
        next.catalog_owed = self.catalog_owed;
        next.sync_error();
        *self = next;
    }

    pub(crate) fn stream_opened(&mut self) {
        let was_online = self.online;
        self.online = true;
        self.reset_recovery_retries();
        let refresh_catalog =
            !std::mem::take(&mut self.skip_initial_catalog_refresh) && !was_online;
        self.refresh(refresh_catalog);
    }

    pub(crate) fn close_picker(&mut self) {
        self.picker = false;
        *self.search = rune::edit::TextEdit::default();
    }

    pub fn toggle_picker(&mut self) {
        self.picker = !self.picker;
        *self.search = rune::edit::TextEdit::default();
        if self.picker {
            self.request_providers();
            self.refresh(true)
        }
    }
    pub fn refresh_controls(&mut self) {
        self.session_error = false;
        self.session_read_failed = false;
        self.permissions_lane.error = false;
        self.permissions_lane.settle_read(true);
        self.invalidate_permission_detail(None);
        self.forms_lane.error = false;
        self.forms_lane.settle_read(true);
        self.catalog_error = false;
        self.stop_error = false;
        self.agents_directory = None;
        self.providers_directory = None;
        self.reset_recovery_retries();
        self.sync_error();
        self.refresh(true)
    }

    pub(super) fn reset_recovery_retries(&mut self) {
        self.session_retry_attempts = 0;
        self.session_retry_at = None;
        self.reconcile_retry_attempts = 0;
        self.reconcile_retry_at = None;
        // A failed read keeps its flag until a read succeeds, with a fresh retry budget.
        for lane in [&mut self.permissions_lane, &mut self.forms_lane] {
            lane.read_retry_attempts = 0;
            lane.read_retry_at = None;
        }
    }

    pub(crate) fn poll_recovery_reads(&mut self, now: f64, tx: &mut rune::Tx) {
        if self.scope_missing || !self.online {
            return;
        }
        let needs_session = !self.known || self.model_pick_pending() || self.session_read_failed;
        if !needs_session {
            self.session_retry_attempts = 0;
            self.session_retry_at = None;
        } else if !self.reading
            && !self.busy
            && self.trailing.is_none()
            && self.session_retry_attempts < MAX_RECOVERY_ATTEMPTS
        {
            let delay = (BASE_DELAY_SECS * (1u32 << self.session_retry_attempts.min(3)) as f64)
                .min(MAX_DELAY_SECS);
            let retry_at = *self.session_retry_at.get_or_insert(now + delay);
            if now < retry_at {
                tx.wake_at(retry_at);
            } else {
                self.session_retry_at = None;
                self.session_retry_attempts = self.session_retry_attempts.saturating_add(1);
                self.refresh_session(false);
            }
        }
        let needs_perm = self.permissions_lane.reconciling
            && !self.permissions_lane.reading
            && !self.permissions_lane.busy
            && !self.permissions_lane.trailing;
        let needs_form = self.forms_lane.reconciling
            && !self.forms_lane.reading
            && !self.forms_lane.busy
            && !self.forms_mutation_reading
            && !self.forms_lane.trailing
            && !self.session_forms_reading;
        if !self.permissions_lane.reconciling && !self.forms_lane.reconciling {
            self.reconcile_retry_attempts = 0;
            self.reconcile_retry_at = None;
        } else if (needs_perm || needs_form)
            && self.reconcile_retry_attempts < MAX_RECOVERY_ATTEMPTS
        {
            let delay = (BASE_DELAY_SECS * (1u32 << self.reconcile_retry_attempts.min(3)) as f64)
                .min(MAX_DELAY_SECS);
            let retry_at = *self.reconcile_retry_at.get_or_insert(now + delay);
            if now < retry_at {
                tx.wake_at(retry_at);
            } else {
                self.reconcile_retry_at = None;
                self.reconcile_retry_attempts = self.reconcile_retry_attempts.saturating_add(1);
                if needs_perm {
                    self.dispatch_permissions_read(self.permissions_lane.generation);
                }
                if needs_form {
                    self.dispatch_session_forms_read(self.forms_lane.generation);
                    self.queue_forms_read(self.forms_lane.generation);
                }
            }
        } else if self.reconcile_retry_attempts >= MAX_RECOVERY_ATTEMPTS {
            if needs_perm && self.reconcile_permission_session.is_some() {
                // Bounded fallback: after MAX_RECOVERY_ATTEMPTS failed external owner reads,
                // release the external-permission lock back to dev's active-session read path
                // so an unreachable or moved external session never locks the app forever.
                self.reconcile_permission_session = None;
                self.permissions_lane.reconciling = false;
                self.dispatch_permissions_read(self.permissions_lane.generation);
                self.refresh_forms();
            }
            if needs_form && self.reconcile_form_owner.is_some() {
                // Bounded fallback: after MAX_RECOVERY_ATTEMPTS failed targeted owner reads,
                // release the external-form lock (keeping the form visible as pending and the
                // error shown) so a persistently failing or truncated scope never locks forever.
                self.reconcile_form_owner = None;
                self.forms_lane.reconciling = false;
                if self.forms_lane.known && !self.session_forms_reading {
                    self.confirmed_forms_generation = self.forms_lane.generation;
                }
                self.queue_forms_read(self.forms_lane.generation);
            }
            if !self.permissions_lane.reconciling && !self.forms_lane.reconciling {
                self.reconcile_retry_attempts = 0;
                self.reconcile_retry_at = None;
            }
        }
        // A failed plain read retries on its own budget; it locks nothing meanwhile.
        let lane = &mut self.permissions_lane;
        if !lane.reconciling
            && !lane.reading
            && !lane.busy
            && !lane.trailing
            && read_retry_due(lane, now, tx)
        {
            self.dispatch_permissions_read(self.permissions_lane.generation);
        }
        let idle_forms = !self.session_forms_reading && !self.forms_mutation_reading;
        let lane = &mut self.forms_lane;
        if idle_forms && !lane.reconciling && !lane.busy && read_retry_due(lane, now, tx) {
            self.dispatch_session_forms_read(self.forms_lane.generation);
        }
    }
    fn can_choose_model(&self, reference: &serde_json::Value) -> bool {
        !self.model_locked()
            && self
                .models
                .iter()
                .any(|model| &model.reference == reference)
    }

    pub fn choose_model(&mut self, reference: serde_json::Value) {
        if !self.can_choose_model(&reference) {
            return;
        }
        self.act(Action::Model(reference));
        self.close_picker();
    }

    pub(crate) fn pick_model(&mut self, reference: serde_json::Value) -> Option<Receiver<bool>> {
        if !self.can_choose_model(&reference) {
            return None;
        }
        let (receipt, result) = bounded(1);
        if !self.dispatch_session_job(Job::PickModel(reference, self.model_generation, receipt)) {
            return None;
        }
        self.model_pick = true;
        Some(result)
    }

    pub(crate) fn model_pick_pending(&self) -> bool {
        self.model_pick
            && (self.busy
                || self.reading
                || self.model_generation != self.confirmed_model_generation)
    }

    pub(crate) fn observe_departed_model_pick(&mut self, waiting: bool) -> bool {
        let next = waiting && !self.model_pick;
        if self.departed_model_pick == next {
            return false;
        }
        self.departed_model_pick = next;
        if !next {
            self.refresh_session(false);
            self.model_pick = true;
        }
        true
    }
    pub fn selectable_agents_for(
        &self,
        is_child: bool,
    ) -> Vec<&codenomad_client::prompt_catalogue::Named> {
        let current = self
            .current_agent
            .as_deref()
            .map(|value| codenomad_client::prompt_catalogue::resolve_agent_id(&self.agents, value));
        self.agents
            .iter()
            .filter(|entry| is_child || entry.primary || current == Some(entry.id.as_str()))
            .collect()
    }
    pub fn selectable_agents(&self) -> Vec<&codenomad_client::prompt_catalogue::Named> {
        self.selectable_agents_for(self.is_child)
    }
    pub fn choose_agent_with_model(&mut self, id: String, model: Option<serde_json::Value>) {
        if self.model_locked() || self.agents_unread() {
            return;
        }
        if !self.selectable_agents().iter().any(|entry| entry.id == id) {
            return;
        }
        if self.current_agent.as_deref() == Some(id.as_str()) {
            return;
        }
        let valid_model =
            model.filter(|reference| self.models.iter().any(|m| &m.reference == reference));
        match valid_model {
            Some(reference) => {
                self.act(Action::AgentModel(id, reference));
            }
            None => self.act(Action::Agent(id)),
        }
    }

    pub(super) fn dispatch_catalog_read(&mut self, directory: String, generation: u64) {
        match self
            .handle
            .catalog
            .try_send(CatalogJob::Models(directory, generation))
        {
            Ok(()) => self.catalog_reading = true,
            Err(error) if error.is_full() => {
                if let CatalogJob::Models(directory, _) = error.into_inner() {
                    self.catalog_trailing = Some(directory);
                }
            }
            Err(_) => {}
        }
    }
    pub(crate) fn request_agents_once(&mut self, now: f64, tx: &mut rune::Tx) {
        const MAX_EAGER_AGENT_ATTEMPTS: u8 = 3;
        const EAGER_RETRY_DELAY_SECS: f64 = 1.5;

        if self.scope_missing || !self.online || self.agents_reading {
            return;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            return;
        };
        let key = (directory, self.catalog_generation);
        if self.agents_eager_scope.as_ref() != Some(&key) {
            self.agents_eager_scope = Some(key);
            self.agents_eager_done = false;
            self.agents_eager_attempts = 0;
            self.agents_eager_failed = false;
            self.agents_eager_retry_at = None;
        }
        if self.agents_eager_done || self.agents_eager_attempts >= MAX_EAGER_AGENT_ATTEMPTS {
            return;
        }
        if self.agents_eager_failed {
            let retry_at = *self
                .agents_eager_retry_at
                .get_or_insert(now + EAGER_RETRY_DELAY_SECS);
            if now < retry_at {
                tx.wake_after(std::time::Duration::from_secs_f64(
                    (retry_at - now).max(0.05),
                ));
                return;
            }
            self.agents_eager_failed = false;
            self.agents_eager_retry_at = None;
        }
        if self.try_request_agents() {
            self.agents_eager_done = true;
            self.agents_eager_attempts = self.agents_eager_attempts.saturating_add(1);
        }
    }

    pub fn request_agents(&mut self) {
        let _ = self.try_request_agents();
    }

    /// The agents changed; `listed` is a new list of them when another reader has one. The shown
    /// list stays until its replacement, and the session keeps its agent. `false`: ask again later.
    pub(crate) fn agents_changed(
        &mut self,
        listed: Option<(&str, Vec<codenomad_client::prompt_catalogue::Named>)>,
    ) -> bool {
        // A read under way may predate the change: ask again after its reply.
        if self.agents_reading {
            return false;
        }
        if let Some((directory, agents)) = listed
            && self.catalog_directory.as_deref() == Some(directory)
        {
            self.agents = agents;
            self.agents_directory = Some(directory.to_owned());
            return true;
        }
        // Never listed: the selector reads when it opens.
        if self.agents.is_empty() && self.agents_directory.is_none() {
            return true;
        }
        self.agents_directory = None;
        self.try_request_agents() || self.scope_missing || !self.online
    }

    pub(super) fn try_request_agents(&mut self) -> bool {
        if self.scope_missing || !self.online || self.agents_reading {
            return false;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            return false;
        };
        if self.agents_directory.as_deref() == Some(directory.as_str()) && !self.agents.is_empty() {
            return false;
        }
        if self
            .handle
            .catalog
            .try_send(CatalogJob::Agents(directory, self.catalog_generation))
            .is_ok()
        {
            self.agents_reading = true;
            return true;
        }
        false
    }
    pub fn request_providers(&mut self) {
        if self.scope_missing || !self.online || self.providers_reading {
            return;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            return;
        };
        if self.providers_directory.as_deref() == Some(directory.as_str())
            && !self.provider_names.is_empty()
        {
            return;
        }
        if self
            .handle
            .catalog
            .try_send(CatalogJob::Providers(directory, self.catalog_generation))
            .is_ok()
        {
            self.providers_reading = true;
        }
    }
    pub(super) fn refresh_catalog(&mut self, directory: String) {
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        self.catalog_directory = Some(directory.clone());
        if self.catalog_reading {
            self.catalog_trailing = Some(directory);
            return;
        }
        self.dispatch_catalog_read(directory, self.catalog_generation);
    }
    pub(super) fn sync_catalog_scope(
        &mut self,
        session_known: bool,
        catalog_dir: Option<String>,
        force_refresh: bool,
    ) {
        if !session_known {
            if force_refresh {
                self.catalog_owed = true;
                self.catalog_error = true;
                self.sync_error();
            }
            return;
        }
        let force_refresh = std::mem::take(&mut self.catalog_owed) || force_refresh;
        let dir_changed = self.catalog_directory != catalog_dir;
        // Lists kept through a reattachment stay until the new read replaces them, under their
        // own folder only.
        let kept = self.lists_kept.take();
        if kept.or_else(|| self.catalog_directory.clone()) != catalog_dir {
            self.models.clear();
            self.agents.clear();
            self.provider_names.clear();
            self.models_directory = None;
            self.agents_directory = None;
            self.providers_directory = None;
            self.catalog_generation = self.catalog_generation.wrapping_add(1);
            self.catalog_trailing = None;
            self.catalog_directory = catalog_dir.clone();
        }
        if let Some(dir) = catalog_dir {
            if force_refresh || dir_changed {
                self.refresh_catalog(dir);
            }
            if self.picker {
                self.request_providers();
            }
        } else if force_refresh {
            self.catalog_error = true;
            self.sync_error();
        }
    }

    pub(crate) fn refresh_usage_model(&mut self, generation: u64) {
        if generation != self.model_generation {
            self.model_generation = generation;
            self.refresh_session(false);
        }
    }

    pub(crate) fn usage_model(&self, generation: u64) -> Option<(&str, &serde_json::Value)> {
        (generation == self.confirmed_model_generation).then_some(())?;
        self.directory.as_deref().zip(self.current.as_ref())
    }

    pub(crate) fn observe_running(&mut self, running: bool) {
        let changed = self.running != running;
        let refresh = (!self.known && !(self.online && self.reading)) || changed;
        self.running = running;
        self.activity_during_job |= self.reading || self.busy;
        if refresh {
            self.refresh_session(false);
        }
    }

    pub(crate) fn observe_usage(&mut self, usage: crate::content::Usage) {
        self.usage = Some(usage);
        self.usage_during_job |= self.reading || self.busy;
    }

    pub(super) fn apply_session(&mut self, s: Snapshot, generation: u64) {
        let current_activity = !std::mem::take(&mut self.activity_during_job);
        let current_usage = !std::mem::take(&mut self.usage_during_job);
        if self.online {
            self.attention
                .observe_session(s.session_known, s.root_directory.as_deref());
        }
        if s.session_known {
            self.known = true;
            self.session_retry_attempts = 0;
            self.session_retry_at = None;
        }
        if generation == self.model_generation && s.session_known {
            self.directory = s.directory;
            if !self.busy && self.trailing.is_none() {
                self.model_pick = false;
            }
            self.current = s.current;
            self.current_agent = s.agent;
            self.is_child = s.is_child;
            self.confirmed_model_generation = generation;
        }
        if s.session_known {
            if current_usage {
                self.usage = s.usage;
            }
            if current_activity {
                self.running = s.running;
            }
        }
        if let Some(models) = s.models {
            self.models = models;
            self.models_directory = self.catalog_directory.clone();
        }
    }
}

const MAX_RECOVERY_ATTEMPTS: u8 = 5;
const BASE_DELAY_SECS: f64 = 1.0;
const MAX_DELAY_SECS: f64 = 8.0;

/// Whether a lane's failed plain read is due again, with the recovery backoff and budget.
fn read_retry_due(lane: &mut super::RequestLane, now: f64, tx: &mut rune::Tx) -> bool {
    if !lane.read_failed || lane.read_retry_attempts >= MAX_RECOVERY_ATTEMPTS {
        return false;
    }
    let delay =
        (BASE_DELAY_SECS * (1u32 << lane.read_retry_attempts.min(3)) as f64).min(MAX_DELAY_SECS);
    let retry_at = *lane.read_retry_at.get_or_insert(now + delay);
    if now < retry_at {
        tx.wake_at(retry_at);
        return false;
    }
    lane.read_retry_at = None;
    lane.read_retry_attempts += 1;
    true
}
