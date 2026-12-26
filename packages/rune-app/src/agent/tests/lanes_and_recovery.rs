use crate::agent_api::{self, Form};

#[test]
fn lane_errors_are_isolated_across_model_pending_catalog_and_stop() {
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut ui = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    ui.online = true;
    let ok_session = || agent_api::Snapshot {
        models: None,
        current: None,
        agent: None,
        directory: Some("/repo".into()),
        is_child: false,
        session_known: true,
        root_directory: Some("/repo".into()),
        usage: None,
        running: false,
        permissions: None,
        forms: None,
    };

    // Permission action fails -> error is set.
    let perm_gen = ui.permissions_lane.generation;
    let form_gen = ui.forms_lane.generation;
    assert!(
        out.try_send(super::super::Result::ActPermission(
            false,
            None,
            Some(vec![]),
            perm_gen
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.error);

    // Unrelated successful model, form, and stop actions must NOT clear permissions error.
    assert!(
        out.try_send(super::super::Result::Act(true, ok_session(), None, 0))
            .is_ok()
    );
    assert!(
        out.try_send(super::super::Result::ActForm(
            crate::agent_api::FormReplyOutcome::Ok,
            None,
            Some(crate::agent_api::FormsSnapshot::complete(vec![])),
            form_gen
        ))
        .is_ok()
    );
    assert!(out.try_send(super::super::Result::Stop(true)).is_ok());
    assert!(ui.poll());
    assert!(
        ui.error,
        "unrelated model/form/stop successes must not mask a failed permission action"
    );

    // Succeeding on the permissions lane clears permissions error.
    let perm_gen = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::super::Result::ActPermission(
            true,
            None,
            Some(vec![]),
            perm_gen
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(!ui.error);

    // Reverse: failed model action must NOT be cleared by succeeding permission/form actions.
    assert!(
        out.try_send(super::super::Result::Act(false, ok_session(), None, 0))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.error);
    let perm_gen = ui.permissions_lane.generation;
    let form_gen = ui.forms_lane.generation;
    assert!(
        out.try_send(super::super::Result::ActPermission(
            true,
            None,
            Some(vec![]),
            perm_gen
        ))
        .is_ok()
    );
    assert!(
        out.try_send(super::super::Result::ActForm(
            crate::agent_api::FormReplyOutcome::Ok,
            None,
            Some(crate::agent_api::FormsSnapshot::complete(vec![])),
            form_gen
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(
        ui.error,
        "permission/form success must not mask a failed model action"
    );

    // Catalog failure stays visible until catalog succeeds or refresh_controls resets all lanes.
    assert!(
        out.try_send(super::super::Result::Act(
            true,
            ok_session(),
            Some("/repo".into()),
            0
        ))
        .is_ok()
    );
    assert!(ui.poll());
    ui.refresh_catalog("/repo".into());
    let catalog_gen = ui.catalog_generation;
    assert!(
        out.try_send(super::super::Result::Catalog(
            None,
            "/repo".into(),
            catalog_gen
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.error);
    assert!(
        out.try_send(super::super::Result::Catalog(
            Some(vec![]),
            "/repo".into(),
            catalog_gen
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(!ui.error);
}

#[test]
fn permission_events_never_invalidate_or_starve_in_flight_forms_read() {
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (permissions, perm_rx) = super::super::bounded(4);
    let (forms, form_rx) = super::super::bounded(4);
    let (catalog, _catalog_rx) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut agent = super::super::Ui::new(super::super::Handle {
        connection: None,
        workspace_id: None,
        session_id: String::new(),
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
    agent.online = true;
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(super::super::PendingJob::Read(1))
    ));
    assert!(matches!(
        form_rx.try_recv(),
        Ok(super::super::PendingJob::Read(1))
    ));
    let initial_form_gen = agent.forms_lane.generation;

    let mut s = crate::init();
    s.agent = Some(agent);
    let (events, inbox) = super::super::bounded(8);
    s.incoming = Some(inbox);

    // Burst of permission SSE events arrives while GET /form (gen 1) is still in flight.
    events
        .try_send(crate::transport::Event::Workspace(
            codenomad_client::transport::WorkspaceEvent::SessionRequest {
                form: false,
                id: "perm_1".into(),
            },
        ))
        .unwrap();
    events
        .try_send(crate::transport::Event::AgentControl(
            codenomad_client::transport::AgentLane::Permissions,
        ))
        .unwrap();
    events
        .try_send(crate::transport::Event::Workspace(
            codenomad_client::transport::WorkspaceEvent::SessionRequestResolved {
                form: false,
                id: "perm_1".into(),
            },
        ))
        .unwrap();
    assert!(crate::poll_chat(&mut s, 8));
    let agent = s.agent.as_ref().unwrap();
    assert_eq!(
        agent.forms_lane.generation, initial_form_gen,
        "permission events must never bump or invalidate the forms lane"
    );
    assert!(
        !agent.forms_lane.trailing,
        "permission events must not queue redundant form reads"
    );
    assert!(
        agent.permissions_lane.generation > 1,
        "permission events must still advance the permissions lane"
    );

    // The slow initial GET /form response returns and unlocks forms immediately.
    out.try_send(super::super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![Form {
            id: "form_1".into(),
            title: "Question".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
        }])),
        initial_form_gen,
    ))
    .unwrap();
    assert!(crate::poll_chat(&mut s, 8));
    let agent = s.agent.as_ref().unwrap();
    assert!(agent.forms_lane.known);
    assert!(!agent.forms_locked());
    assert_eq!(agent.forms.len(), 1);
    assert_eq!(agent.forms[0].id, "form_1");
    assert!(
        form_rx.try_recv().is_err(),
        "no extra GET /form may be dispatched from permission traffic"
    );

    // Symmetric check: form events must not bump the permissions lane generation.
    let perm_gen_before = agent.permissions_lane.generation;
    events
        .try_send(crate::transport::Event::AgentControl(
            codenomad_client::transport::AgentLane::Forms,
        ))
        .unwrap();
    assert!(crate::poll_chat(&mut s, 8));
    let agent = s.agent.as_ref().unwrap();
    assert_eq!(agent.permissions_lane.generation, perm_gen_before);
    assert!(agent.forms_lane.generation > initial_form_gen);
}

#[test]
fn transient_session_refresh_failure_keeps_known_session_sendable_and_retries_unknown_or_reconciling()
 {
    let (jobs_tx, jobs_rx) = super::super::bounded(4);
    let (perm_tx, perm_rx) = super::super::bounded(4);
    let (forms_tx, forms_rx) = super::super::bounded(4);
    let (cat_tx, _cat_rx) = super::super::bounded(4);
    let (stop_tx, _stop_rx) = super::super::bounded(4);
    let (out, results) = super::super::bounded(8);
    let handle = super::super::Handle {
        connection: None,
        workspace_id: None,
        session_id: "ses_live".into(),
        jobs: jobs_tx,
        permissions: perm_tx,
        permission_mutations: None,
        form_mutations: None,
        session_forms: None,
        forms: forms_tx,
        catalog: cat_tx,
        stop: stop_tx,
        results,
    };
    let mut ui = super::super::Ui::new(handle);
    ui.online = true;
    while jobs_rx.try_recv().is_ok() {}
    while perm_rx.try_recv().is_ok() {}
    while forms_rx.try_recv().is_ok() {}
    ui.reading = false;
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;

    let mut tx = rune::Tx::default();

    // 1. Initial failed session read leaves `known == false` (`blocks_prompt == true`);
    //    `poll_recovery_reads` must automatically schedule and dispatch a read-only retry.
    out.try_send(super::super::Result::Session(
        super::super::Snapshot {
            models: None,
            current: None,
            agent: None,
            directory: None,
            root_directory: None,
            usage: None,
            is_child: false,
            session_known: false,
            running: false,
            permissions: None,
            forms: None,
        },
        None,
        false,
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.known);
    assert!(ui.blocks_prompt(false));

    ui.poll_recovery_reads(10.0, &mut tx);
    assert!(jobs_rx.try_recv().is_err());
    ui.poll_recovery_reads(11.1, &mut tx);
    assert!(
        matches!(jobs_rx.try_recv(), Ok(super::super::Job::Read(false, _))),
        "unknown session must schedule an automatic read-only retry"
    );

    // Recovery read succeeds and settles permissions/forms -> composer unblocks.
    out.try_send(super::super::Result::Session(
        super::super::Snapshot {
            models: None,
            current: None,
            agent: None,
            directory: Some("/repo".into()),
            root_directory: Some("/repo".into()),
            usage: None,
            is_child: false,
            session_known: true,
            running: false,
            permissions: None,
            forms: None,
        },
        Some("/repo".into()),
        false,
        0,
    ))
    .unwrap();
    out.try_send(super::super::Result::Permissions(
        Some(vec![]),
        ui.permissions_lane.generation,
    ))
    .unwrap();
    out.try_send(super::super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![])),
        ui.forms_lane.generation,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.known);
    assert_eq!(ui.directory.as_deref(), Some("/repo"));
    assert!(!ui.blocks_prompt(false));

    // 2. Subsequent transient failed GET /session/{id} (e.g. triggered by observe_running)
    //    must preserve `known == true` and `directory` so sending never gets wedged.
    ui.observe_running(true);
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::super::Job::Read(false, _))
    ));
    out.try_send(super::super::Result::Session(
        super::super::Snapshot {
            models: None,
            current: None,
            agent: None,
            directory: None,
            root_directory: None,
            usage: None,
            is_child: false,
            session_known: false,
            running: false,
            permissions: None,
            forms: None,
        },
        None,
        false,
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.known);
    assert_eq!(ui.directory.as_deref(), Some("/repo"));
    assert!(!ui.blocks_prompt(false));

    // 3. Failed post-reply permission reconciliation (`reconciling == true`) must stay locked
    //    immediately and automatically schedule a read-only PendingJob::Read retry without
    //    replaying the reply POST.
    ui.permissions = vec![super::super::Permission {
        id: "perm_retry".into(),
        session_id: "ses_live".into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    }];
    ui.reply_permission("perm_retry".into(), "once");
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::super::Result::ActPermission(
        false, None, None, act_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.permissions_lane.reconciling);
    assert!(ui.blocks_prompt(false));

    ui.poll_recovery_reads(20.0, &mut tx);
    assert!(perm_rx.try_recv().is_err());
    ui.poll_recovery_reads(21.1, &mut tx);
    let retry_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Read(g) => g,
        _ => panic!("expected read-only reconciliation retry, never a replayed Act"),
    };
    out.try_send(super::super::Result::Permissions(Some(vec![]), retry_gen))
        .unwrap();
    assert!(ui.poll());
    assert!(!ui.permissions_lane.reconciling);
    assert!(!ui.blocks_prompt(false));
}

#[test]
fn a_failed_read_shows_until_the_next_read_without_locking_or_hiding_action_errors() {
    let snapshot = |known| crate::agent_api::Snapshot {
        models: None,
        current: None,
        agent: None,
        directory: None,
        is_child: false,
        session_known: known,
        running: false,
        root_directory: None,
        usage: None,
        permissions: None,
        forms: None,
    };
    let (jobs, _jobs_rx) = super::super::bounded(8);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut ui = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    ui.online = true;

    // A passing permissions read failure (#1953): shown, retried on its own, locking nothing.
    let generation = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::super::Result::Permissions(Some(vec![]), generation))
            .is_ok()
    );
    ui.poll();
    assert!(
        out.try_send(super::super::Result::Permissions(None, generation))
            .is_ok()
    );
    ui.poll();
    assert!(ui.error, "a failed read shows the control error");
    assert!(ui.permissions_lane.read_failed);
    assert!(
        !ui.permissions_lane.reconciling,
        "a failed read is no pending action"
    );
    assert!(
        out.try_send(super::super::Result::Permissions(Some(vec![]), generation))
            .is_ok()
    );
    ui.poll();
    assert!(!ui.error, "the next successful read clears it");

    // A failed action stays shown after a successful read.
    assert!(
        out.try_send(super::super::Result::Act(false, snapshot(true), None, 0))
            .is_ok()
    );
    ui.poll();
    assert!(ui.error);
    assert!(
        out.try_send(super::super::Result::Session(
            snapshot(true),
            None,
            false,
            0
        ))
        .is_ok()
    );
    ui.poll();
    assert!(ui.error, "a read does not hide a failed action");
}

/// The stream is back but the first session read still fails: the lists it asked for are read with
/// the next one that answers, once.
#[test]
fn lists_lost_with_a_failed_session_read_are_read_with_the_next_one() {
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(4);
    let (catalog, reads) = super::super::bounded(4);
    let mut handle = super::super::Handle::test(jobs, stop, results);
    handle.catalog = catalog;
    let mut ui = super::super::Ui::new(handle);
    ui.catalog_directory = Some("/repo".into());
    let session = |known: bool| {
        let snapshot = agent_api::Snapshot {
            models: None,
            current: None,
            agent: None,
            directory: None,
            is_child: false,
            session_known: known,
            running: false,
            root_directory: None,
            usage: None,
            permissions: None,
            forms: None,
        };
        super::super::Result::Session(snapshot, known.then(|| "/repo".into()), !known, 0)
    };

    assert!(out.try_send(session(false)).is_ok());
    ui.poll();
    assert!(reads.try_recv().is_err());
    assert!(out.try_send(session(true)).is_ok());
    ui.poll();
    let Ok(super::super::CatalogJob::Models(folder, generation)) = reads.try_recv() else {
        panic!("the models are not read again");
    };

    let failed = super::super::Result::Catalog(None, folder, generation);
    assert!(out.try_send(failed).is_ok());
    ui.poll();
    assert!(out.try_send(session(true)).is_ok());
    ui.poll();
    assert!(reads.try_recv().is_err(), "a failure that repeats loops");
}

#[test]
fn bounded_one_full_channels_preserve_trailing_refreshes_and_verify_idle() {
    let (jobs, jobs_rx) = super::super::bounded(1);
    let (permissions, perm_rx) = super::super::bounded(1);
    let (forms, forms_rx) = super::super::bounded(1);
    let (catalog, catalog_rx) = super::super::bounded(2);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (_out, results) = super::super::bounded(8);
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
    ui.reading = false;
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.catalog_reading = false;
    while jobs_rx.try_recv().is_ok() {}
    while perm_rx.try_recv().is_ok() {}
    while forms_rx.try_recv().is_ok() {}
    while catalog_rx.try_recv().is_ok() {}

    // Full `handle.permissions` (e.g. a queued PermissionDetail) marks trailing instead of dropping.
    let (_cancel, cancelled) = super::super::bounded(1);
    ui.handle
        .permissions
        .try_send(super::super::PendingJob::PermissionDetail {
            target_session: None,
            id: "perm_1".into(),
            generation: 0,
            request_id: 1,
            cancelled,
        })
        .unwrap();
    ui.refresh_permissions();
    assert!(!ui.permissions_lane.reading);
    assert!(ui.permissions_lane.trailing);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(super::super::PendingJob::PermissionDetail { .. })
    ));
    ui.poll();
    assert!(ui.permissions_lane.reading);
    assert!(!ui.permissions_lane.trailing);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(super::super::PendingJob::Read(generation)) if generation == ui.permissions_lane.generation
    ));

    // Full `handle.jobs` (e.g. a queued VerifyIdle) marks session trailing instead of dropping.
    ui.handle
        .jobs
        .try_send(super::super::Job::VerifyIdle(
            "idle_1".into(),
            "/repo".into(),
        ))
        .unwrap();
    ui.refresh_session(true);
    assert!(!ui.reading);
    assert_eq!(ui.trailing, Some(true));
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::super::Job::VerifyIdle(..))
    ));
    ui.poll();
    assert!(ui.reading);
    assert!(ui.trailing.is_none());
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::super::Job::Read(true, _))
    ));

    // Full `handle.jobs` while dispatching VerifyIdle requeues instead of losing the check.
    ui.reading = false;
    ui.busy = false;
    ui.trailing = None;
    ui.attention.observe_session(true, Some("/repo"));
    ui.attention.execution(Some("exec_2".into()));
    ui.handle
        .jobs
        .try_send(super::super::Job::VerifyIdle(
            "exec_1".into(),
            "/repo".into(),
        ))
        .unwrap();
    ui.poll();
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::super::Job::VerifyIdle(id, _)) if id == "exec_1"
    ));
    ui.poll();
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::super::Job::VerifyIdle(id, dir)) if id == "exec_2" && dir == "/repo"
    ));

    // Full `handle.catalog` marks catalog_trailing instead of dropping model refresh.
    ui.handle
        .catalog
        .try_send(super::super::CatalogJob::Agents("/repo".into(), 0))
        .unwrap();
    ui.handle
        .catalog
        .try_send(super::super::CatalogJob::Providers("/repo".into(), 0))
        .unwrap();
    ui.refresh_catalog("/repo".into());
    assert!(!ui.catalog_reading);
    assert_eq!(ui.catalog_trailing.as_deref(), Some("/repo"));
    while catalog_rx.try_recv().is_ok() {}
    ui.poll();
    assert!(ui.catalog_reading);
    assert!(ui.catalog_trailing.is_none());
    assert!(matches!(
        catalog_rx.try_recv(),
        Ok(super::super::CatalogJob::Models(dir, _)) if dir == "/repo"
    ));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cancelled_permission_detail_wakes_worker_and_replays_trailing_read() {
    use crate::files::test_http::{Http, wait};
    use serde_json::json;
    use std::sync::Arc;

    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let worker = super::super::start(http.backend.clone(), wake);
        let (jobs, _jobs_rx) = super::super::bounded(1);
        let (forms, _forms_rx) = super::super::bounded(1);
        let (catalog, _catalog_rx) = super::super::bounded(2);
        let (stop, _stop_rx) = super::super::bounded(1);
        let mut ui = super::super::Ui::new(super::super::Handle {
            connection: worker.connection,
            workspace_id: worker.workspace_id,
            session_id: worker.session_id,
            jobs,
            permissions: worker.permissions,
            permission_mutations: None,
            form_mutations: None,
            session_forms: None,
            forms,
            catalog,
            stop,
            results: worker.results,
        });
        ui.test_mark_ready();
        ui.reading = false;
        ui.forms_lane.reading = false;
        ui.catalog_reading = false;

        let initial = http.accept().await;
        assert!(
            initial
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        initial.reply(200, json!({"data": []})).await;
        while ui.permissions_lane.reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        while wake_rx.try_recv().is_ok() {}

        // 1. Pre-cancelled PermissionDetail wakes the worker without touching HTTP and lets
        //    poll() replay a trailing Read.
        let (cancel_pre, cancelled_pre) = super::super::bounded::<()>(1);
        drop(cancel_pre);
        assert!(cancelled_pre.is_closed());
        ui.permissions_lane.trailing = true;
        ui.handle
            .permissions
            .try_send(super::super::PendingJob::PermissionDetail {
                target_session: None,
                id: "perm_pre".into(),
                generation: ui.permissions_lane.generation,
                request_id: 1,
                cancelled: cancelled_pre,
            })
            .unwrap();
        wait(wake_rx.recv()).await.unwrap();
        assert!(ui.handle.results.try_recv().is_err());
        ui.poll();
        assert!(ui.permissions_lane.reading);
        assert!(!ui.permissions_lane.trailing);
        let replayed = http.accept().await;
        assert!(
            replayed
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        replayed.reply(200, json!({"data": []})).await;
        while ui.permissions_lane.reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        while wake_rx.try_recv().is_ok() {}

        // 2. In-flight PermissionDetail cancelled mid-request wakes promptly without a reply
        //    and lets poll() replay a trailing Read.
        let (cancel_live, cancelled_live) = super::super::bounded::<()>(1);
        ui.handle
            .permissions
            .try_send(super::super::PendingJob::PermissionDetail {
                target_session: None,
                id: "perm_live".into(),
                generation: ui.permissions_lane.generation,
                request_id: 2,
                cancelled: cancelled_live,
            })
            .unwrap();
        let held_detail = http.accept().await;
        assert!(held_detail.header.starts_with(
            "GET /workspaces/owned/instance/api/session/session/permission/perm_live "
        ));
        ui.permissions_lane.trailing = true;
        drop(cancel_live);
        wait(wake_rx.recv()).await.unwrap();
        assert!(ui.handle.results.try_recv().is_err());
        ui.poll();
        assert!(ui.permissions_lane.reading);
        assert!(!ui.permissions_lane.trailing);
        let replayed_after_cancel = http.accept().await;
        assert!(
            replayed_after_cancel
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        replayed_after_cancel.reply(200, json!({"data": []})).await;
        while ui.permissions_lane.reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        drop(held_detail);
    });
}
