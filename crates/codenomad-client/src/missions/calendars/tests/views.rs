use super::*;
use serde_json::json;

#[test]
fn calendar_view_models_pre_first_launch_and_repeated_passages_and_optional_fields() {
    // Before first launch, prepared Mission stands in missionID while `last` is absent.
    let prepared_body = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_prepared_1",
            "launch": {"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]},
            "mission": {
                "title": "Daily review",
                "objective": "Review open changes",
                "template": "custom",
                "taskMode": "native",
                "coordinatorGoal": true
            },
            "rules": [{
                "automationID": "aut_1",
                "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC", "upstreamExtra": true},
                "tz": "UTC",
                "nextDueAt": 1700000000000u64,
                "runCount": 0,
                "upstreamRuleField": "ignored"
            }]
        }]
    });
    let CalendarOutcome::Ok(views) = settle_calendar(StatusCode::OK, prepared_body).unwrap() else {
        panic!("expected ok");
    };
    let view = &views[0];
    let prepared_summary =
        sample_summary("msn_prepared_1", Status::Active, Some(RunState::Prepared));
    let hand_played_summary =
        sample_summary("msn_prepared_1", Status::Active, Some(RunState::Running));
    let other_summary = sample_summary("msn_other", Status::Active, Some(RunState::Prepared));
    assert!(view.is_awaiting_first_launch(&prepared_summary));
    assert!(!view.is_awaiting_first_launch(&hand_played_summary));
    assert!(!view.is_awaiting_first_launch(&other_summary));
    assert_eq!(view.current_mission_id(), Some("msn_prepared_1"));
    assert!(view.launch_policy().is_some());
    assert!(view.history().is_empty());

    // Editing a calendar after its first launch replaces the Automation rows (clearing `last`)
    // while keeping `missionID` pointing at the launched Mission.
    let edited_after_launch = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_launched_1",
            "mission": {"objective": "Review open changes", "template": "custom"},
            "rules": [{
                "automationID": "aut_new",
                "trigger": {"type": "cron", "cron": "0 10 * * *", "tz": "UTC"},
                "tz": "UTC",
                "runCount": 0
            }]
        }]
    });
    let CalendarOutcome::Ok(views) = settle_calendar(StatusCode::OK, edited_after_launch).unwrap()
    else {
        panic!("expected ok");
    };
    assert!(views[0].last.is_none());
    assert_eq!(views[0].current_mission_id(), Some("msn_launched_1"));
    assert!(!views[0].is_awaiting_first_launch(&sample_summary(
        "msn_launched_1",
        Status::Active,
        Some(RunState::Running),
    )));
    assert!(!views[0].is_awaiting_first_launch(&sample_summary(
        "msn_launched_1",
        Status::Completed,
        None,
    )));

    // Event-gated calendar that checked once with no news (`idle` without status/coordinator/history)
    // still matches its prepared Mission when the Mission itself is Active + Prepared.
    let idle_before_first = json!({
        "calendars": [{
            "id": "cal_commits",
            "title": "On commit",
            "paused": false,
            "missionID": "msn_prepared_2",
            "mission": {"objective": "Check diff", "template": "custom"},
            "rules": [{
                "automationID": "aut_2",
                "trigger": {"type": "every", "every": "15 minutes"},
                "tz": "UTC",
                "lastRunAt": 1700000900000u64,
                "runCount": 1
            }],
            "last": {
                "outcome": "idle",
                "missionID": "msn_prepared_2",
                "history": [],
                "at": 1700000900000u64
            }
        }]
    });
    let CalendarOutcome::Ok(views) = settle_calendar(StatusCode::OK, idle_before_first).unwrap()
    else {
        panic!("expected ok");
    };
    assert!(views[0].is_awaiting_first_launch(&sample_summary(
        "msn_prepared_2",
        Status::Active,
        Some(RunState::Prepared),
    )));
    assert!(views[0].launch.is_none());
    assert!(views[0].launch_policy().is_none());

    // Opaque non-criteria `launch` on one stored calendar stays read-only and never breaks the list.
    let mixed_list = json!({
        "calendars": [
            {
                "id": "cal_opaque",
                "title": "Stored non-criteria",
                "paused": false,
                "launch": {"timing": {"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}},
                "mission": {"objective": "Stored", "template": "custom"},
                "rules": [{"automationID": "aut_old", "trigger": {"type": "cron", "cron": "0 9 * * *"}, "tz": "UTC", "runCount": 2}]
            },
            {
                "id": "cal_current",
                "title": "Current criteria",
                "paused": false,
                "launch": {"when": [{"kind": "cron", "expression": "0 8 * * *", "zone": "UTC"}]},
                "mission": {"objective": "Current", "template": "custom"},
                "rules": [{"automationID": "aut_cur", "trigger": {"type": "cron", "cron": "0 8 * * *"}, "tz": "UTC", "runCount": 0}]
            }
        ]
    });
    let CalendarOutcome::Ok(views) = settle_calendar(StatusCode::OK, mixed_list).unwrap() else {
        panic!("expected ok");
    };
    assert_eq!(views.len(), 2);
    assert!(matches!(views[0].launch, Some(CalendarLaunch::Opaque(_))));
    assert!(views[0].launch_policy().is_none());
    assert!(views[1].launch_policy().is_some());

    // Second launch replaces the first in the same coordinator conversation with history.
    let repeated = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_launch_3",
            "launch": {"when": [{"kind": "cron", "expression": "0 9 * * *", "zone": "UTC"}]},
            "mission": {
                "objective": "Review open changes",
                "template": "custom",
                "coordinatorGoal": true
            },
            "rules": [{
                "automationID": "aut_1",
                "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
                "tz": "UTC",
                "lastRunAt": 3000,
                "lastOutcome": "fired",
                "runCount": 3
            }],
            "last": {
                "outcome": "launched",
                "launches": 14,
                "missionID": "msn_launch_3",
                "status": "active",
                "coordinatorSessionID": "ses_coord_1",
                "history": [
                    {"at": 1000, "outcome": "completed"},
                    {"at": 2000, "outcome": "failed", "detail": "Goal timed out"}
                ],
                "at": 3000
            }
        }]
    });
    let CalendarOutcome::Ok(views) = settle_calendar(StatusCode::OK, repeated).unwrap() else {
        panic!("expected ok");
    };
    let active = &views[0];
    assert!(!active.is_awaiting_first_launch(&sample_summary(
        "msn_launch_3",
        Status::Active,
        Some(RunState::Running),
    )));
    assert_eq!(active.current_mission_id(), Some("msn_launch_3"));
    assert_eq!(active.coordinator_session_id(), Some("ses_coord_1"));
    assert_eq!(active.history().len(), 2);
    assert_eq!(active.history()[0].outcome, "completed");
    assert_eq!(active.history()[0].detail, None);
    assert_eq!(active.history()[1].outcome, "failed");
    assert_eq!(
        active.history()[1].detail.as_deref(),
        Some("Goal timed out")
    );
    assert_eq!(active.last.as_ref().and_then(|l| l.launches), Some(14));

    let bad_detail = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_a",
            "mission": {},
            "rules": [{"automationID": "aut_1", "trigger": {"type": "every", "every": "15 minutes"}, "tz": "UTC", "runCount": 1}],
            "last": {
                "outcome": "idle",
                "launches": 1,
                "missionID": "msn_a",
                "history": [{"at": 10, "outcome": "failed", "detail": "   "}],
                "at": 10
            }
        }]
    });
    assert!(settle_calendar(StatusCode::OK, bad_detail).is_err());

    // Validation fails closed on mismatched last.missionID, unsafe launches, >20 history entries, or duplicate IDs.
    let overflow_launches = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_a",
            "mission": {},
            "rules": [{"automationID": "aut_1", "trigger": {"type": "every", "every": "15 minutes"}, "tz": "UTC", "runCount": 1}],
            "last": {"outcome": "idle", "launches": 9_007_199_254_740_992u64, "missionID": "msn_a", "history": [], "at": 10}
        }]
    });
    assert!(settle_calendar(StatusCode::OK, overflow_launches).is_err());
    let mismatch = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_a",
            "mission": {},
            "rules": [{"automationID": "aut_1", "trigger": {"type": "every", "every": "15 minutes"}, "tz": "UTC", "runCount": 1}],
            "last": {"outcome": "waiting", "missionID": "msn_b", "history": [], "at": 10}
        }]
    });
    assert!(settle_calendar(StatusCode::OK, mismatch).is_err());

    let overflow_history: Vec<Value> = (1..=21)
        .map(|i| json!({"at": i, "outcome": "completed"}))
        .collect();
    let too_much_history = json!({
        "calendars": [{
            "id": "cal_review",
            "title": "Daily review",
            "paused": false,
            "missionID": "msn_a",
            "mission": {},
            "rules": [{"automationID": "aut_1", "trigger": {"type": "every", "every": "15 minutes"}, "tz": "UTC", "runCount": 21}],
            "last": {"outcome": "launched", "missionID": "msn_a", "history": overflow_history, "at": 22}
        }]
    });
    assert!(settle_calendar(StatusCode::OK, too_much_history).is_err());
}

#[test]
fn settle_calendar_maps_all_error_codes_and_rejects_malformed_errors() {
    assert_eq!(
        settle_calendar(
            StatusCode::BAD_REQUEST,
            json!({"error": "Invalid Mission calendar request", "code": "calendar-input-invalid"}),
        )
        .unwrap(),
        CalendarOutcome::InvalidInput
    );
    for status in [
        StatusCode::FORBIDDEN,
        StatusCode::NOT_FOUND,
        StatusCode::CONFLICT,
        StatusCode::SERVICE_UNAVAILABLE,
    ] {
        assert_eq!(
            settle_calendar(
                status,
                json!({"error": "Mission calendars unavailable", "code": "calendar-unavailable"}),
            )
            .unwrap(),
            CalendarOutcome::Unavailable,
            "status {status}"
        );
    }
    assert_eq!(
        settle_calendar(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "temporarily unavailable"}),
        )
        .unwrap(),
        CalendarOutcome::Unavailable
    );
    assert_eq!(
        settle_calendar(
            StatusCode::NOT_FOUND,
            json!({"error": "Mission calendar not found", "code": "calendar-missing"}),
        )
        .unwrap(),
        CalendarOutcome::Missing
    );
    // 422 without a typed `reason` and generic 404 without `code` fail closed.
    assert!(
        settle_calendar(
            StatusCode::UNPROCESSABLE_ENTITY,
            json!({"error": "unsupported", "code": "calendar-unsupported"}),
        )
        .is_err()
    );
    assert!(settle_calendar(StatusCode::NOT_FOUND, json!({"error": "Not Found"})).is_err());
    for (status, body) in [
        (StatusCode::NOT_FOUND, json!({"message":"Not Found"})),
        (
            StatusCode::NOT_IMPLEMENTED,
            json!({"error":"Route not implemented in this prototype"}),
        ),
    ] {
        assert_eq!(
            settle_calendar(status, body).unwrap(),
            CalendarOutcome::RouteUnavailable
        );
    }
}

#[test]
fn calendar_last_outcome_unread_deserializes_cleanly() {
    let payload = json!({
        "calendars": [{
            "id": "cal_events",
            "title": "PR watcher",
            "paused": false,
            "missionID": "msn_1",
            "mission": {
                "title": "PR watcher",
                "objective": "Watch PRs",
                "template": "custom",
                "taskMode": "native",
                "profiles": {
                    "coordinator": {
                        "agent": "build",
                        "model": {"providerID": "anthropic", "id": "claude-sonnet"}
                    },
                    "roles": {
                        "specialist": {
                            "agent": "build",
                            "model": {"providerID": "anthropic", "id": "claude-sonnet"}
                        }
                    }
                }
            },
            "rules": [{
                "automationID": "aut_1",
                "trigger": {"type": "every", "every": "15 minutes", "tz": "UTC"},
                "tz": "UTC",
                "runCount": 3
            }],
            "last": {
                "outcome": "unread",
                "missionID": "msn_1",
                "status": "completed",
                "coordinatorSessionID": "ses_coord_1",
                "launches": 1,
                "history": [{"at": 1700000000000u64, "outcome": "completed"}],
                "at": 1700000900000u64
            }
        }]
    });
    let outcome = settle_calendar(StatusCode::OK, payload).expect("unread outcome must decode");
    let CalendarOutcome::Ok(views) = outcome else {
        panic!("expected Ok calendar list");
    };
    assert_eq!(views.len(), 1);
    let last = views[0].last.as_ref().expect("last run present");
    assert_eq!(last.outcome, CalendarLastOutcome::Unread);
    assert_eq!(last.mission_id.as_deref(), Some("msn_1"));
}
