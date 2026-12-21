use crate::agent_api::{self, Form};

#[test]
fn mission_question_reveals_the_exact_session_form_after_the_queue_loads() {
    let (jobs, _incoming) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
    let (_out, results) = super::super::bounded(1);
    let mut dock = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    let form = |id: &str, owner| Form {
        id: id.into(),
        title: "Question".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner,
    };
    dock.test_apply_forms(vec![form("older", Default::default())]);
    dock.dock_collapsed = true;
    let question = codenomad_client::missions::RequestIdentity {
        session_id: "worker".into(),
        id: "exact".into(),
        form: true,
    };
    dock.reveal_mission_question(question);
    assert_eq!(dock.selected, "older");
    dock.test_apply_forms(vec![
        form("older", Default::default()),
        form("exact", Default::default()),
    ]);
    assert_eq!(dock.selected, "exact");
    assert!(!dock.dock_collapsed);
}

#[test]
fn notifications_deliver_a_root_question_once_and_wait_for_an_idle_verification() {
    use crate::shell::notifications::{self, Target};
    let (jobs, incoming) = super::super::bounded(1);
    let (stop, _) = super::super::bounded(1);
    let (out, results) = super::super::bounded(1);
    let mut agent = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    agent.online = true;
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::super::Job::Read(true, 0))
    ));
    let snapshot = || agent_api::Snapshot {
        models: Some(vec![]),
        current: None,
        agent: None,
        directory: None,
        is_child: false,
        session_known: true,
        running: false,
        root_directory: Some("/project/worktree".into()),
        usage: None,
        permissions: Some(vec![]),
        forms: Some(vec![Form {
            id: "question".into(),
            title: "A question".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
            owner: Default::default(),
        }]),
    };
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.chat_title = "Private conversation".into();
    s.agent = Some(agent);
    let (events, inbox) = super::super::bounded(1);
    s.incoming = Some(inbox);
    s.notifications.record();
    let target = Target {
        tab: Some("tab-0".into()),
        backend_url: "http://127.0.0.1:9/".into(),
        server: None,
        occurrence: 0,
        workspace: "project".into(),
        session: "session".into(),
    };
    let mut runtime =
        rune::Runtime::new(s, crate::view, (960.0, 760.0), rune::Env::new(false, 1.0));
    runtime.frame(0.0);
    runtime.window_focus(false);
    runtime.frame(0.02);
    runtime.update(|s, _| {
        let mut foreign = target.clone();
        foreign.server = Some("other-server".into());
        assert!(matches!(crate::settings::system_notification(
            s, &foreign, crate::settings::notification_routing::Category::NeedsInput, false, "foreign"
        ), crate::settings::Delivery::Suppressed));
        assert!(events.try_send(crate::transport::Event::Workspace(
            codenomad_client::transport::WorkspaceEvent::SessionRequest { form: true, id: "question".into() }
        )).is_ok());
        assert!(crate::poll_chat(s, 8));
        for _ in 0..2 {
            assert!(out.try_send(super::super::Result::Read(snapshot(), false, 0)).is_ok());
            assert!(crate::poll_chat(s, 8));
            notifications::collect(s, |_| Some((target.clone(), "Private project".into())));
            let _ = incoming.try_recv();
        }
        assert_eq!(
            s.notifications.recorded(),
            &[(
                0,
                "Private project".into(),
                "Session “Private conversation” needs your answer".into()
            )]
        );
        assert!(events.try_send(crate::transport::Event::Workspace(
            codenomad_client::transport::WorkspaceEvent::SessionExecution { notice: Some("finished".into()) }
        )).is_ok());
        assert!(crate::poll_chat(s, 8));
        assert!(matches!(incoming.try_recv(), Ok(super::super::Job::Read(false, 0))));
        assert!(out.try_send(super::super::Result::Read(snapshot(), false, 0)).is_ok());
        assert!(crate::poll_chat(s, 8));
        assert!(matches!(
            incoming.try_recv(),
            Ok(super::super::Job::VerifyIdle(id, directory)) if id == "finished" && directory == "/project/worktree"
        ));
        notifications::collect(s, |_| Some((target.clone(), "Private project".into())));
        assert_eq!(s.notifications.recorded().len(), 1);
        assert!(out.try_send(super::super::Result::VerifiedIdle("finished".into(), true)).is_ok());
        assert!(crate::poll_chat(s, 8));
        notifications::collect(s, |_| Some((target, "Private project".into())));
        assert_eq!(
            s.notifications.recorded()[1].2,
            "Session “Private conversation” finished"
        );
    });
}

#[test]
fn notification_qualification_is_order_independent_and_never_replays_cached_requests() {
    use crate::shell::notifications::Category;
    let session_snap = || agent_api::Snapshot {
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
    let perm = |id: &str| agent_api::Permission {
        id: id.into(),
        session_id: String::new(),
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
    };

    // Order A: permissions succeed while forms fail BEFORE root session arrives.
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut ui = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    ui.online = true;
    let generation = ui.permissions_lane.generation;
    ui.attention.request(false, "perm_a".into());
    assert!(
        out.try_send(super::super::Result::Permissions(
            Some(vec![perm("perm_a")]),
            generation
        ))
        .is_ok()
    );
    assert!(
        out.try_send(super::super::Result::Forms(None, ui.forms_lane.generation))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(
        !ui.pending_known,
        "failed form read keeps aggregate pending_known false"
    );
    assert!(ui.permissions_lane.known);
    assert!(!ui.permissions_locked());
    assert!(ui.forms_locked());
    assert!(ui.attention.take_pending().is_empty());
    assert!(
        out.try_send(super::super::Result::Session(
            session_snap(),
            Some("/repo".into()),
            false,
            0
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert_eq!(
        ui.attention.take_pending(),
        vec![(Category::NeedsInput, "0:perm_a".into())],
        "valid permissions received before session must still notify even when forms failed"
    );

    // Order B: root session arrives BEFORE permissions, and a later session during refresh
    // must never replay a stale cached permission.
    ui.attention.request(false, "perm_b".into());
    let generation = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::super::Result::Permissions(
            Some(vec![perm("perm_b")]),
            generation
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert_eq!(
        ui.attention.take_pending(),
        vec![(Category::NeedsInput, "0:perm_b".into())]
    );

    // Simulate a late hint for already-cached perm_b while refresh is in flight; Session returns
    // before the fresh empty Permissions response and must NOT confirm stale perm_b.
    ui.notice_request(false, "perm_b".into());
    let fresh_gen = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::super::Result::Session(
            session_snap(),
            Some("/repo".into()),
            false,
            0
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(
        ui.attention.take_pending().is_empty(),
        "session completion must never replay stale cached permissions"
    );
    assert!(
        out.try_send(super::super::Result::Permissions(Some(vec![]), fresh_gen))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(
        ui.attention.take_pending().is_empty(),
        "resolved permission absent from fresh pending read must not notify"
    );

    // Order C: Permissions arrives before Session, then an external settlement hint triggers
    // refresh(false) before Session responds. Session must NOT drain the invalidated deferred list.
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut ui = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    ui.online = true;
    ui.attention.request(false, "perm_settled".into());
    let generation = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::super::Result::Permissions(
            Some(vec![perm("perm_settled")]),
            generation
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.attention.take_pending().is_empty());
    ui.refresh(false);
    let fresh_gen = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::super::Result::Session(
            session_snap(),
            Some("/repo".into()),
            false,
            0
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(
        ui.attention.take_pending().is_empty(),
        "refresh triggered by external settlement must invalidate deferred pending list before session arrives"
    );
    assert!(
        out.try_send(super::super::Result::Permissions(Some(vec![]), fresh_gen))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.attention.take_pending().is_empty());

    // Order D: SSE settlement arrives while an older GET /permission (gen=1) is STILL in flight ->
    // stale HTTP response (gen=1) arrives BEFORE trailing refresh (gen=2) -> must NOT notify
    // either immediately (with known root session) or deferred (before session arrives).
    for with_known_session in [true, false] {
        let (jobs, _jobs_rx) = super::super::bounded(4);
        let (permissions, perm_rx) = super::super::bounded(4);
        let (forms, _form_rx) = super::super::bounded(4);
        let (catalog, _cat_rx) = super::super::bounded(4);
        let (stop, _stop_rx) = super::super::bounded(1);
        let (out, results) = super::super::bounded(8);
        let mut ui = super::super::Ui::new(super::super::Handle {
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
        ui.online = true;
        assert!(matches!(
            perm_rx.try_recv(),
            Ok(super::super::PendingJob::Read(1))
        ));
        if with_known_session {
            assert!(
                out.try_send(super::super::Result::Session(
                    session_snap(),
                    Some("/repo".into()),
                    false,
                    0
                ))
                .is_ok()
            );
            assert!(ui.poll());
        }
        // Hint for perm_in_flight while gen=1 read is still in flight; then settlement SSE calls refresh(false).
        ui.attention.request(false, "perm_in_flight".into());
        ui.refresh(false);
        assert_eq!(ui.permissions_lane.generation, 2);
        assert!(ui.permissions_lane.trailing);

        // Stale HTTP response (gen=1) returns the already-settled permission.
        assert!(
            out.try_send(super::super::Result::Permissions(
                Some(vec![perm("perm_in_flight")]),
                1
            ))
            .is_ok()
        );
        assert!(ui.poll());
        assert!(
            ui.attention.take_pending().is_empty(),
            "stale in-flight response (gen=1) arriving after settlement refresh must not notify"
        );
        // Trailing read (gen=2) was dispatched immediately by poll().
        assert!(matches!(
            perm_rx.try_recv(),
            Ok(super::super::PendingJob::Read(2))
        ));
        if !with_known_session {
            assert!(
                out.try_send(super::super::Result::Session(
                    session_snap(),
                    Some("/repo".into()),
                    false,
                    0
                ))
                .is_ok()
            );
            assert!(ui.poll());
            assert!(
                ui.attention.take_pending().is_empty(),
                "stale in-flight response (gen=1) must not recreate deferred notifications either"
            );
        }
        // Fresh response (gen=2) confirms the permission is gone.
        assert!(
            out.try_send(super::super::Result::Permissions(Some(vec![]), 2))
                .is_ok()
        );
        assert!(ui.poll());
        assert!(ui.attention.take_pending().is_empty());
    }
}

#[test]
fn same_tick_http_result_and_sse_resolution_cancels_notification_before_delivery() {
    use crate::agent_api::Permission;
    use crate::shell::notifications::{self, Target};
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (permissions, _perm_rx) = super::super::bounded(4);
    let (forms, _form_rx) = super::super::bounded(4);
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
    // Root session is already known so HTTP permission results qualify notifications immediately.
    agent.attention.observe_session(true, Some("/project"));
    agent.attention.request(false, "perm_settled".into());
    let perm_gen = agent.permissions_lane.generation;

    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.chat_title = "Direct session".into();
    s.agent = Some(agent);
    let (events, inbox) = super::super::bounded(8);
    s.incoming = Some(inbox);
    s.notifications.record();
    let target = Target {
        tab: Some("tab-0".into()),
        backend_url: "http://127.0.0.1:9/".into(),
        server: None,
        occurrence: 0,
        workspace: "project".into(),
        session: "session".into(),
    };
    let mut runtime =
        rune::Runtime::new(s, crate::view, (960.0, 760.0), rune::Env::new(false, 1.0));
    runtime.frame(0.0);
    runtime.window_focus(false);
    runtime.frame(0.02);
    runtime.update(|s, _| {
        let perm = |id: &str| Permission {
            id: id.into(),
            session_id: String::new(),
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
        };
        // Case 1: Pre-resolution HTTP snapshot AND SSE resolution wait in the SAME tick.
        out.try_send(super::super::Result::Permissions(
            Some(vec![perm("perm_settled")]),
            perm_gen,
        ))
        .unwrap();
        events
            .try_send(crate::transport::Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::SessionRequestResolved {
                    form: false,
                    id: "perm_settled".into(),
                },
            ))
            .unwrap();
        assert!(crate::poll_chat(s, 8));
        notifications::collect(s, |_| Some((target.clone(), "Private project".into())));
        assert!(
            s.notifications.recorded().is_empty(),
            "permission resolved in the same tick must never deliver a stale notification"
        );

        // Case 2: Two permissions in the same HTTP snapshot, only one resolved in the same tick ->
        // the settled permission is cancelled while the still-active permission still notifies.
        let agent = s.agent.as_mut().unwrap();
        let next_gen = agent.permissions_lane.generation;
        agent.attention.request(false, "perm_settled_2".into());
        agent.attention.request(false, "perm_active".into());
        out.try_send(super::super::Result::Permissions(
            Some(vec![perm("perm_settled_2"), perm("perm_active")]),
            next_gen,
        ))
        .unwrap();
        events
            .try_send(crate::transport::Event::Workspace(
                codenomad_client::transport::WorkspaceEvent::SessionRequestResolved {
                    form: false,
                    id: "perm_settled_2".into(),
                },
            ))
            .unwrap();
        assert!(crate::poll_chat(s, 8));
        notifications::collect(s, |_| Some((target.clone(), "Private project".into())));
        assert_eq!(
            s.notifications.recorded().len(),
            1,
            "only the still-active permission must deliver its notification"
        );
    });
}
