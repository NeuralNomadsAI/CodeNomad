use super::*;
use crate::missions::{CriterionConnector, CriterionRole, RepositoryEvent, RepositoryProvider};
use serde_json::json;

#[test]
fn bridge_once_with_an_event_is_not_a_supported_calendar() {
    let mut policy = LaunchPolicy {
        when: vec![LaunchCriterion::At {
            at: "2030-10-10T09:00".into(),
            zone: "UTC".into(),
        }],
    };
    assert!(policy.validate().is_ok() && policy.calendar_unsupported_reason().is_none());
    policy.when.push(LaunchCriterion::FilesChanged {
        paths: vec!["Cargo.toml".into()],
    });
    assert_eq!(
        policy.calendar_unsupported_reason(),
        Some(CalendarUnsupportedReason::Event)
    );
    policy.when[0] = cron("0 9 * * *", "UTC");
    assert_eq!(policy.calendar_unsupported_reason(), None);
}

fn remote_commits() -> LaunchCriterion {
    LaunchCriterion::RemoteBranchCommits {
        provider: RepositoryProvider::Github,
        host: "github.com".into(),
        repository: "owner/repo".into(),
        git_ref: "refs/heads/dev".into(),
    }
}

#[test]
fn launch_policy_round_trips_all_post_1791_criteria_and_rejects_daily_legacy() {
    let criteria = vec![
        LaunchCriterion::Now,
        cron("0 9 * * 1-5", "Europe/Paris"),
        LaunchCriterion::ScheduleSuccess {
            mission_id: "msn_prev".into(),
        },
        LaunchCriterion::MissionCompleted {
            mission_id: "msn_done".into(),
        },
        LaunchCriterion::BranchCommits {
            directory: "D:/CodeNomad".into(),
            git_ref: "refs/heads/dev".into(),
        },
        LaunchCriterion::ConversationMessage {
            conversation_id: "ses_watch".into(),
        },
        LaunchCriterion::FilesChanged {
            paths: vec![
                "Cargo.toml".into(),
                "crates/codenomad-client/src/lib.rs".into(),
            ],
        },
        LaunchCriterion::GithubNotification { repository: None },
        LaunchCriterion::GithubSecurityAlert {
            repository: "owner/repo".into(),
        },
        LaunchCriterion::GithubPullRequest {
            repository: "owner/repo".into(),
            author: Some("@dependabot[bot]".into()),
        },
        LaunchCriterion::GithubIssue {
            repository: "owner/repo".into(),
            author: None,
        },
        LaunchCriterion::RepositoryActivity {
            provider: RepositoryProvider::Gitlab,
            host: "gitlab.example.com:8443".into(),
            repository: "group/sub/repo".into(),
            event: RepositoryEvent::PullRequestMerged,
            author: Some("alice".into()),
        },
        remote_commits(),
    ];
    for item in &criteria {
        item.validate()
            .unwrap_or_else(|e| panic!("expected valid {item:?}: {e}"));
        let value = serde_json::to_value(item).unwrap();
        let back: LaunchCriterion = serde_json::from_value(value).unwrap();
        assert_eq!(&back, item);
    }

    // Unsupported daily/timing shapes are strictly rejected.
    for rejected in [
        json!({"timing": {"kind": "daily", "time": "09:00", "zone": "UTC"}, "condition": null, "ends": {"maxLaunches": null, "afterMs": null, "at": null}}),
        json!({"when": [{"kind": "daily", "time": "09:00", "zone": "UTC"}]}),
        json!({"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC", "extra": true}]}),
        json!({"when": [], "extra": 1}),
    ] {
        assert!(
            serde_json::from_value::<LaunchPolicy>(rejected.clone()).is_err(),
            "should reject {rejected}"
        );
    }
}

#[test]
fn launch_policy_structure_duplicates_limits_and_calendar_support_match_server() {
    // Schedule group -> if -> event group -> else -> fallback schedule group.
    let policy = LaunchPolicy {
        when: vec![
            cron("0 9 * * *", "UTC"),
            cron("0 18 * * *", "UTC"),
            remote_commits(),
            LaunchCriterion::FilesChanged {
                paths: vec!["src/main.rs".into()],
            },
            cron("0 20 * * *", "UTC"),
        ],
    };
    policy.validate().unwrap();
    assert!(policy.requires_calendar());
    let structure = policy.structure();
    assert_eq!(
        structure.connectors,
        vec![
            CriterionConnector::Or,
            CriterionConnector::If,
            CriterionConnector::Or,
            CriterionConnector::Else,
        ]
    );
    assert_eq!(
        structure.roles,
        vec![
            CriterionRole::Trigger,
            CriterionRole::Trigger,
            CriterionRole::Condition,
            CriterionRole::Condition,
            CriterionRole::Trigger,
        ]
    );
    assert!(structure.has_fallback);
    assert_eq!(
        policy.calendar_unsupported_reason(),
        Some(CalendarUnsupportedReason::FallbackSchedule)
    );

    // Leading events trigger (OR); supported by native Automations.
    let event_only = LaunchPolicy {
        when: vec![
            remote_commits(),
            LaunchCriterion::RepositoryActivity {
                provider: RepositoryProvider::Github,
                host: "github.com".into(),
                repository: "owner/repo".into(),
                event: RepositoryEvent::PullRequestCreated,
                author: None,
            },
        ],
    };
    event_only.validate().unwrap();
    assert_eq!(
        event_only.structure().roles,
        vec![CriterionRole::Trigger, CriterionRole::Trigger]
    );
    assert_eq!(event_only.calendar_unsupported_reason(), None);

    // One-time policies (empty or sole `now`).
    for one_time in [
        LaunchPolicy { when: vec![] },
        LaunchPolicy {
            when: vec![LaunchCriterion::Now],
        },
    ] {
        one_time.validate().unwrap();
        assert!(!one_time.requires_calendar());
        assert_eq!(
            one_time.calendar_unsupported_reason(),
            Some(CalendarUnsupportedReason::OneTime)
        );
    }

    // Internal-only events fail calendar support check with `Event`.
    let internal_event = LaunchPolicy {
        when: vec![LaunchCriterion::MissionCompleted {
            mission_id: "msn_other".into(),
        }],
    };
    internal_event.validate().unwrap();
    assert_eq!(
        internal_event.calendar_unsupported_reason(),
        Some(CalendarUnsupportedReason::Event)
    );

    // Duplicates are rejected (including normalized cron spacing & unsorted paths).
    let dup_cron = LaunchPolicy {
        when: vec![cron("0  9 * * *", "UTC"), cron("0 9 * * *", "UTC")],
    };
    assert!(dup_cron.validate().is_err());

    let dup_files = LaunchPolicy {
        when: vec![
            LaunchCriterion::FilesChanged {
                paths: vec!["a.rs".into(), "b.rs".into()],
            },
            LaunchCriterion::FilesChanged {
                paths: vec!["b.rs".into(), "a.rs".into()],
            },
        ],
    };
    assert!(dup_files.validate().is_err());

    // Invalid paths, refs, and hosts are rejected.
    for bad in [
        LaunchCriterion::FilesChanged {
            paths: vec!["../secret".into()],
        },
        LaunchCriterion::FilesChanged {
            paths: vec!["C:/abs".into()],
        },
        LaunchCriterion::BranchCommits {
            directory: "D:/repo".into(),
            git_ref: "refs/tags/v1".into(),
        },
        LaunchCriterion::BranchCommits {
            directory: "D:/repo".into(),
            git_ref: "refs/heads/main\u{00A0}branch".into(),
        },
        LaunchCriterion::RemoteBranchCommits {
            provider: RepositoryProvider::Github,
            host: "github.com/evil".into(),
            repository: "owner/repo".into(),
            git_ref: "refs/heads/main".into(),
        },
    ] {
        assert!(bad.validate().is_err(), "expected invalid {bad:?}");
    }

    // Principal limit (>8 schedules) is rejected.
    let too_many = LaunchPolicy {
        when: (0..9)
            .map(|m| cron(&format!("{m} 9 * * *"), "UTC"))
            .collect(),
    };
    assert!(too_many.validate().is_err());
}
