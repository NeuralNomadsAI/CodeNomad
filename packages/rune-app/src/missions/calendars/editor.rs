//! Structured `launch.when` and calendar configuration editor state.
use super::{
    cron_shortcut::{
        CronShortcut, DEFAULT_WEEKDAYS, HOUR_INTERVALS, MINUTE_INTERVALS, ParsedShortcut,
        format_daily, format_hours, format_minutes, format_monthly, format_time, format_weekly,
        parse_cron, parse_date, parse_month_day, parse_time, today_utc,
    },
    summary::{local_timezone, primary_zone},
};
use crate::missions::{one_time::CreateDraft, view::short_objective_title};
use codenomad_client::missions::{
    CalendarConfiguration, CalendarLaunch, CalendarSaveRequest, CalendarUnsupportedReason,
    CalendarView, LaunchCriterion, LaunchPolicy, MISSION_LAUNCH_CRITERIA_MAX, MISSION_TITLE_MAX,
    Profiles, RepositoryEvent, RepositoryProvider, TaskMode, Template, calendar_id_valid,
    request_id,
};
use rune::edit::TextEdit;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CriterionKind {
    Cron,
    FilesChanged,
    BranchCommits,
    GithubNotification,
    GithubSecurityAlert,
    GithubPullRequest,
    GithubIssue,
    RepositoryActivity,
    RemoteBranchCommits,
}

impl CriterionKind {
    pub(crate) const ALL: [Self; 9] = [
        Self::Cron,
        Self::FilesChanged,
        Self::BranchCommits,
        Self::GithubNotification,
        Self::GithubSecurityAlert,
        Self::GithubPullRequest,
        Self::GithubIssue,
        Self::RepositoryActivity,
        Self::RemoteBranchCommits,
    ];

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            Self::Cron => "missions.scheduling.group.schedule",
            Self::FilesChanged => "missions.scheduling.condition.files-changed",
            Self::BranchCommits => "missions.scheduling.condition.branch-commits",
            Self::GithubNotification => "missions.scheduling.condition.github-notification",
            Self::GithubSecurityAlert => "missions.scheduling.condition.github-security-alert",
            Self::GithubPullRequest => "missions.scheduling.condition.github-pull-request",
            Self::GithubIssue => "missions.scheduling.condition.github-issue",
            Self::RepositoryActivity => "missions.scheduling.condition.repository-activity",
            Self::RemoteBranchCommits => "missions.scheduling.condition.remote-branch-commits",
        }
    }
}

pub(crate) struct CriterionDraft {
    pub(crate) kind: CriterionKind,
    /// Primary input: cron expression, file paths (one per line), GitHub/forge repository, or local dir.
    pub(crate) primary: TextEdit,
    /// Secondary input: IANA zone, branch ref (`refs/heads/...` or branch name), or optional author.
    pub(crate) secondary: TextEdit,
    /// Forge host for `RepositoryActivity` / `RemoteBranchCommits`.
    pub(crate) host: TextEdit,
    /// Optional author for `RepositoryActivity`.
    pub(crate) author: TextEdit,
    pub(crate) provider: RepositoryProvider,
    pub(crate) event: RepositoryEvent,
    pub(crate) shortcut: CronShortcut,
    pub(crate) shortcut_time: TextEdit,
    pub(crate) shortcut_hours: u8,
    pub(crate) shortcut_minutes: u8,
    pub(crate) shortcut_days: [bool; 7],
    pub(crate) shortcut_month_day: TextEdit,
    /// Date of a one-time launch (YYYY-MM-DD), with shortcut_time and the zone in secondary.
    pub(crate) shortcut_date: TextEdit,
}

impl CriterionDraft {
    pub(crate) fn new_cron(zone: &str) -> Self {
        Self {
            kind: CriterionKind::Cron,
            primary: TextEdit::new("0 9 * * *"),
            secondary: TextEdit::new(zone),
            host: TextEdit::new(""),
            author: TextEdit::new(""),
            provider: RepositoryProvider::Github,
            event: RepositoryEvent::PullRequestCreated,
            shortcut: CronShortcut::Daily,
            shortcut_time: TextEdit::new("09:00"),
            shortcut_hours: 4,
            shortcut_minutes: 15,
            shortcut_days: DEFAULT_WEEKDAYS,
            shortcut_month_day: TextEdit::new("1"),
            shortcut_date: TextEdit::new(&today_utc()),
        }
    }

    pub(crate) fn cron_shortcut(&self) -> CronShortcut {
        self.shortcut
    }

    fn apply_parsed_shortcut(&mut self, parsed: ParsedShortcut) {
        match parsed {
            ParsedShortcut::Daily { hour, minute } => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
            }
            ParsedShortcut::Hours { every } => {
                self.shortcut_hours = every;
            }
            ParsedShortcut::Minutes { every } => {
                self.shortcut_minutes = every;
            }
            ParsedShortcut::Weekly { hour, minute, days } => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.shortcut_days = days;
            }
            ParsedShortcut::Monthly { hour, minute, day } => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.shortcut_month_day = TextEdit::new(&day.to_string());
            }
            ParsedShortcut::Custom => {}
        }
    }

    fn init_shortcut_from_cron(&mut self) {
        let parsed = parse_cron(&self.primary.text);
        self.shortcut = parsed.kind();
        self.apply_parsed_shortcut(parsed);
    }

    pub(crate) fn sync_shortcuts_from_cron(&mut self) {
        let parsed = parse_cron(&self.primary.text);
        if self.shortcut != CronShortcut::Custom && self.shortcut != CronShortcut::Once {
            self.shortcut = parsed.kind();
        }
        self.apply_parsed_shortcut(parsed);
    }

    pub(crate) fn select_cron_shortcut(&mut self, shortcut: CronShortcut) {
        self.shortcut = shortcut;
        let (hour, minute) = parse_time(&self.shortcut_time.text).unwrap_or((9, 0));
        match shortcut {
            CronShortcut::Daily => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.primary = TextEdit::new(&format_daily(hour, minute));
            }
            CronShortcut::Hours => {
                let every = if HOUR_INTERVALS.contains(&self.shortcut_hours) {
                    self.shortcut_hours
                } else {
                    4
                };
                self.shortcut_hours = every;
                self.primary = TextEdit::new(&format_hours(every));
            }
            CronShortcut::Minutes => {
                let every = if MINUTE_INTERVALS.contains(&self.shortcut_minutes) {
                    self.shortcut_minutes
                } else {
                    15
                };
                self.shortcut_minutes = every;
                self.primary = TextEdit::new(&format_minutes(every));
            }
            CronShortcut::Weekly => {
                if !self.shortcut_days.iter().any(|&d| d) {
                    self.shortcut_days = DEFAULT_WEEKDAYS;
                }
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                if let Some(expr) = format_weekly(hour, minute, &self.shortcut_days) {
                    self.primary = TextEdit::new(&expr);
                }
            }
            CronShortcut::Monthly => {
                let day = parse_month_day(&self.shortcut_month_day.text).unwrap_or(1);
                self.shortcut_month_day = TextEdit::new(&day.to_string());
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                self.primary = TextEdit::new(&format_monthly(hour, minute, day));
            }
            CronShortcut::Once => {
                self.shortcut_time = TextEdit::new(&format_time(hour, minute));
                if parse_date(&self.shortcut_date.text).is_none() {
                    self.shortcut_date = TextEdit::new(&today_utc());
                }
            }
            CronShortcut::Custom => {}
        }
    }

    pub(crate) fn apply_shortcut_time(&mut self) {
        let Some((hour, minute)) = parse_time(&self.shortcut_time.text) else {
            return;
        };
        match self.cron_shortcut() {
            CronShortcut::Daily => {
                self.primary = TextEdit::new(&format_daily(hour, minute));
            }
            CronShortcut::Weekly => {
                if let Some(expr) = format_weekly(hour, minute, &self.shortcut_days) {
                    self.primary = TextEdit::new(&expr);
                }
            }
            CronShortcut::Monthly => {
                if let Some(day) = parse_month_day(&self.shortcut_month_day.text) {
                    self.primary = TextEdit::new(&format_monthly(hour, minute, day));
                }
            }
            CronShortcut::Hours
            | CronShortcut::Minutes
            | CronShortcut::Once
            | CronShortcut::Custom => {}
        }
    }

    pub(crate) fn set_shortcut_hours(&mut self, every: u8) {
        if HOUR_INTERVALS.contains(&every) {
            self.shortcut_hours = every;
            self.primary = TextEdit::new(&format_hours(every));
        }
    }

    pub(crate) fn set_shortcut_minutes(&mut self, every: u8) {
        if MINUTE_INTERVALS.contains(&every) {
            self.shortcut_minutes = every;
            self.primary = TextEdit::new(&format_minutes(every));
        }
    }

    pub(crate) fn toggle_shortcut_weekday(&mut self, day_index: usize) {
        if let Some(slot) = self.shortcut_days.get_mut(day_index) {
            *slot = !*slot;
            let (hour, minute) = parse_time(&self.shortcut_time.text).unwrap_or((9, 0));
            if let Some(expr) = format_weekly(hour, minute, &self.shortcut_days) {
                self.primary = TextEdit::new(&expr);
            }
        }
    }

    pub(crate) fn apply_shortcut_month_day(&mut self) {
        let Some(day) = parse_month_day(&self.shortcut_month_day.text) else {
            return;
        };
        let (hour, minute) = parse_time(&self.shortcut_time.text).unwrap_or((9, 0));
        self.primary = TextEdit::new(&format_monthly(hour, minute, day));
    }

    pub(super) fn from_criterion(item: &LaunchCriterion, default_zone: &str) -> Option<Self> {
        let mut draft = Self::new_cron(default_zone);
        match item {
            LaunchCriterion::Cron { expression, zone } => {
                draft.kind = CriterionKind::Cron;
                draft.primary = TextEdit::new(expression);
                draft.secondary = TextEdit::new(zone);
                draft.init_shortcut_from_cron();
            }
            LaunchCriterion::At { at, zone } => {
                let (date, time) = at.split_once('T')?;
                draft.kind = CriterionKind::Cron;
                draft.shortcut = CronShortcut::Once;
                draft.shortcut_date = TextEdit::new(date);
                draft.shortcut_time = TextEdit::new(time);
                draft.secondary = TextEdit::new(zone);
            }
            LaunchCriterion::FilesChanged { paths } => {
                draft.kind = CriterionKind::FilesChanged;
                draft.primary = TextEdit::new(paths.join("\n"));
                draft.secondary = TextEdit::new("");
            }
            LaunchCriterion::BranchCommits { directory, git_ref } => {
                draft.kind = CriterionKind::BranchCommits;
                draft.primary = TextEdit::new(directory);
                draft.secondary = TextEdit::new(git_ref);
            }
            LaunchCriterion::GithubNotification { repository } => {
                draft.kind = CriterionKind::GithubNotification;
                draft.primary = TextEdit::new(repository.as_deref().unwrap_or(""));
                draft.secondary = TextEdit::new("");
            }
            LaunchCriterion::GithubSecurityAlert { repository } => {
                draft.kind = CriterionKind::GithubSecurityAlert;
                draft.primary = TextEdit::new(repository);
                draft.secondary = TextEdit::new("");
            }
            LaunchCriterion::GithubPullRequest { repository, author } => {
                draft.kind = CriterionKind::GithubPullRequest;
                draft.primary = TextEdit::new(repository);
                draft.secondary = TextEdit::new(author.as_deref().unwrap_or(""));
            }
            LaunchCriterion::GithubIssue { repository, author } => {
                draft.kind = CriterionKind::GithubIssue;
                draft.primary = TextEdit::new(repository);
                draft.secondary = TextEdit::new(author.as_deref().unwrap_or(""));
            }
            LaunchCriterion::RepositoryActivity {
                provider,
                host,
                repository,
                event,
                author,
            } => {
                draft.kind = CriterionKind::RepositoryActivity;
                draft.provider = *provider;
                draft.host = TextEdit::new(host);
                draft.primary = TextEdit::new(repository);
                draft.event = *event;
                draft.author = TextEdit::new(author.as_deref().unwrap_or(""));
                draft.secondary = TextEdit::new("");
            }
            LaunchCriterion::RemoteBranchCommits {
                provider,
                host,
                repository,
                git_ref,
            } => {
                draft.kind = CriterionKind::RemoteBranchCommits;
                draft.provider = *provider;
                draft.host = TextEdit::new(host);
                draft.primary = TextEdit::new(repository);
                draft.secondary = TextEdit::new(git_ref);
            }
            LaunchCriterion::Now
            | LaunchCriterion::ScheduleSuccess { .. }
            | LaunchCriterion::MissionCompleted { .. }
            | LaunchCriterion::ConversationMessage { .. } => return None,
        }
        Some(draft)
    }

    pub(crate) fn switch_kind(&mut self, next: CriterionKind, default_zone: &str) {
        if self.kind == next {
            return;
        }
        let mut draft = Self::new_cron(default_zone);
        draft.kind = next;
        match next {
            CriterionKind::Cron => {}
            CriterionKind::RepositoryActivity | CriterionKind::RemoteBranchCommits => {
                draft.primary = TextEdit::new("");
                draft.secondary = TextEdit::new(if next == CriterionKind::RemoteBranchCommits {
                    "refs/heads/main"
                } else {
                    ""
                });
                draft.host = TextEdit::new("github.com");
            }
            CriterionKind::BranchCommits => {
                draft.primary = TextEdit::new("");
                draft.secondary = TextEdit::new("refs/heads/main");
            }
            _ => {
                draft.primary = TextEdit::new("");
                draft.secondary = TextEdit::new("");
            }
        }
        *self = draft;
    }

    pub(crate) fn is_composing(&self) -> bool {
        self.primary.is_composing()
            || self.secondary.is_composing()
            || self.host.is_composing()
            || self.author.is_composing()
            || self.shortcut_time.is_composing()
            || self.shortcut_month_day.is_composing()
            || self.shortcut_date.is_composing()
    }

    fn to_criterion(&self) -> Result<LaunchCriterion, &'static str> {
        let primary = self.primary.text.trim();
        let secondary = self.secondary.text.trim();
        let criterion = match self.kind {
            CriterionKind::Cron => {
                match self.cron_shortcut() {
                    CronShortcut::Daily => {
                        if parse_time(&self.shortcut_time.text).is_none() {
                            return Err("missions.scheduling.error.time");
                        }
                    }
                    CronShortcut::Weekly => {
                        if !self.shortcut_days.iter().any(|&d| d) {
                            return Err("missions.scheduling.error.days");
                        }
                        if parse_time(&self.shortcut_time.text).is_none() {
                            return Err("missions.scheduling.error.time");
                        }
                    }
                    CronShortcut::Monthly => {
                        if parse_month_day(&self.shortcut_month_day.text).is_none() {
                            return Err("missions.scheduling.error.monthDay");
                        }
                        if parse_time(&self.shortcut_time.text).is_none() {
                            return Err("missions.scheduling.error.time");
                        }
                    }
                    CronShortcut::Once => {
                        let Some(date) = parse_date(&self.shortcut_date.text) else {
                            return Err("missions.scheduling.error.date");
                        };
                        let Some((hour, minute)) = parse_time(&self.shortcut_time.text) else {
                            return Err("missions.scheduling.error.time");
                        };
                        if secondary.is_empty() {
                            return Err("missions.scheduling.error.zone");
                        }
                        let once = LaunchCriterion::At {
                            at: format!("{date}T{}", format_time(hour, minute)),
                            zone: secondary.to_owned(),
                        };
                        return once
                            .validate()
                            .map(|()| once)
                            .map_err(|_| "missions.scheduling.error.zone");
                    }
                    CronShortcut::Hours | CronShortcut::Minutes | CronShortcut::Custom => {}
                }
                if primary.is_empty() {
                    return Err("missions.scheduling.error.cron");
                }
                if secondary.is_empty() {
                    return Err("missions.scheduling.error.zone");
                }
                LaunchCriterion::Cron {
                    expression: primary.to_owned(),
                    zone: secondary.to_owned(),
                }
            }
            CriterionKind::FilesChanged => {
                let paths: Vec<String> = self
                    .primary
                    .text
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(ToOwned::to_owned)
                    .collect();
                if paths.is_empty() {
                    return Err("missions.scheduling.error.files");
                }
                LaunchCriterion::FilesChanged { paths }
            }
            CriterionKind::BranchCommits => LaunchCriterion::BranchCommits {
                directory: primary.to_owned(),
                git_ref: normalize_branch_ref(secondary),
            },
            CriterionKind::GithubNotification => LaunchCriterion::GithubNotification {
                repository: (!primary.is_empty()).then(|| primary.to_owned()),
            },
            CriterionKind::GithubSecurityAlert => LaunchCriterion::GithubSecurityAlert {
                repository: primary.to_owned(),
            },
            CriterionKind::GithubPullRequest => LaunchCriterion::GithubPullRequest {
                repository: primary.to_owned(),
                author: (!secondary.is_empty()).then(|| secondary.to_owned()),
            },
            CriterionKind::GithubIssue => LaunchCriterion::GithubIssue {
                repository: primary.to_owned(),
                author: (!secondary.is_empty()).then(|| secondary.to_owned()),
            },
            CriterionKind::RepositoryActivity => {
                let author = self.author.text.trim();
                LaunchCriterion::RepositoryActivity {
                    provider: self.provider,
                    host: self.host.text.trim().to_owned(),
                    repository: primary.to_owned(),
                    event: self.event,
                    author: (!author.is_empty()).then(|| author.to_owned()),
                }
            }
            CriterionKind::RemoteBranchCommits => LaunchCriterion::RemoteBranchCommits {
                provider: self.provider,
                host: self.host.text.trim().to_owned(),
                repository: primary.to_owned(),
                git_ref: normalize_branch_ref(secondary),
            },
        };
        if criterion.validate().is_err() {
            return Err(match self.kind {
                CriterionKind::Cron => {
                    let check = LaunchCriterion::Cron {
                        expression: "0 9 * * *".to_owned(),
                        zone: secondary.to_owned(),
                    };
                    if check.validate().is_err() {
                        "missions.scheduling.error.zone"
                    } else {
                        "missions.scheduling.error.cron"
                    }
                }
                CriterionKind::FilesChanged => "missions.scheduling.error.files",
                CriterionKind::GithubPullRequest => {
                    let check = LaunchCriterion::GithubPullRequest {
                        repository: primary.to_owned(),
                        author: None,
                    };
                    if check.validate().is_err() {
                        "missions.scheduling.error.source"
                    } else {
                        "missions.scheduling.error.author"
                    }
                }
                CriterionKind::GithubIssue => {
                    let check = LaunchCriterion::GithubIssue {
                        repository: primary.to_owned(),
                        author: None,
                    };
                    if check.validate().is_err() {
                        "missions.scheduling.error.source"
                    } else {
                        "missions.scheduling.error.author"
                    }
                }
                CriterionKind::RepositoryActivity => {
                    let check = LaunchCriterion::RepositoryActivity {
                        provider: self.provider,
                        host: self.host.text.trim().to_owned(),
                        repository: primary.to_owned(),
                        event: self.event,
                        author: None,
                    };
                    if check.validate().is_err() {
                        "missions.scheduling.error.source"
                    } else {
                        "missions.scheduling.error.author"
                    }
                }
                _ => "missions.scheduling.error.source",
            });
        }
        Ok(criterion)
    }
}

fn normalize_branch_ref(value: &str) -> String {
    if value.is_empty() || value.starts_with("refs/") {
        value.to_owned()
    } else {
        format!("refs/heads/{value}")
    }
}

pub(crate) struct CalendarEditor {
    pub(in crate::missions) brief_library: crate::missions::briefs::DraftLibrary,
    pub(crate) calendar_id: String,
    pub(crate) title: TextEdit,
    pub(crate) objective: TextEdit,
    pub(crate) notes: TextEdit,
    pub(crate) template: Template,
    pub(crate) profiles: Option<Profiles>,
    initial_title: String,
    initial_objective: String,
    initial_notes: String,
    initial_template: Template,
    initial_profiles: Option<Profiles>,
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
                task_mode: Some(TaskMode::Native),
                coordinator_session_id: self.coordinator.selected_id().map(str::to_owned),
                parent_id: draft.parent_id.clone(),
                launch: Some(self.schedule.build_policy()?),
            },
            Some(!draft.start_on_creation),
        )
    }
}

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

pub(super) fn is_retained_policy(view: &CalendarView) -> bool {
    ScheduleDraft::from_view(view).retained_opaque
}

impl CalendarEditor {
    pub(crate) fn from_view(view: &CalendarView) -> Self {
        let schedule = ScheduleDraft::from_view(view);
        let template = view.mission.template.unwrap_or(Template::Custom);
        let profiles = view.mission.profiles.clone();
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
            initial_title: raw_title.trim().to_owned(),
            initial_objective: raw_objective.trim().to_owned(),
            initial_notes: raw_notes.trim().to_owned(),
            initial_template: template,
            initial_profiles: profiles,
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
        let profiles = if self.profiles != self.initial_profiles {
            let Some(profiles) = self.profiles.as_ref() else {
                return Err("missions.recurrence.profilesRequired");
            };
            if template.is_none()
                && profiles
                    .validate_explicit_for_template(self.template)
                    .is_err()
            {
                return Err("missions.recurrence.profilesRequired");
            }
            Some(profiles.clone())
        } else {
            None
        };
        checked_request(
            CalendarConfiguration {
                title: (title_trimmed != self.initial_title).then(|| title_trimmed.to_owned()),
                objective: (objective_trimmed != self.initial_objective)
                    .then(|| objective_trimmed.to_owned()),
                notes: (notes_trimmed != self.initial_notes).then(|| notes_trimmed.to_owned()),
                template,
                profiles,
                task_mode: None,
                coordinator_session_id: None,
                parent_id: None,
                launch,
            },
            None,
        )
    }
}

impl ScheduleDraft {
    fn from_view(view: &CalendarView) -> Self {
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

    fn from_criteria(raw_when: Option<&[LaunchCriterion]>, default_zone: String) -> Self {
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

    fn build_policy(&self) -> Result<LaunchPolicy, &'static str> {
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

fn checked_request(
    configuration: CalendarConfiguration,
    paused: Option<bool>,
) -> Result<CalendarSaveRequest, &'static str> {
    let request = CalendarSaveRequest {
        configuration,
        directory: None,
        paused,
    };
    request.validate().map_err(|err| {
        let text = err.to_string();
        if text.contains("profile") || text.contains("model") {
            "missions.recurrence.profilesRequired"
        } else {
            "missions.control.mutation.error"
        }
    })?;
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
