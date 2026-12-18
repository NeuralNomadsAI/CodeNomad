use super::super::Mode;
use super::{answer_prefs, detail_snapshot, make_panel, poll_until, summary};
use crate::{
    files::test_http::Http,
    missions::lifecycle::{Lifecycle, Source},
};
use codenomad_client::{
    backend::Backend,
    bounded,
    missions::{LifecycleOutcome, MapHeader},
};
use rune::edit::TextEdit;
use serde_json::json;
use std::sync::Arc;

#[test]
fn automatic_first_play_selects_the_created_mission_and_preserves_its_control_outcome() {
    crate::platform::block_on(async {
        for (status, reply, expected) in [
            (503, json!({}), LifecycleOutcome::Unconfirmed),
            (
                200,
                json!({"status":"applied","mission":{"revision":2}}),
                LifecycleOutcome::Unconfirmed,
            ),
            (
                409,
                json!({"code":"revision-conflict"}),
                LifecycleOutcome::Rejected,
            ),
        ] {
            check_automatic_first_play(status, |_| reply, expected, false).await;
        }
    });
}

#[test]
fn automatic_first_play_survives_the_submitting_panel_closing() {
    crate::platform::block_on(check_automatic_first_play(
        503,
        |_| json!({}),
        LifecycleOutcome::Unconfirmed,
        true,
    ));
}

#[test]
fn automatic_first_play_accepts_the_exact_http_acknowledgement() {
    crate::platform::block_on(check_automatic_first_play(
        200,
        |request| {
            json!({
                "mission": {
                    "id":"msn_created_1","revision":2,"projectID":"project","projectCanonical":"/repo",
                    "coordinatorSessionId":"ses_new","actors":[automatic_play_coordinator()],
                    "control":{
                        "missionID":"msn_created_1","requestID":request["requestId"],"action":"start",
                        "expectedRevision":1,"completedRevision":2,"pending":[],"receipts":[]
                    }
                }
            })
        },
        LifecycleOutcome::Acknowledged(2),
        false,
    ));
}

fn automatic_play_coordinator() -> serde_json::Value {
    json!({"sessionId":"ses_new","kind":"coordinator","location":{"directory":"/repo"}})
}

async fn check_automatic_first_play(
    status: u16,
    reply: impl FnOnce(&serde_json::Value) -> serde_json::Value,
    expected: LifecycleOutcome,
    close_panel: bool,
) {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let attest = tokio::spawn(async move { backend.attest_server().await });
    http.accept()
        .await
        .reply(200, json!({"serverId":"server","apiContract":1}))
        .await;
    assert_eq!(attest.await.unwrap().unwrap(), "server");
    let mut lifecycle = Lifecycle::default();
    let mut panel = make_panel(&http).with_lifecycle(&lifecycle, "tab");
    let backend = panel.backend.clone();

    panel.open_create_mission();
    answer_prefs(&http, &mut panel, true).await;
    assert!(panel.one_time.prefs.delete_managed_sessions);
    let Some(Mode::Create(draft)) = &mut panel.one_time.mode else {
        panic!("expected create mode")
    };
    assert!(!draft.start_on_creation);
    draft.objective = TextEdit::new("Deliver one-time Mission editor");
    draft.title = TextEdit::new("One-time editor");
    draft.start_on_creation = true;
    panel.submit_one_time();

    let create = http.accept().await;
    assert!(
        create
            .header
            .starts_with("POST /api/workspaces/fixture/missions ")
    );
    assert_eq!(create.body["objective"], "Deliver one-time Mission editor");
    assert_eq!(create.body["title"], "One-time editor");
    assert_eq!(create.body["template"], "custom");
    assert_eq!(create.body["taskMode"], "native");
    assert!(create.body["requestId"].as_str().is_some());
    let mut panel = (!close_panel).then_some(panel);
    create.reply(201, json!({
        "acknowledgement":"fresh",
        "mission":{"id":"msn_created_1","revision":1,"projectID":"project","projectCanonical":"/repo",
            "coordinatorSessionId":"ses_new","actors":[automatic_play_coordinator()]}
    })).await;

    let play = http.accept().await;
    assert!(
        play.header
            .starts_with("POST /api/workspaces/fixture/missions/msn_created_1/control ")
    );
    assert_eq!(play.body["action"], "start");
    assert_eq!(play.body["expectedRevision"], 1);
    let request_id = play.body["requestId"].as_str().unwrap().to_owned();
    if let Some(panel) = &mut panel {
        poll_until(panel, |p| !p.one_time.is_open()).await;
        assert_eq!(panel.selected.as_deref(), Some("msn_created_1"));
    }
    let response = reply(&play.body);
    play.reply(status, response).await;

    let header: MapHeader = serde_json::from_value(json!({
        "root":{"version":1,"id":"msn_created_1","projectID":"project","projectCanonical":"/repo",
            "excerpt":"Fixture","template":"custom","status":"active","runState":"prepared","coordinatorSessionId":"ses_new",
            "revision":1,"createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{}},
        "collections":{},"tasks":{"page":{"order":"","offset":0,"end":0,"total":0,"counts":{},"reports":0},
            "pins":[],"reportPins":[],"version":""},
        "coordinator":automatic_play_coordinator(),
    })).unwrap();
    let source = Source::new("tab", &backend, &header).unwrap();
    let result = crate::files::test_http::wait(async {
        loop {
            if let Some((_, _, result)) = lifecycle.poll().pop() {
                break result;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(result, expected);
    if expected == LifecycleOutcome::Unconfirmed {
        assert!(lifecycle.unresolved(&source, &header));
        lifecycle.retain_checks_for(Some(&source));
        assert!(lifecycle.check(&source, &header, false, 1));
        assert!(lifecycle.readback(&source, Some(&header), 2).is_none());
        assert!(lifecycle.replayable(&source, 1));
        assert!(lifecycle.check(&source, &header, true, 2));
        assert_eq!(
            lifecycle
                .readback(&source, Some(&header), 3)
                .unwrap()
                .request_id,
            request_id
        );
        if let Some(mut panel) = panel {
            panel.summaries = vec![summary("msn_created_1", "One-time editor", 1)];
            panel.confirm_delete = false;
            panel.open_delete_mission("msn_created_1");
            answer_prefs(&http, &mut panel, false).await;
            let delete = http.accept().await;
            assert!(
                delete
                    .header
                    .starts_with("DELETE /api/workspaces/fixture/missions/msn_created_1 ")
            );
            // Deletion completion belongs to the window even if this panel closes.
            drop(panel);
            delete.reply(200, json!({"deleted":true})).await;
            crate::files::test_http::wait(async {
                while lifecycle.unresolved(&source, &header) {
                    lifecycle.poll();
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert!(lifecycle.idle(&source, &header));
        }
    } else if expected == LifecycleOutcome::Rejected {
        assert_eq!(
            lifecycle.feedback(&source),
            Some("missions.control.run.rejected.start")
        );
    } else {
        assert!(lifecycle.idle(&source, &header));
    }
    http.quiet().await;
}

#[test]
fn automatic_first_play_survives_a_lost_create_acknowledgement() {
    check_replayed_creation(true);
}

#[test]
fn automatic_first_play_does_not_repeat_on_a_replayed_create_post() {
    check_replayed_creation(false);
}

fn check_replayed_creation(lost_ack: bool) {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let backend = http.backend.clone();
        let attest = tokio::spawn(async move { backend.attest_server().await });
        http.accept()
            .await
            .reply(200, json!({"serverId":"server","apiContract":1}))
            .await;
        assert_eq!(attest.await.unwrap().unwrap(), "server");
        let mut lifecycle = Lifecycle::default();
        let mut panel = make_panel(&http).with_lifecycle(&lifecycle, "tab");
        panel.one_time.prefs_loaded = true;
        panel.open_create_mission();
        let draft = panel.one_time.create_draft_mut().unwrap();
        draft.objective = TextEdit::new("Start after creation");
        draft.start_on_creation = true;
        panel.submit_one_time();
        let create = http.accept().await;
        assert!(
            create
                .header
                .starts_with("POST /api/workspaces/fixture/missions ")
        );
        let id = create.body["requestId"].clone();
        let response = json!({
            "requestId":id, "state":"created", "acknowledgement":"replayed",
            "missionID":"msn_created_1", "coordinatorSessionId":"ses_new",
            "mission":{"id":"msn_created_1","revision":1,"projectID":"project","projectCanonical":"/repo",
                "coordinatorSessionId":"ses_new","actors":[automatic_play_coordinator()]}
        });
        if lost_ack {
            drop(create);
            poll_until(&mut panel, |p| !p.one_time.busy).await;
            panel.reconcile_one_time_creation();
            let receipt = http.accept().await;
            assert!(receipt.header.starts_with(&format!(
                "GET /api/workspaces/fixture/missions/creation/{} ",
                id.as_str().unwrap()
            )));
            receipt.reply(200, response).await;
        } else {
            create.reply(200, response).await;
        }
        poll_until(&mut panel, |p| {
            p.selected.as_deref() == Some("msn_created_1")
        })
        .await;
        let snapshot = detail_snapshot("msn_created_1", "project", "Created", 1, None);
        let source = Source::new("tab", &panel.backend, &snapshot.header).unwrap();
        lifecycle.poll();
        if !lost_ack {
            assert!(lifecycle.idle(&source, &snapshot.header));
            http.quiet().await;
            return;
        }
        assert!(
            lifecycle.busy(&source),
            "creation confirmed but automatic Start never dispatched"
        );
        let play = http.accept().await;
        assert!(
            play.header
                .starts_with("POST /api/workspaces/fixture/missions/msn_created_1/control ")
        );
        assert_eq!(play.body["action"], "start");
        assert_eq!(play.body["expectedRevision"], 1);
        panel.reconcile_one_time_creation();
        http.quiet().await;
    });
}

#[test]
fn queued_preferences_from_before_rebind_cannot_seed_a_new_draft() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        let (wake, ready) = bounded(1);
        panel.wake = Arc::new(move || {
            let _ = wake.try_send(());
        });
        panel.open_create_mission();
        while ready.try_recv().is_ok() {}
        let prefs = http.accept().await;
        prefs
            .reply(
                200,
                json!({"settings":{"missionProfileDefaults":[{
                    "template":"custom","profiles":{"coordinator":{"agent":"previous"}}
                }]}}),
            )
            .await;
        crate::files::test_http::wait(ready.recv()).await.unwrap();
        panel.one_time.close();
        let mut replacement = Backend::unauthenticated(&http.backend.base).unwrap();
        replacement.workspace.clone_from(&panel.backend.workspace);
        assert!(panel.same_workspace(&replacement));
        assert!(!panel.matches(&replacement));
        panel.rebind(replacement);
        panel.open_create_mission();
        let current = http.accept().await;
        assert!(current.header.starts_with("GET /api/storage/config/ui "));
        panel.poll();
        let draft = panel.one_time.create_draft_mut().unwrap();
        assert_eq!(draft.execution_for("coordinator"), None);
        current.reply(200, json!({"settings":{}})).await;
        poll_until(&mut panel, |p| p.one_time.prefs_loaded).await;
        assert!(panel.one_time.prefs.defaults.is_empty());
    });
}

#[test]
fn uncertain_creation_reconciles_via_creation_receipt() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.follow_conversation = true;
        panel.one_time.prefs_loaded = true;

        panel.open_create_mission();
        if let Some(Mode::Create(draft)) = &mut panel.one_time.mode {
            draft.objective = TextEdit::new("Recover uncertain creation");
            draft.start_on_creation = false;
        }
        panel.submit_one_time();

        let create_req = http.accept().await;
        assert!(create_req.body.get("watchedConversationIDs").is_none());
        assert!(create_req.body.get("coordinatorGoal").is_none());
        let req_id = create_req.body["requestId"].as_str().unwrap().to_owned();
        // Server returns 409 {"code": "creation-uncertain"} when dispatch outcome is unproven.
        create_req
            .reply(
                409,
                json!({ "code": "creation-uncertain", "error": "uncertain" }),
            )
            .await;

        poll_until(&mut panel, |p| {
            matches!(
                &p.one_time.mode,
                Some(Mode::Create(d)) if d.uncertain_request.as_deref() == Some(req_id.as_str())
            )
        })
        .await;

        // While Create is open, edit/delete/create cannot clobber the draft; submit cannot duplicate.
        panel.summaries = vec![summary("msn_existing", "Existing", 1)];
        panel.open_edit_mission("msn_existing");
        panel.open_delete_mission("msn_existing");
        panel.submit_one_time();
        assert!(!panel.one_time.busy);
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Create(d)) if d.uncertain_request.as_deref() == Some(req_id.as_str())
        ));

        // Closing the editor preserves the held uncertain creation across close & reopen.
        panel.one_time.close();
        assert!(!panel.one_time.is_open());
        panel.open_create_mission();
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Create(d)) if d.uncertain_request.as_deref() == Some(req_id.as_str())
        ));

        // First receipt returns "unknown": draft remains uncertain.
        panel.reconcile_one_time_creation();
        let receipt_req = http.accept().await;
        assert!(
            receipt_req.header.starts_with(&format!(
                "GET /api/workspaces/fixture/missions/creation/{req_id} "
            )),
            "unexpected receipt req: {}",
            receipt_req.header
        );
        receipt_req
            .reply(200, json!({ "requestId": req_id, "state": "unknown" }))
            .await;
        poll_until(&mut panel, |p| !p.one_time.busy).await;
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Create(d)) if d.uncertain_request.as_deref() == Some(req_id.as_str())
        ));

        // Second receipt returns "rejected": uncertain hold clears and rotates requestId.
        panel.reconcile_one_time_creation();
        let rejected_req = http.accept().await;
        rejected_req
            .reply(200, json!({ "requestId": req_id, "state": "rejected" }))
            .await;
        poll_until(&mut panel, |p| {
            !p.one_time.busy
                && matches!(&p.one_time.mode, Some(Mode::Create(d)) if d.uncertain_request.is_none())
        })
        .await;

        // Re-submit -> 502 uncertain -> receipt returns "created" with matching requestId.
        panel.submit_one_time();
        let retry_create = http.accept().await;
        assert!(retry_create.body.get("watchedConversationIDs").is_none());
        let retry_req_id = retry_create.body["requestId"].as_str().unwrap().to_owned();
        assert_ne!(retry_req_id, req_id);
        retry_create.reply(502, json!({ "error": "gateway" })).await;
        poll_until(&mut panel, |p| {
            matches!(
                &p.one_time.mode,
                Some(Mode::Create(d)) if d.uncertain_request.as_deref() == Some(retry_req_id.as_str())
            )
        })
        .await;

        panel.reconcile_one_time_creation();
        let created_req = http.accept().await;
        assert!(
            created_req.header.starts_with(&format!(
                "GET /api/workspaces/fixture/missions/creation/{retry_req_id} "
            )),
            "unexpected receipt req: {}",
            created_req.header
        );
        created_req
            .reply(
                200,
                json!({
                    "requestId": retry_req_id,
                    "state": "created",
                    "mission": {
                        "id": "msn_reconciled_1",
                        "revision": 1,
                        "projectID": "project",
                        "projectCanonical": "/repo",
                        "coordinatorSessionId": "ses_rec",
                        "actors": []
                    }
                }),
            )
            .await;

        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.selected.as_deref() == Some("msn_reconciled_1")
        })
        .await;
        panel.fixture_set_visible(true);
        assert!(panel.take_pending_conversation(None).is_none());
        let mut created = summary("msn_reconciled_1", "Recovered", 1);
        created.coordinator_session_id = "ses_rec".into();
        panel.summaries.push(created);
        assert_eq!(
            panel.take_pending_conversation(None),
            Some(("ses_rec".into(), None))
        );
    });
}
