use super::*;
use crate::files::test_http::{Http, wait};
use crate::missions::view::mission_status_and_tone;
use codenomad_client::missions::RunState;
use rune_theme_codenomad::missions::StatusTone;
use serde_json::json;

fn completed_tone(panel: &Panel) -> StatusTone {
    crate::strings::with_locale("en", || {
        mission_status_and_tone(panel, "m", Status::Completed, None).1
    })
}

fn list(panel: &mut Panel, status: Status, revision: u64) {
    let mut row = summary("m", "Mission");
    row.status = status;
    row.revision = revision;
    row.updated_at = revision as f64;
    assert!(panel.accept(page("project", vec![row])));
}

#[test]
fn a_new_completion_on_the_selected_row_can_be_acknowledged_by_reselecting_it() {
    let mut state = panel();
    list(&mut state, Status::Active, 1);
    state.select("m");
    list(&mut state, Status::Completed, 2);
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert_eq!(completed_tone(&state), StatusTone::Idle);
}

#[test]
fn reviewing_a_scheduled_run_does_not_acknowledge_its_next_completion() {
    let mut state = panel();
    let calendar = serde_json::from_value(json!({
        "id":"cal","title":"Nightly","paused":false,"missionID":"m",
        "mission":{"title":"Nightly","objective":"Fixture"},
        "rules":[{"automationID":"aut","trigger":{"type":"cron","cron":"0 9 * * *","tz":"UTC"},
            "tz":"UTC","nextDueAt":1900000000000u64,"runCount":1}]
    }))
    .unwrap();
    state.calendars.fixture_set_entries(vec![calendar]);
    list(&mut state, Status::Active, 1);
    list(&mut state, Status::Completed, 2);
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert_eq!(completed_tone(&state), StatusTone::Prepared);
    list(&mut state, Status::Active, 3);
    list(&mut state, Status::Completed, 4);
    assert_eq!(completed_tone(&state), StatusTone::Completed);
}

#[test]
fn completed_pass_changes_identity_without_an_intermediate_active_snapshot() {
    let mut state = panel();
    let completed = |revision, sequence, title| {
        let mut row = summary("m", title);
        row.status = Status::Completed;
        row.revision = revision;
        row.updated_at = revision as f64;
        row.finish_sequence = Some(sequence);
        page("project", vec![row])
    };
    list(&mut state, Status::Active, 60);
    assert!(state.accept(completed(61, 30, "Daily")));
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert!(state.accept(completed(63, 30, "Renamed")));
    assert_eq!(completed_tone(&state), StatusTone::Idle);
    // Both the launch and its settlement occurred while the panel was hidden.
    assert!(state.accept(completed(65, 31, "Renamed")));
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert_eq!(completed_tone(&state), StatusTone::Idle);
}

#[test]
fn an_open_mission_newer_than_its_row_gives_the_state() {
    let mut state = panel();
    let mut row = summary("m", "Mission");
    (row.revision, row.run_state) = (1, Some(RunState::Prepared));
    state.summaries.push(row);
    let label = |state: &Panel| {
        crate::strings::with_locale("en", || {
            mission_status_and_tone(state, "m", Status::Active, None).0
        })
    };
    assert_eq!(label(&state), "Prepared");
    state.detail.snapshot = Some(snapshot(
        json!({"root": {
            "id": "m", "projectID": "project", "projectCanonical": "/fixture",
            "excerpt": "Fixture", "template": "custom", "status": "completed",
            "coordinatorSessionId": "ses_fixture", "revision": 2
        }}),
        vec![],
        vec![],
    ));
    assert_eq!(label(&state), "Completed");
    state.summaries[0].revision = 3;
    assert_eq!(label(&state), "Prepared");
}

#[test]
fn a_task_worker_can_clear_its_pending_badge() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut state = panel();
        state.backend = http.backend.clone();
        let mut row = summary("m", "Mission");
        row.task_count = Some(1);
        state.fixture_seed_summaries("project", vec![row]);
        let marks = child_activity::Marks {
            tasks: vec![mark(
                "task",
                "worker-task",
                TaskStatus::Ready,
                1.0,
                Some("ses_worker"),
            )],
            ..Default::default()
        };
        // A separate native read supplied the task actor's pending state.
        let observed = RowObservation {
            marks: Some(Arc::new(marks)),
            activity_read: true,
            actors: Some(HashMap::from([("ses_worker".into(), ActorState::Form)])),
            flag_attempted: true,
            flag_observed: true,
            activity_attempted: true,
            ..Default::default()
        };
        state
            .row_activities
            .insert("m".into(), (0, state.row_activity_epoch, observed));
        let pending = Some(SessionBadgeKind::Permission);
        assert_eq!(state.child_activity(&state.summaries[0]), pending);
        state.activity_changed(1.0, Some("ses_unrelated"));
        state.refresh_when_due(4.0, &mut rune::Tx::default());
        assert!(state.row_activity_flights.is_empty());
        state.settle_question(&codenomad_client::missions::RequestIdentity {
            session_id: "ses_worker".into(),
            id: "form-1".into(),
            form: true,
        });
        state.activity_changed(5.0, Some("ses_worker"));
        state.refresh_when_due(12.0, &mut rune::Tx::default());
        assert!(
            state.child_activity(&state.summaries[0]) != pending
                || state.row_activity_flights.contains_key("m")
                || state.row_chevron_flights.contains_key("m"),
            "settled worker still marked pending with no revalidation"
        );
    });
}

#[test]
fn earlier_directory_read_cannot_deselect_a_confirmed_creation() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut state = panel();
        state.backend = http.backend.clone();
        state.one_time.prefs_loaded = true;
        state.fixture_seed_summaries("project", vec![summary("parent", "Parent")]);
        state.open_create_sub_mission("parent");
        state.one_time.create_draft_mut().unwrap().objective = TextEdit::new("New child");
        let (wake, ready) = bounded(1);
        state.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        state.start();
        let old = http.accept().await;
        assert!(old.header.contains("/missions/v3/summaries "));
        let serial = state.serial;
        state.submit_one_time();
        let create = http.accept().await;
        assert_eq!(create.body["parentID"], "parent");
        create
            .reply(
                200,
                json!({
                    "mission":{"id":"child","revision":1,"projectID":"project",
                        "projectCanonical":"/repo","coordinatorSessionId":"ses_child"},
                    "acknowledgement":"fresh"
                }),
            )
            .await;
        wait(ready.recv()).await.unwrap();
        state.poll();
        assert_eq!(state.selected.as_deref(), Some("child"));
        let rows = vec![summary("parent", "Parent")];
        state
            .out
            .try_send(Completion {
                serial,
                page: Ok(page("project", rows)),
            })
            .unwrap();
        state.poll();
        assert_eq!(state.selected.as_deref(), Some("child"));
        assert!(state.is_mission_expanded("child"));
    });
}

#[test]
fn an_explicit_refresh_queued_behind_a_read_still_runs_whatever_its_outcome() {
    crate::platform::block_on(async {
        for (status, body) in [
            (503, json!({})),
            (200, json!({"projectID":"project","missions":[]})),
        ] {
            let http = Http::new().await;
            let mut state = panel();
            state.backend = http.backend.clone();
            state.fixture_seed_summaries("project", vec![summary("m", "Mission")]);
            state.start();
            let read = http.accept().await;
            assert!(read.header.contains("/missions/v3/summaries "));
            state.refresh();
            read.reply(status, body).await;
            let done = wait(state.incoming.recv()).await.unwrap();
            assert_eq!(done.page.is_err(), status == 503);
            state.out.try_send(done).unwrap();
            state.poll();
            assert!(state.busy(), "queued refresh was lost");
        }
    });
}
