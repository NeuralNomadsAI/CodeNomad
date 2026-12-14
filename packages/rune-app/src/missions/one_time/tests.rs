use super::*;
use crate::missions::lifecycle::{Lifecycle, Source};
use crate::{
    files::test_http::Http,
    missions::{directory::Panel, panel as panel_view, reader_view},
    platform::reads::Reads,
};
use codenomad_client::missions::{
    LifecycleOutcome, MapHeader, RunState, Status, Summary, content_digest,
};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::json;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn make_panel(http: &Http) -> Panel {
    let mut backend = http.backend.clone();
    backend.workspace = "fixture".into();
    let woken = Arc::new(AtomicBool::new(false));
    Panel::new(
        backend,
        Some("project".into()),
        Reads::default(),
        Arc::new(move || woken.store(true, Ordering::Relaxed)),
    )
}

fn summary(id: &str, title: &str, revision: u64) -> Summary {
    Summary {
        id: id.into(),
        parent_id: None,
        root_id: None,
        title: Some(title.into()),
        objective: "Ship parity".into(),
        status: Status::Active,
        run_state: Some(RunState::Running),
        coordinator_session_id: "ses_coord".into(),
        actor_count: 1,
        updated_at: 1000.0,
        revision,
        finish_sequence: None,
        task_count: Some(1),
    }
}

fn detail_snapshot(
    id: &str,
    project_id: &str,
    title: &str,
    revision: u64,
    notes: Option<&str>,
) -> crate::missions::detail::Snapshot {
    let mut bodies = json!({
        "objective": { "characters": 23, "digest": content_digest("Full editable objective") }
    });
    if let Some(notes) = notes {
        bodies["notes"] = json!({
            "characters": notes.encode_utf16().count(), "digest": content_digest(notes)
        });
    }
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "version": 1,
            "id": id,
            "projectID": project_id,
            "projectCanonical": "/fixture",
            "title": title,
            "excerpt": title,
            "template": "custom",
            "status": "active",
            "runState": "running",
            "edit": {"title":title,"parentID":"msn_parent","status":"running","inProgress":true,
                "launch":{"when":[{"kind":"cron","expression":"0 9 * * *","zone":"UTC"}]}},
            "coordinatorSessionId": "ses_coord",
            "revision": revision,
            "createdAt": 1,
            "updatedAt": 2,
            "historyTruncated": false,
            "bodies": bodies
        },
        "collections": {},
        "tasks": {"page": {"order": "", "offset": 0, "end": 0, "total": 0, "counts": {}, "reports": 0}, "pins": [], "reportPins": [], "version": ""}
    }))
    .unwrap();
    crate::missions::detail::Snapshot {
        header,
        tasks: std::rc::Rc::new(crate::missions::task_rows::TaskRows::new(vec![])),
        reports: Default::default(),
        end: 0,
        attention_end: 0,
    }
}

async fn poll_until(panel: &mut Panel, predicate: impl Fn(&Panel) -> bool) {
    for _ in 0..80 {
        panel.poll();
        if predicate(panel) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("condition not reached within timeout");
}

/// Answers the preferences read every deletion send starts with.
async fn answer_prefs(http: &Http, panel: &mut Panel, delete_sessions: bool) {
    let req = http.accept().await;
    assert!(
        req.header.starts_with("GET /api/storage/config/ui "),
        "unexpected prefs req: {}",
        req.header
    );
    req.reply(
        200,
        json!({ "settings": { "missionDeleteSessions": delete_sessions } }),
    )
    .await;
    poll_until(panel, |p| !p.one_time.prefs_loading).await;
}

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

fn edit_panel(http: &Http) -> Panel {
    let mut panel = make_panel(http);
    panel.one_time.open_edit(
        &panel.backend,
        &panel.reads,
        &panel.wake,
        "project",
        "msn_1",
        "Alpha",
        4,
        Template::Custom,
        false,
        false,
        false,
    );
    panel
}

#[test]
fn one_time_objective_cannot_exceed_the_plugins_utf16_limit() {
    let mut draft = CreateDraft::new(&Default::default());
    let text = "😀".repeat(codenomad_client::missions::MISSION_OBJECTIVE_MAX / 2);
    draft.objective = TextEdit::new(&text);
    assert_eq!(draft.build_request().unwrap().objective, text);
    draft.objective.text.push('!');
    assert_eq!(
        draft.build_request().unwrap_err(),
        "missions.create.objectivePlaceholder"
    );

    let http = crate::platform::block_on(Http::new());
    let mut panel = edit_panel(&http);
    let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
        unreachable!()
    };
    edit.form.objective = TextEdit::new(&text);
    assert_eq!(edit.build_request().unwrap().objective, text);
    edit.form.objective.text.push('!');
    assert_eq!(
        edit.build_request().unwrap_err(),
        "missions.create.objectivePlaceholder"
    );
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
fn template_selection_survives_an_app_locale_different_from_the_callback_locale() {
    let http = crate::platform::block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.open_create_mission();
    check_template_selection(panel);
    check_template_selection(edit_panel(&http));
}

fn check_template_selection(panel: Panel) {
    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("fr", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (460.0, 900.0),
        Env::new(true, 1.0),
    );
    crate::strings::with_locale("en", || {
        rt.frame(0.0);
        rt.click("mission-one-time-template-trigger");
        rt.frame(0.02);
        assert!(rt.accessibility_json().to_string().contains("Débogage"));
        rt.click("option1");
        rt.frame(0.02);
    });
    assert_eq!(
        rt.state.0.one_time.form_mut().unwrap().template,
        Template::Debug
    );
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
            .reply(409, json!({ "code": "creation-uncertain", "error": "uncertain" }))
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
        assert_eq!(panel.take_pending_conversation(None), Some(("ses_rec".into(), None)));
    });
}

fn edit_body(field: &str, text: &str) -> serde_json::Value {
    json!({
        "available":true, "version":1, "projectID":"project", "missionID":"msn_1", "revision":4,
        "content":{"kind":"mission", "field":field, "digest":content_digest(text),
            "offset":0, "characters":text.encode_utf16().count(), "text":text, "next":null}
    })
}

#[test]
fn edit_objective_preserves_existing_unicode_notes_at_the_scalar_limit() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        for mut notes in ["a".repeat(19_999) + "😀", "😀".repeat(10_001)] {
            let mut panel = make_panel(&http);
            panel.detail.snapshot = Some(detail_snapshot(
                "msn_1",
                "project",
                "Alpha",
                4,
                Some(&notes),
            ));
            panel.open_edit_mission("msn_1");
            for (field, text) in [
                ("objective", "Full editable objective"),
                ("notes", notes.as_str()),
            ] {
                let read = http.accept().await;
                assert!(read.header.contains(&format!("field={field}")));
                read.reply(200, edit_body(field, text)).await;
            }
            poll_until(
                &mut panel,
                |p| matches!(&p.one_time.mode, Some(Mode::Edit(d)) if d.bodies_ready),
            )
            .await;
            let Some(Mode::Edit(draft)) = &mut panel.one_time.mode else {
                unreachable!()
            };
            assert_eq!(draft.form.notes.text, notes);
            draft.form.objective = TextEdit::new("Updated objective");
            let request = draft
                .build_request()
                .expect("valid notes blocked an objective edit");
            assert_eq!(request.objective, "Updated objective");
            assert!(request.notes.is_none());

            notes.pop();
            notes.push('🚀');
            draft.form.notes = TextEdit::new(&notes);
            assert_eq!(draft.build_request().unwrap().notes, Some(notes));
        }
    });
}

#[test]
fn edit_visible_during_rebind_reloads_the_interrupted_body() {
    crate::platform::block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.fixture_set_visible(true);
        panel.detail.snapshot = Some(detail_snapshot("msn_1", "project", "Alpha", 4, None));
        panel.open_edit_mission("msn_1");
        let interrupted = http.accept().await;
        assert!(interrupted.header.contains("field=objective"));
        let mut replacement = Backend::unauthenticated(&http.backend.base).unwrap();
        replacement.workspace.clone_from(&panel.backend.workspace);
        panel.rebind(replacement);
        panel.poll();
        assert!(
            matches!(&panel.one_time.mode, Some(Mode::Edit(d)) if d.loading_bodies),
            "visible editor left locked after rebind without a replacement read"
        );
        drop(interrupted);
        loop {
            let read = http.accept().await;
            if read.header.contains("/missions/msn_1/content?")
                && read.header.contains("field=objective")
            {
                read.reply(200, edit_body("objective", "Full editable objective"))
                    .await;
                break;
            }
            // Directory refreshes can arrive before the editor read.
            read.reply(503, json!({})).await;
        }
        poll_until(&mut panel, |p| {
            matches!(&p.one_time.mode, Some(Mode::Edit(d))
                if d.bodies_ready && !d.loading_bodies && !d.load_failed
                    && d.form.objective.text == "Full editable objective")
        })
        .await;
    });
}

#[test]
fn edit_and_delete_mission_handle_conflict_and_clean_removal() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.one_time.prefs.delete_managed_sessions = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 4)];
        panel.detail.snapshot = Some(detail_snapshot(
            "msn_1",
            "project",
            "Alpha",
            4,
            Some("Existing notes"),
        ));
        panel.selected = Some("msn_1".into());

        // 1. Edit loads full objective & notes, then handles 409 revision conflict cleanly.
        panel.open_edit_mission("msn_1");
        let obj_req = http.accept().await;
        assert!(
            obj_req.header.contains("field=objective"),
            "expected objective content fetch: {}",
            obj_req.header
        );
        let obj_text = "Full editable objective";
        obj_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_1",
                    "revision": 4,
                    "content": {
                        "kind": "mission",
                        "field": "objective",
                        "digest": content_digest(obj_text),
                        "offset": 0,
                        "characters": obj_text.encode_utf16().count(),
                        "text": obj_text,
                        "next": null
                    }
                }),
            )
            .await;
        let notes_req = http.accept().await;
        assert!(
            notes_req.header.contains("field=notes"),
            "expected notes content fetch: {}",
            notes_req.header
        );
        let notes_text = "Existing notes";
        notes_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_1",
                    "revision": 4,
                    "content": {
                        "kind": "mission",
                        "field": "notes",
                        "digest": content_digest(notes_text),
                        "offset": 0,
                        "characters": notes_text.encode_utf16().count(),
                        "text": notes_text,
                        "next": null
                    }
                }),
            )
            .await;

        poll_until(&mut panel, |p| {
            matches!(
                &p.one_time.mode,
                Some(Mode::Edit(d)) if !d.loading_bodies && d.form.objective.text == obj_text
            )
        })
        .await;

        let Some(Mode::Edit(edit)) = &mut panel.one_time.mode else {
            panic!()
        };
        let unchanged = edit.build_request().unwrap();
        assert!(unchanged.launch.is_none());
        assert!(unchanged.title.is_none());
        assert!(unchanged.notes.is_none());
        edit.form.notes = TextEdit::new("");
        assert!(!edit.can_enable());
        edit.form.title = TextEdit::new("Updated title");
        edit.form.template = Template::Debug;
        edit.form
            .set_role_agent("coordinator", Some("build".into()));
        edit.form.parent_id = None;
        assert!(
            edit.build_request().is_ok(),
            "an existing partial profile can keep inherited models"
        );
        panel.unschedule_new_mission();
        panel.submit_one_time();
        let patch_req = http.accept().await;
        assert!(
            patch_req
                .header
                .starts_with("PATCH /api/workspaces/fixture/missions/msn_1 "),
            "unexpected patch req: {}",
            patch_req.header
        );
        assert_eq!(patch_req.body["expectedRevision"], 4);
        assert_eq!(patch_req.body["title"], "Updated title");
        assert_eq!(patch_req.body["template"], "debug");
        assert_eq!(patch_req.body["profiles"]["coordinator"]["agent"], "build");
        assert_eq!(
            patch_req.body.get("parentID"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(patch_req.body.get("launch"), Some(&serde_json::Value::Null));
        assert!(patch_req.body.get("scheduleEnabled").is_none());
        assert_eq!(patch_req.body["objective"], obj_text);
        assert_eq!(patch_req.body["notes"], "");
        patch_req
            .reply(409, json!({ "code": "revision-conflict" }))
            .await;

        poll_until(&mut panel, |p| {
            !p.one_time.busy && p.one_time.error == Some("missions.control.mutation.conflict")
        })
        .await;

        // 2. Delete uses deleteManagedSessions preference and removes mission from list/selection.
        panel.one_time.close();
        panel.open_delete_mission("msn_1");
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Delete(d)) if d.delete_managed_sessions
        ));
        panel.submit_one_time();
        answer_prefs(&http, &mut panel, true).await;
        let del_req = http.accept().await;
        assert!(
            del_req
                .header
                .starts_with("DELETE /api/workspaces/fixture/missions/msn_1 "),
            "unexpected delete req: {}",
            del_req.header
        );
        assert_eq!(del_req.body["expectedRevision"], 4);
        assert_eq!(del_req.body["deleteManagedSessions"], true);
        del_req.reply(200, json!({ "deleted": true })).await;

        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.selected.is_none() && p.summaries.is_empty()
        })
        .await;
    });
}

#[test]
fn playbook_reader_fetches_and_renders_steps_roles_and_instructions() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    rt_io.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);

        panel.open_playbook(Template::Debug, "mission-editor-playbook");
        panel.poll();
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("GET /api/missions/playbooks?taskMode=native "),
            "unexpected playbook req: {}",
            req.header
        );
        req.reply(
            200,
            json!({
                "taskMode": "native",
                "playbooks": [{
                    "id": "debug",
                    "title": "Debugging",
                    "summary": "Reproduce, isolate, fix, and verify.",
                    "coordinator": "Coordinate the debugging steps.",
                    "sequence": ["Reproduce the bug", "Verify the root cause"],
                    "roles": [{
                        "id": "diagnostician",
                        "title": "Diagnostician",
                        "purpose": "Isolate the failure with evidence."
                    }],
                    "prompts": {
                        "coordinator": {
                            "once": "Coordinate debugging cleanly.",
                            "daily": "Continue debugging cleanly."
                        },
                        "roles": {
                            "diagnostician": {
                                "assignment": "Produce a minimal failing case.",
                                "session": "Keep logs concise."
                            }
                        }
                    }
                }]
            }),
        )
        .await;

        poll_until(&mut panel, |p| p.reader.playbook_details().is_some()).await;

        let mut rt = Runtime::new(
            panel,
            |s, _| {
                crate::strings::with_locale("en", || {
                    reader_view(s, |s: &mut Panel| Some(s), |_, _| {})
                })
            },
            (640.0, 720.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        let dump = tree.to_string();
        assert!(dump.contains("mission-playbook-reader"), "tree={dump}");
        assert!(dump.contains("1. Reproduce the bug"), "tree={dump}");
        assert!(
            dump.contains("Isolate the failure with evidence."),
            "tree={dump}"
        );
        assert!(
            rt.find("mission-playbook-instructions-toggle").is_some(),
            "instructions toggle missing"
        );

        let (x, y) = rt.find("mission-playbook-instructions-toggle").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        let expanded = rt.accessibility_json().to_string();
        assert!(
            expanded.contains("mission-playbook-toggle-playbook-once-Debug"),
            "expanded instructions missing: {expanded}"
        );
    });
}

#[test]
fn one_time_editor_and_delete_dialog_render_without_overlap() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut state = make_panel(&http);
    state.one_time.prefs_loaded = true;
    state.summaries = vec![summary("msn_1", "Alpha", 2)];
    state.selected = Some("msn_1".into());
    state.one_time.mode = Some(Mode::Create(Box::new(CreateDraft::new(
        &state.one_time.prefs,
    ))));

    let mut rt = Runtime::new(
        (state, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (380.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let create_tree = rt.accessibility_json().to_string();
    assert!(create_tree.contains("mission-one-time-editor"));
    assert!(rt.find("mission-one-time-objective").is_some());
    assert!(rt.find("mission-one-time-template-trigger").is_some());
    assert!(rt.find("mission-editor-playbook").is_some());
    assert!(rt.find("mission-one-time-submit").is_some());

    // Template selector is a Select dropdown containing Compare (not a row of radio buttons).
    rt.click("mission-one-time-template-trigger");
    rt.frame(0.02);
    assert!(rt.find("mission-one-time-template-content").is_some());
    assert!(rt.accessibility_json().to_string().contains("Compare"));

    // Deletion never confirms inline in the panel.
    rt.update(|s, _| {
        s.0.one_time.close();
        s.0.open_delete_mission("msn_1");
    });
    rt.frame(0.02);
    assert!(rt.find("mission-delete-dialog").is_none());
}

#[test]
fn delete_confirms_in_a_floating_dialog_with_dont_ask_again() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.summaries = vec![summary("msn_1", "Alpha", 2)];
    panel.open_delete_mission("msn_1");

    let mut rt = Runtime::new(
        panel,
        |s, _| {
            crate::strings::with_locale("en", || {
                crate::missions::mission_delete_confirmation(
                    s,
                    |s: &mut Panel, accept, _| s.decide_delete(accept),
                    |s: &mut Panel| s.toggle_delete_dont_ask(),
                )
                .unwrap_or_else(rune::el)
            })
        },
        (480.0, 360.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("alert-dialog"), "{tree}");
    assert!(tree.contains("Delete mission “Alpha”?"), "{tree}");
    assert!(rt.find("mission-delete-dont-ask").is_some());

    rt.update(|s, _| s.toggle_delete_dont_ask());
    rt.frame(0.02);
    rt.update(|s, _| assert!(s.delete_dont_ask()));
    rt.update(|s, _| s.decide_delete(false));
    rt.frame(0.04);
    assert!(rt.find("mission-delete-dialog").is_none());
}

#[test]
fn delete_without_confirmation_sends_at_once() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.confirm_delete = false;
        // A stale cached preference: the deletion follows the one read now.
        panel.one_time.prefs.delete_managed_sessions = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 3)];

        panel.open_delete_mission("msn_1");
        assert!(panel.one_time.delete_dialog().is_none());
        // Sent once the current preferences are read.
        answer_prefs(&http, &mut panel, false).await;
        let req = http.accept().await;
        assert!(
            req.header
                .starts_with("DELETE /api/workspaces/fixture/missions/msn_1 ")
        );
        assert_eq!(req.body["expectedRevision"], 3);
        assert_eq!(req.body["deleteManagedSessions"], false);
        req.reply(200, json!({ "deleted": true })).await;
        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.summaries.is_empty()
        })
        .await;
    });
}

#[test]
fn a_failed_preferences_read_sends_no_deletion() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        // The cached value would delete the managed conversations.
        panel.one_time.prefs.delete_managed_sessions = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 3)];

        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        let req = http.accept().await;
        assert!(req.header.starts_with("GET /api/storage/config/ui "));
        req.reply(500, json!({})).await;
        poll_until(&mut panel, |p| p.one_time.error.is_some()).await;
        assert!(matches!(&panel.one_time.mode, Some(Mode::Delete(d)) if !d.confirmed));

        // Confirming again reads the preferences before sending.
        panel.decide_delete(true);
        answer_prefs(&http, &mut panel, false).await;
        let delete = http.accept().await;
        assert!(delete.header.starts_with("DELETE "));
        assert_eq!(delete.body["deleteManagedSessions"], false);
    });
}

#[test]
fn pending_cleanup_survives_dismissal_and_a_status_tick() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 4)];
        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        answer_prefs(&http, &mut panel, true).await;
        let first = http.accept().await;
        let body = first.body.clone();
        first.reply(503, json!({"code": "cleanup-pending"})).await;
        poll_until(&mut panel, |p| p.one_time.delete_dialog().is_some()).await;
        panel.decide_delete(false);
        panel.summaries[0].revision = 5;
        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        let retry = http.accept().await;
        assert_eq!(retry.body, body);
        retry.reply(200, json!({"deleted": true})).await;
        poll_until(&mut panel, |p| p.summaries.is_empty()).await;
    });
}

#[test]
fn a_stale_revision_refusal_deletes_at_the_newer_revision() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.summaries = vec![summary("msn_1", "Alpha", 4)];

        panel.open_delete_mission("msn_1");
        panel.decide_delete(true);
        answer_prefs(&http, &mut panel, false).await;
        let first = http.accept().await;
        assert_eq!(first.body["expectedRevision"], 4);
        let first_request = first.body["requestId"].clone();
        // A status tick moves the Mission on before the refusal arrives.
        panel.summaries[0].revision = 5;
        first
            .reply(409, json!({ "code": "revision-conflict" }))
            .await;
        poll_until(
            &mut panel,
            |p| matches!(&p.one_time.mode, Some(Mode::Delete(d)) if d.expected_revision == 5),
        )
        .await;

        // The resend rereads the preferences too.
        answer_prefs(&http, &mut panel, false).await;
        let second = http.accept().await;
        assert_eq!(second.body["expectedRevision"], 5);
        assert_ne!(second.body["requestId"], first_request);
        second.reply(200, json!({ "deleted": true })).await;
        poll_until(&mut panel, |p| {
            !p.one_time.is_open() && p.summaries.is_empty()
        })
        .await;
        assert!(panel.one_time.error.is_none());
    });
}

#[test]
fn compare_artifact_renders_verdict_card_and_criteria_table() {
    use codenomad_client::missions::{CompareArtifact, ExecutionProfile, ModelRef, Profiles};
    use std::collections::BTreeMap;

    let raw = json!({
        "kind": "comparison",
        "version": 1,
        "verdict": "a",
        "runRefs": ["task:run-a", "task:run-b"],
        "results": [{
            "criterion": "Correctness",
            "a": 9.0,
            "b": 6.5,
            "observation": "Passes all edge cases",
            "evidence": [{ "kind": "file", "path": "src/lib.rs", "sha256": "deadbeef" }]
        }]
    });
    let artifact = CompareArtifact::parse(&raw).expect("valid compare artifact");
    let mut roles = BTreeMap::new();
    roles.insert(
        "model-a".to_owned(),
        ExecutionProfile {
            agent: None,
            model: Some(ModelRef {
                provider_id: "anthropic".into(),
                id: "claude-opus".into(),
                variant: None,
            }),
        },
    );
    roles.insert(
        "model-b".to_owned(),
        ExecutionProfile {
            agent: None,
            model: Some(ModelRef {
                provider_id: "openai".into(),
                id: "gpt-5".into(),
                variant: None,
            }),
        },
    );
    let profiles = Profiles {
        coordinator: None,
        roles: Some(roles),
    };
    let mut rt = Runtime::new(
        profiles,
        |profiles, _| {
            let names = codenomad_client::missions::compare_model_names(
                Some(profiles),
                "Model A",
                "Model B",
            );
            rune_theme_codenomad::missions::compare_verdict_card(
                "Verdict",
                "Model A wins",
                &names[0],
                &names[1],
            )
            .key("mission-compare-verdict-test")
        },
        (480.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let dump = rt.accessibility_json().to_string();
    assert!(dump.contains("mission-compare-verdict-test"));
    assert!(dump.contains("anthropic/claude-opus"));
    assert!(dump.contains("openai/gpt-5"));
    assert!(artifact.criteria_markdown().contains("Correctness"));
    assert!(
        artifact
            .criteria_markdown()
            .contains("Passes all edge cases")
    );
}

#[test]
fn edit_blocks_save_until_complete_bodies_load_and_recovers_after_failure_or_hide() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let http = Http::new().await;
        let mut panel = make_panel(&http);
        panel.one_time.prefs_loaded = true;
        panel.summaries = vec![summary("msn_safe", "Safe Edit", 7)];
        panel.detail.snapshot = Some(detail_snapshot("msn_safe", "project", "Safe Edit", 7, None));
        panel.selected = Some("msn_safe".into());

        // 1. Missing project fails closed and refuses to submit PATCH.
        let mut backend_no_project = http.backend.clone();
        backend_no_project.workspace = "fixture".into();
        let mut no_proj_panel = Panel::new(
            backend_no_project,
            None,
            Reads::default(),
            Arc::new(|| {}),
        );
        no_proj_panel.one_time.prefs_loaded = true;
        no_proj_panel.summaries = vec![summary("msn_safe", "Safe Edit", 7)];
        no_proj_panel.detail.snapshot =
            Some(detail_snapshot("msn_safe", "", "Safe Edit", 7, None));
        no_proj_panel.selected = Some("msn_safe".into());
        no_proj_panel.open_edit_mission("msn_safe");
        assert!(matches!(
            &no_proj_panel.one_time.mode,
            Some(Mode::Edit(d)) if !d.bodies_ready && d.load_failed && d.form.objective.text.is_empty()
        ));
        no_proj_panel.submit_one_time();
        assert!(!no_proj_panel.one_time.busy);

        // 2. Refused objective content fails closed (never treats Refused as Ok(None)).
        panel.open_edit_mission("msn_safe");
        let refused_req = http.accept().await;
        assert!(refused_req.header.contains("field=objective"));
        refused_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_safe",
                    "revision": 7,
                    "refused": "content-changed"
                }),
            )
            .await;
        poll_until(&mut panel, |p| {
            matches!(&p.one_time.mode, Some(Mode::Edit(d)) if !d.loading_bodies && d.load_failed && d.load_changed && !d.bodies_ready)
        })
        .await;
        panel.submit_one_time();
        assert!(!panel.one_time.busy);

        // 3. Retry succeeds when objective returns complete text and notes returns content-not-found.
        panel.reload_edit_mission();
        let obj_req = http.accept().await;
        let full_obj = "Complete mission objective body";
        obj_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_safe",
                    "revision": 7,
                    "content": {
                        "kind": "mission",
                        "field": "objective",
                        "digest": content_digest(full_obj),
                        "offset": 0,
                        "characters": full_obj.encode_utf16().count(),
                        "text": full_obj,
                        "next": null
                    }
                }),
            )
            .await;
        let notes_req = http.accept().await;
        notes_req
            .reply(
                200,
                json!({
                    "available": true,
                    "version": 1,
                    "projectID": "project",
                    "missionID": "msn_safe",
                    "revision": 7,
                    "refused": "content-not-found"
                }),
            )
            .await;
        poll_until(&mut panel, |p| {
            matches!(
                &p.one_time.mode,
                Some(Mode::Edit(d)) if d.bodies_ready && !d.load_failed && d.form.objective.text == full_obj && d.form.notes.text.is_empty()
            )
        })
        .await;

        // 4. Hiding panel while edit bodies load cancels cleanly and flags reload without sticking.
        panel.fixture_set_visible(true);
        panel.one_time.close();
        panel.open_edit_mission("msn_safe");
        let cancelled_req = http.accept().await;
        panel.show(false);
        assert!(matches!(
            &panel.one_time.mode,
            Some(Mode::Edit(d)) if !d.loading_bodies && !d.bodies_ready && d.needs_reload
        ));
        drop(cancelled_req);
    });
}

#[test]
fn create_profile_pickers_use_select_dropdowns_and_respect_model_visibility() {
    use codenomad_client::settings::missions::{MissionCatalog, ProfileAgent, ProfileModel};
    use std::collections::BTreeMap;

    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    panel.one_time.catalog = Some(MissionCatalog {
        directory: "/repo".into(),
        agents: vec![ProfileAgent {
            id: "build".into(),
            mode: "primary".into(),
            hidden: false,
        }],
        models: vec![
            ProfileModel {
                provider_id: "anthropic".into(),
                provider_name: "Anthropic".into(),
                id: "claude".into(),
                name: "Claude".into(),
                variants: vec!["high".into()],
            },
            ProfileModel {
                provider_id: "openai".into(),
                provider_name: "OpenAI".into(),
                id: "hidden-m".into(),
                name: "Hidden".into(),
                variants: Vec::new(),
            },
        ],
        all_model_names: BTreeMap::new(),
    });
    let mut draft = CreateDraft::new(&panel.one_time.prefs);
    draft.profiles_open = true;
    panel.one_time.mode = Some(Mode::Create(Box::new(draft)));

    let config = json!({
        "settings": {
            "modelVisibility": {
                "openai": { "hiddenModelIds": ["hidden-m"] }
            }
        }
    });

    let mut rt = Runtime::new(
        (panel, TextEdit::new(""), config),
        |s, _| {
            crate::strings::with_locale("en", || {
                crate::missions::panel_body_with_model_prefs(
                    &s.0,
                    |s: &mut (Panel, TextEdit, serde_json::Value)| (Some(&mut s.0), &mut s.1),
                    None,
                    None,
                    false,
                    |_, _| {},
                    (Some(&s.2), None),
                )
            })
        },
        (380.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("mission-one-time-agent-coordinator-trigger")
            .is_some()
    );
    assert!(
        rt.find("mission-one-time-model-coordinator-trigger")
            .is_some()
    );

    rt.click("mission-one-time-model-coordinator-trigger");
    rt.frame(0.02);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("Anthropic · Claude"), "{tree}");
    assert!(!tree.contains("OpenAI · Hidden"), "{tree}");

    rt.click("option1");
    rt.frame(0.02);
    assert!(
        rt.find("mission-one-time-variant-coordinator-trigger")
            .is_some()
    );
}

#[test]
fn create_notes_multiline_unschedule_escape_and_footer_order() {
    let rt_io = tokio::runtime::Runtime::new().unwrap();
    let http = rt_io.block_on(Http::new());
    let mut panel = make_panel(&http);
    panel.one_time.prefs_loaded = true;
    let mut draft = CreateDraft::new(&panel.one_time.prefs);
    draft.title = TextEdit::new("Keep title");
    draft.objective = TextEdit::new("Keep objective");
    draft.notes = TextEdit::new("");
    panel.one_time.mode = Some(Mode::Create(Box::new(draft)));

    let mut rt = Runtime::new(
        (panel, TextEdit::new("")),
        |s, _| {
            crate::strings::with_locale("en", || {
                panel_view(&s.0, |s: &mut (Panel, TextEdit)| (Some(&mut s.0), &mut s.1))
            })
        },
        (360.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Footer order: Cancel precedes primary Submit.
    let els = rt.elements();
    let cancel_rect = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-one-time-cancel"))
        .expect("cancel button")
        .rect;
    let submit_rect = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-one-time-submit"))
        .expect("submit button")
        .rect;
    assert!(
        cancel_rect[0] < submit_rect[0],
        "Cancel must appear before Submit: cancel={cancel_rect:?} submit={submit_rect:?}"
    );

    // Notes textarea accepts Enter newlines and auto-grows vertically.
    let notes_h_before = els
        .iter()
        .find(|el| el.key.as_deref() == Some("mission-one-time-notes"))
        .expect("notes field")
        .rect[3];
    rt.click("mission-one-time-notes");
    rt.frame(0.02);
    rt.key(rune::Key::Text("Line 1".into()).into());
    rt.key(rune::Key::Enter.into());
    rt.key(rune::Key::Text("Line 2".into()).into());
    rt.frame(1.0);
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft");
    };
    assert_eq!(draft.notes.text, "Line 1\nLine 2");
    let notes_h_after = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("mission-one-time-notes"))
        .expect("notes field after newline")
        .rect[3];
    assert!(
        notes_h_after > notes_h_before,
        "Create Notes textarea must grow across lines: before={notes_h_before} after={notes_h_after}"
    );

    // Scheduling and then returning to one-time keeps title, objective, and notes intact.
    rt.update(|s, _| s.0.schedule_new_mission());
    rt.frame(0.02);
    assert!(
        !rt.state
            .0
            .one_time
            .create_draft_mut()
            .unwrap()
            .profiles_open
    );
    assert!(rt.find("mission-create-unschedule").is_some());
    rt.click("mission-create-unschedule");
    rt.frame(0.02);
    let Some(Mode::Create(draft)) = &rt.state.0.one_time.mode else {
        panic!("expected create draft after unschedule");
    };
    assert!(draft.calendar.is_none());
    assert_eq!(draft.title.text, "Keep title");
    assert_eq!(draft.objective.text, "Keep objective");
    assert_eq!(draft.notes.text, "Line 1\nLine 2");

    // Pressing Escape inside the form closes Create cleanly.
    rt.click("mission-one-time-title");
    rt.frame(0.02);
    rt.key(rune::Key::Escape.into());
    rt.frame(0.02);
    assert!(
        rt.state.0.one_time.mode.is_none(),
        "Escape must close inline Create form"
    );
}
