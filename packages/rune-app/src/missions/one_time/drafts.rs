use super::wire::{from_wire_profiles, to_wire_profiles};
use crate::{missions::briefs::DraftLibrary, model_picker::PickerState};
use codenomad_client::{
    missions::{
        CreateMissionRequest, MISSION_NOTES_MAX, MISSION_OBJECTIVE_MAX, MISSION_TITLE_MAX,
        MissionPreferencesSnapshot, Profiles, TaskMode, Template, UpdateMissionRequest, request_id,
    },
    settings::missions::{
        MissionBrief, MissionExecution, MissionModelRef, MissionProfiles, UserMissionModel,
        change_mission_profile, mission_defaults_for,
    },
};
use rune::edit::TextEdit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::missions) enum CreatePicker {
    Parent,
    Template,
    RoleAgent(String),
    RoleModel(String),
    RoleVariant(String),
}

pub(in crate::missions) struct CreateDraft {
    pub(in crate::missions) parent_id: Option<String>,
    pub(in crate::missions) title: TextEdit,
    pub(in crate::missions) objective: TextEdit,
    pub(in crate::missions) notes: TextEdit,
    pub(in crate::missions) template: Template,
    pub(in crate::missions) profiles: Option<MissionProfiles>,
    pub(in crate::missions) profiles_custom: bool,
    pub(in crate::missions) profiles_open: bool,
    pub(in crate::missions) open_picker: Option<CreatePicker>,
    /// Search and highlight of the open role model list.
    pub(in crate::missions) model_picker: PickerState,
    pub(in crate::missions) start_on_creation: bool,
    pub(in crate::missions) request_id: String,
    pub(in crate::missions) last_payload: Option<String>,
    pub(in crate::missions) uncertain_request: Option<String>,
    pub(in crate::missions) validation_error: Option<&'static str>,
    pub(in crate::missions) calendar: Option<Box<crate::missions::calendars::NewCalendar>>,
    pub(in crate::missions) brief_library: DraftLibrary,
}

impl CreateDraft {
    pub(super) fn new(prefs: &MissionPreferencesSnapshot) -> Self {
        let template = Template::Custom;
        let profiles = prefs
            .defaults_valid
            .then(|| mission_defaults_for(&prefs.defaults, template, true))
            .flatten();
        Self {
            parent_id: None,
            title: TextEdit::new(""),
            objective: TextEdit::new(""),
            notes: TextEdit::new(""),
            template,
            profiles,
            profiles_custom: false,
            profiles_open: false,
            open_picker: None,
            model_picker: PickerState::default(),
            start_on_creation: false,
            request_id: request_id().unwrap_or_else(|_| "req-create".into()),
            last_payload: None,
            uncertain_request: None,
            validation_error: None,
            calendar: None,
            brief_library: Default::default(),
        }
    }

    pub(in crate::missions) fn is_composing(&self) -> bool {
        self.title.is_composing()
            || self.objective.is_composing()
            || self.notes.is_composing()
            || matches!(self.open_picker, Some(CreatePicker::RoleModel(_)))
                && self.model_picker.search.is_composing()
            || self
                .calendar
                .as_ref()
                .is_some_and(|calendar| calendar.schedule.is_composing())
    }

    pub(in crate::missions) fn set_template(
        &mut self,
        next: Template,
        prefs: &MissionPreferencesSnapshot,
    ) {
        if self.template == next {
            return;
        }
        self.template = next;
        self.open_picker = None;
        self.validation_error = None;
        if !self.profiles_custom && prefs.defaults_valid {
            self.profiles = mission_defaults_for(&prefs.defaults, next, true);
        }
        if next == Template::Compare {
            self.profiles_open = true;
        }
    }

    pub(in crate::missions) fn apply_brief(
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
                    .then(|| mission_defaults_for(&prefs.defaults, self.template, true))
                    .flatten()
            });
        self.start_on_creation = model.brief.start_on_creation.unwrap_or(false);
        self.profiles_open |= self.template == Template::Compare;
        self.open_picker = None;
        self.validation_error = None;
        self.brief_library.use_model(model);
    }

    pub(in crate::missions) fn brief(&self) -> MissionBrief {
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
            task_mode: None,
            start_on_creation: Some(self.start_on_creation),
        }
    }

    pub(in crate::missions) fn set_role_agent(&mut self, role: &str, agent: Option<String>) {
        self.profiles_custom = true;
        self.validation_error = None;
        let mut exec = self.execution_for(role).unwrap_or_default();
        exec.agent = agent;
        self.profiles = change_mission_profile(self.profiles.as_ref(), role, exec);
    }

    pub(in crate::missions) fn set_role_model(
        &mut self,
        role: &str,
        model: Option<MissionModelRef>,
    ) {
        self.profiles_custom = true;
        self.validation_error = None;
        let mut exec = self.execution_for(role).unwrap_or_default();
        exec.model = model;
        self.profiles = change_mission_profile(self.profiles.as_ref(), role, exec);
    }

    pub(in crate::missions) fn set_open_picker(&mut self, picker: Option<CreatePicker>) {
        if picker.is_some()
            && let Some(calendar) = self.calendar.as_deref_mut()
        {
            calendar.schedule.open_picker = None;
            calendar.coordinator.picker_open = false;
        }
        self.open_picker = picker;
        self.model_picker = PickerState::default();
    }

    pub(in crate::missions) fn set_role_variant(&mut self, role: &str, variant: Option<String>) {
        let mut exec = self.execution_for(role).unwrap_or_default();
        if let Some(model) = exec.model.as_mut() {
            self.profiles_custom = true;
            self.validation_error = None;
            model.variant = variant;
            self.profiles = change_mission_profile(self.profiles.as_ref(), role, exec);
        }
    }

    pub(in crate::missions) fn execution_for(&self, role: &str) -> Option<MissionExecution> {
        let profiles = self.profiles.as_ref()?;
        if role == "coordinator" {
            profiles.coordinator.clone()
        } else {
            profiles.role(role).cloned()
        }
    }

    pub(in crate::missions) fn compare_error(&self) -> Option<&'static str> {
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

    pub(in crate::missions) fn wire_profiles(&self) -> Option<Profiles> {
        self.profiles
            .as_ref()
            .and_then(|p| to_wire_profiles(self.template, p))
    }

    fn validated_objective(&self) -> Result<String, &'static str> {
        let objective = self.objective.text.trim();
        if objective.is_empty() || objective.encode_utf16().count() > MISSION_OBJECTIVE_MAX {
            return Err("missions.create.objectivePlaceholder");
        }
        Ok(objective.to_owned())
    }

    pub(in crate::missions) fn build_request(
        &mut self,
    ) -> Result<CreateMissionRequest, &'static str> {
        let objective = self.validated_objective()?;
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
        let profiles = self
            .wire_profiles()
            .or_else(|| self.profiles_custom.then(Profiles::default));
        let payload_key = serde_json::json!({
            "parentID": &self.parent_id,
            "objective": &objective,
            "title": &title,
            "notes": &notes,
            "template": self.template,
            "profiles": &profiles,
            "taskMode": TaskMode::Native,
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
            task_mode: Some(TaskMode::Native),
            directory: None,
            parent_id: self.parent_id.clone(),
        };
        req.validate()
            .map_err(|_| "missions.control.mutation.error")?;
        Ok(req)
    }
}

pub(in crate::missions) struct EditDraft {
    pub(in crate::missions) form: CreateDraft,
    pub(super) initial_title: String,
    pub(super) initial_notes: String,
    pub(super) initial_template: Template,
    pub(super) initial_profiles: Option<Profiles>,
    pub(in crate::missions) initial: Option<codenomad_client::missions::EditConfiguration>,
    pub(in crate::missions) coordinator: String,
    pub(in crate::missions) project_id: String,
    pub(in crate::missions) mission_id: String,
    pub(in crate::missions) expected_revision: u64,
    pub(in crate::missions) fetch_objective: bool,
    pub(in crate::missions) fetch_notes: bool,
    pub(in crate::missions) notes_allow_not_found: bool,
    pub(in crate::missions) bodies_ready: bool,
    pub(in crate::missions) loading_bodies: bool,
    pub(in crate::missions) load_failed: bool,
    pub(in crate::missions) load_changed: bool,
    pub(in crate::missions) needs_reload: bool,
    pub(in crate::missions) conflict: bool,
}

impl EditDraft {
    pub(in crate::missions) fn populate(&mut self, header: &codenomad_client::missions::Header) {
        self.initial = header.edit_configuration();
        self.coordinator = header.coordinator_session_id().to_owned();
        self.form.template = header.template();
        self.initial_template = self.form.template;
        self.initial_profiles = header.profiles();
        self.form.profiles = self.initial_profiles.as_ref().map(from_wire_profiles);
        self.form.profiles_custom = self.form.profiles.is_some();
        self.initial_title = self
            .initial
            .as_ref()
            .and_then(|cfg| cfg.title.clone())
            .or_else(|| header.title.clone().filter(|title| !title.is_empty()))
            .unwrap_or_else(|| header.excerpt.clone());
        self.form.title = TextEdit::new(&self.initial_title);
        if let Some(cfg) = &self.initial {
            self.form.parent_id = cfg.parent_id.clone();
            self.form.start_on_creation = matches!(cfg.status.as_str(), "idle" | "running");
            self.form.calendar = cfg.launch.as_ref().map(|launch| {
                Box::new(crate::missions::calendars::NewCalendar::existing(
                    &header.id, launch,
                ))
            });
        }
    }

    pub(in crate::missions) fn locked(&self) -> bool {
        !self.bodies_ready || self.loading_bodies || self.load_failed || self.conflict
    }

    pub(in crate::missions) fn can_enable(&self) -> bool {
        self.initial.as_ref().is_some_and(|cfg| {
            !cfg.in_progress
                && cfg.status != "running"
                && self.form.calendar.as_ref().is_some_and(|calendar| {
                    cfg.has_enabled_rule
                        || cfg.launch.is_none()
                        || !calendar.schedule.retained_opaque
                })
        })
    }

    pub(super) fn build_request(&mut self) -> Result<UpdateMissionRequest, &'static str> {
        let form = &self.form;
        if let Some(error) = form.compare_error() {
            return Err(error);
        }
        let objective = form.validated_objective()?;
        let profiles = form.wire_profiles();
        let profiles_changed =
            profiles != self.initial_profiles || form.template != self.initial_template;
        let mut req = UpdateMissionRequest {
            request_id: form.request_id.clone(),
            expected_revision: self.expected_revision,
            title: (form.title.text != self.initial_title)
                .then(|| form.title.text.trim().to_owned()),
            template: profiles_changed.then_some(form.template),
            profiles: profiles_changed.then(|| profiles.clone().unwrap_or_default()),
            objective,
            notes: (form.notes.text != self.initial_notes).then(|| form.notes.text.clone()),
            parent_id: None,
            launch: None,
            schedule_enabled: None,
        };
        if let Some(cfg) = &self.initial {
            if cfg.parent_id != form.parent_id {
                req.parent_id = Some(form.parent_id.clone());
            }
            if let Some(calendar) = &form.calendar {
                req.launch = calendar.schedule.changed_policy()?.map(Some);
                if self.can_enable()
                    && (cfg.launch.is_none() || form.start_on_creation != (cfg.status == "idle"))
                {
                    req.schedule_enabled = Some(form.start_on_creation);
                }
                // Preserve inherited choices on schedules created with partial profiles.
                let explicit = cfg.launch.is_none()
                    || self.initial_profiles.as_ref().is_some_and(|p| {
                        p.validate_explicit_for_template(self.initial_template)
                            .is_ok()
                    });
                if explicit
                    && !profiles
                        .as_ref()
                        .is_some_and(|p| p.validate_explicit_for_template(form.template).is_ok())
                {
                    return Err("missions.recurrence.profilesRequired");
                }
            } else if cfg.launch.is_some() {
                req.launch = Some(None);
            }
        }
        req.validate()
            .map_err(|_| "missions.control.mutation.error")?;
        let key = serde_json::to_string(&req).map_err(|_| "missions.control.mutation.error")?;
        if self
            .form
            .last_payload
            .as_ref()
            .is_some_and(|old| old != &key)
        {
            req.request_id = request_id().map_err(|_| "missions.control.mutation.error")?;
            self.form.request_id = req.request_id.clone();
        }
        self.form.last_payload = serde_json::to_string(&req).ok();
        Ok(req)
    }
}

pub(in crate::missions) struct DeleteDraft {
    pub(in crate::missions) mission_id: String,
    pub(in crate::missions) title: String,
    pub(in crate::missions) expected_revision: u64,
    pub(in crate::missions) delete_managed_sessions: bool,
    pub(in crate::missions) request_id: String,
    pub(in crate::missions) attempted: bool,
    /// Confirmed, or confirmation turned off: the dialog hides unless the send fails.
    pub(in crate::missions) confirmed: bool,
    pub(in crate::missions) dont_ask_again: bool,
    /// `deleteManagedSessions` already sent under `request_id`: a retry resends it unchanged.
    pub(in crate::missions) sent_sessions: Option<bool>,
    /// Refused at a stale revision: sent once more when the directory shows a newer one.
    pub(in crate::missions) awaiting_revision: bool,
    pub(in crate::missions) rebased: bool,
}

pub(in crate::missions) enum Mode {
    Create(Box<CreateDraft>),
    Edit(Box<EditDraft>),
    Delete(DeleteDraft),
}

pub(in crate::missions) enum PollEffect {
    None,
    Created {
        id: String,
        parent_id: Option<String>,
    },
    Updated,
    Deleted(String),
    RefreshDirectory,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::missions) enum ReadFieldError {
    Failed,
    Changed,
    AuthExpired,
}
