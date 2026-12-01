//! One-time Mission create, edit (`mission.configure`), delete (`mission.delete`),
//! and cleanup-retry controller owned by `missions::Panel`.
mod followed;
use super::{briefs::DraftLibrary, detail::CancelToken};
use crate::platform::{self, reads::Reads};
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    missions::{
        BodyDescriptor, Cleanup, ContentOutcome, ContentRefusal, ContentSelector,
        CreateMissionOutcome, CreateMissionRequest, CreatedMission, CreationReceipt,
        DeleteMissionOutcome, DeleteMissionRequest, ExecutionProfile, LifecycleAction,
        LifecycleRequest, MISSION_NOTES_MAX, MISSION_OBJECTIVE_MAX, MISSION_TITLE_MAX,
        MissionPreferencesSnapshot, ModelRef, Profiles, TaskMode, Template, UpdateMissionOutcome,
        UpdateMissionRequest, content_digest, request_id,
    },
    settings::missions::{
        MissionBrief, MissionCatalog, MissionExecution, MissionModelRef, MissionProfiles,
        MissionTaskMode, MissionTemplate, UserMissionModel, change_mission_profile,
        mission_defaults_for, read_mission_catalog,
    },
};
use rune::edit::TextEdit;
use std::collections::BTreeMap;

pub(super) struct CreateDraft {
    pub(super) title: TextEdit,
    pub(super) objective: TextEdit,
    pub(super) notes: TextEdit,
    pub(super) template: Template,
    pub(super) task_mode: TaskMode,
    pub(super) profiles: Option<MissionProfiles>,
    pub(super) profiles_custom: bool,
    pub(super) task_mode_custom: bool,
    pub(super) profiles_open: bool,
    pub(super) start_on_creation: bool,
    pub(super) coordinator_goal: bool,
    pub(super) followed: followed::Followed,
    pub(super) request_id: String,
    pub(super) last_payload: Option<String>,
    pub(super) uncertain_request: Option<String>,
    pub(super) validation_error: Option<&'static str>,
    pub(super) calendar: Option<Box<super::calendars::NewCalendar>>,
    pub(super) brief_library: DraftLibrary,
}

impl CreateDraft {
    fn new(prefs: &MissionPreferencesSnapshot) -> Self {
        let template = Template::Custom;
        let profiles = prefs
            .defaults_valid
            .then(|| mission_defaults_for(&prefs.defaults, to_settings_template(template), true))
            .flatten();
        let task_mode = default_task_mode(prefs, template);
        Self {
            title: TextEdit::new(""),
            objective: TextEdit::new(""),
            notes: TextEdit::new(""),
            template,
            task_mode,
            profiles,
            profiles_custom: false,
            task_mode_custom: false,
            profiles_open: false,
            start_on_creation: false,
            coordinator_goal: false,
            followed: Default::default(),
            request_id: request_id().unwrap_or_else(|_| "req-create".into()),
            last_payload: None,
            uncertain_request: None,
            validation_error: None,
            calendar: None,
            brief_library: Default::default(),
        }
    }

    pub(super) fn is_composing(&self) -> bool {
        self.title.is_composing()
            || self.objective.is_composing()
            || self.notes.is_composing()
            || self
                .calendar
                .as_ref()
                .is_some_and(|calendar| calendar.schedule.is_composing())
    }

    pub(super) fn set_template(&mut self, next: Template, prefs: &MissionPreferencesSnapshot) {
        if self.template == next {
            return;
        }
        self.template = next;
        self.validation_error = None;
        if !self.profiles_custom && prefs.defaults_valid {
            self.profiles = mission_defaults_for(&prefs.defaults, to_settings_template(next), true);
        }
        if !self.task_mode_custom && prefs.defaults_valid {
            self.task_mode = default_task_mode(prefs, next);
        }
        if next == Template::Compare {
            self.profiles_open = true;
        }
    }

    pub(super) fn apply_brief(
        &mut self,
        model: UserMissionModel,
        prefs: &MissionPreferencesSnapshot,
    ) {
        self.title = TextEdit::new(&model.configuration_title());
        self.objective = TextEdit::new(&model.brief.objective);
        self.notes = TextEdit::new(&model.brief.notes);
        self.template = model.brief.template;
        self.profiles_custom = model.brief.profiles.is_some();
        self.profiles = model
            .brief
            .profiles
            .as_ref()
            .map(from_wire_profiles)
            .or_else(|| {
                prefs
                    .defaults_valid
                    .then(|| {
                        mission_defaults_for(
                            &prefs.defaults,
                            to_settings_template(self.template),
                            true,
                        )
                    })
                    .flatten()
            });
        self.task_mode_custom = model.brief.task_mode.is_some();
        self.task_mode = model
            .brief
            .task_mode
            .unwrap_or_else(|| default_task_mode(prefs, self.template));
        self.profiles_open |= self.template == Template::Compare;
        self.validation_error = None;
        self.brief_library.use_model(model);
    }

    pub(super) fn brief(&self) -> MissionBrief {
        MissionBrief {
            objective: self.objective.text.clone(),
            notes: self.notes.text.clone(),
            template: self.template,
            profiles: self.profiles_custom.then(|| {
                self.profiles
                    .as_ref()
                    .and_then(|profiles| to_wire_profiles(self.template, profiles))
                    .unwrap_or_default()
            }),
            task_mode: self.task_mode_custom.then_some(self.task_mode),
        }
    }

    pub(super) fn set_task_mode(&mut self, next: TaskMode) {
        self.task_mode = next;
        self.task_mode_custom = true;
        self.validation_error = None;
    }

    pub(super) fn set_role_agent(&mut self, role: &str, agent: Option<String>) {
        self.profiles_custom = true;
        self.validation_error = None;
        let mut exec = self.execution_for(role).unwrap_or_default();
        exec.agent = agent;
        self.profiles = change_mission_profile(self.profiles.as_ref(), role, exec);
    }

    pub(super) fn set_role_model(&mut self, role: &str, model: Option<MissionModelRef>) {
        self.profiles_custom = true;
        self.validation_error = None;
        let mut exec = self.execution_for(role).unwrap_or_default();
        exec.model = model;
        self.profiles = change_mission_profile(self.profiles.as_ref(), role, exec);
    }

    pub(super) fn execution_for(&self, role: &str) -> Option<MissionExecution> {
        let profiles = self.profiles.as_ref()?;
        if role == "coordinator" {
            profiles.coordinator.clone()
        } else {
            profiles.role(role).cloned()
        }
    }

    pub(super) fn compare_error(&self) -> Option<&'static str> {
        if self.template != Template::Compare {
            return None;
        }
        let a = self.execution_for("model-a").and_then(|e| e.model);
        let b = self.execution_for("model-b").and_then(|e| e.model);
        match (a, b) {
            (Some(a), Some(b)) if a.provider_id == b.provider_id && a.id == b.id => {
                Some("missions.compare.compare-models-identical")
            }
            (Some(_), Some(_)) => None,
            _ => Some("missions.compare.compare-models-required"),
        }
    }

    pub(super) fn wire_profiles(&self) -> Option<Profiles> {
        self.profiles
            .as_ref()
            .and_then(|p| to_wire_profiles(self.template, p))
    }

    fn build_request(&mut self) -> Result<CreateMissionRequest, &'static str> {
        let objective = self.objective.text.trim().to_owned();
        let obj_len = objective.chars().count();
        if obj_len == 0 || obj_len > MISSION_OBJECTIVE_MAX {
            return Err("missions.create.objectivePlaceholder");
        }
        let title_trimmed = self.title.text.trim();
        let title = if title_trimmed.is_empty() {
            None
        } else {
            let len = title_trimmed.chars().count();
            if len > MISSION_TITLE_MAX || title_trimmed.contains(['\r', '\n']) {
                return Err("missions.control.mutation.error");
            }
            Some(title_trimmed.to_owned())
        };
        let notes = if self.notes.text.is_empty() {
            None
        } else if self.notes.text.chars().count() > MISSION_NOTES_MAX {
            return Err("missions.control.mutation.error");
        } else {
            Some(self.notes.text.clone())
        };
        if let Some(err) = self.compare_error() {
            self.profiles_open = true;
            return Err(err);
        }
        if self.followed.exceeds_budget(&objective) {
            return Err("missions.recurrence.sourceInputTooLong");
        }
        let watched_conversation_ids: Vec<_> = self
            .followed
            .selected
            .iter()
            .map(|row| row.id.clone())
            .collect();
        let directory = if watched_conversation_ids.is_empty() {
            None
        } else {
            Some(
                self.followed
                    .page
                    .as_ref()
                    .ok_or("missions.recurrence.sourceLocationUnavailable")?
                    .scope
                    .directory()
                    .to_owned(),
            )
        };
        let profiles = self
            .wire_profiles()
            .or_else(|| self.profiles_custom.then(Profiles::default));
        let payload_key = serde_json::json!({
            "objective": &objective,
            "title": &title,
            "notes": &notes,
            "template": self.template,
            "profiles": &profiles,
            "taskMode": self.task_mode,
            "coordinatorGoal": self.coordinator_goal,
            "watchedConversationIDs": &watched_conversation_ids,
            "directory": &directory,
        })
        .to_string();
        if self.last_payload.as_deref() != Some(payload_key.as_str()) {
            if self.last_payload.is_some()
                && let Ok(fresh) = request_id()
            {
                self.request_id = fresh;
            }
            self.last_payload = Some(payload_key);
        }
        let req = CreateMissionRequest {
            request_id: self.request_id.clone(),
            objective,
            title,
            notes,
            template: self.template,
            profiles,
            task_mode: Some(self.task_mode),
            coordinator_goal: self.coordinator_goal.then_some(true),
            watched_conversation_ids,
            directory,
        };
        req.validate()
            .map_err(|_| "missions.control.mutation.error")?;
        Ok(req)
    }
}

pub(super) struct EditDraft {
    pub(super) project_id: String,
    pub(super) mission_id: String,
    pub(super) title: String,
    pub(super) expected_revision: u64,
    pub(super) template: Template,
    pub(super) task_mode: TaskMode,
    pub(super) objective: TextEdit,
    pub(super) notes: TextEdit,
    pub(super) fetch_objective: bool,
    pub(super) fetch_notes: bool,
    pub(super) notes_allow_not_found: bool,
    pub(super) bodies_ready: bool,
    pub(super) loading_bodies: bool,
    pub(super) load_failed: bool,
    pub(super) load_changed: bool,
    pub(super) needs_reload: bool,
    pub(super) conflict: bool,
    pub(super) request_id: String,
    pub(super) last_payload: Option<String>,
    pub(super) validation_error: Option<&'static str>,
    pub(super) profiles: Option<Profiles>,
    pub(super) brief_library: DraftLibrary,
}

impl EditDraft {
    pub(super) fn brief(&self) -> MissionBrief {
        MissionBrief {
            objective: self.objective.text.clone(),
            notes: self.notes.text.clone(),
            template: self.template,
            profiles: self.profiles.clone(),
            task_mode: Some(self.task_mode),
        }
    }

    pub(super) fn is_composing(&self) -> bool {
        self.objective.is_composing() || self.notes.is_composing()
    }

    fn build_request(&mut self) -> Result<UpdateMissionRequest, &'static str> {
        let objective = self.objective.text.trim().to_owned();
        let len = objective.chars().count();
        if len == 0 || len > MISSION_OBJECTIVE_MAX {
            return Err("missions.create.objectivePlaceholder");
        }
        let notes = if self.notes.text.chars().count() > MISSION_NOTES_MAX {
            return Err("missions.control.mutation.error");
        } else {
            Some(self.notes.text.clone())
        };
        let payload_key = serde_json::json!({
            "revision": self.expected_revision,
            "objective": &objective,
            "notes": &notes,
        })
        .to_string();
        if self.last_payload.as_deref() != Some(payload_key.as_str()) {
            if self.last_payload.is_some()
                && let Ok(fresh) = request_id()
            {
                self.request_id = fresh;
            }
            self.last_payload = Some(payload_key);
        }
        let req = UpdateMissionRequest {
            request_id: self.request_id.clone(),
            expected_revision: self.expected_revision,
            objective,
            notes,
        };
        req.validate()
            .map_err(|_| "missions.control.mutation.error")?;
        Ok(req)
    }
}

pub(super) struct DeleteDraft {
    pub(super) mission_id: String,
    pub(super) title: String,
    pub(super) expected_revision: u64,
    pub(super) delete_managed_sessions: bool,
    pub(super) request_id: String,
    pub(super) attempted: bool,
}

pub(super) enum Mode {
    Create(Box<CreateDraft>),
    Edit(Box<EditDraft>),
    Delete(DeleteDraft),
}

pub(super) enum PollEffect {
    None,
    Created(String),
    Updated,
    Deleted(String),
    RefreshDirectory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ReadFieldError {
    Failed,
    Changed,
    AuthExpired,
}

enum Event {
    PrefsLoaded(Result<MissionPreferencesSnapshot, ()>),
    CatalogLoaded(Result<MissionCatalog, ()>),
    EditBodiesLoaded {
        read_serial: u64,
        mission_id: String,
        result: Result<(Option<String>, Option<String>), ReadFieldError>,
    },
    CreateDone {
        serial: u64,
        request_id: String,
        outcome: CreateMissionOutcome,
    },
    ReceiptDone {
        serial: u64,
        outcome: CreationReceipt,
    },
    UpdateDone {
        serial: u64,
        outcome: UpdateMissionOutcome,
    },
    DeleteDone {
        serial: u64,
        mission_id: String,
        outcome: DeleteMissionOutcome,
    },
    CleanupRetryDone {
        serial: u64,
        outcome: DeleteMissionOutcome,
    },
}

pub(super) struct OneTimeController {
    out: Sender<Event>,
    incoming: Receiver<Event>,
    serial: u64,
    read_serial: u64,
    pub(super) mode: Option<Mode>,
    held_creation: Option<Box<CreateDraft>>,
    pub(super) busy: bool,
    pub(super) error: Option<&'static str>,
    pub(super) status_note: Option<&'static str>,
    pub(super) catalog: Option<MissionCatalog>,
    pub(super) catalog_loading: bool,
    pub(super) catalog_failed: bool,
    pub(super) prefs: MissionPreferencesSnapshot,
    pub(super) prefs_loaded: bool,
    pub(super) prefs_loading: bool,
    active_mutation: Option<u64>,
    read_cancel: Option<CancelToken>,
    catalog_cancel: Option<CancelToken>,
    prefs_cancel: Option<CancelToken>,
    auth_expired: Option<Backend>,
}

impl Default for OneTimeController {
    fn default() -> Self {
        let (out, incoming) = bounded(16);
        Self {
            out,
            incoming,
            serial: 0,
            read_serial: 0,
            mode: None,
            held_creation: None,
            busy: false,
            error: None,
            status_note: None,
            catalog: None,
            catalog_loading: false,
            catalog_failed: false,
            prefs: MissionPreferencesSnapshot::default(),
            prefs_loaded: false,
            prefs_loading: false,
            active_mutation: None,
            read_cancel: None,
            catalog_cancel: None,
            prefs_cancel: None,
            auth_expired: None,
        }
    }
}

impl OneTimeController {
    pub(super) fn create_draft_mut(&mut self) -> Option<&mut CreateDraft> {
        match self.mode.as_mut()? {
            Mode::Create(draft) => Some(draft),
            _ => None,
        }
    }

    pub(super) fn is_composing(&self) -> bool {
        match &self.mode {
            Some(Mode::Create(d)) => d.is_composing(),
            Some(Mode::Edit(d)) => d.is_composing(),
            Some(Mode::Delete(_)) | None => false,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }

    pub(super) fn cancel_reads(&mut self) {
        if let Some(Mode::Create(draft)) = &mut self.mode {
            if let Some(calendar) = draft.calendar.as_mut() {
                calendar.coordinator.cancel();
            }
            draft.followed.cancel();
        }
        if let Some(cancel) = self.read_cancel.take() {
            cancel.cancel();
            self.read_serial = self.read_serial.wrapping_add(1);
            if let Some(Mode::Edit(draft)) = &mut self.mode
                && draft.loading_bodies
            {
                draft.loading_bodies = false;
                draft.needs_reload = true;
            }
        }
        if let Some(cancel) = self.catalog_cancel.take() {
            cancel.cancel();
            self.catalog_loading = false;
        }
        if let Some(cancel) = self.prefs_cancel.take() {
            cancel.cancel();
            self.prefs_loading = false;
        }
    }

    pub(super) fn resume_reads(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        project_hint: Option<&str>,
    ) {
        if self.mode.is_none() {
            return;
        }
        if !self.prefs_loaded && !self.prefs_loading {
            self.load_prefs(backend, reads, wake);
        }
        match &mut self.mode {
            Some(Mode::Create(draft)) => {
                if draft.uncertain_request.is_none()
                    && let Some(more) = draft.followed.resume_needed()
                {
                    draft.followed.load(backend, project_hint, wake, more);
                }
                if draft.profiles_open
                    && self.catalog.is_none()
                    && !self.catalog_loading
                    && !self.catalog_failed
                {
                    self.ensure_catalog(backend, reads, wake);
                }
            }
            Some(Mode::Edit(draft)) => {
                if !draft.bodies_ready && !draft.loading_bodies && draft.needs_reload {
                    if draft.project_id.is_empty()
                        && let Some(hint) = project_hint
                        && !hint.is_empty()
                    {
                        draft.project_id = hint.to_owned();
                    }
                    if !draft.project_id.is_empty() {
                        draft.needs_reload = false;
                        draft.loading_bodies = true;
                        draft.load_failed = false;
                        draft.load_changed = false;
                        let project = draft.project_id.clone();
                        let mid = draft.mission_id.clone();
                        let fetch_obj = draft.fetch_objective;
                        let fetch_notes = draft.fetch_notes;
                        let allow_nf = draft.notes_allow_not_found;
                        self.load_edit_bodies(
                            backend,
                            reads,
                            wake,
                            &project,
                            &mid,
                            fetch_obj,
                            fetch_notes,
                            allow_nf,
                        );
                    }
                }
            }
            Some(Mode::Delete(_)) | None => {}
        }
    }

    pub(super) fn reset_for_rebind(&mut self) {
        self.cancel_reads();
        if let Some(calendar) = self
            .create_draft_mut()
            .and_then(|draft| draft.calendar.as_mut())
        {
            calendar.coordinator.invalidate();
        }
        self.catalog = None;
        self.catalog_failed = false;
        self.prefs_loaded = false;
        self.prefs_loading = false;
    }

    pub(super) fn reset_followed_scope(&mut self) {
        if !self.busy
            && let Some(Mode::Create(draft)) = &mut self.mode
            && draft.uncertain_request.is_none()
        {
            draft.followed = Default::default();
        }
    }

    pub(super) fn close(&mut self) {
        if self.busy {
            return;
        }
        self.cancel_reads();
        if let Some(Mode::Create(draft)) = self.mode.take()
            && (draft.uncertain_request.is_some()
                || draft
                    .calendar
                    .as_ref()
                    .is_some_and(|calendar| calendar.last_request.is_some()))
        {
            self.held_creation = Some(draft);
        }
        self.error = None;
        self.status_note = None;
    }

    pub(super) fn open_create(&mut self, backend: &Backend, reads: &Reads, wake: &Wake) {
        if self.busy || self.is_open() {
            return;
        }
        self.cancel_reads();
        self.status_note = None;
        if let Some(held) = self.held_creation.take() {
            let calendar = held.calendar.is_some();
            self.mode = Some(Mode::Create(held));
            self.error = Some(if calendar {
                "missions.scheduling.uncertain"
            } else {
                "missions.control.run.error"
            });
            return;
        }
        self.error = None;
        self.mode = Some(Mode::Create(Box::new(CreateDraft::new(&self.prefs))));
        if !self.prefs_loaded {
            self.load_prefs(backend, reads, wake);
        }
    }

    pub(super) fn settle_calendar_creation(&mut self, id: &str) -> bool {
        let matches = |draft: &CreateDraft| {
            draft
                .calendar
                .as_ref()
                .is_some_and(|calendar| calendar.calendar_id == id)
        };
        if self.create_draft_mut().is_some_and(|draft| matches(draft)) {
            if let Some(calendar) = self
                .create_draft_mut()
                .and_then(|draft| draft.calendar.as_mut())
            {
                calendar.last_request = None;
            }
            self.close();
            return true;
        }
        if self.held_creation.as_deref().is_some_and(matches) {
            self.held_creation = None;
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_edit(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        project_id: &str,
        mission_id: &str,
        title: &str,
        revision: u64,
        template: Template,
        task_mode: TaskMode,
        fetch_objective: bool,
        fetch_notes: bool,
        notes_allow_not_found: bool,
    ) {
        if self.busy || self.is_open() {
            return;
        }
        self.cancel_reads();
        self.error = None;
        self.status_note = None;
        let needs_fetch = fetch_objective || fetch_notes;
        let missing_project = needs_fetch && project_id.is_empty();
        let loading_bodies = needs_fetch && !missing_project;
        let bodies_ready = !needs_fetch;
        let draft = EditDraft {
            project_id: project_id.to_owned(),
            mission_id: mission_id.to_owned(),
            title: title.to_owned(),
            expected_revision: revision,
            template,
            task_mode,
            objective: TextEdit::new(""),
            notes: TextEdit::new(""),
            fetch_objective,
            fetch_notes,
            notes_allow_not_found,
            bodies_ready,
            loading_bodies,
            load_failed: missing_project,
            load_changed: false,
            needs_reload: false,
            conflict: false,
            request_id: request_id().unwrap_or_else(|_| "req-edit".into()),
            last_payload: None,
            validation_error: None,
            profiles: None,
            brief_library: Default::default(),
        };
        self.mode = Some(Mode::Edit(Box::new(draft)));
        if loading_bodies {
            self.load_edit_bodies(
                backend,
                reads,
                wake,
                project_id,
                mission_id,
                fetch_objective,
                fetch_notes,
                notes_allow_not_found,
            );
        }
    }

    pub(super) fn retry_edit_bodies(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        project_hint: Option<&str>,
        revision_hint: Option<u64>,
    ) {
        if self.busy {
            return;
        }
        let Some(Mode::Edit(draft)) = &mut self.mode else {
            return;
        };
        if draft.loading_bodies {
            return;
        }
        if let Some(hint) = project_hint
            && !hint.is_empty()
        {
            draft.project_id = hint.to_owned();
        }
        if let Some(rev) = revision_hint
            && rev > draft.expected_revision
        {
            draft.expected_revision = rev;
            draft.last_payload = None;
            if let Ok(fresh) = request_id() {
                draft.request_id = fresh;
            }
        }
        if draft.project_id.is_empty() {
            draft.bodies_ready = false;
            draft.load_failed = true;
            return;
        }
        let project = draft.project_id.clone();
        let mid = draft.mission_id.clone();
        let fetch_obj = true;
        let fetch_notes = true;
        let allow_nf = true;
        draft.fetch_objective = fetch_obj;
        draft.fetch_notes = fetch_notes;
        draft.notes_allow_not_found = allow_nf;
        draft.bodies_ready = false;
        draft.loading_bodies = true;
        draft.load_failed = false;
        draft.load_changed = false;
        draft.needs_reload = false;
        draft.conflict = false;
        self.error = None;
        self.load_edit_bodies(
            backend,
            reads,
            wake,
            &project,
            &mid,
            fetch_obj,
            fetch_notes,
            allow_nf,
        );
    }

    pub(super) fn open_delete(
        &mut self,
        backend: &Backend,
        reads: &Reads,
        wake: &Wake,
        mission_id: &str,
        title: &str,
        revision: u64,
    ) {
        if self.busy || self.is_open() {
            return;
        }
        self.cancel_reads();
        self.error = None;
        self.status_note = None;
        let draft = DeleteDraft {
            mission_id: mission_id.to_owned(),
            title: title.to_owned(),
            expected_revision: revision,
            delete_managed_sessions: self.prefs.delete_managed_sessions,
            request_id: request_id().unwrap_or_else(|_| "req-delete".into()),
            attempted: false,
        };
        self.mode = Some(Mode::Delete(draft));
        if !self.prefs_loaded {
            self.load_prefs(backend, reads, wake);
        }
    }

    pub(super) fn ensure_catalog(&mut self, backend: &Backend, _reads: &Reads, wake: &Wake) {
        if self.catalog.is_some() || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_failed = false;
        let (cancel, signal) = CancelToken::new();
        self.catalog_cancel = Some(cancel);
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let ws = backend.workspace.clone();
            let result = signal
                .run(async {
                    read_mission_catalog(&backend, &ws, None, None)
                        .await
                        .map_err(|_| ())
                })
                .await;
            if let Some(result) = result
                && !signal.is_cancelled()
                && out.send(Event::CatalogLoaded(result)).await.is_ok()
            {
                wake();
            }
        });
    }

    fn load_prefs(&mut self, backend: &Backend, _reads: &Reads, wake: &Wake) {
        self.prefs_loading = true;
        let (cancel, signal) = CancelToken::new();
        self.prefs_cancel = Some(cancel);
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let result = signal
                .run(async {
                    backend
                        .read_mission_preferences_snapshot()
                        .await
                        .map_err(|_| ())
                })
                .await;
            if let Some(result) = result
                && !signal.is_cancelled()
                && out.send(Event::PrefsLoaded(result)).await.is_ok()
            {
                wake();
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn load_edit_bodies(
        &mut self,
        backend: &Backend,
        _reads: &Reads,
        wake: &Wake,
        project_id: &str,
        mission_id: &str,
        fetch_objective: bool,
        fetch_notes: bool,
        notes_allow_not_found: bool,
    ) {
        let (cancel, signal) = CancelToken::new();
        self.read_cancel = Some(cancel);
        self.read_serial = self.read_serial.wrapping_add(1);
        let read_serial = self.read_serial;
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        let project = project_id.to_owned();
        let mid = mission_id.to_owned();
        platform::spawn(async move {
            let outcome = signal
                .run(async {
                    let objective = if fetch_objective {
                        Some(read_whole_field(&backend, &project, &mid, "objective", false).await?)
                    } else {
                        None
                    };
                    let notes = if fetch_notes {
                        Some(
                            read_whole_field(
                                &backend,
                                &project,
                                &mid,
                                "notes",
                                notes_allow_not_found,
                            )
                            .await?,
                        )
                    } else {
                        None
                    };
                    Ok((objective, notes))
                })
                .await;
            if let Some(result) = outcome
                && !signal.is_cancelled()
            {
                let _ = out
                    .send(Event::EditBodiesLoaded {
                        read_serial,
                        mission_id: mid,
                        result,
                    })
                    .await;
                wake();
            }
        });
    }

    pub(super) fn submit(&mut self, backend: &Backend, wake: &Wake) {
        if self.busy {
            return;
        }
        self.error = None;
        self.status_note = None;
        match &mut self.mode {
            Some(Mode::Create(draft)) => {
                if draft.uncertain_request.is_some() || draft.followed.loading() {
                    return;
                }
                draft.validation_error = None;
                let request = match draft.build_request() {
                    Ok(req) => req,
                    Err(err_key) => {
                        draft.validation_error = Some(err_key);
                        return;
                    }
                };
                let start_on_creation = draft.start_on_creation;
                let req_id = request.request_id.clone();
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                self.active_mutation = Some(serial);
                self.busy = true;
                self.status_note = Some("missions.control.mutation.pending");
                let backend = backend.clone();
                let out = self.out.clone();
                let wake = wake.clone();
                platform::spawn(async move {
                    let outcome = backend
                        .create_mission(&request)
                        .await
                        .unwrap_or(CreateMissionOutcome::Uncertain);
                    if start_on_creation
                        && let CreateMissionOutcome::Created(CreatedMission {
                            revision,
                            fresh: true,
                            lifecycle_target: Some(target),
                            ..
                        }) = &outcome
                        && let Ok(start_req) =
                            LifecycleRequest::new(LifecycleAction::Start, *revision, false)
                    {
                        let _ = backend.control_mission(target, &start_req).await;
                    }
                    let _ = out
                        .send(Event::CreateDone {
                            serial,
                            request_id: req_id,
                            outcome,
                        })
                        .await;
                    wake();
                });
            }
            Some(Mode::Edit(draft)) => {
                if !draft.bodies_ready || draft.loading_bodies || draft.load_failed {
                    return;
                }
                draft.validation_error = None;
                let request = match draft.build_request() {
                    Ok(req) => req,
                    Err(err_key) => {
                        draft.validation_error = Some(err_key);
                        return;
                    }
                };
                let mission_id = draft.mission_id.clone();
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                self.active_mutation = Some(serial);
                self.busy = true;
                self.status_note = Some("missions.control.mutation.pending");
                let backend = backend.clone();
                let out = self.out.clone();
                let wake = wake.clone();
                platform::spawn(async move {
                    let outcome = backend
                        .update_mission(&mission_id, &request)
                        .await
                        .unwrap_or(UpdateMissionOutcome::Failed);
                    let _ = out.send(Event::UpdateDone { serial, outcome }).await;
                    wake();
                });
            }
            Some(Mode::Delete(draft)) => {
                if self.prefs_loading && !draft.attempted {
                    return;
                }
                draft.attempted = true;
                let request = DeleteMissionRequest {
                    request_id: draft.request_id.clone(),
                    expected_revision: draft.expected_revision,
                    delete_managed_sessions: draft.delete_managed_sessions,
                };
                let mission_id = draft.mission_id.clone();
                self.serial = self.serial.wrapping_add(1);
                let serial = self.serial;
                self.active_mutation = Some(serial);
                self.busy = true;
                self.status_note = Some("missions.control.mutation.pending");
                let backend = backend.clone();
                let out = self.out.clone();
                let wake = wake.clone();
                platform::spawn(async move {
                    let outcome = backend
                        .delete_mission(&mission_id, &request)
                        .await
                        .unwrap_or(DeleteMissionOutcome::Unconfirmed);
                    let _ = out
                        .send(Event::DeleteDone {
                            serial,
                            mission_id,
                            outcome,
                        })
                        .await;
                    wake();
                });
            }
            None => {}
        }
    }

    pub(super) fn reconcile_creation(&mut self, backend: &Backend, wake: &Wake) {
        if self.busy {
            return;
        }
        let Some(Mode::Create(draft)) = &self.mode else {
            return;
        };
        let Some(req_id) = draft.uncertain_request.clone() else {
            return;
        };
        self.error = None;
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.active_mutation = Some(serial);
        self.busy = true;
        self.status_note = Some("missions.control.run.checking");
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let outcome = backend
                .mission_creation_receipt(&req_id)
                .await
                .unwrap_or(CreationReceipt::Unknown);
            let _ = out.send(Event::ReceiptDone { serial, outcome }).await;
            wake();
        });
    }

    pub(super) fn retry_cleanup(&mut self, backend: &Backend, cleanup: &Cleanup, wake: &Wake) {
        if self.busy {
            return;
        }
        let request = DeleteMissionRequest {
            request_id: cleanup.request_id.clone(),
            expected_revision: cleanup.expected_revision,
            delete_managed_sessions: cleanup.delete_managed_sessions,
        };
        if request.validate().is_err() {
            return;
        }
        let mission_id = cleanup.mission_id.clone();
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.active_mutation = Some(serial);
        self.busy = true;
        self.error = None;
        self.status_note = Some("missions.cleanup.retrying");
        let backend = backend.clone();
        let out = self.out.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let outcome = backend
                .delete_mission(&mission_id, &request)
                .await
                .unwrap_or(DeleteMissionOutcome::Unconfirmed);
            let _ = out.send(Event::CleanupRetryDone { serial, outcome }).await;
            wake();
        });
    }

    pub(super) fn poll(&mut self, backend: &Backend) -> (bool, PollEffect) {
        let mut changed = false;
        if let Some(Mode::Create(draft)) = &mut self.mode {
            if let Some(calendar) = draft.calendar.as_mut() {
                changed |= calendar.coordinator.poll();
            }
            changed |= draft.followed.poll();
        }
        let mut effect = PollEffect::None;
        while let Ok(ev) = self.incoming.try_recv() {
            match ev {
                Event::PrefsLoaded(result) => {
                    self.prefs_cancel = None;
                    self.prefs_loading = false;
                    changed = true;
                    if let Ok(prefs) = result {
                        self.prefs = prefs;
                        self.prefs_loaded = true;
                        match &mut self.mode {
                            Some(Mode::Create(d)) => {
                                if !d.profiles_custom && self.prefs.defaults_valid {
                                    d.profiles = mission_defaults_for(
                                        &self.prefs.defaults,
                                        to_settings_template(d.template),
                                        true,
                                    );
                                }
                                if !d.task_mode_custom && self.prefs.defaults_valid {
                                    d.task_mode = default_task_mode(&self.prefs, d.template);
                                }
                            }
                            Some(Mode::Delete(d)) if !d.attempted => {
                                d.delete_managed_sessions = self.prefs.delete_managed_sessions;
                            }
                            _ => {}
                        }
                    }
                }
                Event::CatalogLoaded(result) => {
                    self.catalog_cancel = None;
                    self.catalog_loading = false;
                    match result {
                        Ok(catalog) => {
                            self.catalog = Some(catalog);
                            self.catalog_failed = false;
                        }
                        Err(()) => {
                            self.catalog_failed = true;
                        }
                    }
                    changed = true;
                }
                Event::EditBodiesLoaded {
                    read_serial,
                    mission_id,
                    result,
                } => {
                    if read_serial != self.read_serial {
                        continue;
                    }
                    self.read_cancel = None;
                    if let Some(Mode::Edit(draft)) = &mut self.mode
                        && draft.mission_id == mission_id
                    {
                        draft.loading_bodies = false;
                        draft.needs_reload = false;
                        match result {
                            Ok((objective, notes)) => {
                                if let Some(obj) = objective {
                                    draft.objective = TextEdit::new(&obj);
                                }
                                if let Some(n) = notes {
                                    draft.notes = TextEdit::new(&n);
                                }
                                draft.bodies_ready = true;
                                draft.load_failed = false;
                                draft.load_changed = false;
                            }
                            Err(ReadFieldError::AuthExpired) => {
                                self.auth_expired = Some(backend.clone());
                                draft.bodies_ready = false;
                                draft.load_failed = true;
                                draft.load_changed = false;
                            }
                            Err(ReadFieldError::Changed) => {
                                draft.bodies_ready = false;
                                draft.load_failed = true;
                                draft.load_changed = true;
                            }
                            Err(ReadFieldError::Failed) => {
                                draft.bodies_ready = false;
                                draft.load_failed = true;
                                draft.load_changed = false;
                            }
                        }
                        changed = true;
                    }
                }
                Event::CreateDone {
                    serial,
                    request_id,
                    outcome,
                } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        CreateMissionOutcome::Created(created) => {
                            self.mode = None;
                            self.error = None;
                            effect = PollEffect::Created(created.id);
                        }
                        CreateMissionOutcome::Rejected { code } => {
                            self.error = Some(create_error_key(code.as_deref()));
                        }
                        CreateMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                            self.error = Some("missions.control.mutation.error");
                        }
                        CreateMissionOutcome::Uncertain => {
                            if let Some(Mode::Create(draft)) = &mut self.mode {
                                draft.uncertain_request = Some(request_id);
                            }
                            self.error = Some("missions.control.run.error");
                        }
                    }
                }
                Event::ReceiptDone { serial, outcome } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        CreationReceipt::Created(created) => {
                            self.mode = None;
                            self.held_creation = None;
                            self.error = None;
                            effect = PollEffect::Created(created.id);
                        }
                        CreationReceipt::Rejected => {
                            self.held_creation = None;
                            if let Some(Mode::Create(draft)) = &mut self.mode {
                                draft.uncertain_request = None;
                                draft.last_payload = None;
                                if let Ok(fresh) = request_id() {
                                    draft.request_id = fresh;
                                }
                            }
                            self.error = Some("missions.control.mutation.error");
                        }
                        CreationReceipt::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                        }
                        CreationReceipt::Unknown => {
                            self.error = Some("missions.control.run.error");
                        }
                    }
                }
                Event::UpdateDone { serial, outcome } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        UpdateMissionOutcome::Saved { .. } => {
                            self.mode = None;
                            self.error = None;
                            effect = PollEffect::Updated;
                        }
                        UpdateMissionOutcome::Conflict => {
                            if let Some(Mode::Edit(draft)) = &mut self.mode {
                                draft.conflict = true;
                            }
                            self.error = Some("missions.control.mutation.conflict");
                            effect = PollEffect::RefreshDirectory;
                        }
                        UpdateMissionOutcome::RequestConflict => {
                            self.error = Some("missions.control.mutation.requestConflict");
                        }
                        UpdateMissionOutcome::Forbidden => {
                            self.error = Some("missions.control.mutation.forbidden");
                        }
                        UpdateMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                            self.error = Some("missions.control.mutation.error");
                        }
                        UpdateMissionOutcome::Failed => {
                            self.error = Some("missions.control.mutation.error");
                        }
                    }
                }
                Event::DeleteDone {
                    serial,
                    mission_id,
                    outcome,
                } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        DeleteMissionOutcome::Deleted | DeleteMissionOutcome::PendingCleanup => {
                            self.mode = None;
                            self.error = None;
                            effect = PollEffect::Deleted(mission_id);
                        }
                        DeleteMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                            self.error = Some("missions.cleanup.error.unconfirmed");
                        }
                        other => {
                            self.error = Some(delete_error_key(other));
                            effect = PollEffect::RefreshDirectory;
                        }
                    }
                }
                Event::CleanupRetryDone { serial, outcome } => {
                    if self.active_mutation != Some(serial) {
                        continue;
                    }
                    self.active_mutation = None;
                    self.busy = false;
                    self.status_note = None;
                    changed = true;
                    match outcome {
                        DeleteMissionOutcome::Deleted => {
                            self.error = None;
                            effect = PollEffect::RefreshDirectory;
                        }
                        DeleteMissionOutcome::AuthExpired => {
                            self.auth_expired = Some(backend.clone());
                        }
                        other => {
                            self.error = Some(delete_error_key(other));
                            effect = PollEffect::RefreshDirectory;
                        }
                    }
                }
            }
        }
        (changed, effect)
    }
}

async fn read_whole_field(
    backend: &Backend,
    project: &str,
    mission: &str,
    field: &str,
    allow_not_found: bool,
) -> Result<String, ReadFieldError> {
    read_field(backend, project, mission, field, allow_not_found, None).await
}

pub(super) async fn read_brief_field(
    backend: &Backend,
    project: &str,
    mission: &str,
    field: &str,
    descriptor: &BodyDescriptor,
) -> Result<String, ReadFieldError> {
    if descriptor.characters > MISSION_OBJECTIVE_MAX as u64 {
        return Err(ReadFieldError::Failed);
    }
    let text = if descriptor.characters == 0 {
        String::new()
    } else {
        read_field(
            backend,
            project,
            mission,
            field,
            false,
            Some(&descriptor.digest),
        )
        .await?
    };
    (text.encode_utf16().count() as u64 == descriptor.characters
        && content_digest(&text) == descriptor.digest)
        .then_some(text)
        .ok_or(ReadFieldError::Changed)
}

async fn read_field(
    backend: &Backend,
    project: &str,
    mission: &str,
    field: &str,
    allow_not_found: bool,
    digest: Option<&str>,
) -> Result<String, ReadFieldError> {
    const MAX_SLICES: usize = 64;
    let selector = ContentSelector::mission(field);
    let mut offset = 0u64;
    let mut expected_digest = digest.map(str::to_owned);
    let mut out = String::new();
    for _ in 0..MAX_SLICES {
        match backend
            .mission_content(
                project,
                mission,
                &selector,
                offset,
                expected_digest.as_deref(),
            )
            .await
        {
            Ok(ContentOutcome::Slice { slice, .. }) => {
                if expected_digest.is_none() {
                    expected_digest = Some(slice.digest.clone());
                }
                out.push_str(&slice.text);
                match slice.next {
                    Some(next) if next > offset => offset = next,
                    Some(_) => return Err(ReadFieldError::Failed),
                    None => return Ok(out),
                }
            }
            Ok(ContentOutcome::Refused {
                refusal: ContentRefusal::ContentNotFound,
                ..
            }) if allow_not_found && offset == 0 => return Ok(String::new()),
            Ok(ContentOutcome::Refused {
                refusal: ContentRefusal::ContentChanged,
                ..
            }) => return Err(ReadFieldError::Changed),
            Ok(ContentOutcome::Refused { .. }) | Err(_) => return Err(ReadFieldError::Failed),
            Ok(ContentOutcome::AuthExpired) => return Err(ReadFieldError::AuthExpired),
        }
    }
    Err(ReadFieldError::Failed)
}

fn create_error_key(code: Option<&str>) -> &'static str {
    match code {
        Some("compare-models-required") => "missions.compare.compare-models-required",
        Some("compare-models-identical") => "missions.compare.compare-models-identical",
        Some("creation-capacity") => "missions.control.creation.capacity",
        Some("creation-unavailable") => "missions.control.creation.unavailable",
        Some("creation-worktree-deleting") => "missions.control.creation.worktreeDeleting",
        Some("forbidden") => "missions.control.mutation.forbidden",
        Some("request-conflict") => "missions.control.mutation.requestConflict",
        _ => "missions.control.mutation.error",
    }
}

fn delete_error_key(outcome: DeleteMissionOutcome) -> &'static str {
    match outcome {
        DeleteMissionOutcome::PendingCleanup => "missions.cleanup.error.pending",
        DeleteMissionOutcome::RevisionConflict => "missions.cleanup.error.revisionConflict",
        DeleteMissionOutcome::RequestConflict => "missions.cleanup.error.requestConflict",
        DeleteMissionOutcome::ControlPending => "missions.cleanup.error.controlPending",
        DeleteMissionOutcome::Forbidden => "missions.cleanup.error.forbidden",
        DeleteMissionOutcome::Missing => "missions.cleanup.error.missing",
        DeleteMissionOutcome::Deleted
        | DeleteMissionOutcome::AuthExpired
        | DeleteMissionOutcome::Unconfirmed => "missions.cleanup.error.unconfirmed",
    }
}

pub(super) fn to_settings_template(template: Template) -> MissionTemplate {
    match template {
        Template::Custom => MissionTemplate::Custom,
        Template::Debug => MissionTemplate::Debug,
        Template::Wayfinder => MissionTemplate::Wayfinder,
        Template::Delivery => MissionTemplate::Delivery,
        Template::Compare => MissionTemplate::Compare,
    }
}

pub(super) fn to_settings_task_mode(mode: TaskMode) -> MissionTaskMode {
    match mode {
        TaskMode::Native => MissionTaskMode::Native,
        TaskMode::Independent => MissionTaskMode::Independent,
    }
}

pub(super) fn default_task_mode(
    prefs: &MissionPreferencesSnapshot,
    template: Template,
) -> TaskMode {
    let target = to_settings_template(template);
    let specific = prefs
        .defaults
        .iter()
        .find(|d| {
            d.template
                == codenomad_client::settings::missions::MissionDefaultScope::Template(target)
        })
        .and_then(|d| d.task_mode);
    let base = prefs
        .defaults
        .iter()
        .find(|d| d.template == codenomad_client::settings::missions::MissionDefaultScope::All)
        .and_then(|d| d.task_mode);
    match specific.or(base) {
        Some(MissionTaskMode::Independent) => TaskMode::Independent,
        _ => TaskMode::Native,
    }
}

fn to_wire_exec(exec: &MissionExecution) -> ExecutionProfile {
    ExecutionProfile {
        agent: exec.agent.clone(),
        model: exec.model.as_ref().map(|m| ModelRef {
            provider_id: m.provider_id.clone(),
            id: m.id.clone(),
            variant: m.variant.clone(),
        }),
    }
}

fn from_wire_profiles(profiles: &Profiles) -> MissionProfiles {
    let convert = |execution: &ExecutionProfile| MissionExecution {
        agent: execution.agent.clone(),
        model: execution.model.as_ref().map(|model| MissionModelRef {
            provider_id: model.provider_id.clone(),
            id: model.id.clone(),
            variant: model.variant.clone(),
        }),
    };
    MissionProfiles {
        coordinator: profiles.coordinator.as_ref().map(convert),
        roles: profiles
            .roles
            .iter()
            .flatten()
            .map(|(role, execution)| (role.clone(), convert(execution)))
            .collect(),
    }
}

pub(super) fn to_wire_profiles(template: Template, profiles: &MissionProfiles) -> Option<Profiles> {
    let coordinator = profiles.coordinator.as_ref().map(to_wire_exec);
    let allowed = template.allowed_roles();
    let mut roles = BTreeMap::new();
    for (role, exec) in &profiles.roles {
        if allowed.contains(&role.as_str()) {
            roles.insert(role.clone(), to_wire_exec(exec));
        }
    }
    if coordinator.is_none() && roles.is_empty() {
        return None;
    }
    Some(Profiles {
        coordinator,
        roles: (!roles.is_empty()).then_some(roles),
    })
}

#[cfg(test)]
mod tests;
