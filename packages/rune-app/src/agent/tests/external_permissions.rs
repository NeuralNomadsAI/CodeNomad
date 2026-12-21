#[cfg(not(target_arch = "wasm32"))]
use serde_json::json;

#[test]
fn external_permission_reconcile_merges_target_session_and_locks_when_owner_read_fails() {
    use crate::agent_api::{FormsSnapshot, Permission};
    let (jobs, _jobs_rx) = super::super::bounded(8);
    let (permissions, perm_rx) = super::super::bounded(8);
    let (forms, _form_rx) = super::super::bounded(8);
    let (catalog, _catalog_rx) = super::super::bounded(8);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut ui = super::super::Ui::new(super::super::Handle {
        connection: None,
        workspace_id: None,
        session_id: "ses_active".into(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms,
        catalog,
        stop,
        results,
    });
    ui.test_mark_ready();
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    while perm_rx.try_recv().is_ok() {}

    let mk_perm = |id: &str, sid: &str| Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec!["git status".into()],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    };
    let perm_own = mk_perm("perm_own", "ses_active");
    let perm_b1 = mk_perm("perm_b1", "ses_b");
    let perm_b2 = mk_perm("perm_b2", "ses_b");
    let perm_c1 = mk_perm("perm_c1", "ses_c");

    ui.apply_permissions(Some(vec![perm_own.clone()]));
    ui.apply_forms(
        Some(FormsSnapshot {
            forms: vec![],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![perm_b1.clone(), perm_c1.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    while perm_rx.try_recv().is_ok() {}

    assert!(ui.reply_permission("perm_b1".into(), "once"));
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };

    // Owning-session read fails after a failed external permission reply: dock stays locked.
    let rev_before = ui.external_requests_rev;
    out.try_send(super::super::Result::ActPermission(
        false,
        Some(("perm_b1".into(), "ses_b".into(), None)),
        Some(vec![perm_own.clone()]),
        act_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.permissions_lane.reconciling);
    assert!(ui.permissions_locked());

    // An own-session permissions read must not prematurely unlock external reconciliation.
    out.try_send(super::super::Result::Permissions(
        Some(vec![perm_own.clone()]),
        act_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(
        ui.permissions_lane.reconciling,
        "own-session read must not clear pending external permission reconciliation"
    );
    assert!(ui.permissions_locked());

    // Recovery retries with ReadSession("ses_b") carrying both active and target snapshots.
    let mut tx = rune::Tx::default();
    ui.poll_recovery_reads(10.0, &mut tx);
    ui.poll_recovery_reads(11.1, &mut tx);
    let retry_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected targeted ReadSession for ses_b"),
    };
    out.try_send(super::super::Result::ExternalSessionPermissions(
        "ses_b".into(),
        Some(vec![perm_own.clone()]),
        Some(vec![perm_b2.clone()]),
        retry_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.permissions_lane.reconciling);
    assert!(!ui.permissions_locked());
    assert!(
        ui.external_requests_rev > rev_before,
        "external permission merge must bump external_requests_rev for sidebar badges"
    );
    let ids: Vec<&str> = ui.permissions.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["perm_own", "perm_c1", "perm_b2"]);
}

#[test]
fn external_permission_reconcile_handles_own_session_events_and_reject_while_unknown() {
    use crate::agent_api::{FormsSnapshot, Permission};
    let (jobs, _jobs_rx) = super::super::bounded(8);
    let (permissions, perm_rx) = super::super::bounded(8);
    let (forms, _form_rx) = super::super::bounded(8);
    let (catalog, _catalog_rx) = super::super::bounded(8);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(16);
    let mut ui = super::super::Ui::new(super::super::Handle {
        connection: None,
        workspace_id: None,
        session_id: "ses_active".into(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms,
        catalog,
        stop,
        results,
    });
    ui.test_mark_ready();
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    while perm_rx.try_recv().is_ok() {}

    let mk_perm = |id: &str, sid: &str| Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec!["git status".into()],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    };
    let perm_own_old = mk_perm("perm_own_old", "ses_active");
    let perm_own_new = mk_perm("perm_own_new", "ses_active");
    let perm_ext = mk_perm("perm_ext", "ses_b");

    ui.apply_permissions(Some(vec![perm_own_old.clone()]));
    ui.apply_forms(
        Some(FormsSnapshot {
            forms: vec![],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![perm_ext.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    while perm_rx.try_recv().is_ok() {}

    // 1. Own-session permission resolved elsewhere AND a new own permission arrives while
    //    external reconciliation is active (`known == true`).
    assert!(ui.reply_permission("perm_ext".into(), "once"));
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    // SSE resolves `perm_own_old` and announces `perm_own_new` while ActPermission is in flight.
    ui.resolve_request(false, "perm_own_old");
    ui.notice_request(false, "perm_own_new".into());
    out.try_send(super::super::Result::ActPermission(
        false,
        Some(("perm_ext".into(), "ses_b".into(), None)),
        Some(vec![perm_own_old.clone()]),
        act_gen,
    ))
    .unwrap();
    ui.poll();
    let read_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected trailing ReadSession carrying both active and target snapshots"),
    };
    out.try_send(super::super::Result::ExternalSessionPermissions(
        "ses_b".into(),
        Some(vec![perm_own_new.clone()]),
        Some(vec![perm_ext.clone()]),
        read_gen,
    ))
    .unwrap();
    ui.poll();
    assert!(!ui.permissions_lane.reconciling);
    let ids: Vec<&str> = ui.permissions.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["perm_own_new", "perm_ext"],
        "own-session permission additions and resolutions must be applied during external reconciliation"
    );

    // 2. Rejecting an external permission while `known == false` (after a failed active read)
    //    must preserve `read_failed` and keep retrying active reads when `own_permissions` is None.
    let failed_gen = ui.permissions_lane.generation;
    out.try_send(super::super::Result::Permissions(None, failed_gen))
        .unwrap();
    ui.poll();
    assert!(!ui.permissions_lane.known);
    assert!(ui.permissions_lane.read_failed);

    assert!(ui.reply_permission("perm_ext".into(), "reject"));
    let reject_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected external reject act"),
    };
    out.try_send(super::super::Result::ActPermission(
        true,
        Some(("perm_ext".into(), "ses_b".into(), Some(vec![]))),
        None,
        reject_gen,
    ))
    .unwrap();
    ui.poll();
    assert!(!ui.permissions_lane.reconciling);
    assert!(!ui.permissions_lane.known);
    assert!(
        ui.permissions_lane.read_failed,
        "external reject with failed active read must keep read_failed so active recovery retries"
    );
    let mut tx = rune::Tx::default();
    ui.poll_recovery_reads(20.0, &mut tx);
    ui.poll_recovery_reads(21.1, &mut tx);
    let recover_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Read(g) => g,
        _ => panic!("expected passive active-session PendingJob::Read retry"),
    };
    out.try_send(super::super::Result::Permissions(Some(vec![]), recover_gen))
        .unwrap();
    ui.poll();
    assert!(ui.permissions_lane.known);
    assert!(!ui.permissions_lane.read_failed);
    assert!(!ui.permissions_locked());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn external_permission_worker_calls_permissions_snapshot_for_and_retires_404_session() {
    use crate::agent_api::{FormsSnapshot, Permission};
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
                                "forms": []
                            }]
                        }]
                    }),
                )
                .await;
            } else {
                req.reply(200, json!({"data":[]})).await;
            }
        }
        while !ui.known || ui.permissions_locked() || ui.forms_locked() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }

        let perm_gone = Permission {
            id: "perm_gone".into(),
            session_id: "ses_deleted".into(),
            action: "bash".into(),
            resources: vec!["echo hi".into()],
            message: String::new(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            tool: None,
            diff: None,
            detail: None,
            review_v2: false,
        };
        ui.apply_forms(
            Some(FormsSnapshot {
                forms: vec![],
                global_complete: true,
                scanned_global_directories: vec![],
                scanned_unscoped_global: false,
                scanned_other_sessions: vec![],
                attempted_global_directories: vec![],
                external_item_directories: vec![],
                external_permissions: vec![perm_gone],
                external_permissions_known: true,
                external_permissions_complete: true,
            }),
            None,
        );

        assert!(ui.reply_permission("perm_gone".into(), "reject"));

        let (mut saw_post, mut saw_active_get, mut saw_target_get) = (false, false, false);
        while !saw_post || !saw_active_get || !saw_target_get {
            let req = http.accept().await;
            if req.header.starts_with(
                "POST /workspaces/owned/instance/api/session/ses_deleted/permission/perm_gone/reply ",
            ) {
                saw_post = true;
                req.reply(404, json!({"error":"session deleted"})).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                saw_active_get = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/ses_deleted/permission ")
            {
                saw_target_get = true;
                req.reply(404, json!({"error":"session deleted"})).await;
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
                req.reply(200, json!({"data":[]})).await;
            }
        }
        while ui.permissions_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(
            saw_target_get,
            "worker must call permissions_snapshot_for on target session"
        );
        assert!(
            !ui.permissions_lane.reconciling,
            "HTTP 404 on deleted external session must confirm absent and clear reconciling"
        );
        assert!(!ui.permissions_locked());
        assert!(ui.permissions.is_empty());
    });
}
