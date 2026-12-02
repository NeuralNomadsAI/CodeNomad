//! Session-owned controls. Session, permissions, forms, model catalogue and stop use separate HTTP lanes.
pub(crate) mod form_view;
#[cfg(test)]
mod form_view_tests;
pub(crate) mod forms;
mod permission_diff;
#[cfg(test)]
mod shortcut_tests;
mod string_constraints;
#[cfg(test)]
mod tests;
pub(crate) mod view;
#[cfg(test)]
mod viewport_tests;
#[cfg(test)]
mod visual_parity_tests;
use crate::{
    agent_api::{Action, Form, FormsSnapshot, Model, Permission, PermissionDiff, Snapshot},
    agent_forms::{self, Drafts},
    backend::Backend,
};
use codenomad_client::{Receiver, Sender, bounded};
use rune::edit::TextEdit;
pub(crate) enum Job {
    Read(bool, u64),
    Act(Action, u64),
    PickModel(serde_json::Value, u64, Sender<bool>),
    VerifyIdle(String, String),
}
enum PendingJob {
    Read(u64),
    Act(Action, u64),
    PermissionDetail(Option<String>, String, u64),
}
enum CatalogJob {
    Models(String, u64),
    Agents(String, u64),
    Providers(String, u64),
}
enum Result {
    #[cfg(test)]
    Read(Snapshot, bool, u64),
    Session(Snapshot, Option<String>, bool, u64),
    Permissions(Option<Vec<Permission>>, u64),
    PermissionDetail(String, u64, Option<Permission>),
    SessionForms(Option<Vec<Form>>, u64),
    GlobalForms(FormsSnapshot, u64),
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
    ActPermission(bool, Option<String>, Option<Vec<Permission>>, u64),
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
    reading: bool,
    busy: bool,
    reconciling: bool,
    trailing: bool,
    error: bool,
    generation: u64,
    hint_during_job: bool,
    started: u64,
}
impl RequestLane {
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
pub(crate) struct SettledRequests(std::collections::VecDeque<(bool, String)>);

impl SettledRequests {
    pub(crate) fn contains(&self, form: bool, id: &str) -> bool {
        self.0.iter().any(|(kind, key)| *kind == form && key == id)
    }

    pub(crate) fn record(&mut self, form: bool, id: &str) {
        if !self.contains(form, id) {
            if self.0.len() == 512 {
                self.0.pop_front();
            }
            self.0.push_back((form, id.to_owned()));
        }
    }
}
pub fn navigation_blocked(s: &crate::State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if s.phase == crate::Phase::RestoreFailed {
        return false;
    }
    s.agent.as_ref().is_some_and(Ui::navigation_blocked)
}

pub(crate) fn focused_field_key(s: &crate::State) -> Option<(String, Option<String>)> {
    let a = s.agent.as_ref()?;
    if a.picker && a.search.focused {
        return Some(("model-search".into(), None));
    }
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected)
        && a.reasons.get(&p.id).is_some_and(|e| e.focused)
    {
        return Some((
            format!("reason-{}", p.id),
            Some(format!("pending-content-{}", p.id)),
        ));
    }
    if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
        let region = format!("pending-content-{}", f.id);
        for field in active_fields
            .into_iter()
            .filter(|field| field["hidden"] != true)
        {
            let Some(key) = field["key"].as_str() else {
                continue;
            };
            let Some(d) = a.drafts.get(&(f.id.clone(), key.to_string())) else {
                continue;
            };
            if d.edit.focused {
                return Some((agent_forms::field_editor_key(key), Some(region)));
            }
            if d.custom.focused {
                return Some((agent_forms::custom_editor_key(key), Some(region)));
            }
        }
    }
    None
}
pub(crate) fn focused_control_key(
    s: &crate::State,
    focused: Option<&str>,
) -> Option<(String, Option<String>)> {
    if let Some(field) = focused_field_key(s) {
        return Some(field);
    }
    let key = focused?;
    let a = s.agent.as_ref()?;
    if key == "controls-refresh" && a.error {
        return Some((key.to_string(), None));
    }
    if matches!(
        key,
        "pending-toggle"
            | "pending-collapsed-pill"
            | "pending-view-conversation"
            | "pending-external-preview"
    ) && !a.ids().is_empty()
    {
        return Some((key.to_string(), None));
    }
    if matches!(key, "pending-prev" | "pending-next") && a.ids().len() > 1 {
        return Some((key.to_string(), None));
    }
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected) {
        if key == "reject" || (p.supported && matches!(key, "allow_once" | "allow_always")) {
            return Some((key.to_string(), None));
        }
        if !p.action.is_empty() && key == rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR {
            return Some((key.to_string(), Some(format!("pending-content-{}", p.id))));
        }
    }
    if matches!(key, "answer-question" | "cancel-question")
        && a.forms.iter().any(|f| f.id == a.selected)
    {
        return Some((key.to_string(), None));
    }
    if a.picker
        && a.models.iter().any(|model| {
            format!("model-{}", model.reference) == key
                || format!("model-recent-{}", model.reference) == key
        })
    {
        return Some((key.to_string(), Some("model-list".into())));
    }
    if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
        let region = format!("pending-content-{}", f.id);
        if key == rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR {
            return Some((key.to_string(), Some(region)));
        }
        for field in active_fields
            .into_iter()
            .filter(|field| field["type"] == "external" || field["hidden"] != true)
        {
            let Some(field_key) = field["key"].as_str() else {
                continue;
            };
            let matched = match field["type"].as_str() {
                Some("boolean") => {
                    key == agent_forms::bool_option_key(field_key, "true")
                        || key == agent_forms::bool_option_key(field_key, "false")
                }
                Some("external") => {
                    agent_forms::external_url(field).is_some()
                        && (key == agent_forms::external_link_key(field_key)
                            || key == agent_forms::external_copy_key(field_key)
                            || key == agent_forms::external_ack_key(field_key))
                }
                Some("string") => {
                    let options = agent_forms::normalized_options(field);
                    options.iter().any(|option| {
                        agent_forms::string_option_key(field_key, option.value) == key
                            || (option.description.is_some()
                                && agent_forms::option_desc_reveal_key(field_key, option.value)
                                    == key)
                    }) || (field["required"] != true
                        && key == agent_forms::clear_option_key(field_key))
                }
                Some("multiselect") => {
                    agent_forms::normalized_options(field).iter().any(|option| {
                        agent_forms::multi_option_key(field_key, option.value) == key
                            || (option.description.is_some()
                                && agent_forms::option_desc_reveal_key(field_key, option.value)
                                    == key)
                    }) || (field["custom"] == true
                        && a.drafts
                            .get(&(f.id.clone(), field_key.to_string()))
                            .is_some_and(|d| {
                                d.preserved_custom
                                    .iter()
                                    .any(|raw| agent_forms::multi_option_key(field_key, raw) == key)
                            }))
                }
                _ => false,
            };
            if matched {
                return Some((key.to_string(), Some(region)));
            }
        }
    }
    None
}
pub(crate) fn focused_form_editor_utf16(s: &crate::State) -> Option<usize> {
    let a = s.agent.as_ref()?;
    let f = a.forms.iter().find(|f| f.id == a.selected)?;
    let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
    for field in active_fields
        .into_iter()
        .filter(|field| field["hidden"] != true)
    {
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let Some(d) = a.drafts.get(&(f.id.clone(), key.to_string())) else {
            continue;
        };
        if d.edit.focused {
            return Some(d.edit.text.encode_utf16().count());
        }
        if d.custom.focused {
            return Some(d.custom.text.encode_utf16().count());
        }
    }
    None
}
pub(crate) fn focused_field_edit(s: &crate::State) -> Option<&rune::TextEdit> {
    let a = s.agent.as_ref()?;
    if a.picker && a.search.focused {
        return Some(&a.search);
    }
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected)
        && let Some(edit) = a.reasons.get(&p.id)
        && edit.focused
    {
        return Some(edit);
    }
    if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
        for field in active_fields
            .into_iter()
            .filter(|field| field["hidden"] != true)
        {
            let Some(key) = field["key"].as_str() else {
                continue;
            };
            let Some(d) = a.drafts.get(&(f.id.clone(), key.to_string())) else {
                continue;
            };
            if d.edit.focused {
                return Some(&d.edit);
            }
            if d.custom.focused {
                return Some(&d.custom);
            }
        }
    }
    None
}

const MAX_SAVED_DRAFT_SESSIONS: usize = 64;
const MAX_SAVED_OWNER_HINTS: usize = MAX_SAVED_DRAFT_SESSIONS * 8;

#[derive(Default)]
pub(crate) struct SavedDrafts {
    entries: std::collections::HashMap<(String, String, String), SavedSessionDrafts>,
    order: std::collections::VecDeque<(String, String, String)>,
    owner_hints: std::collections::HashMap<(String, String, String), String>,
    owner_hint_order: std::collections::VecDeque<(String, String, String)>,
}

struct SavedSessionDrafts {
    drafts: Drafts,
    reasons: std::collections::HashMap<String, TextEdit>,
}

impl SavedDrafts {
    fn record_owner_hint(&mut self, base: &str, workspace: &str, request_id: &str, owner: &str) {
        let key = (base.to_owned(), workspace.to_owned(), request_id.to_owned());
        self.owner_hints.insert(key.clone(), owner.to_owned());
        self.owner_hint_order.retain(|existing| existing != &key);
        self.owner_hint_order.push_back(key);
        while self.owner_hint_order.len() > MAX_SAVED_OWNER_HINTS {
            if let Some(oldest) = self.owner_hint_order.pop_front() {
                self.owner_hints.remove(&oldest);
            }
        }
    }

    pub(crate) fn save(&mut self, base: &str, workspace: &str, session: &str, ui: &Ui) {
        let active_key = (base.to_owned(), workspace.to_owned(), session.to_owned());
        if !ui.has_unsaved_form_drafts() {
            self.remove_key(&active_key);
            return;
        }
        let mut by_owner: std::collections::HashMap<
            String,
            (Drafts, std::collections::HashMap<String, TextEdit>),
        > = std::collections::HashMap::new();
        if ui.drafts.values().any(agent_forms::Draft::is_dirty) {
            for ((form_id, field_key), draft) in &ui.drafts {
                if !draft.is_dirty() {
                    continue;
                }
                let owner = ui
                    .forms
                    .iter()
                    .find(|f| f.id == *form_id)
                    .map(|f| match &f.owner {
                        crate::agent_api::FormOwner::Global(_) => "global".to_owned(),
                        crate::agent_api::FormOwner::OtherSession(sid) => sid.clone(),
                        crate::agent_api::FormOwner::Session => session.to_owned(),
                    })
                    .or_else(|| {
                        self.owner_hints
                            .get(&(base.to_owned(), workspace.to_owned(), form_id.clone()))
                            .cloned()
                    })
                    .unwrap_or_else(|| session.to_owned());
                self.record_owner_hint(base, workspace, form_id, &owner);
                let mut copy = draft.clone();
                copy.edit.focused = false;
                copy.custom.focused = false;
                by_owner
                    .entry(owner)
                    .or_default()
                    .0
                    .insert((form_id.clone(), field_key.clone()), copy);
            }
        }
        for (perm_id, edit) in &ui.reasons {
            if edit.text.is_empty() {
                continue;
            }
            let owner = ui
                .permissions
                .iter()
                .find(|p| p.id == *perm_id)
                .map(|p| p.target_session(session))
                .filter(|sid| !sid.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    self.owner_hints
                        .get(&(base.to_owned(), workspace.to_owned(), perm_id.clone()))
                        .cloned()
                })
                .unwrap_or_else(|| session.to_owned());
            self.record_owner_hint(base, workspace, perm_id, &owner);
            let mut copy = edit.clone();
            copy.focused = false;
            by_owner
                .entry(owner)
                .or_default()
                .1
                .insert(perm_id.clone(), copy);
        }
        if !by_owner.contains_key(session) {
            self.remove_key(&active_key);
        }
        for (owner, (drafts, mut reasons)) in by_owner {
            let key = (base.to_owned(), workspace.to_owned(), owner);
            if drafts.is_empty() && reasons.is_empty() {
                self.remove_key(&key);
                continue;
            }
            if let Some(existing) = self.entries.get_mut(&key) {
                for (k, v) in drafts {
                    existing.drafts.insert(k, v);
                }
                for (k, v) in reasons {
                    existing.reasons.insert(k, v);
                }
                existing.reasons.shrink_to_fit();
            } else {
                reasons.shrink_to_fit();
                self.entries
                    .insert(key.clone(), SavedSessionDrafts { drafts, reasons });
            }
            self.order.retain(|existing| existing != &key);
            self.order.push_back(key);
        }
        while self.order.len() > MAX_SAVED_DRAFT_SESSIONS {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
                self.owner_hints.retain(|(b, ws, _), owner| {
                    !(b == &evicted.0 && ws == &evicted.1 && owner == &evicted.2)
                });
                self.owner_hint_order
                    .retain(|k| self.owner_hints.contains_key(k));
            }
        }
    }

    pub(crate) fn take(
        &mut self,
        base: &str,
        workspace: &str,
        _session: &str,
    ) -> Option<(Drafts, std::collections::HashMap<String, TextEdit>)> {
        let matching_keys: Vec<_> = self
            .entries
            .keys()
            .filter(|(b, ws, _)| b == base && ws == workspace)
            .cloned()
            .collect();
        if matching_keys.is_empty() {
            return None;
        }
        let mut drafts = Drafts::new();
        let mut reasons = std::collections::HashMap::new();
        for key in matching_keys {
            self.order.retain(|existing| existing != &key);
            if let Some(saved) = self.entries.remove(&key) {
                drafts.extend(saved.drafts);
                reasons.extend(saved.reasons);
            }
        }
        (!drafts.is_empty() || !reasons.is_empty()).then_some((drafts, reasons))
    }

    pub(crate) fn remove_session(&mut self, workspace: &str, session: &str) {
        self.entries
            .retain(|(_, ws, ses), _| !(ws == workspace && ses == session));
        self.order
            .retain(|(_, ws, ses)| !(ws == workspace && ses == session));
        self.owner_hints
            .retain(|(_, ws, _), owner| !(ws == workspace && owner == session));
        self.owner_hint_order
            .retain(|k| self.owner_hints.contains_key(k));
    }

    pub(crate) fn remove_workspace(&mut self, workspace: &str) {
        self.entries.retain(|(_, ws, _), _| ws != workspace);
        self.order.retain(|(_, ws, _)| ws != workspace);
        self.owner_hints.retain(|(_, ws, _), _| ws != workspace);
        self.owner_hint_order
            .retain(|k| self.owner_hints.contains_key(k));
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.owner_hints.clear();
        self.owner_hint_order.clear();
    }

    fn remove_key(&mut self, key: &(String, String, String)) {
        self.entries.remove(key);
        self.order.retain(|existing| existing != key);
    }
}

pub struct Handle {
    connection: Option<codenomad_client::http::Http>,
    workspace_id: Option<String>,
    session_id: String,
    jobs: Sender<Job>,
    permissions: Sender<PendingJob>,
    permission_mutations: Option<Sender<PendingJob>>,
    forms: Sender<PendingJob>,
    session_forms: Option<Sender<u64>>,
    form_mutations: Option<Sender<PendingJob>>,
    catalog: Sender<CatalogJob>,
    stop: Sender<()>,
    results: Receiver<Result>,
}
#[cfg(test)]
impl Handle {
    pub(crate) fn test_with_jobs() -> (Self, Receiver<Job>, impl Fn(Snapshot, u64)) {
        let (jobs_tx, jobs_rx) = bounded(8);
        let (stop_tx, _) = bounded(1);
        let (results_tx, results_rx) = bounded(1);
        (
            Self::test(jobs_tx, stop_tx, results_rx),
            jobs_rx,
            move |snapshot, generation| {
                assert!(
                    results_tx
                        .try_send(Result::Act(true, snapshot, None, generation))
                        .is_ok()
                );
            },
        )
    }
    pub(crate) fn test_with_stop() -> (Self, Receiver<()>) {
        let (jobs, _) = bounded(1);
        let (stop, stop_rx) = bounded(2);
        let (_, results) = bounded(1);
        (Self::test(jobs, stop, results), stop_rx)
    }
    #[cfg(test)]
    pub(crate) fn test_for_session(session_id: &str) -> Self {
        let (jobs, _) = bounded(1);
        let (stop, _) = bounded(1);
        let (_, results) = bounded(1);
        let mut handle = Self::test(jobs, stop, results);
        handle.session_id = session_id.to_owned();
        handle
    }
    fn test(jobs: Sender<Job>, stop: Sender<()>, results: Receiver<Result>) -> Self {
        let (permissions, _) = bounded(1);
        let (forms, _) = bounded(1);
        let (catalog, _) = bounded(1);
        Self {
            connection: None,
            workspace_id: None,
            session_id: String::new(),
            jobs,
            permissions,
            permission_mutations: None,
            forms,
            session_forms: None,
            form_mutations: None,
            catalog,
            stop,
            results,
        }
    }
}
impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionControls")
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
    pub(crate) synced_thinking: Option<(String, String, Option<String>)>,
    pub recent_models: Vec<serde_json::Value>,
    pub usage: Option<crate::content::Usage>,
    pub directory: Option<String>,
    model_generation: u64,
    confirmed_model_generation: u64,
    pub permissions: Vec<Permission>,
    permission_reviews: Box<std::collections::HashMap<String, permission_diff::Review>>,
    permission_detail_job: Option<(String, u64)>,
    permission_detail_loaded: Option<String>,
    permission_detail_failed: Option<String>,
    pub forms: Vec<Form>,
    settled_requests: Box<SettledRequests>,
    confirmed_forms_generation: u64,
    pub drafts: Drafts,
    pub reasons: std::collections::HashMap<String, TextEdit>,
    pub selected: String,
    mission_question: Option<Box<codenomad_client::missions::RequestIdentity>>,
    pub picker: bool,
    pub search: TextEdit,
    pub busy: bool,
    pub stopping: bool,
    pub error: bool,
    session_error: bool,
    catalog_error: bool,
    stop_error: bool,
    pub known: bool,
    pub running: bool,
    pub pending_known: bool,
    pub online: bool,
    scope_missing: bool,
    pub(crate) attention: crate::shell::notifications::Attention,
    reading: bool,
    catalog_reading: bool,
    agents_reading: bool,
    providers_reading: bool,
    catalog_generation: u64,
    catalog_directory: Option<String>,
    models_directory: Option<String>,
    agents_directory: Option<String>,
    providers_directory: Option<String>,
    pub provider_names: std::collections::BTreeMap<String, String>,
    agents_eager_scope: Option<(String, u64)>,
    agents_eager_done: bool,
    agents_eager_attempts: u8,
    agents_eager_failed: bool,
    agents_eager_retry_at: Option<f64>,
    permissions_lane: RequestLane,
    forms_lane: RequestLane,
    session_forms_reading: bool,
    session_forms_trailing: bool,
    session_forms_started: u64,
    /// True while a failed form mutation worker is still fetching its post-failure reconciliation
    /// snapshot (`ActFormSnapshot`), tracked separately from `forms_lane.reading` (which belongs
    /// exclusively to the background `handle.forms` reader worker).
    forms_mutation_reading: bool,
    pending_form_mutation_id: Option<String>,
    forms_followup_pending: bool,
    forms_followup_attempts: u16,
    forms_followup_stalls: u8,
    forms_followup_seen_dirs: std::collections::HashSet<String>,
    pub(crate) external_request_dirs: std::collections::HashMap<String, String>,
    pub(crate) external_form_ids:
        std::collections::HashMap<String, std::collections::HashSet<String>>,
    pub(crate) external_form_ids_known: bool,
    pub(crate) external_permission_ids:
        std::collections::HashMap<String, std::collections::HashSet<String>>,
    pub(crate) external_permission_ids_known: bool,
    pub(crate) forms_dir_coverage: Vec<(String, u64)>,
    pub(crate) forms_session_coverage: std::collections::HashMap<String, u64>,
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
    pub(crate) dock_collapsed: bool,
    pub(crate) selected_explicit: bool,
    pub(crate) descendant_sessions: std::collections::HashSet<String>,
    external_permissions_complete: bool,
    pub(crate) external_permissions_complete_rev: u64,
    pub(crate) forms_complete_rev: u64,
    pub(crate) own_permissions_rev: u64,
    pub(crate) own_forms_rev: u64,
    pub(crate) external_requests_rev: u64,
    pub(crate) instance_id: u64,
}

static NEXT_AGENT_INSTANCE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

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
fn extract_field_key_from_message(message: &str, valid_keys: &[&str]) -> Option<String> {
    // OpenCode form validation messages end with `: <field_key>` (e.g.
    // `Form field does not match pattern: code` or `...: code.`). Match only the exact key
    // after `: ` without stripping punctuation or whitespace.
    let mut search = message;
    let mut matched: Option<&str> = None;
    while let Some((_, tail)) = search.split_once(": ") {
        if let Some(&key) = valid_keys.iter().find(|&&k| k == tail)
            && matched.is_none_or(|prev| key.len() > prev.len())
        {
            matched = Some(key);
        }
        search = tail;
    }
    matched.map(str::to_string)
}

fn collect_structured_field_keys(
    value: &serde_json::Value,
    valid_keys: &[&str],
    out: &mut Vec<String>,
) {
    fn push_key(raw: &str, valid_keys: &[&str], out: &mut Vec<String>) {
        if valid_keys.contains(&raw) && !out.iter().any(|existing| existing == raw) {
            out.push(raw.to_string());
        }
    }
    if let Some(obj) = value.as_object() {
        for prop in ["field", "key"] {
            if let Some(k) = obj.get(prop).and_then(serde_json::Value::as_str) {
                push_key(k, valid_keys, out);
            }
        }
        if let Some(path) = obj.get("path").and_then(serde_json::Value::as_array)
            && let Some(last) = path.last().and_then(serde_json::Value::as_str)
        {
            push_key(last, valid_keys, out);
        }
        for map_key in ["fields", "fieldErrors"] {
            if let Some(map) = obj.get(map_key).and_then(serde_json::Value::as_object) {
                for k in map.keys() {
                    push_key(k, valid_keys, out);
                }
            }
        }
        for arr_key in ["issues", "errors", "details"] {
            if let Some(arr) = obj.get(arr_key).and_then(serde_json::Value::as_array) {
                for item in arr {
                    collect_structured_field_keys(item, valid_keys, out);
                }
            }
        }
        for nested in ["error", "data"] {
            if let Some(child) = obj.get(nested) {
                if child.is_object() {
                    collect_structured_field_keys(child, valid_keys, out);
                } else if let Some(msg) = child.as_str()
                    && let Some(k) = extract_field_key_from_message(msg, valid_keys)
                {
                    push_key(&k, valid_keys, out);
                }
            }
        }
        if let Some(msg) = obj.get("message").and_then(serde_json::Value::as_str)
            && let Some(k) = extract_field_key_from_message(msg, valid_keys)
        {
            push_key(&k, valid_keys, out);
        }
    }
}

fn extract_rejected_field_keys(body: &str, valid_keys: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
        collect_structured_field_keys(&json, valid_keys, &mut out);
        if !out.is_empty() {
            return out;
        }
        if let Some(s) = json.as_str()
            && let Some(k) = extract_field_key_from_message(s, valid_keys)
        {
            out.push(k);
            return out;
        }
        return out;
    }
    if let Some(k) = extract_field_key_from_message(body, valid_keys) {
        out.push(k);
    }
    out
}

pub fn start(backend: Backend, wake: rune::Waker) -> Handle {
    start_with_catalog(backend, wake, None)
}

fn start_with_catalog(
    backend: Backend,
    wake: rune::Waker,
    catalog: Option<Sender<CatalogJob>>,
) -> Handle {
    let (jobs, rx) = bounded(1);
    let (permissions, prx) = bounded(1);
    let (permission_mutations, mutations) = bounded(1);
    let (forms, frx) = bounded(1);
    let (session_forms, sfrx) = bounded::<u64>(1);
    let (form_mutations, fmrx) = bounded(1);
    let (stop, srx) = bounded(1);
    let (out, results) = bounded(16);
    let connection = Some(backend.client.clone());
    let workspace_id = Some(backend.workspace.clone());
    let session_id = backend.session.clone();
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while srx.recv().await.is_ok() {
            if o.send(Result::Stop(b.interrupt().await.is_ok()))
                .await
                .is_err()
            {
                break;
            }
            w();
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(job) = prx.recv().await {
            match job {
                PendingJob::PermissionDetail(target_session, id, generation) => {
                    let (b, o, w) = (b.clone(), o.clone(), w.clone());
                    crate::platform::spawn(async move {
                        let detail = b
                            .permission_detail_for(target_session.as_deref(), &id)
                            .await
                            .ok();
                        let _ = o
                            .send(Result::PermissionDetail(id, generation, detail))
                            .await;
                        w();
                    });
                }
                PendingJob::Read(generation) => {
                    if o.send(Result::Permissions(
                        b.permissions_snapshot().await,
                        generation,
                    ))
                    .await
                    .is_err()
                    {
                        break;
                    }
                    w();
                }
                PendingJob::Act(..) => continue,
            }
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(PendingJob::Act(action, generation)) = mutations.recv().await {
            let external_id = match &action {
                Action::Permission(id, _, _, _, Some(_)) => Some(id.clone()),
                _ => None,
            };
            let ok = b.agent_action(&action).await.is_ok();
            if o.send(Result::ActPermission(
                ok,
                external_id,
                b.permissions_snapshot().await,
                generation,
            ))
            .await
            .is_err()
            {
                break;
            }
            w();
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(generation) = sfrx.recv().await {
            if o.send(Result::SessionForms(
                b.session_forms_snapshot().await,
                generation,
            ))
            .await
            .is_err()
            {
                break;
            }
            w();
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(job) = frx.recv().await {
            match job {
                PendingJob::PermissionDetail(..) => continue,
                PendingJob::Read(generation) => {
                    if o.send(Result::GlobalForms(
                        b.global_forms_only_snapshot().await,
                        generation,
                    ))
                    .await
                    .is_err()
                    {
                        break;
                    }
                    w();
                }
                PendingJob::Act(action, generation) => {
                    let outcome = b.agent_form_action(&action).await;
                    let ok = matches!(outcome, crate::agent_api::FormReplyOutcome::Ok);
                    if o.send(Result::ActFormOutcome(outcome, generation))
                        .await
                        .is_err()
                    {
                        break;
                    }
                    w();
                    if !ok {
                        let snapshot = b.reconcile_form_owner_snapshot(&action).await;
                        if o.send(Result::ActFormSnapshot(snapshot, generation))
                            .await
                            .is_err()
                        {
                            break;
                        }
                        w();
                    }
                }
            }
        }
    });
    let b = backend.clone();
    let w = wake.clone();
    let o = out.clone();
    crate::platform::spawn(async move {
        while let Ok(job) = fmrx.recv().await {
            let PendingJob::Act(action, generation) = job else {
                continue;
            };
            let outcome = b.agent_form_action(&action).await;
            let ok = matches!(outcome, crate::agent_api::FormReplyOutcome::Ok);
            if o.send(Result::ActFormOutcome(outcome, generation))
                .await
                .is_err()
            {
                break;
            }
            w();
            if !ok {
                let snapshot = b.reconcile_form_owner_snapshot(&action).await;
                if o.send(Result::ActFormSnapshot(snapshot, generation))
                    .await
                    .is_err()
                {
                    break;
                }
                w();
            }
        }
    });
    let catalog = catalog.unwrap_or_else(|| {
        let (catalog, crx) = bounded::<CatalogJob>(2);
        let b = backend.clone();
        let w = wake.clone();
        let o = out.clone();
        crate::platform::spawn(async move {
            while let Ok(job) = crx.recv().await {
                let result = match job {
                    CatalogJob::Models(directory, generation) => {
                        Result::Catalog(b.model_catalog(&directory).await, directory, generation)
                    }
                    CatalogJob::Agents(directory, generation) => Result::AgentCatalog(
                        b.prompt_agent_catalog(&directory).await,
                        directory,
                        generation,
                    ),
                    CatalogJob::Providers(directory, generation) => Result::ProviderNames(
                        b.provider_names(&directory).await,
                        directory,
                        generation,
                    ),
                };
                if o.send(result).await.is_err() {
                    break;
                }
                w();
            }
        });
        catalog
    });
    crate::platform::spawn(async move {
        while let Ok(job) = rx.recv().await {
            let result = match job {
                Job::Read(catalog, generation) => {
                    let (snapshot, catalog_dir) = backend.session_snapshot().await;
                    Result::Session(snapshot, catalog_dir, catalog, generation)
                }
                Job::PickModel(reference, generation, receipt) => {
                    let result = apply_model(&backend, &reference, generation).await;
                    if receipt
                        .try_send(matches!(result, Result::Act(true, ..)))
                        .is_ok()
                    {
                        wake();
                    }
                    result
                }
                Job::Act(action, generation) => match action {
                    Action::Model(reference) => apply_model(&backend, &reference, generation).await,
                    Action::Agent(agent) => match backend.apply_agent(&agent).await {
                        Ok((snapshot, catalog_dir)) => {
                            Result::Act(true, snapshot, catalog_dir, generation)
                        }
                        Err(_) => {
                            let (snapshot, catalog_dir) = backend.session_snapshot().await;
                            Result::Act(false, snapshot, catalog_dir, generation)
                        }
                    },
                    Action::AgentModel(agent, reference) => {
                        match backend.apply_agent_and_model(&agent, &reference).await {
                            Ok((snapshot, catalog_dir)) => {
                                Result::Act(true, snapshot, catalog_dir, generation)
                            }
                            Err(_) => {
                                let (snapshot, catalog_dir) = backend.session_snapshot().await;
                                Result::Act(false, snapshot, catalog_dir, generation)
                            }
                        }
                    }
                    other => {
                        let ok = backend.agent_action(&other).await.is_ok();
                        let (snapshot, catalog_dir) = backend.session_snapshot().await;
                        Result::Act(ok, snapshot, catalog_dir, generation)
                    }
                },
                Job::VerifyIdle(id, directory) => {
                    Result::VerifiedIdle(id, backend.session_inactive_at(&directory).await)
                }
            };
            if out.send(result).await.is_err() {
                break;
            }
            wake();
        }
    });
    Handle {
        connection,
        workspace_id,
        session_id,
        jobs,
        permissions,
        permission_mutations: Some(permission_mutations),
        forms,
        session_forms: Some(session_forms),
        form_mutations: Some(form_mutations),
        catalog,
        stop,
        results,
    }
}
async fn apply_model(backend: &Backend, reference: &serde_json::Value, generation: u64) -> Result {
    match backend.apply_model(reference).await {
        Ok((snapshot, directory)) => Result::Act(true, snapshot, directory, generation),
        Err(_) => {
            let (snapshot, directory) = backend.session_snapshot().await;
            Result::Act(false, snapshot, directory, generation)
        }
    }
}

impl Ui {
    pub(crate) fn includes_cost(&self, provider: &str, id: &str) -> bool {
        self.models.iter().any(|model| {
            model.included
                && model.reference["providerID"] == provider
                && model.reference["id"] == id
        })
    }

    fn sync_error(&mut self) {
        self.error = self.session_error
            || self.permissions_lane.error
            || self.forms_lane.error
            || self.catalog_error
            || self.stop_error;
    }

    fn sync_pending_known(&mut self) {
        self.pending_known = self.permissions_lane.known && self.forms_lane.known;
    }

    pub(crate) fn mark_offline(&mut self) {
        self.online = false;
        self.permissions_lane.known = false;
        self.forms_lane.known = false;
        self.sync_pending_known();
    }

    pub(crate) fn is_scope_missing(&self) -> bool {
        self.scope_missing
    }

    pub(crate) fn mark_scope_missing(&mut self) {
        self.permission_reviews.clear();
        self.permission_detail_job = None;
        self.permission_detail_loaded = None;
        self.permission_detail_failed = None;
        self.model_pick = false;
        self.departed_model_pick = false;
        self.scope_missing = true;
        self.online = false;
        self.known = false;
        self.trailing = None;
        self.catalog_trailing = None;
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        self.session_error = false;
        self.catalog_error = false;
        self.stop_error = false;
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
        self.reset_forms_followup();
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

    #[cfg(any(target_arch = "wasm32", test))]
    pub fn rebind(&mut self, handle: Handle) {
        self.permissions.clear();
        self.forms.clear();
        self.permission_reviews.clear();
        self.permission_detail_job = None;
        self.permission_detail_loaded = None;
        self.permission_detail_failed = None;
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
        self.external_permissions_complete_rev = 0;
        self.forms_complete_rev = 0;
        self.own_permissions_rev = 0;
        self.own_forms_rev = 0;
        self.external_requests_rev = 0;
        self.external_request_dirs.clear();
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
        self.selected.clear();
        self.selected_explicit = false;
        self.dock_collapsed = false;
        self.clear_form_editor_focus();
        self.session_forms_reading = false;
        self.session_forms_trailing = false;
        self.session_forms_started = 0;
        self.forms_mutation_reading = false;
        self.pending_form_mutation_id = None;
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

    pub(crate) fn reauthenticate(&mut self, handle: Handle) {
        let mut replacement = Self::new(handle);
        replacement.drafts = std::mem::take(&mut self.drafts);
        replacement.reasons = std::mem::take(&mut self.reasons);
        replacement.settled_requests = std::mem::take(&mut self.settled_requests);
        replacement.attention = std::mem::take(&mut self.attention);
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
        next.recent_models = std::mem::take(&mut self.recent_models);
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
        next.sync_error();
        *self = next;
    }

    pub(crate) fn stream_opened(&mut self) {
        let was_online = self.online;
        self.online = true;
        let refresh_catalog =
            !std::mem::take(&mut self.skip_initial_catalog_refresh) && !was_online;
        self.refresh(refresh_catalog);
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
        drafts: Drafts,
        reasons: std::collections::HashMap<String, TextEdit>,
    ) {
        self.drafts = drafts;
        self.reasons = reasons;
        agent_forms::seed_with_coverage(&self.forms, &mut self.drafts, false);
        self.sync_permission_aux_state();
    }

    pub(crate) fn has_unsaved_form_drafts(&self) -> bool {
        self.drafts.values().any(agent_forms::Draft::is_dirty)
            || self.reasons.values().any(|d| !d.text.is_empty())
    }
    pub fn toggle_picker(&mut self) {
        self.picker = !self.picker;
        if self.picker {
            self.request_providers();
            self.refresh(true)
        }
    }
    pub fn refresh_controls(&mut self) {
        self.session_error = false;
        self.permissions_lane.error = false;
        self.forms_lane.error = false;
        self.catalog_error = false;
        self.stop_error = false;
        self.agents_directory = None;
        self.providers_directory = None;
        self.sync_error();
        self.refresh(true)
    }
    pub fn record_recent_model(&mut self, reference: &serde_json::Value) {
        const MAX_RECENT_MODELS: usize = 8;
        let Some((provider, id)) = reference
            .get("providerID")
            .and_then(|v| v.as_str())
            .zip(reference.get("id").and_then(|v| v.as_str()))
        else {
            return;
        };
        if provider.is_empty() || id.is_empty() {
            return;
        }
        if self.recent_models.first().is_some_and(|head| {
            head.get("providerID").and_then(|v| v.as_str()) == Some(provider)
                && head.get("id").and_then(|v| v.as_str()) == Some(id)
        }) {
            return;
        }
        self.recent_models.retain(|existing| {
            existing.get("providerID").and_then(|v| v.as_str()) != Some(provider)
                || existing.get("id").and_then(|v| v.as_str()) != Some(id)
        });
        self.recent_models.insert(0, reference.clone());
        if self.recent_models.len() > MAX_RECENT_MODELS {
            self.recent_models.drain(MAX_RECENT_MODELS..);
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
        self.synced_thinking = None;
        self.act(Action::Model(reference));
        self.picker = false;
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
        self.synced_thinking = None;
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
        let current = self.current_agent.as_deref();
        self.agents
            .iter()
            .filter(|entry| is_child || entry.primary || current == Some(entry.id.as_str()))
            .collect()
    }
    pub fn selectable_agents(&self) -> Vec<&codenomad_client::prompt_catalogue::Named> {
        self.selectable_agents_for(self.is_child)
    }
    pub fn choose_agent_with_model(&mut self, id: String, model: Option<serde_json::Value>) {
        if self.model_locked() {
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
                self.synced_thinking = None;
                self.act(Action::AgentModel(id, reference));
            }
            None => self.act(Action::Agent(id)),
        }
    }
    pub(crate) fn session_id(&self) -> &str {
        self.handle.session_id.as_str()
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
        self.permissions.iter().any(|p| self.is_own_permission(p))
    }

    pub(crate) fn has_own_forms(&self) -> bool {
        self.forms.iter().any(|f| self.is_own_form(f))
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

    pub fn select_request(&mut self, id: String) {
        if self.permissions.iter().any(|p| p.id == id) || self.forms.iter().any(|f| f.id == id) {
            self.mission_question = None;
            self.selected_explicit = true;
            if self.selected != id {
                if let Some(loaded) = self.permission_detail_loaded.take()
                    && let Some(previous) = self.permissions.iter_mut().find(|p| p.id == loaded)
                {
                    previous.diff = Some(PermissionDiff::Deferred);
                }
                self.selected = id;
                self.permission_detail_failed = None;
                self.request_permission_detail();
            }
        }
    }

    pub(crate) fn step_request(&mut self, id: String) {
        let external = self.is_external_request(&id);
        self.select_request(id);
        self.dock_collapsed = external;
    }

    pub(crate) fn open_request(&mut self, id: String) {
        self.select_request(id);
        self.dock_collapsed = false;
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

    fn reconcile_mission_question(&mut self, form: bool, authoritative: bool) {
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

    fn can_reply_permission(&self, permission: &Permission, decision: &str) -> bool {
        match decision {
            "reject" => self.can_reject_permission(),
            "once" | "always" => {
                !self.permissions_locked()
                    && permission.supported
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

    fn can_reject_permission(&self) -> bool {
        !self.scope_missing
            && self.online
            && !self.permissions_lane.busy
            && !self.permissions_lane.reconciling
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
        let diff = if decision == "reject" {
            None
        } else {
            permission.diff.clone()
        };
        let message = self
            .reasons
            .get(&id)
            .map(|v| v.text.clone())
            .unwrap_or_default();
        let action = Action::Permission(id, decision.into(), message, diff, target_session);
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
        self.permissions_lane.generation = generation;
        self.permissions_lane.started = started;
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
    pub(crate) fn reconcile_custom_focus(&mut self) -> bool {
        let mut changed = false;
        for form in &self.forms {
            for field in &form.fields {
                if field["type"] != "multiselect" || field["custom"] != true {
                    continue;
                }
                let Some(key) = field["key"].as_str() else {
                    continue;
                };
                let Some(draft) = self.drafts.get_mut(&(form.id.clone(), key.to_string())) else {
                    continue;
                };
                if draft.custom.focused {
                    draft.custom_was_focused = true;
                } else if draft.custom_was_focused {
                    let options = agent_forms::normalized_options(field);
                    if draft.reconcile_committed_multiselect_custom(&options) {
                        changed = true;
                    }
                }
            }
        }
        changed
    }
    fn clear_form_editor_focus(&mut self) {
        for draft in self.drafts.values_mut() {
            draft.edit.focused = false;
            draft.custom.focused = false;
            draft.custom_was_focused = false;
        }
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
    fn new_session(handle: Handle, refresh_catalog: bool) -> Self {
        let mut ui = Self {
            handle: Box::new(handle),
            models: vec![],
            agents: vec![],
            current: None,
            model_pick: false,
            departed_model_pick: false,
            current_agent: None,
            is_child: false,
            synced_thinking: None,
            recent_models: vec![],
            usage: None,
            directory: None,
            model_generation: 0,
            confirmed_model_generation: 0,
            permissions: vec![],
            permission_reviews: Default::default(),
            permission_detail_job: None,
            permission_detail_loaded: None,
            permission_detail_failed: None,
            forms: vec![],
            settled_requests: Box::default(),
            confirmed_forms_generation: 0,
            drafts: Default::default(),
            reasons: Default::default(),
            selected: String::new(),
            picker: false,
            search: TextEdit::new(""),
            busy: false,
            stopping: false,
            error: false,
            session_error: false,
            catalog_error: false,
            stop_error: false,
            known: false,
            running: false,
            pending_known: false,
            online: false,
            scope_missing: false,
            attention: Default::default(),
            reading: false,
            catalog_reading: false,
            agents_reading: false,
            providers_reading: false,
            catalog_generation: 0,
            catalog_directory: None,
            models_directory: None,
            agents_directory: None,
            providers_directory: None,
            provider_names: std::collections::BTreeMap::new(),
            agents_eager_scope: None,
            agents_eager_done: false,
            agents_eager_attempts: 0,
            agents_eager_failed: false,
            agents_eager_retry_at: None,
            permissions_lane: RequestLane::default(),
            forms_lane: RequestLane::default(),
            session_forms_reading: false,
            session_forms_trailing: false,
            session_forms_started: 0,
            forms_mutation_reading: false,
            pending_form_mutation_id: None,
            forms_followup_pending: false,
            forms_followup_attempts: 0,
            forms_followup_stalls: 0,
            forms_followup_seen_dirs: std::collections::HashSet::new(),
            external_request_dirs: std::collections::HashMap::new(),
            external_form_ids: std::collections::HashMap::new(),
            external_form_ids_known: false,
            external_permission_ids: std::collections::HashMap::new(),
            external_permission_ids_known: false,
            forms_dir_coverage: Vec::new(),
            forms_session_coverage: std::collections::HashMap::new(),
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
            dock_collapsed: false,
            selected_explicit: false,
            descendant_sessions: std::collections::HashSet::new(),
            external_permissions_complete: false,
            external_permissions_complete_rev: 0,
            forms_complete_rev: 0,
            own_permissions_rev: 0,
            own_forms_rev: 0,
            external_requests_rev: 0,
            instance_id: NEXT_AGENT_INSTANCE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            mission_question: None,
        };
        ui.refresh(refresh_catalog);
        ui
    }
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
        if self
            .handle
            .jobs
            .try_send(Job::Read(catalog, self.model_generation))
            .is_ok()
        {
            self.reading = true
        }
    }
    fn dispatch_permissions_read(&mut self, generation: u64) {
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
    fn dispatch_forms_read(&mut self, generation: u64) {
        let started = codenomad_client::stream::pending_observation();
        if self
            .handle
            .forms
            .try_send(PendingJob::Read(generation))
            .is_ok()
        {
            self.forms_lane.reading = true;
            self.forms_lane.started = started;
            self.forms_lane.hint_during_job = false;
        }
    }
    fn reset_forms_followup(&mut self) {
        self.forms_followup_pending = false;
        self.forms_followup_attempts = 0;
        self.forms_followup_stalls = 0;
        self.forms_followup_seen_dirs.clear();
        self.forms_followup_at = None;
    }

    fn dispatch_session_forms_read(&mut self, generation: u64) {
        let Some(tx) = &self.handle.session_forms else {
            return;
        };
        if self.session_forms_reading || self.forms_lane.busy || self.forms_mutation_reading {
            self.session_forms_trailing = true;
            return;
        }
        let started = codenomad_client::stream::pending_observation();
        if tx.try_send(generation).is_ok() {
            self.session_forms_reading = true;
            self.session_forms_started = started;
            self.forms_lane.hint_during_job = false;
        }
    }

    pub(crate) fn refresh_forms(&mut self) {
        if self.scope_missing {
            return;
        }
        self.reset_forms_followup();
        let generation = self.forms_lane.bump();
        self.attention.invalidate_kind(1);
        self.dispatch_session_forms_read(generation);
        self.queue_forms_read(generation);
    }

    pub(crate) fn refresh_external_requests(&mut self) {
        if !self.scope_missing {
            self.reset_forms_followup();
            self.queue_forms_read(self.forms_lane.generation);
        }
    }

    pub(crate) fn poll_forms_followup(&mut self, now: f64, tx: &mut rune::Tx) {
        const MAX_GLOBAL_FORMS_FOLLOWUPS: u16 = 256;
        const MAX_GLOBAL_FORMS_STALLS: u8 = 4;
        const PROGRESS_DELAY_SECS: f64 = 0.5;
        const STALL_BASE_DELAY_SECS: f64 = 2.0;
        const MAX_DELAY_SECS: f64 = 30.0;
        if self.scope_missing
            || !self.online
            || !self.forms_followup_pending
            || self.forms_followup_attempts >= MAX_GLOBAL_FORMS_FOLLOWUPS
            || self.forms_followup_stalls > MAX_GLOBAL_FORMS_STALLS
            || self.forms_lane.reading
            || self.forms_lane.busy
            || self.forms_mutation_reading
            || self.forms_lane.trailing
        {
            return;
        }
        let delay = if self.forms_followup_stalls == 0 {
            PROGRESS_DELAY_SECS
        } else {
            (STALL_BASE_DELAY_SECS
                * (1u32 << self.forms_followup_stalls.saturating_sub(1).min(4)) as f64)
                .min(MAX_DELAY_SECS)
        };
        let retry_at = *self.forms_followup_at.get_or_insert(now + delay);
        if now < retry_at {
            tx.wake_at(retry_at);
            return;
        }
        self.forms_followup_pending = false;
        self.forms_followup_at = None;
        self.forms_followup_attempts = self.forms_followup_attempts.saturating_add(1);
        self.dispatch_forms_read(self.forms_lane.generation);
    }

    fn queue_forms_read(&mut self, generation: u64) {
        if self.forms_lane.reading || self.forms_lane.busy || self.forms_mutation_reading {
            self.forms_lane.trailing = true;
            return;
        }
        self.dispatch_forms_read(generation);
    }
    fn dispatch_catalog_read(&mut self, directory: String, generation: u64) {
        if self
            .handle
            .catalog
            .try_send(CatalogJob::Models(directory, generation))
            .is_ok()
        {
            self.catalog_reading = true;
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

    fn try_request_agents(&mut self) -> bool {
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
    fn refresh_catalog(&mut self, directory: String) {
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        self.catalog_directory = Some(directory.clone());
        if self.catalog_reading {
            self.catalog_trailing = Some(directory);
            return;
        }
        self.dispatch_catalog_read(directory, self.catalog_generation);
    }
    fn sync_catalog_scope(
        &mut self,
        session_known: bool,
        catalog_dir: Option<String>,
        force_refresh: bool,
    ) {
        if !session_known {
            if force_refresh {
                self.catalog_error = true;
                self.sync_error();
            }
            return;
        }
        let dir_changed = self.catalog_directory != catalog_dir;
        if dir_changed {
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
        let refresh = !self.known || self.running != running;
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
    fn dispatch_session_job(&mut self, job: Job) -> bool {
        if self.model_locked() || self.handle.jobs.try_send(job).is_err() {
            return false;
        }
        self.busy = true;
        self.session_error = false;
        self.sync_error();
        true
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Model(_) | Action::Agent(_) | Action::AgentModel(_, _) => {
                self.dispatch_session_job(Job::Act(action, self.model_generation));
            }
            Action::Permission(..) => {}
            Action::Answer(_, _, _, _) | Action::Cancel(_, _) => {
                if self.forms_locked() {
                    return;
                }
                let settled_id = match &action {
                    Action::Answer(id, _, _, _) | Action::Cancel(id, _) => Some(id.clone()),
                    _ => None,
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
                    self.forms_lane.busy = true;
                    self.forms_lane.started = started;
                    self.forms_lane.hint_during_job = false;
                    self.forms_lane.error = false;
                    self.sync_error();
                } else {
                    self.pending_form_mutation_id = None;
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

    fn forget_pending_request(&mut self, form: bool, id: &str) {
        self.settled_requests.record(form, id);
        if self
            .mission_question
            .as_ref()
            .is_some_and(|question| question.form == form && question.id == id)
        {
            self.mission_question = None;
        }
        if form {
            self.forms.retain(|f| f.id != id);
            self.drafts.retain(|(form_id, _), _| form_id != id);
            self.external_form_ids.retain(|_, ids| {
                ids.remove(id);
                !ids.is_empty()
            });
        } else {
            self.permissions.retain(|p| p.id != id);
            self.external_permission_ids.retain(|_, ids| {
                ids.remove(id);
                !ids.is_empty()
            });
            self.reasons.remove(id);
            self.permission_reviews.remove(id);
            if self.permission_detail_loaded.as_deref() == Some(id) {
                self.permission_detail_loaded = None;
            }
        }
        self.reconcile_selected();
    }

    fn apply_session(&mut self, s: Snapshot, generation: u64) {
        let current_activity = !std::mem::take(&mut self.activity_during_job);
        let current_usage = !std::mem::take(&mut self.usage_during_job);
        if self.online {
            self.attention
                .observe_session(s.session_known, s.root_directory.as_deref());
        }
        self.known = s.session_known;
        if generation == self.model_generation {
            self.directory = s.directory;
            if s.session_known {
                if !self.busy && self.trailing.is_none() {
                    self.model_pick = false;
                }
                if let Some(ref current) = s.current {
                    self.record_recent_model(current);
                }
                self.current = s.current;
                self.current_agent = s.agent;
                self.is_child = s.is_child;
                self.confirmed_model_generation = generation;
            }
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

    fn reconcile_selected(&mut self) {
        let ids = self.ids();
        if ids.is_empty() {
            self.dock_collapsed = false;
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
        self.dock_collapsed = self.is_external_request(&next);
        self.selected_explicit = false;
        self.selected = next;
        self.permission_detail_failed = None;
        self.request_permission_detail();
    }

    fn sync_permission_aux_state(&mut self) {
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

    fn apply_permissions(&mut self, permissions: Option<Vec<Permission>>) {
        self.apply_permissions_with_settled(permissions, None);
    }

    fn apply_permissions_with_settled(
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

    fn request_permission_detail(&mut self) {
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

    fn apply_permission_detail(&mut self, id: String, generation: u64, detail: Option<Permission>) {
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

    fn apply_forms(&mut self, forms: Option<FormsSnapshot>, settled_id: Option<&str>) {
        self.apply_forms_with_authority(forms, settled_id, true);
    }

    fn apply_forms_with_authority(
        &mut self,
        forms: Option<FormsSnapshot>,
        settled_id: Option<&str>,
        session_authoritative: bool,
    ) {
        if let Some(id) = settled_id {
            self.forget_pending_request(true, id);
        }
        let current_requests = if session_authoritative {
            !std::mem::take(&mut self.forms_lane.hint_during_job)
        } else {
            false
        };
        if session_authoritative {
            self.forms_lane.known = forms.is_some();
        }
        self.external_permissions_complete = forms
            .as_ref()
            .is_some_and(|s| s.external_permissions_known && s.external_permissions_complete);
        self.sync_pending_known();
        if let Some(mut snapshot) = forms {
            if session_authoritative {
                self.confirmed_forms_generation = self.forms_lane.generation;
            }
            let ext_known = snapshot.external_permissions_known;
            let ext_complete = snapshot.external_permissions_complete;
            let global_complete = snapshot.global_complete;
            let scanned_dirs = if !global_complete || (ext_known && !ext_complete) {
                snapshot.scanned_global_directories.clone()
            } else {
                Vec::new()
            };
            let scanned_other_sessions = snapshot.scanned_other_sessions.clone();
            let attempted_dirs = if global_complete {
                Vec::new()
            } else {
                std::mem::take(&mut snapshot.attempted_global_directories)
            };
            for (req_id, dir) in std::mem::take(&mut snapshot.external_item_directories) {
                if self.external_request_dirs.len() < 4096
                    || self.external_request_dirs.contains_key(&req_id)
                {
                    self.external_request_dirs.insert(req_id, dir);
                }
            }
            let ext_perms = std::mem::take(&mut snapshot.external_permissions);
            snapshot
                .forms
                .retain(|f| !self.settled_requests.contains(true, &f.id));
            // Update the uncapped authoritative external-form ID index BEFORE applying the
            // 128-row dock display limit so badge pruning is independent of dock truncation and
            // of whether SessionForms or GlobalForms finishes first.
            if global_complete {
                self.external_form_ids.clear();
            } else if !scanned_other_sessions.is_empty() || !scanned_dirs.is_empty() {
                let ext_dirs = &self.external_request_dirs;
                self.external_form_ids.retain(|sid, ids| {
                    if scanned_other_sessions.iter().any(|scanned| scanned == sid) {
                        return false;
                    }
                    if !scanned_dirs.is_empty() {
                        ids.retain(|fid| {
                            !ext_dirs.get(fid).is_some_and(|dir| {
                                scanned_dirs
                                    .iter()
                                    .any(|cov| codenomad_client::same_server_path(cov, dir))
                            })
                        });
                    }
                    !ids.is_empty()
                });
            }
            let own_session = self.session_id().to_owned();
            for form in &snapshot.forms {
                if let crate::agent_api::FormOwner::OtherSession(ref sid) = form.owner
                    && !sid.is_empty()
                    && sid != own_session.as_str()
                {
                    self.external_form_ids
                        .entry(sid.clone())
                        .or_default()
                        .insert(form.id.clone());
                }
            }
            self.external_form_ids_known = true;

            let mut dock_truncated = false;
            if !session_authoritative {
                let mut merged_forms: Vec<Form> = self
                    .forms
                    .iter()
                    .filter(|f| {
                        matches!(f.owner, crate::agent_api::FormOwner::Session)
                            && !self.settled_requests.contains(true, &f.id)
                    })
                    .cloned()
                    .collect();
                let mut seen: std::collections::HashSet<String> =
                    merged_forms.iter().map(|f| f.id.clone()).collect();
                for form in snapshot.forms {
                    if matches!(form.owner, crate::agent_api::FormOwner::Session) {
                        continue;
                    }
                    if merged_forms.len() >= 128 {
                        dock_truncated = true;
                        break;
                    }
                    if seen.insert(form.id.clone()) {
                        merged_forms.push(form);
                    }
                }
                snapshot.forms = merged_forms;
            } else if snapshot.forms.len() > 128 {
                snapshot.forms.drain(128..);
                dock_truncated = true;
            }
            let merged =
                snapshot.merge_prior_with_dirs(&self.forms, None, &self.external_request_dirs);
            if session_authoritative && self.online {
                self.attention.observe_kind(
                    1,
                    merged
                        .iter()
                        .filter(|f| matches!(f.owner, crate::agent_api::FormOwner::Session))
                        .map(|f| f.id.clone()),
                    current_requests,
                );
            }
            if !global_complete && session_authoritative {
                self.drafts.retain(|(id, _), _| {
                    !self.forms.iter().any(|form| {
                        form.id == *id && matches!(form.owner, crate::agent_api::FormOwner::Session)
                    }) || merged.iter().any(|form| form.id == *id)
                });
            }
            self.forms = merged;
            agent_forms::seed_with_coverage(
                &self.forms,
                &mut self.drafts,
                global_complete && !dock_truncated,
            );
            self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
            let rev = if session_authoritative {
                let r = self.forms_lane.observation();
                self.own_forms_rev = r;
                r
            } else {
                self.forms_lane.observation()
            };
            if global_complete {
                self.forms_complete_rev = rev;
                self.forms_dir_coverage.clear();
                self.forms_session_coverage.clear();
                self.reset_forms_followup();
            } else {
                const MAX_GLOBAL_FORMS_FOLLOWUPS: u16 = 256;
                const MAX_GLOBAL_FORMS_STALLS: u8 = 4;
                const MAX_TRACKED_SCANNED_DIRS: usize = 4096;
                for dir in &scanned_dirs {
                    record_dir_coverage(&mut self.forms_dir_coverage, dir, rev);
                }
                for sid in &scanned_other_sessions {
                    if self.forms_session_coverage.len() < 512
                        || self.forms_session_coverage.contains_key(sid)
                    {
                        self.forms_session_coverage
                            .entry(sid.clone())
                            .and_modify(|stamp| *stamp = (*stamp).max(rev))
                            .or_insert(rev);
                    }
                }
                let mut newly_covered = 0usize;
                for dir in scanned_dirs.iter().chain(attempted_dirs.iter()) {
                    if self.forms_followup_seen_dirs.len() >= MAX_TRACKED_SCANNED_DIRS {
                        break;
                    }
                    if self.forms_followup_seen_dirs.insert(dir.clone()) {
                        newly_covered += 1;
                    }
                }
                if newly_covered > 0 {
                    self.forms_followup_stalls = 0;
                } else {
                    self.forms_followup_stalls = self.forms_followup_stalls.saturating_add(1);
                }
                if self.forms_followup_stalls <= MAX_GLOBAL_FORMS_STALLS
                    && self.forms_followup_attempts < MAX_GLOBAL_FORMS_FOLLOWUPS
                {
                    self.forms_followup_pending = true;
                    self.forms_followup_at = None;
                } else {
                    self.forms_followup_pending = false;
                    self.forms_followup_at = None;
                }
            }
            if ext_known {
                if ext_complete {
                    self.external_permissions_complete_rev = rev;
                    self.external_perms_dir_coverage.clear();
                    self.external_permission_ids.clear();
                } else {
                    for dir in &scanned_dirs {
                        record_dir_coverage(&mut self.external_perms_dir_coverage, dir, rev);
                    }
                    if !scanned_dirs.is_empty() {
                        let ext_dirs = &self.external_request_dirs;
                        self.external_permission_ids.retain(|_, ids| {
                            ids.retain(|pid| {
                                !ext_dirs.get(pid).is_some_and(|dir| {
                                    scanned_dirs
                                        .iter()
                                        .any(|cov| codenomad_client::same_server_path(cov, dir))
                                })
                            });
                            !ids.is_empty()
                        });
                    }
                }
                // Update the uncapped authoritative external-permission ID index BEFORE applying
                // the 128-row dock display limit so badge pruning stays independent of dock
                // truncation across partial worktree scans.
                for perm in &ext_perms {
                    if self.settled_requests.contains(false, &perm.id) {
                        continue;
                    }
                    let sid = perm.target_session(&own_session);
                    if !sid.is_empty() && sid != own_session.as_str() {
                        self.external_permission_ids
                            .entry(sid.to_owned())
                            .or_default()
                            .insert(perm.id.clone());
                    }
                }
                self.external_permission_ids_known = true;
                let loaded_detail = self.permission_detail_loaded.as_deref().and_then(|id| {
                    self.permissions
                        .iter()
                        .find(|p| {
                            p.id == id
                                && !self.is_own_permission(p)
                                && p.diff != Some(PermissionDiff::Deferred)
                        })
                        .cloned()
                });
                let mut combined: Vec<Permission> = self
                    .permissions
                    .iter()
                    .filter(|p| self.is_own_permission(p))
                    .cloned()
                    .collect();
                let mut seen: std::collections::HashSet<String> =
                    combined.iter().map(|p| p.id.clone()).collect();
                let limit = combined.len() + 128;
                for mut perm in ext_perms {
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
                if !ext_complete {
                    for existing in &self.permissions {
                        if combined.len() >= limit {
                            break;
                        }
                        if !self.is_own_permission(existing) && !seen.contains(&existing.id) {
                            let dir_scanned = self
                                .external_request_dirs
                                .get(&existing.id)
                                .is_some_and(|dir| {
                                    scanned_dirs.iter().any(|scanned| {
                                        codenomad_client::same_server_path(scanned, dir)
                                    })
                                });
                            if dir_scanned {
                                self.reasons.remove(&existing.id);
                            } else if seen.insert(existing.id.clone()) {
                                combined.push(existing.clone());
                            }
                        }
                    }
                } else {
                    for existing in &self.permissions {
                        if !self.is_own_permission(existing)
                            && !combined.iter().any(|p| p.id == existing.id)
                        {
                            self.reasons.remove(&existing.id);
                        }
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
            }
            if (global_complete && (!ext_known || ext_complete))
                || self.external_request_dirs.len() > 2048
            {
                self.external_request_dirs.retain(|id, _| {
                    self.forms.iter().any(|f| f.id == *id)
                        || self.permissions.iter().any(|p| p.id == *id)
                        || self.external_form_ids.values().any(|ids| ids.contains(id))
                        || self
                            .external_permission_ids
                            .values()
                            .any(|ids| ids.contains(id))
                });
            }
            if let Some(rejection) = self.pending_field_rejection.take() {
                if self
                    .forms
                    .iter()
                    .any(|f| f.id == rejection.form_id && f.fields == rejection.submitted_fields)
                {
                    for (field_key, submitted_value) in rejection.to_mark {
                        if let Some(field_schema) = rejection
                            .submitted_fields
                            .iter()
                            .find(|f| f["key"].as_str() == Some(field_key.as_str()))
                            && let Some(draft) =
                                self.drafts.get_mut(&(rejection.form_id.clone(), field_key))
                        {
                            draft.set_server_rejected(field_schema.clone(), submitted_value);
                        }
                    }
                } else {
                    for (field_key, submitted_value) in rejection.to_mark {
                        if let Some(draft) =
                            self.drafts.get_mut(&(rejection.form_id.clone(), field_key))
                            && draft.server_rejected_value.as_ref() == Some(&submitted_value)
                        {
                            draft.clear_server_rejected();
                        }
                    }
                }
            }
        }
        self.reconcile_selected();
        self.reconcile_mission_question(
            true,
            session_authoritative && current_requests && self.forms_lane.known,
        );
    }

    fn handle_act_form_outcome(
        &mut self,
        outcome: crate::agent_api::FormReplyOutcome,
        generation: u64,
        reconcile_in_background: bool,
    ) {
        self.forms_lane.busy = false;
        self.clear_form_editor_focus();
        let submitted_deferred = self.pending_deferred_submission.take();
        let settled_id = self.pending_form_mutation_id.take();
        let ok = matches!(outcome, crate::agent_api::FormReplyOutcome::Ok);
        if self.scope_missing {
            self.forms_lane.reconciling = false;
            self.forms_mutation_reading = false;
            self.pending_field_rejection = None;
            return;
        }
        if ok && reconcile_in_background {
            if let Some(id) = settled_id.as_deref() {
                self.forget_pending_request(true, id);
                self.reconcile_selected();
            }
            self.forms_lane.error = false;
            self.forms_lane.reconciling = false;
            self.forms_mutation_reading = false;
            if generation == self.forms_lane.generation {
                self.confirmed_forms_generation = self.forms_lane.generation;
            }
            self.sync_error();
            self.dispatch_session_forms_read(self.forms_lane.generation);
            self.queue_forms_read(self.forms_lane.generation);
            return;
        }
        if let crate::agent_api::FormReplyOutcome::ValidationRejected(ref detail) = outcome
            && let Some(submitted) = submitted_deferred
        {
            let PendingDeferredSubmission {
                form_id,
                submitted_fields,
                deferred_fields,
            } = *submitted;
            let all_keys: Vec<&str> = submitted_fields
                .iter()
                .filter_map(|f| f["key"].as_str())
                .collect();
            let rejected_keys = detail
                .as_deref()
                .map(|body| extract_rejected_field_keys(body, &all_keys))
                .unwrap_or_default();
            let to_mark: Vec<(String, serde_json::Value)> = if !rejected_keys.is_empty() {
                deferred_fields
                    .into_iter()
                    .filter(|(k, _)| rejected_keys.iter().any(|r| r == k))
                    .collect()
            } else {
                Vec::new()
            };
            if !to_mark.is_empty() {
                if self
                    .forms
                    .iter()
                    .any(|f| f.id == form_id && f.fields == submitted_fields)
                {
                    for (field_key, submitted_value) in &to_mark {
                        if let Some(field_schema) = submitted_fields
                            .iter()
                            .find(|f| f["key"].as_str() == Some(field_key.as_str()))
                            && let Some(draft) =
                                self.drafts.get_mut(&(form_id.clone(), field_key.clone()))
                        {
                            draft
                                .set_server_rejected(field_schema.clone(), submitted_value.clone());
                        }
                    }
                }
                self.pending_field_rejection = Some(Box::new(PendingFieldRejection {
                    form_id,
                    submitted_fields,
                    to_mark,
                }));
            }
        }
        self.forms_lane.error = !ok;
        self.forms_lane.reconciling = true;
        self.forms_mutation_reading = reconcile_in_background;
        self.sync_error();
    }

    fn handle_act_form_snapshot(
        &mut self,
        forms: Option<FormsSnapshot>,
        settled_id: Option<&str>,
        generation: u64,
    ) {
        self.forms_mutation_reading = false;
        if self.scope_missing {
            self.forms_lane.reconciling = false;
            return;
        }
        let fresh = generation == self.forms_lane.generation;
        self.forms_lane.error |= fresh && forms.is_none();
        self.sync_error();
        if fresh {
            self.forms_lane.reconciling = forms.is_none();
            self.apply_forms(forms, settled_id);
        } else {
            if let Some(id) = settled_id {
                self.forget_pending_request(true, id);
            }
            self.forms_lane.reconciling = true;
            self.forms_lane.trailing = true;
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
                        self.session_error |= !session_known;
                        self.sync_error();
                        self.apply_session(s, generation);
                        self.sync_catalog_scope(session_known, catalog_dir, catalog);
                    }
                }
                Result::Permissions(permissions, generation) => {
                    self.permissions_lane.reading = false;
                    if !self.scope_missing && generation == self.permissions_lane.generation {
                        if permissions.is_some() {
                            self.permissions_lane.reconciling = false;
                        }
                        self.permissions_lane.error |= permissions.is_none();
                        self.sync_error();
                        self.apply_permissions(permissions);
                    }
                }
                Result::PermissionDetail(id, generation, detail) => {
                    self.apply_permission_detail(id, generation, detail);
                }
                Result::SessionForms(session_forms, generation) => {
                    self.session_forms_reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        self.forms_lane.known = session_forms.is_some();
                        self.sync_pending_known();
                        self.forms_lane.error |= session_forms.is_none();
                        self.sync_error();
                        if let Some(mut fresh_session) = session_forms {
                            self.forms_lane.reconciling = false;
                            self.confirmed_forms_generation = self.forms_lane.generation;
                            let current_requests =
                                !std::mem::take(&mut self.forms_lane.hint_during_job);
                            fresh_session.retain(|f| !self.settled_requests.contains(true, &f.id));
                            let mut seen: std::collections::HashSet<String> =
                                fresh_session.iter().map(|f| f.id.clone()).collect();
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
                            self.drafts.retain(|(id, _), _| {
                                !self.forms.iter().any(|form| {
                                    form.id == *id
                                        && matches!(
                                            form.owner,
                                            crate::agent_api::FormOwner::Session
                                        )
                                }) || fresh_session.iter().any(|form| form.id == *id)
                            });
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
                Result::GlobalForms(snapshot, generation) => {
                    self.forms_lane.reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        self.apply_forms_with_authority(Some(snapshot), None, false);
                    }
                }
                #[cfg(test)]
                Result::Forms(forms, generation) => {
                    // `forms_lane.reading` exclusively owns the background `handle.forms` worker,
                    // so every `Result::Forms` releases it even when superseded mid-reconciliation.
                    self.forms_lane.reading = false;
                    if !self.scope_missing && generation == self.forms_lane.generation {
                        if forms.is_some() {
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
                Result::ActPermission(ok, external_id, permissions, generation) => {
                    self.permissions_lane.busy = false;
                    if self.scope_missing {
                        self.permissions_lane.reconciling = false;
                    } else {
                        let fresh = generation == self.permissions_lane.generation;
                        let settled_external = ok.then_some(external_id.as_deref()).flatten();
                        self.permissions_lane.error = !ok || (fresh && permissions.is_none());
                        self.sync_error();
                        if fresh {
                            self.permissions_lane.reconciling = permissions.is_none();
                            self.apply_permissions_with_settled(permissions, settled_external);
                        } else {
                            if let Some(id) = settled_external {
                                self.forget_pending_request(false, id);
                            }
                            self.permissions_lane.reconciling = true;
                            self.permissions_lane.trailing = true;
                        }
                        if external_id.is_some() {
                            self.refresh_forms();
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
                    let _ = self.handle.jobs.try_send(Job::VerifyIdle(id, directory));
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
