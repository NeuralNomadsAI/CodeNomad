//! Multi-criterion schedule draft state, normalization, and policy building.
use super::{
    super::summary::{local_timezone, primary_zone},
    CriterionDraft, unsupported_error_key,
};
use codenomad_client::missions::{
    CalendarLaunch, CalendarView, LaunchCriterion, LaunchPolicy, MISSION_LAUNCH_CRITERIA_MAX,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SchedulePicker {
    Kind(usize),
    Shortcut(usize),
    Hours(usize),
    Minutes(usize),
    Provider(usize),
    Event(usize),
}

pub(crate) struct ScheduleDraft {
    pub(crate) default_zone: String,
    pub(crate) retained_opaque: bool,
    pub(crate) initial_criteria: Option<Vec<LaunchCriterion>>,
    pub(crate) criteria: Vec<CriterionDraft>,
    pub(crate) open_picker: Option<SchedulePicker>,
}

fn normalize_criterion(item: LaunchCriterion) -> LaunchCriterion {
    match item {
        LaunchCriterion::Cron { expression, zone } => LaunchCriterion::Cron {
            expression: expression.split_whitespace().collect::<Vec<_>>().join(" "),
            zone: zone.trim().to_owned(),
        },
        LaunchCriterion::At { at, zone } => LaunchCriterion::At {
            at: at.trim().to_owned(),
            zone: zone.trim().to_owned(),
        },
        other => other,
    }
}

fn normalize_criteria(items: &[LaunchCriterion]) -> Vec<LaunchCriterion> {
    items.iter().cloned().map(normalize_criterion).collect()
}

pub(in crate::missions::calendars) fn is_retained_policy(view: &CalendarView) -> bool {
    ScheduleDraft::from_view(view).retained_opaque
}

impl ScheduleDraft {
    pub(super) fn from_view(view: &CalendarView) -> Self {
        let default_zone = {
            let zone = primary_zone(view);
            if zone.is_empty() {
                local_timezone()
            } else {
                zone.to_owned()
            }
        };
        let raw_when: Option<&[LaunchCriterion]> = match &view.launch {
            Some(CalendarLaunch::Criteria(policy)) => Some(policy.when.as_slice()),
            Some(CalendarLaunch::Opaque(_)) => None,
            None => view.mission.when.as_deref(),
        };
        Self::from_criteria(raw_when, default_zone)
    }

    pub(super) fn from_criteria(
        raw_when: Option<&[LaunchCriterion]>,
        default_zone: String,
    ) -> Self {
        let loaded = raw_when.and_then(|when| {
            let mut rows = Vec::with_capacity(when.len());
            for item in when {
                rows.push(CriterionDraft::from_criterion(item, &default_zone)?);
            }
            let draft = Self {
                default_zone: default_zone.clone(),
                retained_opaque: false,
                initial_criteria: None,
                criteria: rows,
                open_picker: None,
            };
            let policy = draft.build_policy().ok()?;
            Some(Self {
                initial_criteria: Some(normalize_criteria(&policy.when)),
                ..draft
            })
        });
        loaded.unwrap_or_else(|| Self {
            default_zone,
            retained_opaque: true,
            initial_criteria: None,
            criteria: Vec::new(),
            open_picker: None,
        })
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.criteria.iter().any(CriterionDraft::is_composing)
    }

    pub(crate) fn replace_retained(&mut self) {
        self.retained_opaque = false;
        self.initial_criteria = None;
        self.criteria = vec![CriterionDraft::new_cron(&self.default_zone)];
        self.open_picker = None;
    }

    pub(crate) fn add_criterion(&mut self) {
        if self.criteria.len() < MISSION_LAUNCH_CRITERIA_MAX {
            self.criteria
                .push(CriterionDraft::new_cron(&self.default_zone));
            self.open_picker = None;
        }
    }

    pub(crate) fn remove_criterion(&mut self, index: usize) {
        if index < self.criteria.len() {
            self.criteria.remove(index);
            self.open_picker = None;
        }
    }

    pub(crate) fn move_criterion(&mut self, index: usize, delta: isize) {
        let Some(target) = index.checked_add_signed(delta) else {
            return;
        };
        if index < self.criteria.len() && target < self.criteria.len() {
            self.criteria.swap(index, target);
            self.open_picker = None;
        }
    }

    pub(in crate::missions) fn changed_policy(&self) -> Result<Option<LaunchPolicy>, &'static str> {
        if self.retained_opaque {
            return Ok(None);
        }
        let policy = self.build_policy()?;
        Ok(
            (self.initial_criteria.as_ref() != Some(&normalize_criteria(&policy.when)))
                .then_some(policy),
        )
    }

    pub(super) fn build_policy(&self) -> Result<LaunchPolicy, &'static str> {
        if self.retained_opaque {
            return Err("missions.scheduling.error.retained");
        }
        if self.criteria.is_empty() {
            return Err("missions.scheduling.error.empty");
        }
        let mut when = Vec::with_capacity(self.criteria.len());
        for draft in &self.criteria {
            when.push(draft.to_criterion()?);
        }
        let launch = LaunchPolicy { when };
        if let Err(err) = launch.validate() {
            let text = err.to_string();
            return Err(if text.contains("duplicate") {
                "missions.scheduling.error.duplicate"
            } else if text.contains("maximum") || text.contains("limit") {
                "missions.scheduling.error.count"
            } else {
                "missions.scheduling.error.source"
            });
        }
        if let Some(reason) = launch.calendar_unsupported_reason() {
            return Err(unsupported_error_key(reason));
        }
        Ok(launch)
    }
}
