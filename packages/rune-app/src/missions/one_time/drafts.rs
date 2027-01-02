use super::wire::{from_wire_profiles, to_wire_profiles};
use crate::{missions::briefs::DraftLibrary, model_picker::PickerState};
use codenomad_client::{
    missions::{
        CreateMissionRequest, ExecutionProfile, MISSION_NOTES_MAX, MISSION_OBJECTIVE_MAX,
        MISSION_TITLE_MAX, MissionPreferencesSnapshot, Profiles, TaskMode, Template,
        UpdateMissionRequest, request_id,
    },
    settings::missions::{
        ExecutionChoice, FieldChoice, MissionBrief, MissionExecution, MissionModelId,
        MissionProfiles, ProfileChoices, ProfileModel, UserMissionModel, freeze_mission_choices,
        inherited_variant_for_mission, profile_choices_from_legacy, resolve_mission_choices,
        set_profile_choice_role,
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
    pub(in crate::missions) choices: ProfileChoices,
    pub(in crate::missions) uses_choices: bool,
    pub(in crate::missions) profiles: Option<MissionProfiles>,
    pub(in crate::missions) profiles_custom: bool,
    brief_empty_coordinator: bool,
    pub(in crate::missions) profiles_open: bool,
    pub(in crate::missions) open_picker: Option<CreatePicker>,
    /// Search and highlight of the open role agent or model list.
    pub(in crate::missions) model_picker: PickerState,
    pub(in crate::missions) start_on_creation: bool,
    pub(in crate::missions) unattended: bool,
    pub(in crate::missions) request_id: String,
    pub(in crate::missions) last_payload: Option<String>,
    pub(in crate::missions) uncertain_request: Option<String>,
    pub(in crate::missions) validation_error: Option<&'static str>,
    pub(in crate::missions) calendar: Option<Box<crate::missions::calendars::NewCalendar>>,
    pub(in crate::missions) brief_library: DraftLibrary,
}

impl CreateDraft {
    pub(super) fn new(prefs: &MissionPreferencesSnapshot) -> Self {
        let mut draft = Self {
            parent_id: None,
            title: TextEdit::new(""),
            objective: TextEdit::new(""),
            notes: TextEdit::new(""),
            template: Template::Custom,
            choices: ProfileChoices::default(),
            uses_choices: true,
            profiles: None,
            profiles_custom: false,
            brief_empty_coordinator: false,
            profiles_open: false,
            open_picker: None,
            model_picker: PickerState::default(),
            start_on_creation: false,
            unattended: false,
            request_id: request_id().unwrap_or_else(|_| "req-create".into()),
            last_payload: None,
            uncertain_request: None,
            validation_error: None,
            calendar: None,
            brief_library: Default::default(),
        };
        draft.sync_resolved(prefs);
        draft
    }

    pub(in crate::missions) fn sync_resolved(&mut self, prefs: &MissionPreferencesSnapshot) {
        if !self.uses_choices {
            return;
        }
        let defaults = if prefs.defaults_valid {
            prefs.defaults.as_slice()
        } else {
            &[]
        };
        self.profiles = resolve_mission_choices(defaults, self.template, &self.choices);
    }

    pub(in crate::missions) fn choices_for_template(&self) -> ProfileChoices {
        let allowed = self.template.allowed_roles();
        let mut choices = self.choices.clone();
        choices
            .roles
            .retain(|role, _| allowed.contains(&role.as_str()));
        choices
    }

    pub(in crate::missions) fn is_composing(&self) -> bool {
        self.title.is_composing()
            || self.objective.is_composing()
            || self.notes.is_composing()
            || matches!(
                self.open_picker,
                Some(CreatePicker::RoleModel(_) | CreatePicker::RoleAgent(_))
            ) && self.model_picker.search.is_composing()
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
        let prev_template = self.template;
        let prev_profiles = self.profiles.clone();
        let was_legacy = !self.uses_choices;
        self.template = next;
        self.open_picker = None;
        self.validation_error = None;
        if was_legacy {
            self.uses_choices = true;
            self.choices = profile_choices_from_legacy(prev_template, prev_profiles.as_ref());
        }
        self.sync_resolved(prefs);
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
        let non_empty_profiles = model.brief.profiles.as_ref().filter(|profiles| {
            profiles.coordinator.is_some()
                || profiles
                    .roles
                    .as_ref()
                    .is_some_and(|roles| !roles.is_empty())
        });
        let partial_choice = |exec: &ExecutionProfile| {
            if exec.agent.is_none() && exec.model.is_none() {
                ExecutionChoice {
                    agent: FieldChoice::Default,
                    model: FieldChoice::Default,
                    variant: FieldChoice::Default,
                }
            } else {
                let agent = exec
                    .agent
                    .clone()
                    .map_or(FieldChoice::Inherit, FieldChoice::Value);
                let (model, variant) = match exec.model.as_ref() {
                    Some(m) => (
                        FieldChoice::Value(MissionModelId {
                            provider_id: m.provider_id.clone(),
                            id: m.id.clone(),
                        }),
                        m.variant
                            .clone()
                            .map_or(FieldChoice::Inherit, FieldChoice::Value),
                    ),
                    None => (FieldChoice::Inherit, FieldChoice::Inherit),
                };
                ExecutionChoice {
                    agent,
                    model,
                    variant,
                }
            }
        };
        self.uses_choices = true;
        match non_empty_profiles {
            Some(raw) => {
                self.brief_empty_coordinator = raw
                    .coordinator
                    .as_ref()
                    .is_some_and(|c| c.agent.is_none() && c.model.is_none());
                let coordinator = raw
                    .coordinator
                    .as_ref()
                    .map(partial_choice)
                    .unwrap_or_default();
                let roles = raw
                    .roles
                    .iter()
                    .flatten()
                    .map(|(role, exec)| (role.clone(), partial_choice(exec)))
                    .collect();
                self.choices = ProfileChoices { coordinator, roles };
                self.profiles_custom = true;
            }
            None => {
                self.brief_empty_coordinator = false;
                self.choices = ProfileChoices::default();
                self.profiles_custom = false;
            }
        }
        self.sync_resolved(prefs);
        self.start_on_creation = model.brief.start_on_creation.unwrap_or(false);
        self.profiles_open |= self.template == Template::Compare;
        self.open_picker = None;
        self.validation_error = None;
        self.brief_library.use_model(model);
    }

    pub(in crate::missions) fn brief(&self) -> MissionBrief {
        let profiles = if !self.profiles_custom && !self.choices.has_any() {
            None
        } else {
            let mut wire = self.wire_profiles().unwrap_or_default();
            if self.brief_empty_coordinator && wire.coordinator.is_none() {
                wire.coordinator = Some(Default::default());
            }
            Some(wire)
        };
        MissionBrief {
            objective: self.objective.text.clone(),
            notes: self.notes.text.clone(),
            template: self.template,
            profiles,
            task_mode: None,
            start_on_creation: Some(self.start_on_creation),
        }
    }

    pub(in crate::missions) fn set_role_agent_choice(
        &mut self,
        role: &str,
        choice: FieldChoice<String>,
        prefs: &MissionPreferencesSnapshot,
    ) {
        self.uses_choices = true;
        if role == "coordinator" {
            self.brief_empty_coordinator = false;
        }
        self.validation_error = None;
        let mut own = self.choices.role_or_default(role);
        own.agent = choice;
        self.choices = set_profile_choice_role(Some(&self.choices), role, own).unwrap_or_default();
        self.profiles_custom = self.choices.has_any();
        self.sync_resolved(prefs);
    }

    pub(in crate::missions) fn set_role_model_choice(
        &mut self,
        role: &str,
        choice: FieldChoice<MissionModelId>,
        prefs: &MissionPreferencesSnapshot,
        models: &[ProfileModel],
    ) {
        let effective_before =
            self.execution_for(role)
                .and_then(|e| e.model)
                .map(|m| MissionModelId {
                    provider_id: m.provider_id,
                    id: m.id,
                });
        let inherited_variant = if prefs.defaults_valid {
            inherited_variant_for_mission(&prefs.defaults, self.template, &self.choices, role)
        } else {
            None
        };
        let mut own = self.choices.role_or_default(role);
        match &choice {
            FieldChoice::Default => {
                own.model = FieldChoice::Default;
                if matches!(own.variant, FieldChoice::Value(_)) {
                    own.variant = FieldChoice::Default;
                }
            }
            FieldChoice::Value(next_id) => {
                let same_as_effective = effective_before.as_ref() == Some(next_id);
                own.model = FieldChoice::Value(next_id.clone());
                if !same_as_effective {
                    if matches!(own.variant, FieldChoice::Value(_)) {
                        own.variant = FieldChoice::Default;
                    } else if own.variant.is_inherit()
                        && let Some(variant) = inherited_variant.as_deref()
                        && models
                            .iter()
                            .find(|m| m.provider_id == next_id.provider_id && m.id == next_id.id)
                            .is_some_and(|m| !m.variants.iter().any(|v| v == variant))
                    {
                        own.variant = FieldChoice::Default;
                    }
                }
            }
            FieldChoice::Inherit => {
                own.model = FieldChoice::Inherit;
            }
        }
        self.uses_choices = true;
        if role == "coordinator" {
            self.brief_empty_coordinator = false;
        }
        self.validation_error = None;
        self.choices = set_profile_choice_role(Some(&self.choices), role, own).unwrap_or_default();
        self.sync_resolved(prefs);
        if choice.is_inherit()
            && let FieldChoice::Value(variant) = self.choices.role_or_default(role).variant
        {
            let next_model = self.execution_for(role).and_then(|e| e.model);
            let unsupported = match next_model {
                None => true,
                Some(model) => models
                    .iter()
                    .find(|m| m.provider_id == model.provider_id && m.id == model.id)
                    .is_some_and(|m| !m.variants.iter().any(|v| v == &variant)),
            };
            if unsupported {
                let mut own = self.choices.role_or_default(role);
                own.variant = FieldChoice::Inherit;
                self.choices =
                    set_profile_choice_role(Some(&self.choices), role, own).unwrap_or_default();
                self.sync_resolved(prefs);
            }
        }
        self.profiles_custom = self.choices.has_any();
    }

    pub(in crate::missions) fn set_role_variant_choice(
        &mut self,
        role: &str,
        choice: FieldChoice<String>,
        prefs: &MissionPreferencesSnapshot,
    ) {
        self.uses_choices = true;
        if role == "coordinator" {
            self.brief_empty_coordinator = false;
        }
        self.validation_error = None;
        let mut own = self.choices.role_or_default(role);
        own.variant = choice;
        self.choices = set_profile_choice_role(Some(&self.choices), role, own).unwrap_or_default();
        self.profiles_custom = self.choices.has_any();
        self.sync_resolved(prefs);
    }

    pub(in crate::missions) fn freeze_choices(
        &mut self,
        prefs: &MissionPreferencesSnapshot,
        models: &[ProfileModel],
    ) {
        let defaults = if prefs.defaults_valid {
            prefs.defaults.as_slice()
        } else {
            &[]
        };
        self.uses_choices = true;
        self.brief_empty_coordinator = false;
        self.choices = freeze_mission_choices(defaults, self.template, &self.choices, models);
        self.profiles_custom = self.choices.has_any();
        self.validation_error = None;
        self.sync_resolved(prefs);
    }

    #[cfg(test)]
    pub(in crate::missions) fn set_role_agent(&mut self, role: &str, agent: Option<String>) {
        let choice = agent.map_or(FieldChoice::Default, FieldChoice::Value);
        self.set_role_agent_choice(role, choice, &MissionPreferencesSnapshot::default());
    }

    #[cfg(test)]
    pub(in crate::missions) fn set_role_model(
        &mut self,
        role: &str,
        model: Option<codenomad_client::settings::missions::MissionModelRef>,
    ) {
        let prefs = MissionPreferencesSnapshot::default();
        match model {
            None => self.set_role_model_choice(role, FieldChoice::Default, &prefs, &[]),
            Some(model) => {
                self.set_role_model_choice(
                    role,
                    FieldChoice::Value(MissionModelId {
                        provider_id: model.provider_id,
                        id: model.id,
                    }),
                    &prefs,
                    &[],
                );
                let variant = model
                    .variant
                    .map_or(FieldChoice::Default, FieldChoice::Value);
                self.set_role_variant_choice(role, variant, &prefs);
            }
        }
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
        if objective.is_empty()
            || !codenomad_client::within_utf16_units(objective, MISSION_OBJECTIVE_MAX)
        {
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
        let profiles = self.wire_profiles();
        let profile_choices = self.uses_choices.then(|| self.choices_for_template());
        let payload_key = serde_json::json!({
            "parentID": &self.parent_id,
            "objective": &objective,
            "title": &title,
            "notes": &notes,
            "template": self.template,
            "profiles": &profiles,
            "profileChoices": &profile_choices,
            "taskMode": TaskMode::Native,
            "unattended": self.unattended,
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
            profile_choices,
            task_mode: Some(TaskMode::Native),
            directory: None,
            parent_id: self.parent_id.clone(),
            unattended: self.unattended.then_some(true),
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
    pub(in crate::missions) initial_template: Template,
    pub(in crate::missions) initial_profiles: Option<Profiles>,
    pub(super) initial_choices: Option<ProfileChoices>,
    pub(super) initial_unattended: bool,
    pub(in crate::missions) coordinator_dedicated: bool,
    pub(in crate::missions) coordinator_sync_pending: bool,
    pub(in crate::missions) has_recorded_session: bool,
    pub(in crate::missions) live_coordinator: Option<ExecutionProfile>,
    pub(in crate::missions) live_coordinator_loaded: bool,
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
    pub(in crate::missions) needs_reload: bool,
    pub(in crate::missions) conflict: bool,
}

impl EditDraft {
    pub(in crate::missions) fn populate(
        &mut self,
        header: &codenomad_client::missions::Header,
        prefs: &MissionPreferencesSnapshot,
    ) {
        self.initial = header.edit_configuration();
        self.coordinator = header.coordinator_session_id().to_owned();
        self.coordinator_dedicated = header.coordinator_dedicated();
        self.coordinator_sync_pending = header.coordinator_sync_pending();
        self.has_recorded_session = header.has_recorded_session();
        self.form.template = header.template();
        self.initial_template = self.form.template;
        self.initial_profiles = header.profiles();
        self.initial_choices = header.profile_choices();
        if let Some(choices) = self.initial_choices.clone() {
            self.form.uses_choices = true;
            self.form.choices = choices;
            self.form.profiles_custom = self.form.choices.has_any();
            self.form.sync_resolved(prefs);
        } else {
            self.form.uses_choices = false;
            self.form.profiles = self.initial_profiles.as_ref().map(from_wire_profiles);
            self.form.choices =
                profile_choices_from_legacy(self.form.template, self.form.profiles.as_ref());
            self.form.profiles_custom = self.form.profiles.is_some();
        }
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
        self.initial_unattended = self
            .initial
            .as_ref()
            .map_or(header.unattended(), |cfg| cfg.unattended);
        self.form.unattended = self.initial_unattended;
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
        let resolved = form.wire_profiles();
        let resolved_coord = resolved
            .as_ref()
            .and_then(|p| p.coordinator.clone())
            .unwrap_or_default();
        let choices = form.uses_choices.then(|| form.choices_for_template());
        let initial_choices = self.initial_choices.as_ref().map(|c| {
            let allowed = self.initial_template.allowed_roles();
            let mut copy = c.clone();
            copy.roles
                .retain(|role, _| allowed.contains(&role.as_str()));
            copy
        });
        let live_drifted = self.coordinator_dedicated
            && self.live_coordinator_loaded
            && self
                .live_coordinator
                .as_ref()
                .is_some_and(|live| *live != resolved_coord);
        let profiles_changed = form.template != self.initial_template
            || (form.uses_choices
                && (choices.as_ref() != initial_choices.as_ref()
                    || resolved != self.initial_profiles
                    || live_drifted));
        let send_choices = profiles_changed && form.uses_choices;
        let mut req = UpdateMissionRequest {
            request_id: form.request_id.clone(),
            expected_revision: self.expected_revision,
            title: (form.title.text != self.initial_title)
                .then(|| form.title.text.trim().to_owned()),
            template: profiles_changed.then_some(form.template),
            profiles: profiles_changed.then(|| resolved.clone().unwrap_or_default()),
            profile_choices: send_choices.then(|| choices.unwrap_or_default()),
            expected_coordinator: (send_choices
                && self.coordinator_dedicated
                && self.live_coordinator_loaded)
                .then(|| self.live_coordinator.clone().unwrap_or_default()),
            expected_resolved_coordinator: send_choices.then_some(resolved_coord),
            objective,
            notes: (form.notes.text != self.initial_notes).then(|| form.notes.text.clone()),
            parent_id: None,
            launch: None,
            schedule_enabled: None,
            unattended: (form.unattended != self.initial_unattended).then_some(form.unattended),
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
