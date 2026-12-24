use super::*;
use crate::missions::view::mission_status_and_tone;
use codenomad_client::missions::{Activity, CalendarView, RequestIdentity, RunState, Window};
use rune_theme_codenomad::missions::StatusTone;
use serde_json::json;

fn row_status_and_tone(state: &Panel, id: &str, fallback: Status) -> (&'static str, StatusTone) {
    crate::strings::with_locale("en", || {
        mission_status_and_tone(state, id, fallback, Some(RunState::Running))
    })
}

fn empty_observation(revision: u64) -> Activity {
    Activity {
        revision,
        observed_at: 1.0,
        window: Window {
            order: "order".into(),
            offset: 0,
            end: 0,
            total: 0,
        },
        actors: Vec::new(),
    }
}

#[test]
fn unselected_row_reflects_live_coordinator_permission_without_row_probe_and_clears_on_resolution()
{
    let mut state = panel();
    state.summaries.push(summary("m", "Mission"));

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
            row_status_and_tone(&state, "m", Status::Active),
            ("In progress", StatusTone::Blocked),
            "{pending:?}"
        );
        assert!(state.selected_question().is_none());
        assert!(!state.matches_active_question(&fake_request));
    }

    state.session_activity(HashMap::new());
    assert_eq!(
        row_status_and_tone(&state, "m", Status::Active),
        ("In progress", StatusTone::Idle)
    );
}

#[test]
fn selected_row_reflects_and_clears_live_coordinator_permission() {
    let mut state = panel();
    let mut row = summary("m", "Mission");
    row.revision = 1;
    state.summaries.push(row);
    state.selected = Some("m".into());
    state.observation.fixture_page(empty_observation(1));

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
            row_status_and_tone(&state, "m", Status::Active),
            ("In progress", StatusTone::Blocked),
            "{pending:?}"
        );
        assert!(state.selected_question().is_none());
        assert!(!state.matches_active_question(&fake_request));
    }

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
            assert_eq!(state.cached_coordinator_state(&state.summaries[0]), None);
            assert_eq!(
                row_status_and_tone(&state, id, Status::Active),
                ("In progress", StatusTone::Idle),
                "{coord}"
            );
        }
    }
}

#[test]
fn live_coordinator_working_marks_running_without_hiding_scheduled_between_runs() {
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

    assert_eq!(
        row_status_and_tone(&state, "m-active", Status::Active),
        ("In progress", StatusTone::Idle)
    );
    assert_eq!(
        row_status_and_tone(&state, "m-sched", Status::Completed),
        ("Waiting for scheduled run", StatusTone::Prepared)
    );

    state.session_activity(HashMap::from([
        ("ses_coord".into(), ActorState::Running),
        ("ses_sched".into(), ActorState::Running),
    ]));
    assert_eq!(
        row_status_and_tone(&state, "m-active", Status::Active),
        ("In progress", StatusTone::Running)
    );
    assert_eq!(
        row_status_and_tone(&state, "m-sched", Status::Completed),
        ("Waiting for scheduled run", StatusTone::Prepared)
    );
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
        ("In progress", StatusTone::Idle)
    );
    assert_eq!(
        row_status_and_tone(&state, "m-sched", Status::Completed),
        ("Waiting for scheduled run", StatusTone::Prepared)
    );
}
