use super::{Handle, PendingJob, Result, Ui, bounded};
use crate::agent_api::{Form, FormOwner, FormReplyOutcome, FormsSnapshot};
use serde_json::json;

#[test]
fn form_reply_after_in_flight_sse_dispatches_single_session_and_global_sweep() {
    let (jobs, _jobs_rx) = bounded(8);
    let (permissions, _perm_rx) = bounded(8);
    let (forms, forms_rx) = bounded(16);
    let (form_mutations, fm_rx) = bounded(8);
    let (session_forms, sf_rx) = bounded(16);
    let (catalog, _catalog_rx) = bounded(8);
    let (stop, _stop_rx) = bounded(1);
    let (out, results) = bounded(32);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        session_id: "ses_active".into(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: Some(form_mutations),
        session_forms: Some(session_forms),
        forms,
        catalog,
        stop,
        results,
    });
    ui.test_mark_ready();
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.session_forms_reading = false;
    while forms_rx.try_recv().is_ok() {}
    while sf_rx.try_recv().is_ok() {}

    let form = Form {
        id: "frm_1".into(),
        title: "Confirm".into(),
        fields: vec![json!({"key": "ok", "type": "boolean", "required": true})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Session,
    };
    ui.apply_forms(Some(FormsSnapshot::complete(vec![form])), None);
    ui.drafts
        .get_mut(&("frm_1".into(), "ok".into()))
        .unwrap()
        .choice = Some("true".into());

    // 1. User submits form reply -> POST is in flight (`forms_lane.busy == true`).
    ui.answer_form("frm_1");
    let act_gen = match fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected form answer act"),
    };
    assert!(ui.forms_lane.busy);

    // 2. SSE `form.replied` arrives before the HTTP POST response returns.
    ui.resolve_request(true, "frm_1");
    let sse_gen = ui.forms_lane.generation;
    assert_ne!(sse_gen, act_gen);
    assert!(sf_rx.try_recv().is_err());
    assert!(forms_rx.try_recv().is_err());

    // 3. HTTP POST returns Ok -> dispatches ONE SessionForms(sse_gen) and ONE GlobalForms(sse_gen).
    out.try_send(Result::ActFormOutcome(FormReplyOutcome::Ok, act_gen))
        .unwrap();
    ui.poll();
    assert_eq!(sf_rx.try_recv().unwrap(), sse_gen);
    assert!(matches!(forms_rx.try_recv().unwrap(), PendingJob::Read(g) if g == sse_gen));

    // 4. Both reads complete -> poll() must NOT dispatch a redundant second sweep.
    out.try_send(Result::SessionForms(Some(vec![]), sse_gen))
        .unwrap();
    out.try_send(Result::GlobalForms(
        FormsSnapshot::complete(vec![]),
        sse_gen,
    ))
    .unwrap();
    ui.poll();
    assert!(
        sf_rx.try_recv().is_err(),
        "must not dispatch a duplicate SessionForms read for the same generation"
    );
    assert!(
        forms_rx.try_recv().is_err(),
        "must not dispatch a duplicate GlobalForms sweep for the same generation"
    );

    // 5. A new SSE event arriving while a post-reply read IS in flight must still queue a
    //    trailing read for the newer generation (no dropped updates).
    ui.refresh_forms();
    let gen_a = sf_rx.try_recv().unwrap();
    assert!(matches!(forms_rx.try_recv().unwrap(), PendingJob::Read(g) if g == gen_a));
    ui.refresh_forms();
    let gen_b = ui.forms_lane.generation;
    assert_ne!(gen_b, gen_a);
    out.try_send(Result::SessionForms(Some(vec![]), gen_a))
        .unwrap();
    out.try_send(Result::GlobalForms(FormsSnapshot::complete(vec![]), gen_a))
        .unwrap();
    ui.poll();
    assert_eq!(
        sf_rx.try_recv().unwrap(),
        gen_b,
        "newer SSE during in-flight read must still dispatch trailing SessionForms"
    );
    assert!(
        matches!(forms_rx.try_recv().unwrap(), PendingJob::Read(g) if g == gen_b),
        "newer SSE during in-flight read must still dispatch trailing GlobalForms"
    );
}

#[test]
fn concurrent_second_form_notice_during_reply_stays_locked_until_session_forms_loads_it() {
    let (jobs, _jobs_rx) = bounded(8);
    let (permissions, _perm_rx) = bounded(8);
    let (forms, forms_rx) = bounded(16);
    let (form_mutations, fm_rx) = bounded(8);
    let (session_forms, sf_rx) = bounded(16);
    let (catalog, _catalog_rx) = bounded(8);
    let (stop, _stop_rx) = bounded(1);
    let (out, results) = bounded(32);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        session_id: "ses_active".into(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: Some(form_mutations),
        session_forms: Some(session_forms),
        forms,
        catalog,
        stop,
        results,
    });
    ui.test_mark_ready();
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.session_forms_reading = false;
    while forms_rx.try_recv().is_ok() {}
    while sf_rx.try_recv().is_ok() {}

    let frm_1 = Form {
        id: "frm_1".into(),
        title: "First".into(),
        fields: vec![json!({"key": "ok", "type": "boolean", "required": true})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Session,
    };
    let frm_2 = Form {
        id: "frm_2".into(),
        title: "Second".into(),
        fields: vec![json!({"key": "note", "type": "string"})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Session,
    };
    ui.apply_forms(Some(FormsSnapshot::complete(vec![frm_1])), None);
    ui.drafts
        .get_mut(&("frm_1".into(), "ok".into()))
        .unwrap()
        .choice = Some("true".into());

    ui.answer_form("frm_1");
    let act_gen = match fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected form answer act"),
    };

    // Concurrent second own-session form arrives via SSE before ActFormOutcome(Ok).
    ui.notice_request(true, "frm_2".into());
    let sse_gen = ui.forms_lane.generation;
    assert_ne!(sse_gen, act_gen);

    out.try_send(Result::ActFormOutcome(FormReplyOutcome::Ok, act_gen))
        .unwrap();
    ui.poll();
    assert_eq!(sf_rx.try_recv().unwrap(), sse_gen);
    assert!(matches!(forms_rx.try_recv().unwrap(), PendingJob::Read(g) if g == sse_gen));
    assert!(
        ui.forms_locked(),
        "forms dock must stay locked until SessionForms(sse_gen) delivers the concurrent form"
    );

    out.try_send(Result::SessionForms(Some(vec![frm_2]), sse_gen))
        .unwrap();
    out.try_send(Result::GlobalForms(
        FormsSnapshot::complete(vec![]),
        sse_gen,
    ))
    .unwrap();
    ui.poll();
    assert!(!ui.forms_locked());
    assert_eq!(ui.forms.len(), 1);
    assert_eq!(ui.forms[0].id, "frm_2");
    assert_eq!(ui.selected, "frm_2");
    assert!(sf_rx.try_recv().is_err());
    assert!(forms_rx.try_recv().is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn form_reply_sse_race_avoids_duplicate_workspace_sweep_end_to_end() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = bounded::<()>(32);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = Ui::new(super::start(http.backend.clone(), wake));
        ui.online = true;

        let form_json = json!({
            "id": "frm_bench",
            "sessionID": "session",
            "title": "Confirm",
            "fields": [{"key": "ok", "type": "boolean", "required": true}]
        });

        // Initial hydration until ui.idle().
        let (mut got_session, mut got_perm, mut got_form, mut got_pending) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_pending {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":0,"idle":1}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, json!({"data":[form_json]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees":[{"directory":"/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_pending = true;
                req.reply(
                    200,
                    json!({
                        "supported": true,
                        "directories": [{
                            "directory": "/private",
                            "status": "ok",
                            "locations": [{
                                "location": {"directory": "/private"},
                                "permissions": [],
                                "forms": []
                            }]
                        }]
                    }),
                )
                .await;
            } else {
                panic!("unexpected hydration request: {}", req.header);
            }
        }
        while !ui.known || !ui.pending_known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let model_req = http.accept().await;
        model_req.reply(200, json!({"data":[]})).await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.forms.len(), 1);
        assert_eq!(ui.forms[0].id, "frm_bench");

        ui.drafts
            .get_mut(&("frm_bench".into(), "ok".into()))
            .unwrap()
            .choice = Some("true".into());

        // Submit reply, answer pre-POST schema revalidation GET, hold POST so SSE beats HTTP 200.
        ui.answer_form("frm_bench");
        let post_req = loop {
            let req = http.accept().await;
            if req.header.starts_with(
                "POST /workspaces/owned/instance/api/session/session/form/frm_bench/reply ",
            ) {
                break req;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                req.reply(200, json!({"data":[form_json]})).await;
            } else {
                panic!("unexpected pre-POST request: {}", req.header);
            }
        };
        ui.resolve_request(true, "frm_bench");
        post_req.reply(200, json!({"ok": true})).await;

        // Wait for ActFormOutcome(Ok) to dispatch the single post-reply SessionForms + GlobalForms sweep.
        while ui.forms_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }

        let mut session_form_gets = 0usize;
        let mut worktrees_gets = 0usize;
        let mut pending_requests_gets = 0usize;
        while session_form_gets < 1 || worktrees_gets < 1 || pending_requests_gets < 1 {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                session_form_gets += 1;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                worktrees_gets += 1;
                req.reply(200, json!({"worktrees":[{"directory":"/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                pending_requests_gets += 1;
                req.reply(
                    200,
                    json!({
                        "supported": true,
                        "directories": [{
                            "directory": "/private",
                            "status": "ok",
                            "locations": [{
                                "location": {"directory": "/private"},
                                "permissions": [],
                                "forms": []
                            }]
                        }]
                    }),
                )
                .await;
            } else {
                panic!("unexpected post-reply request: {}", req.header);
            }
        }

        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        http.quiet().await;
        assert_eq!(session_form_gets, 1, "expected exactly 1 SessionForms GET");
        assert_eq!(worktrees_gets, 1, "expected exactly 1 worktrees GET");
        assert_eq!(
            pending_requests_gets, 1,
            "expected exactly 1 pending-requests GET"
        );
        assert!(ui.forms.is_empty());
        assert!(!ui.forms_locked());
        assert!(ui.idle());
    });
}
