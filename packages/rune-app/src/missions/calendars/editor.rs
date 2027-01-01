//! Structured `launch.when` and calendar configuration editor state.
mod criterion;
mod schedule;
mod shortcuts;

pub(crate) use criterion::{CriterionDraft, CriterionKind};
pub(super) use schedule::is_retained_policy;
pub(crate) use schedule::{ScheduleDraft, SchedulePicker};

use super::summary::local_timezone;
use crate::missions::{one_time::CreateDraft, view::short_objective_title};
use codenomad_client::missions::{
    CalendarConfiguration, CalendarLaunch, CalendarSaveRequest, CalendarUnsupportedReason,
    CalendarView, LaunchCriterion, MISSION_TITLE_MAX, Profiles, TaskMode, Template,
    calendar_id_valid, request_id,
};
use rune::edit::TextEdit;

pub(crate) struct CalendarEditor {
    pub(in crate::missions) brief_library: crate::missions::briefs::DraftLibrary,
    pub(crate) calendar_id: String,
    pub(crate) title: TextEdit,
    pub(crate) objective: TextEdit,
    pub(crate) notes: TextEdit,
    pub(crate) template: Template,
    pub(crate) profiles: Option<Profiles>,
    pub(crate) unattended: bool,
    initial_title: String,
    initial_objective: String,
    initial_notes: String,
    initial_template: Template,
    initial_profiles: Option<Profiles>,
    initial_unattended: bool,
    pub(crate) schedule: ScheduleDraft,
    pub(crate) validation_error: Option<&'static str>,
}

pub(in crate::missions) struct NewCalendar {
    pub calendar_id: String,
    pub schedule: ScheduleDraft,
    pub coordinator: super::coordinator::CoordinatorChoice,
    pub last_request: Option<CalendarSaveRequest>,
}

impl NewCalendar {
    pub fn existing(id: &str, launch: &CalendarLaunch) -> Self {
        let when = match launch {
            CalendarLaunch::Criteria(policy) => Some(policy.when.as_slice()),
            CalendarLaunch::Opaque(_) => None,
        };
        let zone = when
            .and_then(|rows| {
                rows.iter().find_map(|row| match row {
                    LaunchCriterion::Cron { zone, .. } | LaunchCriterion::At { zone, .. } => {
                        Some(zone.clone())
                    }
                    _ => None,
                })
            })
            .unwrap_or_else(local_timezone);
        Self {
            calendar_id: id.to_owned(),
            schedule: ScheduleDraft::from_criteria(when, zone),
            coordinator: Default::default(),
            last_request: None,
        }
    }

    pub fn new() -> Option<Self> {
        let calendar_id = format!("cal_{}", request_id().ok()?.replace('-', ""));
        if !calendar_id_valid(&calendar_id) {
            return None;
        }
        let zone = local_timezone();
        Some(Self {
            calendar_id,
            schedule: ScheduleDraft {
                criteria: vec![CriterionDraft::new_cron(&zone)],
                default_zone: zone,
                retained_opaque: false,
                initial_criteria: None,
                open_picker: None,
            },
            coordinator: Default::default(),
            last_request: None,
        })
    }

    pub fn build_request(&self, draft: &CreateDraft) -> Result<CalendarSaveRequest, &'static str> {
        if self.coordinator.needs_selection() {
            return Err("missions.scheduling.coordinatorUnavailable");
        }
        if let Some(error) = draft.compare_error() {
            return Err(error);
        }
        let objective = draft.objective.text.trim();
        let title = draft.title.text.trim();
        let title = if title.is_empty() {
            let first = short_objective_title(objective);
            let label = if first.is_empty() { objective } else { &first };
            label
                .chars()
                .scan(0, |length, ch| {
                    *length += ch.len_utf16();
                    (*length <= MISSION_TITLE_MAX).then_some(ch)
                })
                .collect()
        } else {
            title.to_owned()
        };
        checked_request(
            CalendarConfiguration {
                title: Some(title),
                objective: Some(objective.to_owned()),
                notes: (!draft.notes.text.is_empty()).then(|| draft.notes.text.clone()),
                template: Some(draft.template),
                profiles: draft.wire_profiles(),
                profile_choices: draft.uses_choices.then(|| draft.choices_for_template()),
                task_mode: Some(TaskMode::Native),
                coordinator_session_id: self.coordinator.selected_id().map(str::to_owned),
                parent_id: draft.parent_id.clone(),
                unattended: draft.unattended.then_some(true),
                launch: Some(self.schedule.build_policy()?),
            },
            Some(!draft.start_on_creation),
        )
    }
}

impl CalendarEditor {
    pub(crate) fn from_view(view: &CalendarView) -> Self {
        let schedule = ScheduleDraft::from_view(view);
        let template = view.mission.template.unwrap_or(Template::Custom);
        let profiles = view.mission.profiles.clone();
        let unattended = view.mission.unattended.unwrap_or(false);
        let raw_title = view.mission.title.as_deref().unwrap_or(&view.title);
        let raw_objective = view.mission.objective.as_deref().unwrap_or("");
        let raw_notes = view.mission.notes.as_deref().unwrap_or("");
        Self {
            brief_library: Default::default(),
            calendar_id: view.id.clone(),
            title: TextEdit::new(raw_title),
            objective: TextEdit::new(raw_objective),
            notes: TextEdit::new(raw_notes),
            template,
            profiles: profiles.clone(),
            unattended,
            initial_title: raw_title.trim().to_owned(),
            initial_objective: raw_objective.trim().to_owned(),
            initial_notes: raw_notes.trim().to_owned(),
            initial_template: template,
            initial_profiles: profiles,
            initial_unattended: unattended,
            schedule,
            validation_error: None,
        }
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.title.is_composing()
            || self.objective.is_composing()
            || self.notes.is_composing()
            || self.schedule.is_composing()
    }

    pub(crate) fn build_request(&mut self) -> Result<CalendarSaveRequest, &'static str> {
        let result = self.build_request_inner();
        self.validation_error = result.as_ref().err().copied();
        result
    }

    fn build_request_inner(&self) -> Result<CalendarSaveRequest, &'static str> {
        let title_trimmed = self.title.text.trim();
        let objective_trimmed = self.objective.text.trim();
        let notes_trimmed = self.notes.text.trim();
        let launch = self.schedule.changed_policy()?;
        let template = (self.template != self.initial_template).then_some(self.template);
        let profiles = (self.profiles != self.initial_profiles)
            .then(|| self.profiles.clone().unwrap_or_default());
        if template.is_some() || profiles.is_some() {
            self.profiles
                .clone()
                .unwrap_or_default()
                .validate_for_template(self.template)
                .map_err(|_| match self.template {
                    Template::Compare => "missions.compare.compare-models-required",
                    _ => "missions.control.mutation.error",
                })?;
        }
        checked_request(
            CalendarConfiguration {
                title: (title_trimmed != self.initial_title).then(|| title_trimmed.to_owned()),
                objective: (objective_trimmed != self.initial_objective)
                    .then(|| objective_trimmed.to_owned()),
                notes: (notes_trimmed != self.initial_notes).then(|| notes_trimmed.to_owned()),
                template,
                profiles,
                profile_choices: None,
                task_mode: None,
                coordinator_session_id: None,
                parent_id: None,
                unattended: (self.unattended != self.initial_unattended).then_some(self.unattended),
                launch,
            },
            None,
        )
    }
}

fn checked_request(
    configuration: CalendarConfiguration,
    paused: Option<bool>,
) -> Result<CalendarSaveRequest, &'static str> {
    let request = CalendarSaveRequest {
        configuration,
        directory: None,
        paused,
    };
    request
        .validate()
        .map_err(|_| "missions.control.mutation.error")?;
    Ok(request)
}

pub(crate) fn unsupported_error_key(reason: CalendarUnsupportedReason) -> &'static str {
    match reason {
        CalendarUnsupportedReason::OneTime => "missions.scheduling.error.empty",
        CalendarUnsupportedReason::FallbackSchedule => "missions.scheduling.error.unsupported",
        CalendarUnsupportedReason::Ending => "missions.scheduling.error.unsupported",
        CalendarUnsupportedReason::Event => "missions.scheduling.error.source",
    }
}
