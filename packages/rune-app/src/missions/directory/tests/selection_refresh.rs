use super::*;
use crate::files::test_http::{Http, wait};
use crate::missions::view::mission_status_and_tone;
use rune_theme_codenomad::missions::StatusTone;
use serde_json::json;

fn completed_tone(panel: &Panel) -> StatusTone {
    crate::strings::with_locale("en", || {
        mission_status_and_tone(panel, "m", Status::Completed, None).1
    })
}

fn first_page(panel: &mut Panel, status: Status, revision: u64, total: u64) {
    let mut row = summary("m", "Mission");
    row.status = status;
    row.revision = revision;
    row.updated_at = revision as f64;
    let mut rows = vec![row];
    rows.extend((1..total.min(50)).map(|i| summary(&format!("other-{i}"), "Other")));
    assert!(panel.accept(
        Kind::Summaries,
        Read::Refresh,
        page("project", &format!("order-{revision}"), 0, total, rows),
    ));
}

#[test]
fn a_new_completion_on_the_selected_row_can_be_acknowledged_by_reselecting_it() {
    let mut state = panel();
    first_page(&mut state, Status::Active, 1, 1);
    state.select("m");
    first_page(&mut state, Status::Completed, 2, 1);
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
    first_page(&mut state, Status::Active, 1, 1);
    first_page(&mut state, Status::Completed, 2, 1);
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert_eq!(completed_tone(&state), StatusTone::Prepared);
    first_page(&mut state, Status::Active, 3, 1);
    first_page(&mut state, Status::Completed, 4, 1);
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
        page("project", &format!("order-{revision}"), 0, 1, vec![row])
    };
    first_page(&mut state, Status::Active, 60, 1);
    assert!(state.accept(Kind::Summaries, Read::Refresh, completed(61, 30, "Daily")));
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert!(state.accept(Kind::Summaries, Read::Refresh, completed(63, 30, "Renamed")));
    assert_eq!(completed_tone(&state), StatusTone::Idle);
    // Both the launch and its settlement occurred while the panel was hidden.
    assert!(state.accept(Kind::Summaries, Read::Refresh, completed(65, 31, "Renamed")));
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    state.select("m");
    assert_eq!(completed_tone(&state), StatusTone::Idle);
}

#[test]
fn a_worker_outside_the_coordinator_family_can_clear_its_pending_badge() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut state = panel();
        state.backend = http.backend.clone();
        let mut row = summary("m", "Mission");
        row.task_count = Some(1);
        row.actor_count = 2;
        state.fixture_seed_summaries("project", vec![row]);
        let marks = child_activity::Marks {
            tasks: vec![
                serde_json::from_value(json!({
                    "id":"task","key":"worker-task","status":"ready","updatedAt":1,
                    "actorSessionId":"ses_worker"
                }))
                .unwrap(),
            ],
            ..Default::default()
        };
        // The panel-page projection covers the coordinator. A separate native read
        // supplied the task actor's pending state.
        let observed = RowObservation {
            marks: Some(Arc::new(marks)),
            family_sessions: Some(HashSet::from(["ses_fixture".into()])),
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
fn loading_the_second_page_preserves_unread_completions_on_the_first() {
    let mut state = panel();
    first_page(&mut state, Status::Active, 1, 51);
    first_page(&mut state, Status::Completed, 2, 51);
    assert_eq!(completed_tone(&state), StatusTone::Completed);
    assert!(state.accept(
        Kind::Summaries,
        Read::More,
        page("project", "order-2", 50, 51, vec![summary("last", "Last")]),
    ));
    assert_eq!(completed_tone(&state), StatusTone::Completed);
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
        state.start(Kind::Summaries, Read::Refresh);
        let old = http.accept().await;
        assert_eq!(old.body["source"], "summaries");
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
                kind: Kind::Summaries,
                read: Read::Refresh,
                serial,
                page: Ok(page("project", "before", 0, 1, rows)),
            })
            .unwrap();
        state.poll();
        assert_eq!(state.selected.as_deref(), Some("child"));
        assert!(state.is_mission_expanded("child"));
    });
}

#[test]
fn an_explicit_refresh_queued_behind_a_failed_read_still_runs() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut state = panel();
        state.backend = http.backend.clone();
        state.fixture_seed_summaries("project", vec![summary("m", "Mission")]);
        state.start(Kind::Summaries, Read::Refresh);
        let read = http.accept().await;
        assert_eq!(read.body["source"], "summaries");
        state.refresh();
        read.reply(503, json!({})).await;
        let done = wait(state.incoming.recv()).await.unwrap();
        assert_eq!(done.kind, Kind::Summaries);
        assert!(done.page.is_err());
        state.out.try_send(done).unwrap();
        state.poll();
        assert!(state.busy(Kind::Summaries), "queued refresh was lost");
    });
}
