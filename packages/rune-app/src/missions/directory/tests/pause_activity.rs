use super::*;
use crate::{
    files::test_http::Http,
    missions::{Gesture, Lifecycle, controls, detail::Snapshot, task_rows::TaskRows},
};
use codenomad_client::missions::LifecycleAction;
use serde_json::json;
use std::rc::Rc;

async fn paused() -> (Http, Panel) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let attest = tokio::spawn(async move { backend.attest_server().await });
    http.accept()
        .await
        .reply(200, json!({"serverId":"server","apiContract":1}))
        .await;
    assert_eq!(attest.await.unwrap().unwrap(), "server");
    let mut state = panel();
    state.backend = http.backend.clone();
    state.selected = Some("mission".into());
    state.detail.observe("mission", 7);
    state.detail.snapshot = Some(Snapshot {
        header: serde_json::from_value(json!({
            "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
                "excerpt":"Fixture","template":"custom","status":"active","runState":"paused",
                "coordinatorSessionId":"ses_coord","revision":7,"createdAt":1,"updatedAt":1,
                "historyTruncated":false,"bodies":{}},
            "collections":{},"tasks":{"page":{"order":"","offset":0,"end":3,"total":3,"counts":{},"reports":0},
                "pins":[],"reportPins":[],"version":""},
            "control":{"id":"pause","requestID":"soft","action":"pause","graceful":true,
                "expectedRevision":6,"completedRevision":7,"pending":0,"receipts":0,
                "unconfirmedReceipts":0,"partialDescendants":0}
        })).unwrap(),
        tasks: Rc::new(TaskRows::new(
            [("ses_done_0", "dispatching"), ("ses_worker", "dispatching"), ("ses_done", "completed")]
                .into_iter()
                .enumerate()
                .map(|(i, (id, status))| serde_json::from_value(json!({
                    "id":id,"key":id,"title":"Work","role":"worker","status":status,
                    "order":i,"blockedBy":[],"actorSessionId":id,"createdAt":1,"updatedAt":1,
                    "dependents":0,"reportCount":0,"outstandingExecution":status == "dispatching"
                })).unwrap())
                .collect(),
        )),
        reports: Default::default(),
        end: 3,
        attention_end: 0,
    });
    (http, state)
}

fn interrupt_available(state: &Panel, owner: &Lifecycle) -> bool {
    crate::strings::with_locale("en", || {
        let _ = controls(state, owner, "tab", |_, _, _| {});
    });
    let toolbar = state.toolbar_staging.borrow();
    assert!(
        toolbar
            .primary
            .as_ref()
            .is_some_and(|action| !action.disabled)
    );
    toolbar
        .interrupt
        .as_ref()
        .is_some_and(|action| !action.disabled)
}

#[test]
fn refused_stop_blocks_resume_and_requires_a_new_confirmation_at_the_observed_revision() {
    crate::platform::block_on(async {
        let (http, mut state) = paused().await;
        let mut owner = Lifecycle::default();
        let source = state.control_source("tab").unwrap().0;
        let mut prior = None;
        for revision in [7, 8, 8] {
            if revision == 8 {
                state.detail.observe("mission", revision);
                let header = &mut state.detail.snapshot.as_mut().unwrap().header;
                header.root.revision = revision;
                header.root.stop_pending = true;
                header.control = None;
                state.settle_controls("tab", &mut owner, &[]);
                crate::strings::with_locale("en", || {
                    let _ = controls(&state, &owner, "tab", |_, _, _| {});
                });
                {
                    let toolbar = state.toolbar_staging.borrow();
                    assert!(toolbar.primary.as_ref().is_none_or(|a| a.disabled));
                    assert!(toolbar.stop.as_ref().is_some_and(|a| !a.disabled));
                }
                state.control(
                    "tab",
                    &mut owner,
                    &source,
                    Gesture::New(LifecycleAction::Start, false, revision),
                );
                assert!(!owner.busy(&source));
                state.control("tab", &mut owner, &source, Gesture::StopDialog(7));
                assert!(owner.confirmation.is_none());
            }
            state.control("tab", &mut owner, &source, Gesture::StopDialog(revision));
            state.control("tab", &mut owner, &source, Gesture::ConfirmStop(true));
            let request = http.accept().await;
            assert_eq!(request.body["action"], "stop");
            assert_eq!(request.body["expectedRevision"], revision);
            assert_ne!(prior.as_ref(), Some(&request.body["requestId"]));
            prior = Some(request.body["requestId"].clone());
            request
                .reply(409, json!({"error":"interruption refused"}))
                .await;
            crate::files::test_http::wait(async {
                while owner.poll().is_empty() {
                    tokio::task::yield_now().await;
                }
            })
            .await;
        }
    });
}

#[test]
fn soft_pause_offers_interrupt_only_for_current_mission_activity() {
    crate::platform::block_on(async {
        let (_http, mut state) = paused().await;
        let owner = Lifecycle::default();
        for (session, available) in [
            ("ses_other", false),
            ("ses_done", false),
            ("ses_coord", true),
            ("ses_worker", true),
        ] {
            state.session_activity(HashMap::from([(session.into(), ActorState::Running)]));
            assert_eq!(interrupt_available(&state, &owner), available, "{session}");
        }
        state.session_activity(HashMap::new());
        assert!(!interrupt_available(&state, &owner));
        state.session_activity(HashMap::from([("ses_coord".into(), ActorState::Form)]));
        assert!(interrupt_available(&state, &owner));
        state.invalidate(None, 1.0);
        assert!(!interrupt_available(&state, &owner));
    });
}

#[test]
fn interrupt_rechecks_native_activity_at_dispatch_and_sends_an_immediate_pause() {
    crate::platform::block_on(async {
        let (http, mut state) = paused().await;
        let mut owner = Lifecycle::default();
        let source = state.control_source("tab").unwrap().0;
        let interrupt = || Gesture::New(LifecycleAction::Pause, false, 7);
        let active = HashMap::from([("ses_coord".into(), ActorState::Running)]);
        state.session_activity(active.clone());
        state.session_activity(HashMap::new());
        state.control("tab", &mut owner, &source, interrupt());
        assert!(!owner.busy(&source));
        state.session_activity(active);
        state.control("tab", &mut owner, &source, interrupt());
        assert!(owner.busy(&source));
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("POST /api/workspaces/owned/missions/mission/control ")
        );
        assert_eq!(request.body["action"], "pause");
        assert_eq!(request.body["expectedRevision"], 7);
        assert!(request.body.get("graceful").is_none());
    });
}

// One worker finished while paused. The other can be on the next task page.
fn after_report(state: &mut Panel, off_page: bool) {
    let end = if off_page { 50 } else { 3 };
    let total = if off_page { 51 } else { 3 };
    let tasks = (0..end)
        .map(|index| {
            let running = index == 1 && !off_page;
            let session = if running {
                "ses_worker".into()
            } else if index == 2 {
                "ses_done".into()
            } else {
                format!("ses_done_{index}")
            };
            serde_json::from_value(json!({
                "id":session,"key":session,"title":"Work","role":"worker",
                "status":if running { "dispatching" } else { "completed" },
                "order":index,"blockedBy":[],"actorSessionId":session,"createdAt":1,"updatedAt":2,
                "dependents":0,"reportCount":0,"outstandingExecution":running
            }))
            .unwrap()
        })
        .collect();
    state.detail.observe("mission", 8);
    state.detail.snapshot = Some(Snapshot {
        header: serde_json::from_value(json!({
            "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
                "excerpt":"Fixture","template":"custom","status":"active","runState":"paused",
                "coordinatorSessionId":"ses_coord","revision":8,"createdAt":1,"updatedAt":2,
                "gracefulPause":true,"runningTaskSessionIDs":["ses_worker"],
                "historyTruncated":false,"bodies":{}},
            "collections":{},"tasks":{"page":{"order":"","offset":0,"end":end,"total":total,
                "counts":{"completed":total-1,"dispatching":1},"reports":1},
                "pins":[],"reportPins":[],"version":""}
        }))
        .unwrap(),
        tasks: Rc::new(TaskRows::new(tasks)),
        reports: Default::default(),
        end,
        attention_end: 0,
    });
}

#[test]
fn soft_pause_survives_a_report_without_reusing_the_old_receipt() {
    crate::platform::block_on(async {
        let (http, mut state) = paused().await;
        let mut owner = Lifecycle::default();
        let source = state.control_source("tab").unwrap().0;
        let interrupt = |revision| Gesture::New(LifecycleAction::Pause, false, revision);
        state.session_activity(HashMap::from([
            ("ses_done_0".into(), ActorState::Running),
            ("ses_worker".into(), ActorState::Running),
        ]));
        assert!(interrupt_available(&state, &owner));
        after_report(&mut state, false);
        state.session_activity(HashMap::from([("ses_worker".into(), ActorState::Running)]));
        assert!(interrupt_available(&state, &owner));
        state.control("tab", &mut owner, &source, interrupt(7));
        assert!(!owner.busy(&source));
        state.control("tab", &mut owner, &source, interrupt(8));
        assert!(owner.busy(&source));
        let request = http.accept().await;
        assert_eq!(request.body["expectedRevision"], 8);
        assert_eq!(request.body["action"], "pause");
        assert!(request.body.get("graceful").is_none());
    });
}

#[test]
fn a_running_worker_on_page_two_can_be_interrupted_only_while_active() {
    crate::platform::block_on(async {
        let (http, mut state) = paused().await;
        let mut owner = Lifecycle::default();
        after_report(&mut state, true);
        let source = state.control_source("tab").unwrap().0;
        let interrupt = || Gesture::New(LifecycleAction::Pause, false, 8);
        let worker = HashMap::from([("ses_worker".into(), ActorState::Running)]);
        state.session_activity(worker.clone());
        assert!(interrupt_available(&state, &owner));
        for id in ["ses_other", "ses_done_0"] {
            state.session_activity(HashMap::from([(id.into(), ActorState::Running)]));
            assert!(!interrupt_available(&state, &owner));
            state.control("tab", &mut owner, &source, interrupt());
            assert!(!owner.busy(&source));
        }
        state.session_activity(worker);
        state.control("tab", &mut owner, &source, interrupt());
        assert!(owner.busy(&source));
        let request = http.accept().await;
        assert!(
            request
                .header
                .starts_with("POST /api/workspaces/owned/missions/mission/control ")
        );
        assert_eq!(request.body["expectedRevision"], 8);
        assert!(request.body.get("graceful").is_none());
    });
}
