use crate::agent_api::{self, Form};
#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn incomplete_global_form_scan_retains_global_form_and_draft_until_scanned_clean() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::super::Ui::new(super::super::start(http.backend.clone(), wake));
        ui.online = true;

        let global_form_json = json!({
            "id": "frm_global_auth",
            "sessionID": "global",
            "title": "MCP Auth",
            "fields": [
                {"key": "auth", "title": "Authorize", "type": "external", "url": "https://example.com/auth"},
                {"key": "note", "title": "Note", "type": "string"}
            ]
        });

        // Pass 1: pending-requests returns status:"ok" with a project-owned global form.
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
                req.reply(200, json!({"data":[]})).await;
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
                                "forms": [global_form_json]
                            }]
                        }]
                    }),
                )
                .await;
            } else {
                panic!("unexpected pass-1 request: {}", req.header);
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
        assert_eq!(ui.forms[0].id, "frm_global_auth");

        // User acknowledges external link and types into the global form draft.
        ui.drafts
            .get_mut(&("frm_global_auth".into(), "auth".into()))
            .unwrap()
            .toggle_external_acknowledged();
        ui.drafts
            .get_mut(&("frm_global_auth".into(), "note".into()))
            .unwrap()
            .choose("keep-my-draft");

        // Pass 2: refresh hits pending-requests status:"error" (e.g. directory changed/unavailable).
        ui.refresh_forms();
        let (mut got_form, mut got_pending) = (false, false);
        while !got_form || !got_pending {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, json!({"data":[]})).await;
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
                            "status": "error",
                            "reason": "changed"
                        }]
                    }),
                )
                .await;
            } else {
                panic!("unexpected pass-2 request: {}", req.header);
            }
        }
        while ui.forms_lane.reading || ui.session_forms_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(
            ui.forms.len(),
            1,
            "incomplete pending-requests scan must retain existing global form"
        );
        assert_eq!(ui.forms[0].id, "frm_global_auth");
        assert!(
            ui.drafts
                .get(&("frm_global_auth".into(), "auth".into()))
                .unwrap()
                .external_acknowledged,
            "global form acknowledgement draft must survive incomplete scan"
        );
        assert_eq!(
            ui.drafts
                .get(&("frm_global_auth".into(), "note".into()))
                .unwrap()
                .edit
                .text,
            "keep-my-draft",
            "global form text draft must survive incomplete scan"
        );

        // Pass 3: worktree read fails (500) and unscoped /api/form scans a different directory.
        ui.refresh_forms();
        let (mut got_form, mut got_unscoped) = (false, false);
        while !got_form || !got_unscoped {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(500, json!({"error":"worktrees unavailable"}))
                    .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/form ")
            {
                got_unscoped = true;
                req.reply(200, json!({"location":{"directory":"/other"},"data":[]}))
                    .await;
            } else {
                panic!("unexpected pass-3 request: {}", req.header);
            }
        }
        while ui.forms_lane.reading || ui.session_forms_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(
            ui.forms.len(),
            1,
            "failed worktree list must retain global forms in unscanned directories"
        );
        assert_eq!(
            ui.drafts
                .get(&("frm_global_auth".into(), "note".into()))
                .unwrap()
                .edit
                .text,
            "keep-my-draft"
        );

        // Pass 4: authoritative status:"ok" with empty forms for /private clears form and draft.
        ui.refresh_forms();
        let (mut got_form, mut got_pending) = (false, false);
        while !got_form || !got_pending {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, json!({"data":[]})).await;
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
                panic!("unexpected pass-4 request: {}", req.header);
            }
        }
        while ui.forms_lane.reading || ui.session_forms_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(
            ui.forms.is_empty(),
            "authoritative empty scan of /private must clear settled global form"
        );
        assert!(
            !ui.drafts
                .contains_key(&("frm_global_auth".into(), "note".into())),
            "draft must be pruned once global form is confirmed gone"
        );
    });
}

#[test]
fn incomplete_global_forms_snapshot_schedules_bounded_followups_until_complete() {
    let (jobs, _incoming) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
    let (out, results) = super::super::bounded(4);
    let (forms_tx, forms_rx) = super::super::bounded(1);
    let (mut_tx, mut_rx) = super::super::bounded(1);
    let mut handle = super::super::Handle::test(jobs, stop, results);
    handle.forms = forms_tx;
    handle.form_mutations = Some(mut_tx);
    let mut ui = super::super::Ui::new(handle);
    ui.online = true;
    let generation = ui.forms_lane.generation;
    assert!(
        matches!(forms_rx.try_recv(), Ok(super::super::PendingJob::Read(g)) if g == generation),
        "Ui::new must dispatch the initial forms scan"
    );

    // 1. Simulate 10 partial passes covering 16 new directories each (160 directories total),
    //    proving the coverage-based scheduler does not stop prematurely at 8 retries and reaches
    //    directory 155 on pass 10.
    let mut clock = 10.0;
    let mut tx = rune::Tx::default();
    for pass in 0..10usize {
        let start = pass * 16;
        let scanned: Vec<String> = (start..start + 16)
            .map(|i| {
                if i == 0 {
                    "/repo".to_string()
                } else {
                    format!("/repo/.wt/{i}")
                }
            })
            .collect();
        // First 6 passes fail (zero scanned directories, 16 attempted directories each), proving
        // traversal progress does not stall before healthy worktrees are reached on passes 6..10.
        let (scanned_dirs, attempted_dirs) = if pass < 6 {
            (Vec::new(), scanned)
        } else {
            (scanned, Vec::new())
        };
        let forms = if pass == 9 {
            vec![Form {
                id: "form_155".into(),
                title: "Deep form".into(),
                fields: vec![],
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::Global(Some(agent_api::FormLocation {
                    directory: "/repo/.wt/155".into(),
                    workspace_id: None,
                })),
            }]
        } else {
            Vec::new()
        };
        out.try_send(super::super::Result::Forms(
            Some(agent_api::FormsSnapshot {
                forms,
                global_complete: false,
                scanned_global_directories: scanned_dirs,
                scanned_unscoped_global: false,
                scanned_other_sessions: Vec::new(),
                attempted_global_directories: attempted_dirs,
                external_item_directories: Vec::new(),
                external_permissions: Vec::new(),
                external_permissions_known: true,
                external_permissions_complete: false,
            }),
            generation,
        ))
        .unwrap();
        assert!(ui.poll());
        assert!(!ui.forms_lane.reading);
        assert!(
            ui.forms_followup_pending,
            "pass {pass} made forward coverage progress and must schedule follow-up"
        );
        if pass < 9 {
            ui.poll_forms_followup(clock, &mut tx);
            assert!(forms_rx.try_recv().is_err());
            clock += 0.6;
            ui.poll_forms_followup(clock, &mut tx);
            assert!(
                matches!(forms_rx.try_recv(), Ok(super::super::PendingJob::Read(g)) if g == generation),
                "follow-up {} must dispatch after progress delay",
                pass + 1
            );
            clock += 1.0;
        }
    }
    assert!(
        ui.forms.iter().any(|f| f.id == "form_155"),
        "scheduler must reach pass 10 (directory 155) across 160 directories"
    );

    // 2. While a background forms read is in flight (even with forms read channel occupied),
    //    Cancel/Answer dispatches immediately on dedicated `form_mutations` and fences stale reads.
    ui.poll_forms_followup(clock, &mut tx);
    clock += 0.6;
    ui.poll_forms_followup(clock, &mut tx);
    assert!(ui.forms_lane.reading);
    let stale_gen = ui.forms_lane.generation;
    ui.act(agent_api::Action::Cancel(
        "form_155".into(),
        agent_api::FormOwner::Global(None),
    ));
    assert!(
        ui.forms_lane.busy,
        "form mutation must dispatch immediately without waiting behind in-flight background read"
    );
    assert!(matches!(
        mut_rx.try_recv(),
        Ok(super::super::PendingJob::Act(agent_api::Action::Cancel(id, _), g))
            if id == "form_155" && g > stale_gen
    ));
    let active_gen = ui.forms_lane.generation;
    // Superseded background read completing must release `forms_lane.reading` while keeping the
    // active mutation busy and discarding the stale payload.
    out.try_send(super::super::Result::Forms(
        Some(agent_api::FormsSnapshot {
            forms: Vec::new(),
            global_complete: true,
            scanned_global_directories: Vec::new(),
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: Vec::new(),
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        stale_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.forms_lane.busy);
    assert!(!ui.forms_lane.reading);
    assert!(
        ui.forms.iter().any(|f| f.id == "form_155"),
        "stale read payload must be ignored while mutation is active"
    );

    // 3. Confirmed Ok outcome unlocks UI immediately (clearing busy/locked/navigation and settling
    //    `form_155`) and schedules separate background reconciliation on `handle.forms` without
    //    waiting 50s for a full workspace scan.
    let _ = forms_rx.try_recv();
    out.try_send(super::super::Result::ActFormOutcome(
        agent_api::FormReplyOutcome::Ok,
        active_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.forms_mutating());
    assert!(!ui.forms_locked());
    assert!(!ui.navigation_blocked());
    assert!(
        !ui.forms.iter().any(|f| f.id == "form_155"),
        "confirmed Ok must immediately remove the settled form"
    );
    assert!(
        matches!(forms_rx.try_recv(), Ok(super::super::PendingJob::Read(g)) if g == active_gen),
        "confirmed Ok must trigger separate background reconciliation read"
    );
    out.try_send(super::super::Result::Forms(
        Some(agent_api::FormsSnapshot {
            forms: Vec::new(),
            global_complete: true,
            scanned_global_directories: Vec::new(),
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: Vec::new(),
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        active_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.forms_lane.reading);
    assert!(!ui.forms_followup_pending);
    assert_eq!(ui.forms_followup_attempts, 0);
    ui.poll_forms_followup(clock + 100.0, &mut tx);
    assert!(forms_rx.try_recv().is_err());

    // 4. Superseded reconciliation read (SSE bumps generation while `reconciling` is true and a
    //    reconciliation `Result::Forms` is in flight) must release `reading` and immediately
    //    dispatch the trailing reconciliation read instead of permanently deadlocking Forms.
    ui.forms_lane.reconciling = true;
    ui.refresh_forms();
    let first_reconcile_gen = match forms_rx.try_recv().unwrap() {
        super::super::PendingJob::Read(g) => g,
        _ => panic!("expected reconciliation read"),
    };
    assert!(ui.forms_lane.reading);
    assert!(ui.forms_locked());
    // SSE hint arrives mid-reconciliation, bumping generation and setting trailing = true.
    ui.refresh_forms();
    let second_reconcile_gen = ui.forms_lane.generation;
    assert!(second_reconcile_gen > first_reconcile_gen);
    assert!(ui.forms_lane.trailing);
    // Stale first reconciliation read completes -> must release `reading` and dispatch second read.
    out.try_send(super::super::Result::Forms(
        Some(agent_api::FormsSnapshot::complete(Vec::new())),
        first_reconcile_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(
        matches!(forms_rx.try_recv(), Ok(super::super::PendingJob::Read(g)) if g == second_reconcile_gen),
        "superseded reconciliation read must release lane and dispatch trailing read"
    );
    out.try_send(super::super::Result::Forms(
        Some(agent_api::FormsSnapshot::complete(Vec::new())),
        second_reconcile_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.forms_lane.reading);
    assert!(!ui.forms_lane.reconciling);
    assert!(!ui.forms_locked());

    // 5. Newly arrived session Forms publish and unlock immediately on the independent
    //    `session_forms` lane even while a slow global sweep stays stalled on `handle.forms`.
    let (sf_tx, sf_rx) = super::super::bounded::<u64>(1);
    ui.handle.session_forms = Some(sf_tx);
    ui.refresh_forms();
    let stall_gen = ui.forms_lane.generation;
    assert_eq!(sf_rx.try_recv().ok(), Some(stall_gen));
    assert!(matches!(forms_rx.try_recv(), Ok(super::super::PendingJob::Read(g)) if g == stall_gen));
    assert!(ui.forms_lane.reading);
    assert!(ui.session_forms_reading);
    // While `handle.forms` is STILL occupied with the slow global sweep, an SSE hint triggers
    // a fresh `session_forms` read that completes immediately and makes the new session Form
    // visible and actionable without waiting for the stalled global sweep!
    out.try_send(super::super::Result::SessionForms(
        Some(Vec::new()),
        stall_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.session_forms_reading);
    assert!(ui.forms_lane.reading);
    ui.refresh_forms();
    let arrived_gen = ui.forms_lane.generation;
    assert!(arrived_gen > stall_gen);
    assert_eq!(
        sf_rx.try_recv().ok(),
        Some(arrived_gen),
        "session_forms read must dispatch immediately even while global sweep is stalled"
    );
    out.try_send(super::super::Result::SessionForms(
        Some(vec![Form {
            id: "form_urgent_session".into(),
            title: "Urgent session form".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: agent_api::FormOwner::Session,
        }]),
        arrived_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.forms.iter().any(|f| f.id == "form_urgent_session"));
    assert!(
        !ui.forms_locked(),
        "newly arrived session Form must be actionable immediately while global sweep is still stalled"
    );
    assert!(ui.forms_lane.reading);
}
