//! Launch criterion draft state, kind switching, and wire conversion.
use super::super::cron_shortcut::{
    CronShortcut, DEFAULT_WEEKDAYS, format_time, parse_date, parse_month_day, parse_time, today_utc,
};
use codenomad_client::missions::{LaunchCriterion, RepositoryEvent, RepositoryProvider};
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

    pub(in crate::missions::calendars) fn from_criterion(
        item: &LaunchCriterion,
        default_zone: &str,
    ) -> Option<Self> {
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

    pub(super) fn to_criterion(&self) -> Result<LaunchCriterion, &'static str> {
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
