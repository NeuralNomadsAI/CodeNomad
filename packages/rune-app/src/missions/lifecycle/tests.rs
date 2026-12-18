use super::*;
use crate::{
    files::test_http::{Http, wait},
    missions::Panel,
};
use codenomad_client::{
    Wake,
    missions::{CalendarAction, RunState, Status},
};
use serde_json::{Value, json};

fn source(occurrence: &str) -> Source {
    Source {
        occurrence: occurrence.into(),
        workspace: occurrence.into(),
        mission: MissionKey {
            server: "server".into(),
            id: "mission".into(),
        },
        target: header(7, None).lifecycle_target(),
    }
}

fn header(revision: u64, control: Option<Value>) -> MapHeader {
    serde_json::from_value(json!({
        "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
            "excerpt":"Fixture","template":"custom","status":"active","coordinatorSessionId":"session",
            "revision":revision,"createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{}},
        "collections":{},"tasks":{"page":{"order":"","offset":0,"end":0,"total":0,"counts":{},"reports":0},
            "pins":[],"reportPins":[],"version":""},
        "control":control,
    })).unwrap()
}

fn receipt(request: &LifecycleRequest, pending: u64, unconfirmed: u64) -> Value {
    json!({"id":request.request_id,"requestID":request.request_id,"action":request.action,
        "expectedRevision":request.expected_revision,"graceful":request.graceful,
        "pending":pending,"receipts":unconfirmed,"unconfirmedReceipts":unconfirmed,
        "partialDescendants":0,"completedRevision":(pending == 0).then_some(request.expected_revision + 1)})
}

fn action(action: LifecycleAction, revision: u64) -> LifecycleRequest {
    LifecycleRequest::new(action, revision, action == LifecycleAction::Pause).unwrap()
}

fn witness() -> (Wake, Receiver<()>) {
    let (send, done) = bounded(1);
    (
        std::sync::Arc::new(move || {
            let _ = send.try_send(());
        }),
        done,
    )
}

fn calendar(paused: bool) -> Value {
    json!({"calendars":[{
        "id":"cal_audit","title":"Audit","paused":paused,"missionID":"mission","mission":{},
        "rules":[{"automationID":"aut_1","trigger":{"type":"cron","cron":"0 9 * * *","tz":"UTC"},
                  "tz":"UTC","runCount":0}]
    }]})
}

fn lifecycle_ack(request: &LifecycleRequest) -> Value {
    let revision = request.expected_revision + 1;
    let mut control = json!({
        "missionID":"mission","requestID":request.request_id,"action":request.action,
        "expectedRevision":request.expected_revision,"pending":[],"receipts":[],
        "completedRevision":revision
    });
    if let Some(graceful) = request.graceful {
        control["graceful"] = json!(graceful);
    }
    json!({"mission":{"id":"mission","projectID":"project","projectCanonical":"/fixture",
        "coordinatorSessionId":"session","revision":revision,"control":control}})
}

#[test]
fn acknowledged_pause_settles_even_if_a_later_task_page_failed() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await });
        http.accept()
            .await
            .reply(200, json!({"serverId":"server","apiContract":1}))
            .await;
        attest.await.unwrap().unwrap();
        let (wake, done) = witness();
        let mut panel = Panel::new(
            http.backend.clone(),
            Some("project".into()),
            Default::default(),
            wake.clone(),
        );
        let mut current = header(8, None);
        current.tasks.page.total = 51;
        current.tasks.page.order = "a".repeat(43);
        panel
            .detail
            .fixture_snapshot_and_lookup(current, "task".into(), "key".into());
        panel.detail.cancel_lookup();
        panel.detail.snapshot.as_mut().unwrap().end = 50;
        assert!(panel.detail.continue_tasks());
        panel.detail.poll(
            &http.backend,
            "project",
            "mission",
            None,
            &panel.reads,
            &wake,
        );
        http.accept().await.reply(503, json!({})).await;
        wait(done.recv()).await.unwrap();
        panel.detail.poll(
            &http.backend,
            "project",
            "mission",
            None,
            &panel.reads,
            &wake,
        );
        assert!(panel.detail.failed);

        let (source, _) = panel.control_source("a").unwrap();
        let mut owner = Lifecycle::default();
        let mut intent = Intent::new(&source, action(LifecycleAction::Pause, 7), None);
        intent.acknowledged = Some(8);
        owner.intents.insert(source.mission.clone(), intent);
        panel.settle_controls("a", &mut owner, &[]);
        assert!(owner.idle(&source, &panel.detail.snapshot.as_ref().unwrap().header));
    });
}

#[test]
fn programmed_pause_waits_and_keeps_the_captured_request_if_calendar_reply_is_unknown() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let source = source("a");
        let request = action(LifecycleAction::Pause, 7);
        let original = header(7, None);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        owner.start_programmed(
            &source,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
            Some(CalendarAction::Pause),
        );
        http.accept().await.reply(200, calendar(false)).await;
        let first = http.accept().await;
        assert!(
            first
                .header
                .starts_with("POST /api/workspaces/owned/missions/calendars/cal_audit/pause ")
        );
        let expected = json!({"missionID":"mission","expectedRevision":7});
        assert_eq!(first.body, expected);
        http.quiet().await;
        drop(first);
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
        assert!(owner.unresolved(&source, &original));
        http.quiet().await;

        assert!(owner.check(&source, &original, false, 1));
        assert_eq!(owner.readback(&source, Some(&original), 2), None);
        assert!(owner.replayable(&source, 7));
        assert!(owner.check(&source, &original, true, 2));
        let replay = owner.readback(&source, Some(&original), 3).unwrap();
        assert_eq!(replay, request);
        owner.start(&source, replay, None, http.backend.clone(), wake);
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/workspaces/owned/missions/calendars ")
        );
        read.reply(200, calendar(false)).await;
        let pause = http.accept().await;
        assert!(
            pause
                .header
                .starts_with("POST /api/workspaces/owned/missions/calendars/cal_audit/pause ")
        );
        assert_eq!(pause.body, expected);
        http.quiet().await;
        pause.reply(200, calendar(true)).await;
        let mission = http.accept().await;
        assert!(
            mission
                .header
                .starts_with("POST /api/workspaces/owned/missions/mission/control ")
        );
        assert_eq!(mission.body, serde_json::to_value(&request).unwrap());
        mission.reply(200, lifecycle_ack(&request)).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Acknowledged(8));
        http.quiet().await;
    });
}

#[test]
fn programmed_resume_waits_for_the_exact_lifecycle_receipt_and_keeps_calendar_identity() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let source = source("a");
        let request = action(LifecycleAction::Start, 7);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        owner.start_programmed(
            &source,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
            Some(CalendarAction::Resume),
        );
        let discovery = http.accept().await;
        assert!(
            discovery
                .header
                .starts_with("GET /api/workspaces/owned/missions/calendars ")
        );
        discovery.reply(200, calendar(false)).await;
        let first = http.accept().await;
        assert!(
            first
                .header
                .starts_with("POST /api/workspaces/owned/missions/mission/control ")
        );
        assert_eq!(first.body, serde_json::to_value(&request).unwrap());
        http.quiet().await;
        drop(first);
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
        let mut partial = header(8, Some(receipt(&request, 1, 0)));
        partial.root.run_state = Some(RunState::Running);
        assert_eq!(owner.readback(&source, Some(&partial), 1), None);
        http.quiet().await;

        let mut confirmed = header(8, Some(receipt(&request, 0, 0)));
        confirmed.root.status = Status::Completed;
        let continuation = owner.readback(&source, Some(&confirmed), 2).unwrap();
        assert_eq!(continuation, request);
        owner.start(
            &source,
            continuation,
            None,
            http.backend.clone(),
            wake.clone(),
        );
        http.accept().await.reply(200, calendar(true)).await;
        let resume = http.accept().await;
        let path = "POST /api/workspaces/owned/missions/calendars/cal_audit/resume ";
        assert!(resume.header.starts_with(path));
        drop(resume);
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
        assert!(owner.unresolved(&source, &confirmed));
        assert!(owner.check(&source, &confirmed, true, 2));
        let replay = owner.readback(&source, Some(&confirmed), 3).unwrap();
        assert_eq!(replay, request);
        owner.start(&source, replay, None, http.backend.clone(), wake);
        http.accept().await.reply(200, calendar(false)).await;
        let same = http.accept().await;
        assert!(same.header.starts_with(path));
        same.reply(200, calendar(false)).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Acknowledged(8));
        assert_eq!(owner.readback(&source, Some(&confirmed), 4), None);
        assert!(!owner.unresolved(&source, &confirmed));
        http.quiet().await;
    });
}

fn settled_resume(request: &LifecycleRequest) -> (Value, MapHeader) {
    let mut ack = lifecycle_ack(request);
    ack["mission"]["status"] = json!("completed");
    ack["mission"]["runState"] = json!("running");
    ack["mission"]["revision"] = json!(11);
    ack["mission"]["control"]["completedRevision"] = json!(11);
    let mut control = receipt(request, 0, 0);
    control["completedRevision"] = json!(11);
    let mut current = header(11, Some(control));
    current.root.status = Status::Completed;
    current.root.run_state = Some(RunState::Running);
    (ack, current)
}

#[test]
fn programmed_resume_settles_the_last_pass_but_resumes_a_remaining_calendar() {
    crate::platform::block_on(async {
        // The first pass finishes during Resume. Both limits project completed/running.
        for (launch_limit, lost, failed) in [
            (1, false, false),
            (1, true, false),
            (1, false, true),
            (2, false, false),
        ] {
            let http = Http::new().await;
            let (wake, done) = witness();
            let source = source("tab");
            let request = action(LifecycleAction::Start, 5);
            let mut owner = Lifecycle::default();
            owner.retain_checks_for(Some(&source));
            owner.start_programmed(
                &source,
                request.clone(),
                None,
                http.backend.clone(),
                wake.clone(),
                Some(CalendarAction::Resume),
            );
            http.accept().await.reply(200, calendar(true)).await;
            let start = http.accept().await;
            assert_eq!(start.body, serde_json::to_value(&request).unwrap());
            let (mut ack, mut current) = settled_resume(&request);
            if failed {
                ack["mission"]["status"] = json!("failed");
                current.root.status = Status::Failed;
            }
            if lost {
                drop(start);
                wait(done.recv()).await.unwrap();
                assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
                let retry = owner.readback(&source, Some(&current), 1).unwrap();
                assert_eq!(retry, request);
                owner.start(&source, retry, None, http.backend.clone(), wake);
            } else {
                start.reply(200, ack).await;
            }
            let read = http.accept().await;
            assert!(read.header.starts_with("GET "));
            if launch_limit == 2 {
                read.reply(200, calendar(false)).await;
                let resume = http.accept().await;
                assert!(resume.header.starts_with(
                    "POST /api/workspaces/owned/missions/calendars/cal_audit/resume "
                ));
                assert_eq!(
                    resume.body,
                    json!({"missionID":"mission","expectedRevision":11})
                );
                resume.reply(200, calendar(false)).await;
            } else {
                read.reply(200, json!({"calendars":[]})).await;
            }
            wait(done.recv()).await.unwrap();
            owner.poll();
            assert_eq!(owner.readback(&source, Some(&current), 2), None);
            assert!(owner.idle(&source, &current));
            assert_eq!(owner.feedback(&source), None);
            http.quiet().await;
        }
    });
}

#[test]
fn programmed_resume_requires_an_empty_inventory_and_an_exact_final_receipt() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let source = source("tab");
        let request = action(LifecycleAction::Start, 5);
        let (ack, current) = settled_resume(&request);
        let mut replaced = calendar(false);
        replaced["calendars"][0]["id"] = json!("cal_other");
        let mut foreign = calendar(false);
        foreign["calendars"][0]["missionID"] = json!("another");
        for (status, body) in [
            (503, json!({"code":"calendar-unavailable"})),
            (404, json!({"message":"Not Found"})),
            (200, replaced),
            (200, foreign),
            (200, json!({"calendars":[], "window":{"total":1}})),
            (200, json!({"calendars":[]})),
        ] {
            let empty = body == json!({"calendars":[]});
            let mut owner = Lifecycle::default();
            let (wake, done) = witness();
            owner.retain_checks_for(Some(&source));
            owner.start_programmed(
                &source,
                request.clone(),
                None,
                http.backend.clone(),
                wake,
                Some(CalendarAction::Resume),
            );
            http.accept().await.reply(200, calendar(true)).await;
            http.accept().await.reply(200, ack.clone()).await;
            http.accept().await.reply(status, body).await;
            wait(done.recv()).await.unwrap();
            owner.poll();
            http.quiet().await;
            if !empty {
                assert_eq!(owner.readback(&source, Some(&current), 1), None);
                assert!(owner.unresolved(&source, &current));
                continue;
            }
            let (_, mut invalid) = settled_resume(&request);
            invalid.root.revision = 12;
            assert_eq!(owner.readback(&source, Some(&invalid), 1), None);
            assert!(owner.unresolved(&source, &invalid));
            invalid.root.revision = 11;
            invalid.root.status = Status::Active;
            assert_eq!(owner.readback(&source, Some(&invalid), 2), None);
            assert!(owner.unresolved(&source, &invalid));
            for mut invalid in [
                header(11, None),
                header(11, Some(receipt(&request, 1, 0))),
                header(11, Some(receipt(&request, 0, 1))),
                header(11, Some(receipt(&request, 0, 0))), // Completed at revision 6.
            ] {
                invalid.root.status = Status::Completed;
                invalid.root.run_state = Some(RunState::Running);
                assert_eq!(owner.readback(&source, Some(&invalid), 3), None);
                assert!(owner.unresolved(&source, &invalid));
            }
        }
    });
}

#[test]
fn programmed_resume_can_recover_after_calendar_ack_loss_with_a_v3_header() {
    check_programmed_resume_after_ack_loss(None);
}

#[test]
fn programmed_resume_yields_to_a_newer_pause_without_a_control_receipt() {
    let mut paused = header(9, None);
    paused.root.run_state = Some(RunState::Paused);
    check_programmed_resume_after_ack_loss(Some(paused));
}

#[test]
fn programmed_resume_respects_a_newer_calendar_pause_between_passes() {
    // The pass ended at revision 9. Pausing the calendar at 10 preserves
    // the last pass outcome and the compatibility run state running.
    for status in [Status::Completed, Status::Failed, Status::Stopped] {
        let mut paused = header(10, None);
        paused.root.status = status;
        paused.root.run_state = Some(RunState::Running);
        check_programmed_resume_after_ack_loss(Some(paused));
    }
}

fn check_programmed_resume_after_ack_loss(paused_again: Option<MapHeader>) {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let source = source("tab");
        let request = action(LifecycleAction::Start, 7);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        owner.start_programmed(
            &source,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
            Some(CalendarAction::Resume),
        );
        http.accept().await.reply(200, calendar(true)).await;
        let start = http.accept().await;
        assert_eq!(start.body["requestId"], request.request_id);
        start.reply(200, lifecycle_ack(&request)).await;
        http.accept().await.reply(200, calendar(false)).await;
        let resume = http.accept().await;
        let path = "POST /api/workspaces/owned/missions/calendars/cal_audit/resume ";
        assert!(resume.header.starts_with(path));
        drop(resume);
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);

        // The compatibility header has control:null even after the exact HTTP acknowledgement.
        let mut live = header(8, None);
        live.root.run_state = Some(RunState::Running);
        assert!(owner.check(&source, &live, false, 1));
        assert_eq!(owner.readback(&source, Some(&live), 2), None);
        assert!(owner.replayable(&source, 8));
        http.quiet().await;
        assert!(owner.check(&source, &live, true, 2));
        if let Some(paused) = paused_again {
            // A different client paused the Mission between Check and the retry read.
            if let Some(retry) = owner.readback(&source, Some(&paused), 3) {
                owner.start(&source, retry, None, http.backend.clone(), wake);
                let read = http.accept().await;
                assert!(
                    read.header
                        .starts_with("GET /api/workspaces/owned/missions/calendars ")
                );
                read.reply(200, calendar(true)).await;
                http.quiet().await;
                wait(done.recv()).await.unwrap();
                owner.poll();
            }
            assert!(!owner.replayable(&source, paused.root.revision));
            assert!(
                owner.idle(&source, &paused),
                "newer pause left Resume stuck on Check"
            );
            http.quiet().await;
            return;
        }
        let retry = owner.readback(&source, Some(&live), 3).unwrap();
        assert_eq!(retry, request);
        owner.start(&source, retry, None, http.backend.clone(), wake);
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/workspaces/owned/missions/calendars ")
        );
        read.reply(200, calendar(true)).await;
        let resume = http.accept().await;
        assert!(resume.header.starts_with(path));
        resume.reply(200, calendar(false)).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Acknowledged(8));
        assert_eq!(owner.readback(&source, Some(&live), 4), None);
        assert!(owner.idle(&source, &live));
        http.quiet().await;
    });
}

#[test]
fn stale_programmed_pause_can_finish_partial_calendar_without_sending_the_old_lifecycle() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let source = source("a");
        let request = action(LifecycleAction::Pause, 7);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        owner.start_programmed(
            &source,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
            Some(CalendarAction::Pause),
        );
        http.accept().await.reply(200, calendar(false)).await;
        let unknown = http.accept().await;
        assert!(
            unknown
                .header
                .starts_with("POST /api/workspaces/owned/missions/calendars/cal_audit/pause ")
        );
        drop(unknown);
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
        let later = header(8, None);
        assert!(owner.check(&source, &later, false, 1));
        let check = owner.readback(&source, Some(&later), 2).unwrap();
        assert_eq!(check, request);
        owner.start(&source, check, None, http.backend.clone(), wake.clone());
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/workspaces/owned/missions/calendars ")
        );
        read.reply(200, calendar(false)).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
        http.quiet().await;
        assert!(owner.replayable(&source, 8));
        assert!(owner.check(&source, &later, true, 2));
        let retry = owner.readback(&source, Some(&later), 3).unwrap();
        assert_eq!(retry, request);
        owner.start(&source, retry, None, http.backend.clone(), wake);
        http.accept().await.reply(200, calendar(false)).await;
        let pause = http.accept().await;
        assert!(
            pause
                .header
                .starts_with("POST /api/workspaces/owned/missions/calendars/cal_audit/pause ")
        );
        pause.reply(200, calendar(true)).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Rejected);
        assert!(owner.idle(&source, &later));
        assert!(owner.can_stop(&source, &later));
        http.quiet().await;
    });
}

#[test]
fn durable_partial_allows_stop_but_unknown_ack_and_supersession_stay_distinct() {
    let mut owner = Lifecycle::default();
    let source = source("a");
    owner.retain_checks_for(Some(&source));
    let start = action(LifecycleAction::Start, 7);
    let partial = header(8, Some(receipt(&start, 1, 0)));
    assert!(owner.unresolved(&source, &partial));
    assert!(owner.can_stop(&source, &partial));
    assert!(owner.check(&source, &partial, false, 0));
    owner.readback(&source, Some(&partial), 1);
    assert!(owner.can_stop(&source, &partial));
    owner.readback(&source, Some(&header(8, Some(receipt(&start, 0, 1)))), 2);
    assert!(owner.unresolved(&source, &header(8, None)));
    assert!(!owner.can_stop(&source, &header(8, None)));
    let later = action(LifecycleAction::Pause, 8);
    owner.readback(&source, Some(&header(9, Some(receipt(&later, 0, 0)))), 3);
    assert!(!owner.unresolved(&source, &header(9, None)));
    assert_eq!(
        owner.feedback(&source),
        Some("missions.control.run.superseded")
    );
}

#[test]
fn stop_lost_before_admission_replays_over_the_same_partial_play() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let source = source("a");
        let start = action(LifecycleAction::Start, 7);
        let partial = header(8, Some(receipt(&start, 1, 0)));
        let stop = action(LifecycleAction::Stop, 8);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        assert!(owner.can_stop(&source, &partial));
        owner.start(
            &source,
            stop.clone(),
            durable(&partial),
            http.backend.clone(),
            wake.clone(),
        );
        let first = http.accept().await;
        assert_eq!(first.body["action"], "stop");
        let first_body = first.body.clone();
        assert_eq!(first_body["requestId"], stop.request_id);
        first.reply(503, json!({})).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
        assert!(
            !owner.can_stop(&source, &partial),
            "a new request would lose Stop's identity"
        );
        assert!(owner.check(&source, &partial, false, 0));
        assert_eq!(owner.readback(&source, Some(&partial), 1), None);
        assert!(owner.replayable(&source, 8));
        assert!(owner.check(&source, &partial, true, 1));
        let replay = owner.readback(&source, Some(&partial), 2).unwrap();
        assert_eq!(replay, stop);
        owner.start(&source, replay, None, http.backend.clone(), wake);
        let again = http.accept().await;
        assert_eq!(again.body, first_body);
        again.reply(503, json!({})).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Unconfirmed);
    });
}

#[test]
fn revision_conflict_at_the_same_expected_revision_releases_to_the_durable_winner() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let source = source("a");
        let winner = action(LifecycleAction::Start, 7);
        let loser = action(LifecycleAction::Pause, 7);
        let current = header(8, Some(receipt(&winner, 2, 0)));
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        owner.start(&source, loser, None, http.backend.clone(), wake);
        let held = http.accept().await;
        // The winner may be observed before the losing POST's response arrives.
        assert_eq!(owner.readback(&source, Some(&current), 1), None);
        assert!(owner.busy(&source));
        held.reply(409, json!({"code":"revision-conflict"})).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(owner.poll()[0].2, LifecycleOutcome::Rejected);
        assert!(owner.check(&source, &current, false, 1));
        assert_eq!(owner.readback(&source, Some(&current), 2), None);
        assert!(owner.replayable(&source, 8));
        assert!(owner.check(&source, &current, true, 2));
        assert_eq!(owner.readback(&source, Some(&current), 3), Some(winner));
    });
}

#[test]
fn acknowledged_automatic_plays_release_capacity_without_opening_those_missions() {
    let mut owner = Lifecycle::default();
    for n in 0..CAPACITY {
        let mut source = source("automatic");
        source.mission.id = format!("automatic-{n}");
        source.target.mission.clone_from(&source.mission.id);
        let (send, flight) = bounded(1);
        send.try_send((Step::Mission, None, LifecycleOutcome::Acknowledged(8)))
            .unwrap();
        let mut intent = Intent::new(&source, action(LifecycleAction::Start, 7), None);
        intent.flight = Some(flight);
        assert!(
            owner
                .updates_out
                .try_send(LifecycleUpdate::AutomaticPlay(Box::new((source, intent))))
                .is_ok()
        );
    }

    assert_eq!(owner.poll().len(), CAPACITY);
    assert!(owner.idle(&source("manual"), &header(7, None)));
}

#[test]
fn rejected_automatic_plays_keep_feedback_for_each_mission() {
    let mut owner = Lifecycle::default();
    let a = source("tab-a");
    let mut b = source("tab-b");
    b.mission.id = "mission-b".into();
    b.target.mission.clone_from(&b.mission.id);
    for source in [&a, &b] {
        let (send, flight) = bounded(1);
        send.try_send((Step::Mission, None, LifecycleOutcome::Rejected))
            .unwrap();
        let mut intent = Intent::new(source, action(LifecycleAction::Start, 7), None);
        intent.flight = Some(flight);
        assert!(
            owner
                .updates_out
                .try_send(LifecycleUpdate::AutomaticPlay(Box::new((
                    source.clone(),
                    intent,
                ))))
                .is_ok()
        );
    }

    assert_eq!(owner.poll().len(), 2);
    for source in [&a, &b] {
        assert_eq!(
            owner.feedback(source),
            Some("missions.control.run.rejected.start")
        );
    }
}

#[test]
fn a_delayed_post_excludes_duplicates_and_can_settle_in_another_tab() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let a = source("tab-a");
        let b = source("tab-b");
        let replacement = Backend::unauthenticated(&http.backend.base).unwrap();
        let (wake, done) = witness();
        let request = action(LifecycleAction::Pause, 7);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&a));
        owner.start(
            &a,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
        );
        let held = http.accept().await;
        assert_eq!(held.body["requestId"], request.request_id);
        owner.start(
            &a,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
        );
        owner.retain_checks_for(None); // The sending occurrence closed.
        owner.retain_checks_for(Some(&b));
        assert!(owner.busy(&b));
        owner.start(
            &b,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
        );
        owner.start(&b, request.clone(), None, replacement, wake);
        http.quiet().await;
        held.reply(503, json!({})).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(
            owner.poll(),
            vec![(
                b.mission.clone(),
                b.target.clone(),
                LifecycleOutcome::Unconfirmed
            )]
        );
        assert!(owner.unresolved(&b, &header(7, None)));
        let mut wrong = b.clone();
        wrong.target.project = "another-project".into();
        let saved = header(8, Some(receipt(&request, 0, 0)));
        owner.readback(&wrong, Some(&saved), 1);
        assert!(owner.unresolved(&b, &header(7, None)));
        owner.readback(&b, Some(&saved), 1);
        assert!(!owner.unresolved(&b, &header(7, None)));
    });
}

#[test]
fn unchanged_header_does_not_clear_intent_and_departure_cancels_only_the_check() {
    let source = source("a");
    let request = action(LifecycleAction::Pause, 7);
    let mut owner = Lifecycle::default();
    owner.retain_checks_for(Some(&source));
    owner.intents.insert(
        source.mission.clone(),
        Intent::new(&source, request.clone(), None),
    );
    let empty = header(7, None);
    assert!(owner.check(&source, &empty, false, 0));
    owner.readback(&source, None, 0);
    assert!(!owner.replayable(&source, 7));
    assert!(owner.check(&source, &empty, false, 0));
    owner.readback(&source, Some(&empty), 1);
    assert!(owner.replayable(&source, 7));
    assert!(!owner.replayable(&source, 8));
    assert!(owner.check(&source, &empty, true, 1));
    assert_eq!(owner.readback(&source, Some(&empty), 1), None);
    assert_eq!(owner.readback(&source, Some(&empty), 2), Some(request));
    assert!(owner.check(&source, &empty, true, 2));
    owner.retain_checks_for(None);
    assert_eq!(owner.readback(&source, Some(&empty), 3), None);
    assert!(owner.unresolved(&source, &empty));
}

#[test]
fn a_revision_advance_retires_an_unrecorded_stop_but_not_a_recorded_partial_stop() {
    let source = source("a");
    let play = action(LifecycleAction::Start, 7);
    let stop = action(LifecycleAction::Stop, 8);
    let partial = header(8, Some(receipt(&play, 1, 0)));
    for saved in [false, true] {
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&source));
        owner.intents.insert(
            source.mission.clone(),
            Intent::new(&source, stop.clone(), durable(&partial)),
        );
        assert!(owner.check(&source, &partial, false, 0));
        owner.readback(&source, Some(&partial), 1);
        assert!(owner.replayable(&source, 8));
        assert!(owner.check(&source, &partial, true, 1));
        let updated = header(9, Some(receipt(if saved { &stop } else { &play }, 1, 0)));
        let replay = owner.readback(&source, Some(&updated), 2);
        if saved {
            assert_eq!(replay, Some(stop.clone()));
        } else {
            assert_eq!(replay, None);
            assert!(!owner.replayable(&source, 9));
            assert!(owner.can_stop(&source, &updated));
            assert_eq!(
                owner.feedback(&source),
                Some("missions.control.run.rejected.stop")
            );
            assert_eq!(updated.root.revision, 9);
        }
    }
}

#[test]
fn capacity_keeps_uncertain_intents_and_reopens_after_an_exact_late_ack() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake, done) = witness();
        let a = source("tab-a");
        let b = source("tab-b");
        let request = action(LifecycleAction::Stop, 7);
        let mut owner = Lifecycle::default();
        owner.retain_checks_for(Some(&a));
        owner.start(
            &a,
            request.clone(),
            None,
            http.backend.clone(),
            wake.clone(),
        );
        let post = http.accept().await;
        for n in 1..CAPACITY {
            let mut other = source("retained");
            other.mission.id = format!("mission-{n}");
            other.target.mission.clone_from(&other.mission.id);
            owner.intents.insert(
                other.mission.clone(),
                Intent::new(&other, request.clone(), None),
            );
        }
        let mut extra = source("extra");
        extra.mission.id = "mission-extra".into();
        extra.target.mission.clone_from(&extra.mission.id);
        let partial = header(8, Some(receipt(&action(LifecycleAction::Start, 7), 1, 0)));
        owner.retain_checks_for(Some(&extra));
        assert!(!owner.idle(&extra, &header(7, None)));
        assert!(!owner.can_stop(&extra, &partial));
        assert!(!owner.check(&extra, &partial, false, 0));
        owner.start(&extra, request.clone(), None, http.backend.clone(), wake);
        http.quiet().await;
        assert_eq!(owner.intents.len(), CAPACITY);

        owner.retain_checks_for(Some(&b));
        post.reply(200, json!({"mission":{
            "id":"mission","projectID":"project","projectCanonical":"/fixture","coordinatorSessionId":"session",
            "revision":8,"control":{"missionID":"mission","requestID":request.request_id,"action":"stop",
            "expectedRevision":7,"pending":[],"completedRevision":8,"receipts":[]}
        }})).await;
        wait(done.recv()).await.unwrap();
        assert_eq!(
            owner.poll(),
            vec![(
                b.mission.clone(),
                b.target.clone(),
                LifecycleOutcome::Acknowledged(8)
            )]
        );
        assert_eq!(owner.readback(&b, Some(&header(7, None)), 1), None);
        assert_eq!(
            owner.intents.len(),
            CAPACITY,
            "the old header cannot settle the late acknowledgement"
        );
        assert_eq!(
            owner.readback(&b, Some(&header(8, Some(receipt(&request, 0, 0)))), 2),
            None
        );
        assert_eq!(owner.intents.len(), CAPACITY - 1);
        assert!(owner.idle(&extra, &header(8, None)));
        http.quiet().await;
    });
}
