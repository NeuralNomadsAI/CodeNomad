use super::*;
use crate::missions::{detail::Snapshot, task_rows::TaskRows, view::mission_status_and_tone};
use codenomad_client::missions::{
    Activity, CalendarView, Coverage, MissionQuestion, RequestIdentity, RunState, Task, Window,
};
use rune_theme_codenomad::missions::StatusTone;
use serde_json::json;
use std::rc::Rc;

fn row_status_and_tone(state: &Panel, id: &str, fallback: Status) -> (&'static str, StatusTone) {
    crate::strings::with_locale("en", || {
        mission_status_and_tone(state, id, fallback, Some(RunState::Running))
    })
}

fn empty_observation(revision: u64, coverage: Coverage, requests: Coverage) -> Activity {
    Activity {
        revision,
        observed_at: 1.0,
        window: Window {
            order: "order".into(),
            offset: 0,
            end: 0,
            total: 0,
        },
        coverage,
        requests,
        questions: Vec::new(),
        actors: Vec::new(),
        family_sessions: None,
        native_children: Vec::new(),
    }
}

#[test]
fn unselected_row_reflects_live_coordinator_permission_without_row_probe_and_clears_on_resolution()
{
    let mut state = panel();
    state.summaries.push(summary("m", "Mission"));

    assert_eq!(state.row_activity(&state.summaries[0]), None);
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Idle)
    );

    let fake_request = RequestIdentity {
        session_id: "ses_fixture".into(),
        id: "perm-1".into(),
        form: false,
    };
    for pending in [ActorState::Permission, ActorState::Form] {
        state.session_activity(HashMap::from([("ses_fixture".into(), pending)]));
        assert_eq!(
            state.row_activity(&state.summaries[0]),
            Some(RowActivity {
                has_permission: true,
                has_working: false,
                coordinator_state: Some(pending),
            }),
            "{pending:?}"
        );
        assert_eq!(
            row_status_and_tone(&state, "m", Status::Active),
            ("In progress", StatusTone::Blocked),
            "{pending:?}"
        );
        assert!(state.closed_row_question("m").is_none());
        assert!(state.selected_question().is_none());
        assert!(!state.matches_active_question(&fake_request));
    }

    state.session_activity(HashMap::new());
    assert_eq!(state.row_activity(&state.summaries[0]), None);
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Idle)
    );

    // Settled flag_questions never reactivate display.has_permission once cleared.
    let settled = RequestIdentity {
        session_id: "ses_fixture".into(),
        id: "flag-1".into(),
        form: true,
    };
    state.row_activities.insert(
        "m".into(),
        (
            0,
            state.row_activity_epoch,
            RowObservation {
                display: RowActivity {
                    has_permission: true,
                    ..RowActivity::default()
                },
                flag_questions: vec![MissionQuestion {
                    request: settled.clone(),
                    actor_session_id: "ses_fixture".into(),
                    coordinator_child: None,
                    decision_tasks: vec![],
                }],
                ..RowObservation::default()
            },
        ),
    );
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Blocked)
    );
    state.settle_question(&settled);
    assert_eq!(
        state.row_activity(&state.summaries[0]),
        Some(RowActivity::default())
    );
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Idle)
    );
}

#[test]
fn selected_row_with_incomplete_v3_observation_reflects_and_clears_live_coordinator_permission() {
    for (coverage, requests) in [
        (Coverage::Unknown, Coverage::Unknown),
        (Coverage::Observed, Coverage::Observed),
    ] {
        let mut state = panel();
        let mut row = summary("m", "Mission");
        row.revision = 1;
        state.summaries.push(row);
        state.selected = Some("m".into());
        state
            .observation
            .fixture_page(empty_observation(1, coverage, requests));

        assert_eq!(
            state.row_activity(&state.summaries[0]),
            Some(RowActivity {
                has_permission: false,
                has_working: false,
                coordinator_state: None,
            })
        );
        assert_eq!(
            row_status_and_tone(&state, "m", Status::Active),
            ("In progress", StatusTone::Idle)
        );

        let fake_request = RequestIdentity {
            session_id: "ses_fixture".into(),
            id: "form-1".into(),
            form: true,
        };
        for pending in [ActorState::Permission, ActorState::Form] {
            state.session_activity(HashMap::from([("ses_fixture".into(), pending)]));
            assert_eq!(
                state.row_activity(&state.summaries[0]),
                Some(RowActivity {
                    has_permission: true,
                    has_working: false,
                    coordinator_state: Some(pending),
                }),
                "{coverage:?}/{pending:?}"
            );
            assert_eq!(
                row_status_and_tone(&state, "m", Status::Active),
                ("In progress", StatusTone::Blocked),
                "{coverage:?}/{pending:?}"
            );
            assert!(state.selected_question().is_none());
            assert!(!state.matches_active_question(&fake_request));
        }

        state.session_activity(HashMap::new());
        assert_eq!(
            state.row_activity(&state.summaries[0]),
            Some(RowActivity {
                has_permission: false,
                has_working: false,
                coordinator_state: None,
            })
        );
        assert_eq!(
            row_status_and_tone(&state, "m", Status::Active),
            ("In progress", StatusTone::Idle)
        );
    }
}

#[test]
fn expanded_wayfinder_decision_task_avoids_duplicate_row_badge_while_live_permission_surfaces() {
    let mut state = panel();
    let mut row = summary("m", "Wayfinder");
    row.revision = 1;
    row.coordinator_session_id = "ses_coord".into();
    state.summaries.push(row);
    state.selected = Some("m".into());
    state.expanded_missions.insert("m".into());

    let decision_task: Task = serde_json::from_value(json!({
        "id": "choose",
        "key": "choose",
        "title": "Choose",
        "role": "decision",
        "status": "ready",
        "blockedBy": [],
        "order": 0,
        "createdAt": 1,
        "updatedAt": 1,
        "dependents": 0,
        "reportCount": 0,
        "outstandingExecution": false
    }))
    .unwrap();
    state.detail.snapshot = Some(Snapshot {
        header: serde_json::from_value(json!({
            "root": {
                "version": 1, "id": "m", "projectID": "project", "projectCanonical": "/fixture",
                "excerpt": "Fixture", "template": "wayfinder", "status": "active",
                "coordinatorSessionId": "ses_coord", "revision": 1, "createdAt": 1, "updatedAt": 1,
                "historyTruncated": false, "bodies": {}
            },
            "collections": {},
            "tasks": {
                "page": {"order": "", "offset": 0, "end": 1, "total": 1, "counts": {}, "reports": 0},
                "pins": [], "reportPins": [], "version": ""
            }
        }))
        .unwrap(),
        tasks: Rc::new(TaskRows::new(vec![decision_task])),
        reports: Default::default(),
        end: 1,
        attention_end: 0,
    });
    let decision_request = RequestIdentity {
        session_id: "ses_coord".into(),
        id: "form-decision".into(),
        form: true,
    };
    let mut page = empty_observation(1, Coverage::Observed, Coverage::Observed);
    page.questions.push(MissionQuestion {
        request: decision_request.clone(),
        actor_session_id: "ses_coord".into(),
        coordinator_child: None,
        decision_tasks: vec!["choose".into()],
    });
    state.observation.fixture_page(page);

    state.session_activity(HashMap::from([("ses_coord".into(), ActorState::Form)]));
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Idle)
    );

    state.session_activity(HashMap::from([(
        "ses_coord".into(),
        ActorState::Permission,
    )]));
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Blocked)
    );

    state.settle_question(&decision_request);
    state.session_activity(HashMap::new());
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Idle)
    );
}

#[test]
fn worker_session_activity_stays_on_child_chevron_and_never_marks_mission_row() {
    let mut state = panel();
    let mut row = summary("m", "Mission");
    row.coordinator_session_id = "ses_coord".into();
    row.task_count = Some(1);
    let revision = row.revision;
    state.summaries.push(row);

    let marks = child_activity::Marks {
        revision,
        tasks: vec![
            serde_json::from_value(json!({
                "id": "task-1",
                "key": "worker-task",
                "status": "ready",
                "updatedAt": 1,
                "actorSessionId": "ses_worker"
            }))
            .unwrap(),
        ],
        ..Default::default()
    };
    state.row_activities.insert(
        "m".into(),
        (
            revision,
            state.row_activity_epoch,
            RowObservation {
                marks: Some(Arc::new(marks)),
                ..RowObservation::default()
            },
        ),
    );

    for (worker_state, expected_child) in [
        (ActorState::Permission, Some(SessionBadgeKind::Permission)),
        (ActorState::Form, Some(SessionBadgeKind::Permission)),
        (ActorState::Running, Some(SessionBadgeKind::Working)),
    ] {
        state.session_activity(HashMap::from([("ses_worker".into(), worker_state)]));
        for selected in [None, Some("m".into())] {
            state.selected = selected;
            assert_eq!(state.child_activity(&state.summaries[0]), expected_child);
            assert_eq!(
                state.row_activity(&state.summaries[0]),
                Some(RowActivity::default()),
                "{worker_state:?}, selected={:?}",
                state.selected
            );
            assert_eq!(
                row_status_and_tone(&state, "m", Status::Active),
                ("In progress", StatusTone::Idle),
                "{worker_state:?}, selected={:?}",
                state.selected
            );
        }
    }
}

#[test]
fn invalid_coordinator_session_ids_never_match_cached_session_activity() {
    let mut state = panel();
    state.session_activity(HashMap::from([
        ("".into(), ActorState::Permission),
        ("global".into(), ActorState::Form),
        ("pending:m-pending".into(), ActorState::Running),
    ]));

    for (id, coord) in [
        ("m-empty", ""),
        ("m-global", "global"),
        ("m-pending", "pending:m-pending"),
    ] {
        let mut row = summary(id, id);
        row.coordinator_session_id = coord.into();
        state.summaries = vec![row];
        for selected in [None, Some(id.into())] {
            state.selected = selected;
            assert_eq!(state.row_activity(&state.summaries[0]), None, "{coord}");
            assert_eq!(
                row_status_and_tone(&state, id, Status::Active),
                ("In progress", StatusTone::Idle),
                "{coord}"
            );
        }
    }
}

#[test]
fn live_coordinator_working_marks_running_without_hiding_interrupted_or_scheduled_between_runs() {
    let mut state = panel();
    let mut active = summary("m-active", "Active");
    active.coordinator_session_id = "ses_coord".into();
    active.run_state = Some(RunState::Running);

    let mut scheduled = summary("m-sched", "Scheduled");
    scheduled.status = Status::Completed;
    scheduled.coordinator_session_id = "ses_sched".into();
    scheduled.finish_sequence = Some(1);
    let calendar: CalendarView = serde_json::from_value(json!({
        "id": "cal-1",
        "title": "Scheduled",
        "paused": false,
        "missionID": "m-sched",
        "mission": {"title": "Scheduled", "objective": "Fixture"},
        "rules": [{
            "automationID": "aut-1",
            "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"},
            "tz": "UTC",
            "nextDueAt": 1900000000000u64,
            "runCount": 1
        }]
    }))
    .unwrap();
    state.calendars.entries = vec![calendar];
    state.seen_completed.insert("m-sched".into(), Some(1));
    state.summaries = vec![active, scheduled];

    // Empty cache preserves IdleWithoutReport on the active row and Waiting between runs.
    state.fixture_row_activity(
        "m-active",
        0,
        RowActivity {
            has_permission: false,
            has_working: false,
            coordinator_state: Some(ActorState::IdleWithoutReport),
        },
    );
    assert_eq!(
        row_status_and_tone(&state, "m-active", Status::Active),
        ("Interrupted", StatusTone::Paused)
    );
    assert_eq!(
        row_status_and_tone(&state, "m-sched", Status::Completed),
        ("Waiting for scheduled run", StatusTone::Prepared)
    );

    for working in [
        ActorState::Running,
        ActorState::Queued,
        ActorState::Background,
    ] {
        state.session_activity(HashMap::from([
            ("ses_coord".into(), working),
            ("ses_sched".into(), working),
        ]));
        assert_eq!(
            state.row_activity(&state.summaries[0]),
            Some(RowActivity {
                has_permission: false,
                has_working: true,
                coordinator_state: Some(working),
            }),
            "{working:?}"
        );
        assert_eq!(
            row_status_and_tone(&state, "m-active", Status::Active),
            ("In progress", StatusTone::Running),
            "{working:?}"
        );
        assert_eq!(
            row_status_and_tone(&state, "m-sched", Status::Completed),
            ("Waiting for scheduled run", StatusTone::Prepared),
            "{working:?}"
        );
    }

    state.session_activity(HashMap::from([(
        "ses_sched".into(),
        ActorState::Permission,
    )]));
    assert_eq!(
        row_status_and_tone(&state, "m-sched", Status::Completed),
        ("Completed", StatusTone::Blocked)
    );

    state.session_activity(HashMap::new());
    assert_eq!(
        row_status_and_tone(&state, "m-active", Status::Active),
        ("Interrupted", StatusTone::Paused)
    );
    assert_eq!(
        row_status_and_tone(&state, "m-sched", Status::Completed),
        ("Waiting for scheduled run", StatusTone::Prepared)
    );
}
