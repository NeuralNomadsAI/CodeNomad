use super::{
    followed,
    wire::{default_task_mode, from_wire_profiles, to_settings_template, to_wire_profiles},
};
use crate::missions::briefs::DraftLibrary;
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

pub(in crate::missions) struct CreateDraft {
    pub(in crate::missions) title: TextEdit,
    pub(in crate::missions) objective: TextEdit,
    pub(in crate::missions) notes: TextEdit,
    pub(in crate::missions) template: Template,
    pub(in crate::missions) task_mode: TaskMode,
    pub(in crate::missions) profiles: Option<MissionProfiles>,
    pub(in crate::missions) profiles_custom: bool,
    pub(in crate::missions) task_mode_custom: bool,
    pub(in crate::missions) profiles_open: bool,
    pub(in crate::missions) start_on_creation: bool,
    pub(in crate::missions) coordinator_goal: bool,
    pub(in crate::missions) coordinator_goal_hint_open: bool,
    pub(in crate::missions) followed: followed::Followed,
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
            coordinator_goal_hint_open: false,
            followed: Default::default(),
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
            task_mode: self.task_mode_custom.then_some(self.task_mode),
        }
    }

    pub(in crate::missions) fn set_task_mode(&mut self, next: TaskMode) {
        self.task_mode = next;
        self.task_mode_custom = true;
        self.validation_error = None;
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

    pub(super) fn build_request(&mut self) -> Result<CreateMissionRequest, &'static str> {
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

pub(in crate::missions) struct EditDraft {
    pub(in crate::missions) project_id: String,
    pub(in crate::missions) mission_id: String,
    pub(in crate::missions) title: String,
    pub(in crate::missions) expected_revision: u64,
    pub(in crate::missions) template: Template,
    pub(in crate::missions) task_mode: TaskMode,
    pub(in crate::missions) objective: TextEdit,
    pub(in crate::missions) notes: TextEdit,
    pub(in crate::missions) fetch_objective: bool,
    pub(in crate::missions) fetch_notes: bool,
    pub(in crate::missions) notes_allow_not_found: bool,
    pub(in crate::missions) bodies_ready: bool,
    pub(in crate::missions) loading_bodies: bool,
    pub(in crate::missions) load_failed: bool,
    pub(in crate::missions) load_changed: bool,
    pub(in crate::missions) needs_reload: bool,
    pub(in crate::missions) conflict: bool,
    pub(in crate::missions) request_id: String,
    pub(in crate::missions) last_payload: Option<String>,
    pub(in crate::missions) validation_error: Option<&'static str>,
    pub(in crate::missions) profiles: Option<Profiles>,
    pub(in crate::missions) brief_library: DraftLibrary,
}

impl EditDraft {
    pub(in crate::missions) fn brief(&self) -> MissionBrief {
        MissionBrief {
            objective: self.objective.text.clone(),
            notes: self.notes.text.clone(),
            template: self.template,
            profiles: self.profiles.clone(),
            task_mode: Some(self.task_mode),
        }
    }

    pub(in crate::missions) fn is_composing(&self) -> bool {
        self.objective.is_composing() || self.notes.is_composing()
    }

    pub(super) fn build_request(&mut self) -> Result<UpdateMissionRequest, &'static str> {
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
    Created(codenomad_client::missions::CreatedMission, bool),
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
