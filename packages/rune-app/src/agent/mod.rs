//! Session-owned controls. Session, permissions, forms, model catalogue and stop use separate HTTP lanes.
mod actions;
mod catalog;
mod dock_keys;
mod drafts;
mod focus;
pub(crate) mod form_view;
#[cfg(test)]
mod form_view_tests;
#[cfg(test)]
mod form_work;
pub(crate) mod forms;
mod forms_sync;
mod permission_diff;
mod permissions_sync;
mod poll;
mod question_keys;
#[cfg(test)]
mod reauthentication_tests;
mod session;
#[cfg(test)]
mod shortcut_tests;
mod string_constraints;
mod worker;
#[cfg(test)]
use crate::agent_api::PermissionDiff;
#[cfg(test)]
use codenomad_client::bounded;
pub(crate) use drafts::SavedDrafts;
pub use focus::navigation_blocked;
pub(crate) use focus::{
    focused_control_key, focused_field_edit, focused_field_key, focused_form_editor_utf16,
};
pub use worker::{Handle, start};
#[cfg(test)]
mod external_form_reconcile_tests;
#[cfg(test)]
mod form_reply_dedup_tests;
#[cfg(test)]
mod tests;
pub(crate) mod view;
#[cfg(test)]
mod viewport_tests;
use crate::{
    agent_api::{Action, Form, FormsSnapshot, Model, Permission, PermissionList, Snapshot},
    agent_forms::{self, Drafts},
};
use codenomad_client::{Receiver, Sender};
use rune::edit::TextEdit;
pub(crate) enum Job {
    Read(bool, u64),
    Act(Action, u64),
    PickModel(serde_json::Value, u64, Sender<bool>),
    VerifyIdle(String, String),
}
enum PendingJob {
    Read(u64),
    ReadSession(String, u64),
    ReconcileFormOwner(crate::agent_api::FormOwner, u64),
    Act(Action, u64),
    PermissionDetail {
        target_session: Option<String>,
        id: String,
        generation: u64,
        request_id: u64,
        cancelled: Receiver<()>,
    },
}
enum CatalogJob {
    Models(String, u64),
    Agents(String, u64),
    Providers(String, u64),
}
type OwnerRead =
    Option<std::result::Result<PermissionList, codenomad_client::catalog::SessionAbsence>>;

enum Result {
    #[cfg(test)]
    Read(Snapshot, bool, u64),
    Session(Snapshot, Option<String>, bool, u64),
    PermissionRead(Option<PermissionList>, u64),
    PermissionOwnerRead(String, Option<PermissionList>, OwnerRead, u64),
    PermissionDetail(String, u64, u64, Option<Permission>),
    SessionForms(Option<Vec<Form>>, u64),
    GlobalForms(FormsSnapshot, u64),
    FormOwnerReconcile(Option<FormsSnapshot>, u64),
    FormOwnerDeparture {
        session: String,
        generation: u64,
        mutation: bool,
    },
    #[cfg(test)]
    Forms(Option<FormsSnapshot>, u64),
    Catalog(Option<Vec<Model>>, String, u64),
    AgentCatalog(
        Option<Vec<codenomad_client::prompt_catalogue::Named>>,
        String,
        u64,
    ),
    ProviderNames(std::collections::BTreeMap<String, String>, String, u64),
    Act(bool, Snapshot, Option<String>, u64),
    PermissionReply(
        bool,
        Option<(String, String, OwnerRead)>,
        Option<PermissionList>,
        u64,
    ),
    #[cfg(test)]
    ActForm(
        crate::agent_api::FormReplyOutcome,
        Option<String>,
        Option<FormsSnapshot>,
        u64,
    ),
    ActFormOutcome(crate::agent_api::FormReplyOutcome, u64),
    ActFormSnapshot(Option<FormsSnapshot>, u64),
    Stop(bool),
    VerifiedIdle(String, bool),
}
#[derive(Default)]
struct RequestLane {
    known: bool,
    truncated: bool,
    positive_rev: u64,
    owner_coverage: std::collections::HashMap<String, u64>,
    local_departures: std::collections::HashMap<String, u64>,
    reading: bool,
    busy: bool,
    reconciling: bool,
    trailing: bool,
    // The marker tracker also reads parked agents, through a shared reference.
    marker_refresh: std::cell::Cell<bool>,
    error: bool,
    /// The last plain read failed: shown with `error`, cleared by the next read, retried on its
    /// own (it locks nothing, unlike `reconciling` after an action).
    read_failed: bool,
    read_retry_attempts: u8,
    read_retry_at: Option<f64>,
    generation: u64,
    hint_during_job: bool,
    started: u64,
}
impl RequestLane {
    /// Records a plain read's outcome: a success clears the failure and its retries.
    fn settle_read(&mut self, ok: bool) {
        self.read_failed = !ok;
        if ok {
            self.read_retry_attempts = 0;
            self.read_retry_at = None;
        }
    }

    fn observation(&self) -> u64 {
        if self.started == 0 {
            codenomad_client::stream::pending_observation()
        } else {
            self.started
        }
    }

    fn locked(&self, online: bool) -> bool {
        self.busy || self.reading || self.reconciling || !self.known || !online
    }
    fn mutation_pending(&self) -> bool {
        self.busy || self.reconciling
    }
    #[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
    fn idle(&self) -> bool {
        !self.reading && !self.busy && !self.reconciling && !self.trailing
    }
    fn bump(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
    #[cfg(any(target_arch = "wasm32", test))]
    fn reset(&mut self) {
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            generation,
            ..Self::default()
        };
    }
}

fn record_dir_coverage(coverage: &mut Vec<(String, u64)>, dir: &str, rev: u64) {
    if let Some((_, stamp)) = coverage
        .iter_mut()
        .find(|(existing, _)| codenomad_client::same_server_path(existing, dir))
    {
        *stamp = (*stamp).max(rev);
    } else if coverage.len() < 4096 {
        coverage.push((dir.to_owned(), rev));
    }
}
#[derive(Default)]
pub(crate) struct SettledRequests {
    entries: std::collections::VecDeque<(bool, String)>,
    revision: u64,
}

impl SettledRequests {
    pub(crate) fn contains(&self, form: bool, id: &str) -> bool {
        self.entries
            .iter()
            .any(|(kind, key)| *kind == form && key == id)
    }

    pub(crate) fn record(&mut self, form: bool, id: &str) {
        if !self.contains(form, id) {
            if self.entries.len() == 512 {
                self.entries.pop_front();
            }
            self.entries.push_back((form, id.to_owned()));
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

pub struct Ui {
    handle: Box<Handle>,
    pub models: Vec<Model>,
    pub agents: Vec<codenomad_client::prompt_catalogue::Named>,
    pub current: Option<serde_json::Value>,
    model_pick: bool,
    departed_model_pick: bool,
    pub current_agent: Option<String>,
    pub is_child: bool,
    pub usage: Option<crate::content::Usage>,
    pub directory: Option<String>,
    model_generation: u64,
    confirmed_model_generation: u64,
    pub permissions: Vec<Permission>,
    permission_reviews: Box<std::collections::HashMap<String, permission_diff::Review>>,
    permission_detail_seq: u64,
    permission_detail_job: Option<Box<permission_diff::DetailJob>>,
    permission_detail_loaded: Option<String>,
    permission_detail_failed: Option<String>,
    reconcile_permission_session: Option<PermissionRecovery>,
    pending_permission_mutation_id: Option<String>,
    pub forms: Vec<Form>,
    settled_requests: Box<SettledRequests>,
    confirmed_forms_generation: u64,
    pub drafts: Drafts,
    pub reasons: std::collections::HashMap<String, TextEdit>,
    // A saved reason is an edit, not evidence that the permission is pending.
    restored_reason_owners: std::collections::HashMap<String, String>,
    pub selected: String,
    mission_question: Option<Box<codenomad_client::missions::RequestIdentity>>,
    pub picker: bool,
    pub search: Box<TextEdit>,
    pub busy: bool,
    pub stopping: bool,
    pub error: bool,
    session_error: bool,
    /// The last plain session read failed; cleared by the next one.
    session_read_failed: bool,
    catalog_error: bool,
    /// Lists asked for with a session read that failed: the next one that answers reads them.
    catalog_owed: bool,
    stop_error: bool,
    pub known: bool,
    pub running: bool,
    pub pending_known: bool,
    pub online: bool,
    scope_missing: bool,
    pub(crate) attention: Box<crate::shell::notifications::Attention>,
    reading: bool,
    catalog_reading: bool,
    agents_reading: bool,
    providers_reading: bool,
    catalog_generation: u64,
    catalog_directory: Option<String>,
    /// The lists were carried through a reattachment and the new server has not placed them yet.
    lists_kept: Option<String>,
    models_directory: Option<String>,
    agents_directory: Option<String>,
    providers_directory: Option<String>,
    pub provider_names: std::collections::BTreeMap<String, String>,
    agents_eager_scope: Option<(String, u64)>,
    agents_eager_done: bool,
    agents_eager_attempts: u8,
    agents_eager_failed: bool,
    agents_eager_retry_at: Option<f64>,
    session_retry_attempts: u8,
    session_retry_at: Option<f64>,
    catalog_retry_attempts: u8,
    catalog_retry_at: Option<f64>,
    reconcile_retry_attempts: u8,
    reconcile_retry_at: Option<f64>,
    permissions_lane: Box<RequestLane>,
    forms_lane: Box<RequestLane>,
    session_forms_reading: bool,
    session_forms_trailing: bool,
    session_marker_refresh: std::cell::Cell<bool>,
    session_forms_started: u64,
    /// True while a failed form mutation worker is still fetching its post-failure reconciliation
    /// snapshot (`ActFormSnapshot`), tracked separately from `forms_lane.reading` (which belongs
    /// exclusively to the background `handle.forms` reader worker).
    forms_mutation_reading: bool,
    pending_form_mutation_id: Option<String>,
    pending_form_mutation_owner: Option<crate::agent_api::FormOwner>,
    reconcile_form_owner: Option<(String, crate::agent_api::FormOwner)>,
    forms_followup_pending: bool,
    forms_followup_attempts: u16,
    forms_followup_stalls: u8,
    forms_followup_seen_dirs: Box<std::collections::HashSet<String>>,
    pub(crate) external_request_dirs: std::collections::HashMap<String, String>,
    // Only rows actually returned by a read acquire its timestamp. Partial reads
    // retain older IDs without renewing their evidence.
    external_observations: std::collections::HashMap<(bool, String), (String, u64, u64)>,
    pub(crate) external_form_ids:
        std::collections::HashMap<String, std::collections::HashSet<String>>,
    pub(crate) external_form_ids_known: bool,
    pub(crate) external_permission_ids:
        std::collections::HashMap<String, std::collections::HashSet<String>>,
    pub(crate) external_permission_ids_known: bool,
    /// Requests kept across a reauthentication: (is a form, ID), and whether the conversation's
    /// own read lists it.
    unread: std::collections::HashMap<(bool, String), bool>,
    pub(crate) forms_dir_coverage: Vec<(String, u64)>,
    pub(crate) forms_session_coverage: Box<std::collections::HashMap<String, u64>>,
    pub(crate) external_perms_dir_coverage: Vec<(String, u64)>,
    forms_followup_at: Option<f64>,
    pending_deferred_submission: Option<Box<PendingDeferredSubmission>>,
    pending_field_rejection: Option<Box<PendingFieldRejection>>,
    activity_during_job: bool,
    usage_during_job: bool,
    trailing: Option<bool>,
    catalog_trailing: Option<String>,
    reused_catalog_results: Option<Receiver<Result>>,
    skip_initial_catalog_refresh: bool,
    pub(crate) panel_mounted: std::cell::Cell<bool>,
    question_guard: std::cell::RefCell<question_keys::QuestionKeyGuard>,
    pub(crate) dock_collapsed: bool,
    pub(crate) selected_explicit: bool,
    pub(crate) descendant_sessions: std::collections::HashSet<String>,
    descendants_stamp: Option<(String, Option<String>, u64, u64)>,
    external_permissions_complete: bool,
    permission_owner_rev: u64,
    pub(crate) external_permissions_complete_rev: u64,
    pub(crate) forms_complete_rev: u64,
    pub(crate) own_permissions_rev: u64,
    pub(crate) own_forms_rev: u64,
    pub(crate) external_requests_rev: u64,
    pub(crate) pending_mutation_rev: u64,
    pub(crate) instance_id: u64,
}

static NEXT_AGENT_INSTANCE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct PermissionRecovery {
    session: String,
    confirmed: bool,
}

struct PendingDeferredSubmission {
    form_id: String,
    submitted_fields: Vec<serde_json::Value>,
    deferred_fields: Vec<(String, serde_json::Value)>,
}

struct PendingFieldRejection {
    form_id: String,
    submitted_fields: Vec<serde_json::Value>,
    to_mark: Vec<(String, serde_json::Value)>,
}

impl Ui {
    pub(crate) fn includes_cost(&self, provider: &str, id: &str) -> bool {
        self.models.iter().any(|model| {
            model.included
                && model.reference["providerID"] == provider
                && model.reference["id"] == id
        })
    }

    pub(super) fn sync_error(&mut self) {
        self.error = self.session_error
            || self.session_read_failed
            || self.permissions_lane.error
            || self.permissions_lane.read_failed
            || self.forms_lane.error
            || self.forms_lane.read_failed
            || self.catalog_error
            || self.stop_error;
    }

    pub(super) fn sync_pending_known(&mut self) {
        self.pending_known = self.permissions_lane.known
            && !self.permissions_lane.truncated
            && self.forms_lane.known;
    }

    pub fn navigation_blocked(&self) -> bool {
        if self.scope_missing {
            return false;
        }
        self.busy
            || self.permissions_lane.mutation_pending()
            || self.forms_lane.mutation_pending()
            || self.stopping
            || self.has_unsaved_form_drafts()
    }
    pub(crate) fn restore_saved_drafts(
        &mut self,
        drafts: drafts::RestoredDrafts,
        reasons: std::collections::HashMap<String, TextEdit>,
    ) {
        self.drafts = drafts.fields;
        for (id, dir) in drafts.directories {
            if self.external_request_dirs.len() >= 4096 {
                break;
            }
            self.external_request_dirs.entry(id).or_insert(dir);
        }
        self.restored_reason_owners = drafts.reason_owners;
        self.reasons = reasons;
        agent_forms::seed_with_coverage(&self.forms, &mut self.drafts, false);
        self.sync_permission_aux_state();
    }

    pub(crate) fn has_unsaved_form_drafts(&self) -> bool {
        self.drafts.values().any(agent_forms::Draft::is_dirty)
            || self.reasons.values().any(|d| !d.text.is_empty())
    }

    pub(crate) fn session_id(&self) -> &str {
        self.handle.session_id.as_str()
    }

    pub(crate) fn external_observation(
        &self,
        form: bool,
        session: &str,
        id: &str,
    ) -> Option<(u64, u64)> {
        self.external_observations
            .get(&(form, id.to_owned()))
            .filter(|(sid, _, _)| sid == session)
            .map(|(_, observed, revision)| (*observed, *revision))
    }

    pub(crate) fn own_permission_observation(&self) -> u64 {
        self.permissions_lane
            .positive_rev
            .max(self.own_permissions_rev)
    }

    pub(crate) fn retry_marker_read(&self, form: bool, own: bool) {
        if self.scope_missing || !self.online {
            return;
        }
        // A project sweep delivers both kinds of external requests.
        if !own {
            self.forms_lane.marker_refresh.set(true);
        } else if form {
            self.session_marker_refresh.set(true);
        } else {
            self.permissions_lane.marker_refresh.set(true);
        }
    }

    pub(crate) fn marker_refresh_pending(&self) -> bool {
        self.forms_lane.marker_refresh.get()
            || self.permissions_lane.marker_refresh.get()
            || self.session_marker_refresh.get()
    }

    pub(crate) fn permission_owner_coverage(&self) -> &std::collections::HashMap<String, u64> {
        &self.permissions_lane.owner_coverage
    }

    pub(crate) fn request_departures(&self, form: bool) -> &std::collections::HashMap<String, u64> {
        if form {
            &self.forms_lane.local_departures
        } else {
            &self.permissions_lane.local_departures
        }
    }

    pub(crate) fn settlements_since(&self, seen: &mut u64) -> impl Iterator<Item = (bool, &str)> {
        let settled = &self.settled_requests;
        let count = settled.revision.wrapping_sub(*seen) as usize;
        *seen = settled.revision;
        settled
            .entries
            .iter()
            .skip(settled.entries.len().saturating_sub(count))
            .map(|(form, id)| (*form, id.as_str()))
    }

    pub(crate) fn is_own_permission(&self, permission: &Permission) -> bool {
        permission.session_id.is_empty()
            || self.handle.session_id.is_empty()
            || permission.session_id == self.handle.session_id
    }

    pub(crate) fn is_own_form(&self, form: &Form) -> bool {
        matches!(form.owner, crate::agent_api::FormOwner::Session)
    }

    pub(crate) fn has_own_permissions(&self) -> bool {
        self.permissions
            .iter()
            .any(|p| self.is_own_permission(p) && !self.settled_requests.contains(false, &p.id))
    }

    pub(crate) fn has_own_forms(&self) -> bool {
        self.forms
            .iter()
            .any(|f| self.is_own_form(f) && !self.settled_requests.contains(true, &f.id))
    }

    pub(crate) fn has_own_or_global_input(&self) -> bool {
        self.has_own_permissions()
            || self.forms.iter().any(|f| {
                matches!(
                    f.owner,
                    crate::agent_api::FormOwner::Session | crate::agent_api::FormOwner::Global(_)
                ) && !self.settled_requests.contains(true, &f.id)
            })
    }

    pub(crate) fn has_session_permission(&self, session_id: &str) -> bool {
        self.permissions
            .iter()
            .any(|p| p.target_session(self.session_id()) == session_id)
    }

    pub(crate) fn has_session_form(&self, session_id: &str) -> bool {
        self.forms.iter().any(|f| {
            !matches!(f.owner, crate::agent_api::FormOwner::Global(_))
                && f.owner.session_id(self.session_id()) == session_id
        })
    }

    pub(crate) fn is_external_request(&self, id: &str) -> bool {
        if let Some(p) = self.permissions.iter().find(|p| p.id == id) {
            return !self.is_own_permission(p) && !self.descendant_sessions.contains(&p.session_id);
        }
        if let Some(f) = self.forms.iter().find(|f| f.id == id) {
            return match &f.owner {
                crate::agent_api::FormOwner::Session => false,
                crate::agent_api::FormOwner::OtherSession(sid) => {
                    !self.descendant_sessions.contains(sid)
                }
                crate::agent_api::FormOwner::Global(_) => true,
            };
        }
        false
    }

    #[cfg(any(test, all(feature = "test-support", not(target_arch = "wasm32"))))]
    pub fn idle(&self) -> bool {
        !self.reading
            && !self.busy
            && self.permissions_lane.idle()
            && self.forms_lane.idle()
            && !self.session_forms_reading
            && !self.session_forms_trailing
            && !self.forms_mutation_reading
            && !self.catalog_reading
            && !self.stopping
            && self.trailing.is_none()
            && self.catalog_trailing.is_none()
    }
    #[cfg(test)]
    pub(crate) fn fixture_ready(&mut self) {
        self.reading = false;
        self.catalog_reading = false;
        self.trailing = None;
        self.catalog_trailing = None;
        self.known = true;
        self.pending_known = true;
        self.online = true;
    }
    pub fn new(handle: Handle) -> Self {
        Self::new_session(handle, true)
    }
    pub(super) fn new_session(handle: Handle, refresh_catalog: bool) -> Self {
        let mut ui = Self {
            handle: Box::new(handle),
            models: vec![],
            agents: vec![],
            current: None,
            model_pick: false,
            departed_model_pick: false,
            current_agent: None,
            is_child: false,
            usage: None,
            directory: None,
            model_generation: 0,
            confirmed_model_generation: 0,
            permissions: vec![],
            permission_reviews: Default::default(),
            permission_detail_seq: 0,
            permission_detail_job: None,
            permission_detail_loaded: None,
            permission_detail_failed: None,
            reconcile_permission_session: None,
            pending_permission_mutation_id: None,
            forms: vec![],
            settled_requests: Box::default(),
            confirmed_forms_generation: 0,
            drafts: Default::default(),
            reasons: Default::default(),
            restored_reason_owners: Default::default(),
            selected: String::new(),
            picker: false,
            search: Box::new(TextEdit::new("")),
            busy: false,
            stopping: false,
            error: false,
            session_error: false,
            session_read_failed: false,
            catalog_error: false,
            catalog_owed: false,
            stop_error: false,
            known: false,
            running: false,
            pending_known: false,
            online: false,
            scope_missing: false,
            attention: Box::default(),
            reading: false,
            catalog_reading: false,
            agents_reading: false,
            providers_reading: false,
            catalog_generation: 0,
            catalog_directory: None,
            lists_kept: None,
            models_directory: None,
            agents_directory: None,
            providers_directory: None,
            provider_names: std::collections::BTreeMap::new(),
            agents_eager_scope: None,
            agents_eager_done: false,
            agents_eager_attempts: 0,
            agents_eager_failed: false,
            agents_eager_retry_at: None,
            session_retry_attempts: 0,
            session_retry_at: None,
            catalog_retry_attempts: 0,
            catalog_retry_at: None,
            reconcile_retry_attempts: 0,
            reconcile_retry_at: None,
            permissions_lane: Box::default(),
            forms_lane: Box::default(),
            session_forms_reading: false,
            session_forms_trailing: false,
            session_marker_refresh: Default::default(),
            session_forms_started: 0,
            forms_mutation_reading: false,
            pending_form_mutation_id: None,
            pending_form_mutation_owner: None,
            reconcile_form_owner: None,
            forms_followup_pending: false,
            forms_followup_attempts: 0,
            forms_followup_stalls: 0,
            forms_followup_seen_dirs: Box::default(),
            external_request_dirs: std::collections::HashMap::new(),
            external_observations: Default::default(),
            external_form_ids: std::collections::HashMap::new(),
            external_form_ids_known: false,
            external_permission_ids: std::collections::HashMap::new(),
            external_permission_ids_known: false,
            unread: Default::default(),
            forms_dir_coverage: Vec::new(),
            forms_session_coverage: Box::default(),
            external_perms_dir_coverage: Vec::new(),
            forms_followup_at: None,
            pending_deferred_submission: None,
            pending_field_rejection: None,
            activity_during_job: false,
            usage_during_job: false,
            trailing: None,
            catalog_trailing: None,
            reused_catalog_results: None,
            skip_initial_catalog_refresh: false,
            panel_mounted: std::cell::Cell::new(false),
            question_guard: std::cell::RefCell::default(),
            dock_collapsed: false,
            selected_explicit: false,
            descendant_sessions: std::collections::HashSet::new(),
            descendants_stamp: None,
            external_permissions_complete: false,
            permission_owner_rev: 0,
            external_permissions_complete_rev: 0,
            forms_complete_rev: 0,
            own_permissions_rev: 0,
            own_forms_rev: 0,
            external_requests_rev: 0,
            pending_mutation_rev: 0,
            instance_id: NEXT_AGENT_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            mission_question: None,
        };
        ui.refresh(refresh_catalog);
        ui
    }

    pub fn blocked(&self) -> bool {
        self.blocks_prompt(false)
    }
    pub(crate) fn blocks_prompt(&self, stream_disconnected: bool) -> bool {
        self.scope_missing
            || self.busy
            || self.model_pick_pending()
            || self.departed_model_pick
            || self.permissions_lane.mutation_pending()
            || self.forms_lane.mutation_pending()
            || !self.known
            || (!self.online && !stream_disconnected)
            || self.stopping
    }
    /// Agents are listed which were not read for this folder, as after a reattachment.
    pub(crate) fn agents_unread(&self) -> bool {
        !self.agents.is_empty() && self.agents_directory != self.catalog_directory
    }
    /// A read is in flight, after which the conversation may say otherwise.
    pub(crate) fn refreshing(&self) -> bool {
        !self.online || self.busy || self.reading || self.catalog_reading
    }
    pub fn model_locked(&self) -> bool {
        self.scope_missing
            || self.busy
            || self.departed_model_pick
            || self.reading
            || self.catalog_reading
            || !self.online
            || self.models_directory != self.catalog_directory
    }
    pub fn permissions_locked(&self) -> bool {
        self.scope_missing || self.permissions_lane.locked(self.online)
    }
    pub fn forms_locked(&self) -> bool {
        let lane = &self.forms_lane;
        let waiting_for_session_forms = if self.handle.session_forms.is_some() {
            self.session_forms_reading && lane.generation != self.confirmed_forms_generation
        } else {
            lane.reading && lane.generation != self.confirmed_forms_generation
        };
        self.scope_missing
            || lane.busy
            || lane.reconciling
            || self.forms_mutation_reading
            || !lane.known
            || !self.online
            || waiting_for_session_forms
    }
    /// True only while a form reply/cancel POST is actively in flight. Draft editing remains
    /// available once the POST finishes even if post-reply reconciliation is still pending, while
    /// Answer/Cancel stay gated by `forms_locked()`.
    pub fn forms_mutating(&self) -> bool {
        self.forms_lane.busy
    }
    pub fn ids(&self) -> Vec<String> {
        self.permissions
            .iter()
            .map(|p| p.id.clone())
            .chain(self.forms.iter().map(|p| p.id.clone()))
            .collect()
    }
}
