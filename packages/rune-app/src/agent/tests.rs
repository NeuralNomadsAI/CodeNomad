use crate::{
    agent_api::{self, Form},
    agent_forms::{self, Draft},
};
use serde_json::json;

#[test]
fn mission_question_reveals_the_exact_session_form_after_the_queue_loads() {
    let (jobs, _incoming) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (_out, results) = super::bounded(1);
    let mut dock = super::Ui::new(super::Handle::test(jobs, stop, results));
    let form = |id: &str, owner| Form {
        id: id.into(),
        title: "Question".into(),
        fields: vec![],
        tool: None,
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
    let (jobs, incoming) = super::bounded(1);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(1);
    let mut agent = super::Ui::new(super::Handle::test(jobs, stop, results));
    agent.online = true;
    assert!(matches!(incoming.try_recv(), Ok(super::Job::Read(true, 0))));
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
            infer_websearch: false,
            owner: Default::default(),
        }]),
    };
    let mut s = crate::init();
    crate::settings::notification_fixture(&s);
    s.chat_title = "Private conversation".into();
    s.agent = Some(agent);
    let (events, inbox) = super::bounded(1);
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
            assert!(out.try_send(super::Result::Read(snapshot(), false, 0)).is_ok());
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
        assert!(matches!(incoming.try_recv(), Ok(super::Job::Read(false, 0))));
        assert!(out.try_send(super::Result::Read(snapshot(), false, 0)).is_ok());
        assert!(crate::poll_chat(s, 8));
        assert!(matches!(
            incoming.try_recv(),
            Ok(super::Job::VerifyIdle(id, directory)) if id == "finished" && directory == "/project/worktree"
        ));
        notifications::collect(s, |_| Some((target.clone(), "Private project".into())));
        assert_eq!(s.notifications.recorded().len(), 1);
        assert!(out.try_send(super::Result::VerifiedIdle("finished".into(), true)).is_ok());
        assert!(crate::poll_chat(s, 8));
        notifications::collect(s, |_| Some((target, "Private project".into())));
        assert_eq!(
            s.notifications.recorded()[1].2,
            "Session “Private conversation” finished"
        );
    });
}

#[test]
fn terminal_event_fences_only_activity_in_a_pending_control_response() {
    let (jobs, incoming) = super::bounded(1);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(1);
    let mut ui = super::Ui::new(super::Handle::test(jobs, stop, results));
    assert!(matches!(incoming.try_recv(), Ok(super::Job::Read(true, 0))));
    ui.known = true;
    ui.observe_running(false);
    let snapshot = |forms| agent_api::Snapshot {
        models: Some(vec![]),
        current: None,
        agent: None,
        directory: None,
        is_child: false,
        session_known: true,
        root_directory: None,
        usage: None,
        running: true,
        permissions: Some(vec![]),
        forms: Some(forms),
    };
    assert!(
        out.try_send(super::Result::Read(
            snapshot(vec![Form {
                tool: None,
                infer_websearch: false,
                owner: Default::default(),
                id: "form_pending".into(),
                title: "Pending question".into(),
                fields: vec![],
            }]),
            true,
            0
        ))
        .is_ok()
    );
    assert!(ui.poll());
    assert!(!ui.running);
    assert_eq!(ui.selected, "form_pending");
    ui.refresh(false);
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::Job::Read(false, 0))
    ));
    assert!(
        out.try_send(super::Result::Read(snapshot(vec![]), false, 0))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.running);
}

#[test]
fn observed_running_false_during_initial_unknown_read_fences_stale_running_session_result() {
    let (jobs, incoming) = super::bounded(1);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(1);
    let mut ui = super::Ui::new(super::Handle::test(jobs, stop, results));
    assert!(matches!(incoming.try_recv(), Ok(super::Job::Read(true, 0))));
    ui.online = true;
    assert!(!ui.known && ui.reading && !ui.running);

    ui.observe_running(false);
    assert!(ui.trailing.is_none());
    assert!(incoming.try_recv().is_err());

    let stale = agent_api::Snapshot {
        models: Some(vec![]),
        current: None,
        agent: None,
        directory: Some("/repo".into()),
        is_child: false,
        session_known: true,
        root_directory: None,
        usage: None,
        running: true,
        permissions: Some(vec![]),
        forms: Some(vec![]),
    };
    assert!(
        out.try_send(super::Result::Session(stale, None, false, 0))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.known);
    assert!(!ui.reading);
    assert!(
        !ui.running,
        "stale Result::Session(running: true) must not overwrite ObservedRunning(false) received during the initial !known read"
    );
    assert!(incoming.try_recv().is_err());
}

#[test]
fn quota_model_waits_for_a_snapshot_requested_after_the_native_change() {
    use super::{Handle, Job, Result, Ui, bounded};
    let (jobs, read) = bounded(1);
    let (stop, _stopped) = bounded(1);
    let (out, results) = bounded(1);
    let mut ui = Ui::new(Handle::test(jobs, stop, results));
    assert!(matches!(read.try_recv(), Ok(Job::Read(true, 0))));
    let snapshot = |model| agent_api::Snapshot {
        models: Some(vec![]),
        current: Some(json!({"providerID":"fixture","id":model})),
        agent: None,
        directory: Some("/fixture".into()),
        root_directory: None,
        usage: None,
        is_child: false,
        session_known: true,
        running: false,
        permissions: Some(vec![]),
        forms: Some(vec![]),
    };
    ui.refresh_usage_model(1);
    assert!(out.try_send(Result::Read(snapshot("old"), true, 0)).is_ok());
    assert!(ui.poll());
    assert!(ui.usage_model(1).is_none());
    assert!(matches!(read.try_recv(), Ok(Job::Read(false, 1))));
    assert!(
        out.try_send(Result::Read(snapshot("new"), false, 1))
            .is_ok()
    );
    assert!(ui.poll());
    assert_eq!(ui.usage_model(1).unwrap().1["id"], "new");
}

#[test]
fn settled_requests_and_removed_models_reject_late_actions_before_dispatch() {
    let (jobs, incoming) = super::bounded(4);
    let (permissions, perm_incoming) = super::bounded(4);
    let (forms, form_incoming) = super::bounded(4);
    let (catalog, _catalog_incoming) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (_, results) = super::bounded(1);
    let mut ui = super::Ui::new(super::Handle {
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
    assert!(matches!(incoming.try_recv(), Ok(super::Job::Read(true, 0))));
    assert!(matches!(
        perm_incoming.try_recv(),
        Ok(super::PendingJob::Read(1))
    ));
    assert!(matches!(
        form_incoming.try_recv(),
        Ok(super::PendingJob::Read(1))
    ));
    ui.reading = false;
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.mark_pending_known();
    ui.online = true;
    let model = super::Model {
        reference: json!({"id":"model","providerID":"fixture"}),
        label: "Model".into(),
        included: false,
        limit: None,
    };
    ui.models.push(model);
    let model = ui.models.pop().unwrap();
    ui.picker = true;
    ui.choose_model(model.reference.clone());
    assert!(ui.picker);
    ui.selected = "current".into();
    ui.select_request("settled".into());
    ui.reply_permission("settled".into(), "once");
    ui.cancel_form("settled".into());
    assert_eq!(ui.selected, "current");
    assert!(incoming.try_recv().is_err());
    assert!(perm_incoming.try_recv().is_err());
    assert!(form_incoming.try_recv().is_err());
    assert!(!ui.busy);
    assert!(!ui.permissions_lane.busy);
    assert!(!ui.forms_lane.busy);
    ui.permissions.push(agent_api::Permission {
        id: "live_perm".into(),
        session_id: String::new(),
        action: "bash".into(),
        resources: vec!["git status".into()],
        message: String::new(),
        supported: true,
        can_save: true,
        tool: None,
        diff: None,
    });
    ui.reply_permission("live_perm".into(), "once");
    assert!(matches!(
        perm_incoming.try_recv(),
        Ok(super::PendingJob::Act(agent_api::Action::Permission(id, decision, _, _, _), 2))
            if id == "live_perm" && decision == "once"
    ));
    assert!(ui.permissions_lane.busy);
    ui.forms.push(Form {
        id: "live_form".into(),
        title: "Confirm".into(),
        fields: vec![],
        tool: None,
        infer_websearch: false,
        owner: Default::default(),
    });
    ui.cancel_form("live_form".into());
    assert!(matches!(
        form_incoming.try_recv(),
        Ok(super::PendingJob::Act(agent_api::Action::Cancel(id, _), 2)) if id == "live_form"
    ));
    assert!(ui.forms_lane.busy);
    ui.models.push(model.clone());
    ui.choose_model(model.reference);
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::Job::Act(agent_api::Action::Model(_), 0))
    ));
    assert!(ui.busy);
    assert!(!ui.picker);
}

#[test]
fn model_selection_survives_running_turn_events_and_the_idle_session_refresh() {
    use super::{Handle, Job, Result, Ui, bounded};
    use crate::transport::Event;
    use codenomad_client::transport::AgentLane;
    let (jobs, requests) = bounded(1);
    let (stop, _) = bounded(1);
    let (out, results) = bounded(1);
    let (events, incoming) = bounded(3);
    let model = json!({"id":"next","providerID":"fixture"});
    let previous = json!({"id":"previous","providerID":"fixture"});
    let snapshot = |current: &serde_json::Value, running| agent_api::Snapshot {
        models: None,
        current: Some(current.clone()),
        agent: None,
        directory: None,
        is_child: false,
        session_known: true,
        running,
        root_directory: None,
        usage: None,
        permissions: None,
        forms: None,
    };
    let mut ui = Ui::new(Handle::test(jobs, stop, results));
    assert!(matches!(requests.try_recv(), Ok(Job::Read(true, 0))));
    ui.fixture_ready();
    ui.current = Some(previous.clone());
    ui.models.push(agent_api::Model {
        reference: model.clone(),
        label: "Next".into(),
        included: false,
        limit: None,
    });
    ui.running = true;
    let mut s = crate::init();
    s.phase = crate::Phase::Streaming;
    s.incoming = Some(incoming);
    crate::settings::fixture_state(&mut s, json!({}));
    let result = ui.pick_model(model.clone()).expect("model pick");
    crate::composer::recall::remember_model_pick(&mut s, "fixture", "next", None, result);
    assert!(ui.blocks_prompt(false));
    let Ok(Job::PickModel(reference, 0, rejected)) = requests.try_recv() else {
        panic!("model pick must dispatch");
    };
    assert_eq!(reference, model);
    s.agent = Some(ui);

    events
        .try_send(Event::AgentControl(AgentLane::Session))
        .unwrap();
    crate::poll_chat(&mut s, 8);
    assert!(requests.try_recv().is_err());
    assert!(crate::settings::recent_models(&s).is_empty());

    rejected.try_send(false).unwrap();
    assert!(
        out.try_send(Result::Act(false, snapshot(&previous, true), None, 0))
            .is_ok()
    );
    crate::poll_chat(&mut s, 8);
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert_eq!(s.agent.as_ref().unwrap().current.as_ref(), Some(&previous));
    assert!(crate::settings::recent_models(&s).is_empty());
    assert!(matches!(requests.try_recv(), Ok(Job::Read(false, 0))));
    assert!(
        out.try_send(Result::Session(snapshot(&previous, true), None, false, 0))
            .is_ok()
    );
    crate::poll_chat(&mut s, 8);
    assert!(!s.agent.as_ref().unwrap().blocks_prompt(false));
    let result = s.agent.as_mut().unwrap().pick_model(model.clone()).unwrap();
    crate::composer::recall::remember_model_pick(&mut s, "fixture", "next", None, result);
    let Ok(Job::PickModel(_, 0, accepted)) = requests.try_recv() else {
        panic!("model pick must dispatch");
    };
    events
        .try_send(Event::ObservedRunning {
            running: false,
            version: 1,
        })
        .unwrap();
    crate::poll_chat(&mut s, 8);
    s.agent.as_mut().unwrap().refresh_usage_model(1);
    accepted.try_send(true).unwrap();
    assert!(
        out.try_send(Result::Act(true, snapshot(&model, true), None, 0))
            .is_ok()
    );
    crate::poll_chat(&mut s, 8);
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert!(!s.agent.as_ref().unwrap().running);
    assert!(s.agent.as_ref().unwrap().blocks_prompt(false));
    assert!(crate::settings::recent_models(&s).is_empty());
    assert!(matches!(requests.try_recv(), Ok(Job::Read(false, 1))));
    assert!(
        out.try_send(Result::Session(snapshot(&model, false), None, false, 1))
            .is_ok()
    );
    crate::poll_chat(&mut s, 8);
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    let agent = s.agent.as_ref().unwrap();
    assert!(s.phase == crate::Phase::Ready);
    assert!(!agent.running);
    assert_eq!(agent.current.as_ref(), Some(&model));
    assert!(!agent.blocks_prompt(false));
    assert_eq!(
        crate::settings::recent_models(&s),
        [("fixture".into(), "next".into())]
    );
}

#[test]
fn confirmed_model_pick_updates_preferences_after_replacing_session_controls() {
    let (handle, jobs, _keep) = super::Handle::test_with_jobs();
    let mut previous_session = super::Ui::new(handle);
    assert!(matches!(jobs.try_recv(), Ok(super::Job::Read(..))));
    previous_session.fixture_ready();
    let model = json!({"id":"next","providerID":"fixture"});
    previous_session.models.push(agent_api::Model {
        reference: model.clone(),
        label: "Next".into(),
        included: false,
        limit: None,
    });
    let mut s = crate::init();
    let result = previous_session.pick_model(model).unwrap();
    crate::composer::recall::remember_model_pick(
        &mut s,
        "fixture",
        "next",
        Some("build".into()),
        result,
    );
    let Ok(super::Job::PickModel(_, _, receipt)) = jobs.try_recv() else {
        panic!("model pick must dispatch");
    };
    drop(previous_session);
    s.renew_scope();
    let (new_handle, new_jobs, _keep) = super::Handle::test_with_jobs();
    let mut reopened = super::Ui::new(new_handle);
    assert!(matches!(new_jobs.try_recv(), Ok(super::Job::Read(..))));
    reopened.fixture_ready();
    s.agent = Some(reopened);
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert!(s.agent.as_ref().unwrap().blocks_prompt(false));

    receipt.try_send(true).unwrap();
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert!(matches!(
        new_jobs.try_recv(),
        Ok(super::Job::Read(false, 0))
    ));
    assert!(s.agent.as_ref().unwrap().blocks_prompt(false));
    s.agent.as_mut().unwrap().fixture_ready();
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert_eq!(
        crate::composer::recall::agent_model_selection(&s, "build"),
        Some(("fixture".into(), "next".into()))
    );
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
        can_save: true,
        tool: None,
        diff: None,
    };

    // Order A: permissions succeed while forms fail BEFORE root session arrives.
    let (jobs, _jobs_rx) = super::bounded(4);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle::test(jobs, stop, results));
    ui.online = true;
    let generation = ui.permissions_lane.generation;
    ui.attention.request(false, "perm_a".into());
    assert!(
        out.try_send(super::Result::Permissions(
            Some(vec![perm("perm_a")]),
            generation
        ))
        .is_ok()
    );
    assert!(
        out.try_send(super::Result::Forms(None, ui.forms_lane.generation))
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
        out.try_send(super::Result::Session(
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
        out.try_send(super::Result::Permissions(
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
        out.try_send(super::Result::Session(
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
        out.try_send(super::Result::Permissions(Some(vec![]), fresh_gen))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(
        ui.attention.take_pending().is_empty(),
        "resolved permission absent from fresh pending read must not notify"
    );

    // Order C: Permissions arrives before Session, then an external settlement hint triggers
    // refresh(false) before Session responds. Session must NOT drain the invalidated deferred list.
    let (jobs, _jobs_rx) = super::bounded(4);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle::test(jobs, stop, results));
    ui.online = true;
    ui.attention.request(false, "perm_settled".into());
    let generation = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::Result::Permissions(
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
        out.try_send(super::Result::Session(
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
        out.try_send(super::Result::Permissions(Some(vec![]), fresh_gen))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.attention.take_pending().is_empty());

    // Order D: SSE settlement arrives while an older GET /permission (gen=1) is STILL in flight ->
    // stale HTTP response (gen=1) arrives BEFORE trailing refresh (gen=2) -> must NOT notify
    // either immediately (with known root session) or deferred (before session arrives).
    for with_known_session in [true, false] {
        let (jobs, _jobs_rx) = super::bounded(4);
        let (permissions, perm_rx) = super::bounded(4);
        let (forms, _form_rx) = super::bounded(4);
        let (catalog, _cat_rx) = super::bounded(4);
        let (stop, _stop_rx) = super::bounded(1);
        let (out, results) = super::bounded(8);
        let mut ui = super::Ui::new(super::Handle {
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
        assert!(matches!(perm_rx.try_recv(), Ok(super::PendingJob::Read(1))));
        if with_known_session {
            assert!(
                out.try_send(super::Result::Session(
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
            out.try_send(super::Result::Permissions(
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
        assert!(matches!(perm_rx.try_recv(), Ok(super::PendingJob::Read(2))));
        if !with_known_session {
            assert!(
                out.try_send(super::Result::Session(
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
            out.try_send(super::Result::Permissions(Some(vec![]), 2))
                .is_ok()
        );
        assert!(ui.poll());
        assert!(ui.attention.take_pending().is_empty());
    }
}

#[test]
fn lane_errors_are_isolated_across_model_pending_catalog_and_stop() {
    let (jobs, _jobs_rx) = super::bounded(4);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle::test(jobs, stop, results));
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
        out.try_send(super::Result::ActPermission(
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
        out.try_send(super::Result::Act(true, ok_session(), None, 0))
            .is_ok()
    );
    assert!(
        out.try_send(super::Result::ActForm(
            crate::agent_api::FormReplyOutcome::Ok,
            None,
            Some(crate::agent_api::FormsSnapshot::complete(vec![])),
            form_gen
        ))
        .is_ok()
    );
    assert!(out.try_send(super::Result::Stop(true)).is_ok());
    assert!(ui.poll());
    assert!(
        ui.error,
        "unrelated model/form/stop successes must not mask a failed permission action"
    );

    // Succeeding on the permissions lane clears permissions error.
    let perm_gen = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::Result::ActPermission(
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
        out.try_send(super::Result::Act(false, ok_session(), None, 0))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.error);
    let perm_gen = ui.permissions_lane.generation;
    let form_gen = ui.forms_lane.generation;
    assert!(
        out.try_send(super::Result::ActPermission(
            true,
            None,
            Some(vec![]),
            perm_gen
        ))
        .is_ok()
    );
    assert!(
        out.try_send(super::Result::ActForm(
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
        out.try_send(super::Result::Act(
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
        out.try_send(super::Result::Catalog(None, "/repo".into(), catalog_gen))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.error);
    assert!(
        out.try_send(super::Result::Catalog(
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
fn native_questions_keep_typed_defaults_conditions_and_validation() {
    let form = Form {
        tool: None,
        infer_websearch: false,
        owner: Default::default(),
        id: "form_one".into(),
        title: "Synthetic".into(),
        fields: vec![
            json!({"key":"choice","type":"boolean","default":false}),
            json!({"key":"detail","type":"string","required":true,"when":[{"key":"choice","op":"eq","value":true}]}),
            json!({"key":"count","type":"integer","minimum":1,"maximum":4,"required":true}),
            json!({"key":"hidden","type":"string","hidden":true,"default":"retained"}),
        ],
    };
    let mut drafts = Default::default();
    agent_forms::seed(&[form.clone()], &mut drafts);
    assert!(agent_forms::answer(&form, &drafts).is_err());
    drafts
        .get_mut(&(form.id.clone(), "count".into()))
        .unwrap()
        .edit = rune::edit::TextEdit::new("2");
    let answer = agent_forms::answer(&form, &drafts).unwrap();
    assert!(answer.get("detail").is_none());
    assert_eq!(answer["hidden"], "retained");
    drafts
        .get_mut(&(form.id.clone(), "choice".into()))
        .unwrap()
        .edit = rune::edit::TextEdit::new("true");
    assert!(
        agent_forms::answer(&form, &drafts).is_err(),
        "active required conditional field"
    );
    drafts
        .get_mut(&(form.id.clone(), "detail".into()))
        .unwrap()
        .edit = rune::edit::TextEdit::new("draft preserved");
    agent_forms::seed(&[form.clone()], &mut drafts);
    assert_eq!(
        agent_forms::answer(&form, &drafts).unwrap()["detail"],
        "draft preserved"
    );
    for invalid in ["1.5", "NaN", "Infinity", "5"] {
        let mut d = Draft::default();
        d.edit = rune::edit::TextEdit::new(invalid);
        assert!(agent_forms::value(&form.fields[2], &d).is_err())
    }
    let external = Form {
        fields: vec![json!({"key":"auth","type":"external","url":"https://example.invalid"})],
        ..form.clone()
    };
    assert!(agent_forms::supported(&external));
    let bad_external = Form {
        fields: vec![json!({"key":"auth","type":"external","url":"javascript:alert(1)"})],
        ..form.clone()
    };
    assert!(!agent_forms::supported(&bad_external));
    let poison = Form {
        fields: vec![json!({"key":"__proto__","type":"string"})],
        ..form
    };
    assert!(!agent_forms::supported(&poison));
}
#[test]
fn controls_reject_foreign_pending_and_strip_model_configuration() {
    let catalog = json!({"data":[{"id":"m","providerID":"p","name":"Name","enabled":true,"headers":{"Authorization":"never display"},"variants":[{"id":"fast"}]},{"id":"disabled","enabled":false}]});
    let models = agent_api::models(&catalog).unwrap();
    assert_eq!(models.len(), 2);
    assert!(!models[0].label.contains("never display"));
    assert_eq!(
        models[1].reference,
        json!({"id":"m","providerID":"p","variant":"fast"})
    );
    assert!(
        agent_api::permissions(
            &json!({"data":[{"id":"per_x","sessionID":"other","action":"read","resources":[]}]}),
            "ses_one"
        )
        .is_err()
    );
    assert!(agent_api::forms(&json!({"data":[{"id":"form_x","sessionID":"other","title":"Question","fields":[{"type":"string","key":"value"}]}]}),"ses_one").is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stop_bypasses_blocked_catalogue_read_on_its_own_lane() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
        ui.online = true;

        // Initial refresh(true) reads session + pending concurrently; once polled, catalog starts on its own lane.
        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":1}}}),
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
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known || !ui.pending_known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_model = http.accept().await;
        assert!(
            held_model
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?"),
            "{}",
            held_model.header
        );

        // Trigger stop while GET /api/model is still held open without a response.
        ui.stop();
        assert!(ui.stopping);
        let interrupt = http.accept().await;
        assert!(
            interrupt
                .header
                .starts_with("POST /workspaces/owned/instance/api/session/session/interrupt "),
            "{}",
            interrupt.header
        );
        assert_eq!(interrupt.body, json!({"resume": true}));
        interrupt
            .reply(200, json!({"data":{"interrupted": true}}))
            .await;

        // Result::Stop must clear `stopping` and refresh session/pending even while GET /api/model remains blocked.
        while ui.stopping {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.stopping);
        assert!(!ui.error);

        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":3}}}),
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
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected post-stop request: {}", req.header);
            }
        }
        while ui.running || ui.reading || ui.permissions_lane.reading || ui.forms_lane.reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.running);
        assert!(ui.models.is_empty());

        // Now release GET /api/model and verify the catalogue populates and Ui becomes idle.
        held_model
            .reply(
                200,
                json!({"data":[{"id":"m","providerID":"p","name":"Model","enabled":true}]}),
            )
            .await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.models.len(), 1);
        assert!(!ui.error);
        assert!(!ui.running);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn permission_and_form_reply_bypass_blocked_catalogue_read() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
        ui.online = true;

        let perm_body = json!({"data":[{"id":"perm_1","sessionID":"session","action":"bash","resources":["git status"]}]});
        let form_body = json!({"data":[{"id":"form_1","sessionID":"session","title":"Confirm","fields":[{"type":"string","key":"value"}]}]});

        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":1}}}),
                )
                .await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, perm_body.clone()).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_form = true;
                req.reply(200, form_body.clone()).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known || !ui.pending_known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_model = http.accept().await;
        assert!(
            held_model
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?"),
            "{}",
            held_model.header
        );

        // Permissions and forms must be visible and unlocked while GET /api/model is still blocked.
        assert_eq!(ui.permissions.len(), 1);
        assert_eq!(ui.forms.len(), 1);
        assert!(!ui.permissions_locked());
        assert!(!ui.forms_locked());
        assert!(!ui.blocked());
        assert!(ui.models.is_empty());

        ui.reply_permission("perm_1".into(), "once");
        assert!(ui.permissions_lane.busy);
        assert!(
            ui.blocked(),
            "composer must stay blocked while a permission reply is in flight"
        );
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_body).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_1/reply "
        ));
        assert_eq!(reply_perm.body, json!({"decision":"once","message":""}));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, json!({"data":[]})).await;
        while ui.permissions_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.permissions.is_empty());
        assert_eq!(ui.forms.len(), 1);
        assert!(!ui.error);
        assert!(!ui.permissions_locked());
        assert!(!ui.forms_locked());
        assert!(!ui.blocked());

        ui.cancel_form("form_1".into());
        assert!(ui.forms_lane.busy);
        assert!(
            ui.blocked(),
            "composer must stay blocked while a form cancellation is in flight"
        );
        let check_form = http.accept().await;
        assert!(
            check_form
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
        );
        check_form.reply(200, form_body).await;
        let delete_form = http.accept().await;
        assert!(
            delete_form
                .header
                .starts_with("DELETE /workspaces/owned/instance/api/session/session/form/form_1 ")
        );
        delete_form.reply(200, json!({"ok":true})).await;
        // Confirmed form cancellation must unlock immediately on the POST/DELETE outcome before
        // the separate background reconciliation GET finishes.
        while ui.forms_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.forms.is_empty());
        assert!(!ui.forms_locked());
        assert!(!ui.blocked());
        let (mut got_session_form, mut got_global_form) = (false, false);
        while !got_session_form || !got_global_form {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                got_session_form = true;
                req.reply(200, json!({"data":[]})).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global_form = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected reconciliation request: {}", req.header);
            }
        }
        while ui.forms_lane.reading || ui.session_forms_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.forms.is_empty());
        assert!(!ui.error);
        assert!(ui.models.is_empty());

        // Release GET /api/model after both replies already completed.
        held_model
            .reply(
                200,
                json!({"data":[{"id":"m","providerID":"p","name":"Model","enabled":true}]}),
            )
            .await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.models.len(), 1);
        assert!(!ui.error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn rejected_form_reply_unlocks_draft_editing_before_followup_snapshot_finishes() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
        ui.online = true;

        let form_body = json!({
            "data": [{
                "id": "form_1",
                "sessionID": "session",
                "title": "Code",
                "fields": [{
                    "type": "string",
                    "key": "code",
                    "required": true,
                    "pattern": "^[a-z]{257}$"
                }]
            }]
        });

        let (mut got_session, mut got_perm, mut got_form, mut got_global) =
            (false, false, false, false);
        while !got_session || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                got_session = true;
                req.reply(
                    200,
                    json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":2,"idle":1}}}),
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
                req.reply(200, form_body.clone()).await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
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

        ui.drafts
            .get_mut(&("form_1".into(), "code".into()))
            .unwrap()
            .edit
            .text = "bad".into();
        ui.answer_form("form_1");
        assert!(ui.forms_mutating());
        assert!(ui.forms_locked());

        let pre_check = http.accept().await;
        assert!(
            pre_check
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
        );
        pre_check.reply(200, form_body.clone()).await;

        let post_reply = http.accept().await;
        assert!(
            post_reply.header.starts_with(
                "POST /workspaces/owned/instance/api/session/session/form/form_1/reply "
            )
        );
        post_reply
            .reply(
                400,
                json!({"error":"Form field does not match pattern: code"}),
            )
            .await;

        // Hold the follow-up GET /form open while verifying the UI already unlocked draft editing.
        let held_refresh = http.accept().await;
        assert!(
            held_refresh
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
        );
        while ui.forms_mutating() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(
            !ui.forms_mutating(),
            "rejected POST must immediately unlock draft editing before follow-up GET finishes"
        );
        assert!(
            ui.forms_locked(),
            "Answer/Cancel must remain locked until follow-up GET finishes"
        );
        assert!(ui.error);
        assert_eq!(
            ui.drafts
                .get(&("form_1".into(), "code".into()))
                .unwrap()
                .server_rejected_value,
            Some(json!("bad"))
        );

        let fixed = "a".repeat(257);
        ui.drafts
            .get_mut(&("form_1".into(), "code".into()))
            .unwrap()
            .edit
            .text = fixed.clone();

        held_refresh.reply(200, form_body).await;
        // Failed session-form reconciliation completes directly from the owner's GET /form
        // without blocking on a workspace-wide global sweep.
        while ui.forms_locked() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.forms_mutating());
        assert_eq!(
            ui.drafts
                .get(&("form_1".into(), "code".into()))
                .unwrap()
                .edit
                .text,
            fixed
        );
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn pending_requests_publish_and_accept_replies_while_session_read_stalls() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
        ui.online = true;

        let perm_body = json!({"data":[{"id":"perm_1","sessionID":"session","action":"bash","resources":["git status"]}]});
        let mut held_session = None;
        let (mut got_perm, mut got_form, mut got_global) = (false, false, false);
        while held_session.is_none() || !got_perm || !got_form || !got_global {
            let req = http.accept().await;
            if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session ")
            {
                held_session = Some(req);
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
            {
                got_perm = true;
                req.reply(200, perm_body.clone()).await;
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
                req.reply(200, json!({"worktrees": [{"directory": "/private"}]}))
                    .await;
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?")
            {
                got_global = true;
                req.reply(200, json!({"supported": true, "directories": []}))
                    .await;
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.pending_known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_session = held_session.unwrap();

        // Even while GET /session/session is still blocked, pending permissions are visible and answerable.
        assert!(!ui.known);
        assert_eq!(ui.permissions.len(), 1);
        assert!(!ui.permissions_locked());

        ui.reply_permission("perm_1".into(), "once");
        assert!(ui.permissions_lane.busy);
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_body).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_1/reply "
        ));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, json!({"data":[]})).await;
        while ui.permissions_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.permissions.is_empty());
        assert!(!ui.known);
        assert!(!ui.error);

        // Release GET /session/session, poll so catalog starts, then serve GET /api/model and confirm settlement.
        held_session
            .reply(
                200,
                json!({"data":{"id":"session","location":{"directory":"/private"},"time":{"busy":0,"idle":1}}}),
            )
            .await;
        while !ui.known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let model_req = http.accept().await;
        assert!(
            model_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?")
        );
        model_req
            .reply(
                200,
                json!({"data":[{"id":"m","providerID":"p","name":"Model","enabled":true}]}),
            )
            .await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.known);
        assert_eq!(ui.models.len(), 1);
        assert!(!ui.error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn permission_publishes_and_accepts_reply_while_forms_read_stalls_or_fails() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
        ui.online = true;

        let perm_one = json!({"data":[{"id":"perm_1","sessionID":"session","action":"bash","resources":["git status"]}]});
        let perm_two = json!({"data":[{"id":"perm_2","sessionID":"session","action":"bash","resources":["git diff"]}]});
        let mut held_form = None;
        let mut held_global_worktrees = None;
        let (mut got_session, mut got_perm) = (false, false);
        while !got_session || !got_perm || held_form.is_none() || held_global_worktrees.is_none() {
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
                req.reply(200, perm_one.clone()).await;
            } else if req
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/form ")
            {
                held_form = Some(req);
            } else if req
                .header
                .starts_with("GET /api/workspaces/owned/worktrees ")
            {
                held_global_worktrees = Some(req);
            } else {
                panic!("unexpected initial request: {}", req.header);
            }
        }
        while !ui.known || !ui.permissions_lane.known {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        let held_form = held_form.unwrap();
        let held_global_worktrees = held_global_worktrees.unwrap();
        let model_req = http.accept().await;
        assert!(
            model_req
                .header
                .starts_with("GET /workspaces/owned/instance/api/model?")
        );
        model_req.reply(200, json!({"data":[]})).await;

        // Part 1: WHILE GET /form is still stalled, perm_1 is visible and immediately answerable.
        assert_eq!(ui.permissions.len(), 1);
        assert!(!ui.permissions_locked());
        assert!(ui.forms_locked());
        ui.reply_permission("perm_1".into(), "once");
        assert!(ui.permissions_lane.busy);
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_one).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_1/reply "
        ));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, perm_two.clone()).await;
        while ui.permissions_lane.busy {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert_eq!(ui.permissions.len(), 1);
        assert_eq!(ui.permissions[0].id, "perm_2");

        // Part 2: GET /form FAILS with 500 -> forms remain locked and error=true,
        // yet perm_2 remains unlocked and answerable without waiting on forms!
        held_form.reply(500, json!({"error":"forms down"})).await;
        held_global_worktrees
            .reply(200, json!({"worktrees":[{"directory":"/private"}]}))
            .await;
        let pending_req = http.accept().await;
        assert!(
            pending_req
                .header
                .starts_with("GET /api/workspaces/owned/pending-requests?"),
            "{}",
            pending_req.header
        );
        pending_req
            .reply(200, json!({"supported":true,"directories":[]}))
            .await;
        while ui.session_forms_reading || ui.forms_lane.reading || ui.catalog_reading {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(!ui.forms_lane.known);
        assert!(ui.forms_locked());
        assert!(ui.error);
        assert!(!ui.permissions_locked());

        ui.reply_permission("perm_2".into(), "once");
        assert!(ui.permissions_lane.busy);
        let check_perm = http.accept().await;
        assert!(
            check_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        check_perm.reply(200, perm_two).await;
        let reply_perm = http.accept().await;
        assert!(reply_perm.header.starts_with(
            "POST /workspaces/owned/instance/api/session/session/permission/perm_2/reply "
        ));
        reply_perm.reply(200, json!({"ok":true})).await;
        let refresh_perm = http.accept().await;
        assert!(
            refresh_perm
                .header
                .starts_with("GET /workspaces/owned/instance/api/session/session/permission ")
        );
        refresh_perm.reply(200, json!({"data":[]})).await;
        while !ui.idle() {
            wait(wake_rx.recv()).await.unwrap();
            ui.poll();
        }
        assert!(ui.permissions.is_empty());
        assert!(
            ui.error,
            "forms failure remains visible while permissions succeeded"
        );
    });
}

#[test]
fn permission_events_never_invalidate_or_starve_in_flight_forms_read() {
    let (jobs, _jobs_rx) = super::bounded(4);
    let (permissions, perm_rx) = super::bounded(4);
    let (forms, form_rx) = super::bounded(4);
    let (catalog, _catalog_rx) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut agent = super::Ui::new(super::Handle {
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
    assert!(matches!(perm_rx.try_recv(), Ok(super::PendingJob::Read(1))));
    assert!(matches!(form_rx.try_recv(), Ok(super::PendingJob::Read(1))));
    let initial_form_gen = agent.forms_lane.generation;

    let mut s = crate::init();
    s.agent = Some(agent);
    let (events, inbox) = super::bounded(8);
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
    out.try_send(super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![Form {
            id: "form_1".into(),
            title: "Question".into(),
            fields: vec![],
            tool: None,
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
fn same_tick_http_result_and_sse_resolution_cancels_notification_before_delivery() {
    use crate::agent_api::Permission;
    use crate::shell::notifications::{self, Target};
    let (jobs, _jobs_rx) = super::bounded(4);
    let (permissions, _perm_rx) = super::bounded(4);
    let (forms, _form_rx) = super::bounded(4);
    let (catalog, _catalog_rx) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut agent = super::Ui::new(super::Handle {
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
    let (events, inbox) = super::bounded(8);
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
            can_save: true,
            tool: None,
            diff: None,
        };
        // Case 1: Pre-resolution HTTP snapshot AND SSE resolution wait in the SAME tick.
        out.try_send(super::Result::Permissions(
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
        out.try_send(super::Result::Permissions(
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

#[test]
fn stale_catalog_response_for_previous_directory_or_generation_is_discarded() {
    let (jobs, _jobs_rx) = super::bounded(4);
    let (permissions, _perm_rx) = super::bounded(4);
    let (forms, _form_rx) = super::bounded(4);
    let (catalog, catalog_rx) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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
    let model = |id: &str| super::Model {
        reference: json!({"id": id, "providerID": "p"}),
        label: id.into(),
        included: false,
        limit: None,
    };

    ui.refresh_catalog("/repo-a".into());
    let super::CatalogJob::Models(dir_a, gen_a) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_a, "/repo-a");
    // A newer directory refresh starts while /repo-a is still in flight.
    ui.refresh_catalog("/repo-b".into());
    let gen_b = ui.catalog_generation;
    assert_ne!(gen_a, gen_b);

    // Late response for /repo-a (stale generation and directory) must be ignored completely.
    out.try_send(super::Result::Catalog(
        Some(vec![model("stale-model")]),
        "/repo-a".into(),
        gen_a,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(!ui.error);

    // The trailing /repo-b read was dispatched with gen_b; its response publishes cleanly.
    let super::CatalogJob::Models(dir_b, dispatched_gen) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_b, "/repo-b");
    assert_eq!(dispatched_gen, gen_b);
    out.try_send(super::Result::Catalog(
        Some(vec![model("fresh-model")]),
        "/repo-b".into(),
        gen_b,
    ))
    .unwrap();
    assert!(ui.poll());
    assert_eq!(ui.models.len(), 1);
    assert_eq!(ui.models[0].label, "fresh-model");
    assert!(!ui.error);
}

#[test]
fn directory_change_via_session_or_action_clears_old_models_and_fetches_new_catalog() {
    let (jobs, jobs_rx) = super::bounded(4);
    let (permissions, _perm_rx) = super::bounded(4);
    let (forms, _form_rx) = super::bounded(4);
    let (catalog, catalog_rx) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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
    let _ = jobs_rx.try_recv();
    let model = |id: &str| super::Model {
        reference: json!({"id": id, "providerID": "p"}),
        label: id.into(),
        included: false,
        limit: None,
    };
    let snap = |dir: &str| agent_api::Snapshot {
        models: None,
        current: None,
        agent: None,
        directory: Some(dir.into()),
        root_directory: Some(dir.into()),
        usage: None,
        is_child: false,
        session_known: true,
        running: false,
        permissions: None,
        forms: None,
    };

    // Initial session + catalog for /repo-a.
    out.try_send(super::Result::Session(
        snap("/repo-a"),
        Some("/repo-a".into()),
        true,
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    let super::CatalogJob::Models(dir_a, gen_a) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_a, "/repo-a");
    assert!(ui.model_locked());
    out.try_send(super::Result::Catalog(
        Some(vec![model("model-a")]),
        "/repo-a".into(),
        gen_a,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.model_locked());
    assert_eq!(ui.models.len(), 1);

    // Ordinary non-catalog Session response discovers directory changed to /repo-b:
    // old models clear immediately, model picker locks, and /repo-b catalog is fetched automatically.
    out.try_send(super::Result::Session(
        snap("/repo-b"),
        Some("/repo-b".into()),
        false,
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    let super::CatalogJob::Models(dir_b, gen_b) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_b, "/repo-b");
    // Stale /repo-a catalog cannot overwrite /repo-b.
    out.try_send(super::Result::Catalog(
        Some(vec![model("stale-a")]),
        "/repo-a".into(),
        gen_a,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    // Choosing old model-a is rejected before dispatch.
    ui.choose_model(json!({"id": "model-a", "providerID": "p"}));
    assert!(jobs_rx.try_recv().is_err());

    // /repo-b catalog arrives and unlocks.
    out.try_send(super::Result::Catalog(
        Some(vec![model("model-b")]),
        "/repo-b".into(),
        gen_b,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.model_locked());
    assert_eq!(ui.models[0].label, "model-b");

    // Action result discovers directory changed to /repo-c: clears /repo-b and dispatches /repo-c catalog.
    out.try_send(super::Result::Act(
        true,
        snap("/repo-c"),
        Some("/repo-c".into()),
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    let super::CatalogJob::Models(dir_c, gen_c) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_c, "/repo-c");
    out.try_send(super::Result::Catalog(
        Some(vec![model("model-c")]),
        "/repo-c".into(),
        gen_c,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.model_locked());
    assert_eq!(ui.models[0].label, "model-c");

    // Rebinding clears previously published models immediately so old binding's rows cannot be picked.
    let (jobs2, _) = super::bounded(4);
    let (stop2, _) = super::bounded(1);
    let (_, results2) = super::bounded(4);
    ui.test_apply_forms(vec![Form {
        id: "form-old-workspace".into(),
        owner: crate::agent_api::FormOwner::OtherSession("ses_old".into()),
        title: "Question".into(),
        fields: vec![],
        tool: None,
        infer_websearch: false,
    }]);
    ui.rebind(super::Handle::test(jobs2, stop2, results2));
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    assert!(ui.forms.is_empty());
    assert!(!ui.has_session_form("ses_old"));
}

#[test]
fn composer_stays_blocked_until_reconciliation_read_after_superseded_pending_reply() {
    use crate::agent_api::Permission;
    let (jobs, _jobs_rx) = super::bounded(4);
    let (permissions, perm_rx) = super::bounded(4);
    let (forms, form_rx) = super::bounded(4);
    let (catalog, _catalog_rx) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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
    ui.known = true;
    ui.reading = false;
    let _ = perm_rx.try_recv();
    let _ = form_rx.try_recv();
    let initial_perm_gen = ui.permissions_lane.generation;
    out.try_send(super::Result::Permissions(
        Some(vec![Permission {
            id: "perm_1".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            supported: true,
            can_save: true,
            tool: None,
            diff: None,
        }]),
        initial_perm_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.blocked());

    // Passive refresh_permissions does NOT block the composer.
    ui.refresh_permissions();
    assert!(!ui.blocked());
    let passive_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Read(generation) => generation,
        _ => panic!("expected passive permission read"),
    };
    out.try_send(super::Result::Permissions(
        Some(vec![Permission {
            id: "perm_1".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            supported: true,
            can_save: true,
            tool: None,
            diff: None,
        }]),
        passive_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.blocked());

    // 1. User replies to perm_1 -> POST starts, composer is blocked.
    ui.reply_permission("perm_1".into(), "once");
    assert!(ui.blocked());
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, generation) => generation,
        _ => panic!("expected permission act"),
    };

    // 2. SSE resolution arrives BEFORE the worker's post-POST HTTP response finishes.
    ui.resolve_request(false, "perm_1");
    let reconcile_gen = ui.permissions_lane.generation;
    assert_ne!(reconcile_gen, act_gen);
    assert!(ui.blocked());

    // 3. Worker's post-POST HTTP result returns with superseded act_gen: dock still shows perm_1
    // while the trailing reconciliation read is dispatched -> composer MUST stay blocked!
    out.try_send(super::Result::ActPermission(
        true,
        None,
        Some(vec![]),
        act_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert_eq!(ui.permissions.len(), 1);
    assert!(
        ui.blocked(),
        "composer must stay blocked while awaiting reconciliation read after superseded reply"
    );
    assert!(ui.navigation_blocked());
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(super::PendingJob::Read(generation)) if generation == reconcile_gen
    ));

    // 4. If the reconciliation read fails, composer & navigation stay blocked and the reply
    // button stays locked; user retries via refresh_controls (read only, never replaying POST).
    out.try_send(super::Result::Permissions(None, reconcile_gen))
        .unwrap();
    assert!(ui.poll());
    assert_eq!(ui.permissions.len(), 1);
    assert!(ui.error);
    assert!(
        ui.blocked(),
        "failed reconciliation read must keep composer blocked until a valid read settles the dock"
    );
    assert!(ui.navigation_blocked());
    assert!(ui.permissions_locked());

    ui.refresh_controls();
    let retry_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Read(generation) => generation,
        _ => panic!("refresh_controls must retry with a read, never replaying the reply"),
    };
    out.try_send(super::Result::Permissions(Some(vec![]), retry_gen))
        .unwrap();
    assert!(ui.poll());
    assert!(ui.permissions.is_empty());
    assert!(!ui.blocked());
    assert!(!ui.navigation_blocked());
}

#[test]
fn uncertain_reply_failure_without_sse_keeps_lock_until_read_and_unblocks_on_missing_scope() {
    use crate::agent_api::{Form, Permission};
    let (jobs, jobs_rx) = super::bounded(4);
    let (permissions, perm_rx) = super::bounded(4);
    let (forms, form_rx) = super::bounded(4);
    let (catalog, _catalog_rx) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
        connection: None,
        workspace_id: Some("ws_dead".into()),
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
    ui.known = true;
    ui.reading = false;
    let _ = perm_rx.try_recv();
    let _ = form_rx.try_recv();
    let perm_gen = ui.permissions_lane.generation;
    let form_gen = ui.forms_lane.generation;
    out.try_send(super::Result::Permissions(
        Some(vec![Permission {
            id: "perm_1".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec![],
            message: String::new(),
            supported: true,
            can_save: true,
            tool: None,
            diff: None,
        }]),
        perm_gen,
    ))
    .unwrap();
    out.try_send(super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![Form {
            id: "form_1".into(),
            title: String::new(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
            owner: Default::default(),
        }])),
        form_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.blocked());
    assert!(!ui.navigation_blocked());

    // 1. Uncertain permission POST timeout (ok=false) + failed follow-up GET (None), no SSE:
    //    must keep composer blocked, reply locked, and navigation blocked until a valid read.
    ui.reply_permission("perm_1".into(), "once");
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, generation) => generation,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::Result::ActPermission(false, None, None, act_gen))
        .unwrap();
    assert!(ui.poll());
    assert!(ui.error);
    assert!(ui.blocked());
    assert!(ui.navigation_blocked());
    assert!(ui.permissions_locked());

    ui.refresh_controls();
    let retry_perm_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Read(generation) => generation,
        _ => panic!("expected read-only retry on permission lane"),
    };
    let retry_form_gen = match form_rx.try_recv().unwrap() {
        super::PendingJob::Read(generation) => generation,
        _ => panic!("expected read-only retry on form lane"),
    };
    out.try_send(super::Result::Permissions(Some(vec![]), retry_perm_gen))
        .unwrap();
    out.try_send(super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![Form {
            id: "form_1".into(),
            title: String::new(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
            owner: Default::default(),
        }])),
        retry_form_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.blocked());
    assert!(!ui.navigation_blocked());

    // 2. Uncertain form cancel (ok=false, None) with dirty draft and typed reason, then
    //    workspace disappears: navigation must unblock so the dead tab can close, while
    //    composer/model/reply locks remain active even if late online/read results arrive.
    let mut draft = crate::agent_forms::Draft::default();
    draft.choose("typed answer");
    ui.drafts.insert(("form_1".into(), "q0".into()), draft);
    ui.reasons
        .insert("perm_1".into(), rune::edit::TextEdit::new("typed reason"));
    ui.cancel_form("form_1".into());
    let form_act_gen = match form_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, generation) => generation,
        _ => panic!("expected form cancel act"),
    };
    out.try_send(super::Result::ActForm(
        crate::agent_api::FormReplyOutcome::Failed,
        None,
        None,
        form_act_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.blocked());
    assert!(ui.navigation_blocked());
    assert!(ui.forms_locked());

    assert!(!ui.workspace_stopped("ws_other"));
    assert!(ui.navigation_blocked());
    assert!(ui.workspace_stopped("ws_dead"));
    assert!(ui.is_scope_missing());
    assert!(
        !ui.navigation_blocked(),
        "missing workspace must release tab-close/navigation lock even with dirty drafts or reasons"
    );
    assert!(ui.blocked());
    assert!(ui.model_locked());
    assert!(ui.permissions_locked());
    assert!(ui.forms_locked());

    // Late post-mutation failures, valid reads, stop failures, or online flips arriving after
    // workspace_stopped must neither set errors, dispatch VerifyIdle/reads, re-arm
    // navigation_blocked, nor unlock composer/model/reply controls.
    while jobs_rx.try_recv().is_ok() {}
    ui.online = true;
    ui.attention.observe_session(true, Some("/repo"));
    ui.attention.execution(Some("idle_1".into()));
    out.try_send(super::Result::ActPermission(false, None, None, act_gen))
        .unwrap();
    out.try_send(super::Result::ActForm(
        crate::agent_api::FormReplyOutcome::Failed,
        None,
        None,
        form_act_gen,
    ))
    .unwrap();
    out.try_send(super::Result::Stop(false)).unwrap();
    out.try_send(super::Result::Session(
        super::Snapshot {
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
    let perm_gen_now = ui.permissions_lane.generation;
    let form_gen_now = ui.forms_lane.generation;
    out.try_send(super::Result::Permissions(Some(vec![]), perm_gen_now))
        .unwrap();
    out.try_send(super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![])),
        form_gen_now,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.error);
    assert!(!ui.known);
    assert!(!ui.pending_known);
    assert!(jobs_rx.try_recv().is_err());
    assert!(!ui.navigation_blocked());
    assert!(ui.blocked());
    assert!(ui.model_locked());
    assert!(ui.permissions_locked());
    assert!(ui.forms_locked());
}

#[test]
fn bounded_permission_keeps_reject_active_while_disabling_approvals() {
    use rune::{Env, Runtime};

    let (jobs_tx, _jobs_rx) = super::bounded(4);
    let (perm_tx, perm_rx) = super::bounded(4);
    let (forms_tx, _forms_rx) = super::bounded(4);
    let (cat_tx, _cat_rx) = super::bounded(4);
    let (stop_tx, _stop_rx) = super::bounded(4);
    let (_out, results) = super::bounded(8);
    let handle = super::Handle {
        connection: None,
        workspace_id: None,
        session_id: String::new(),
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
    let mut ui = super::Ui::new(handle);
    while perm_rx.try_recv().is_ok() {}
    ui.permissions_lane.reading = false;
    ui.fixture_ready();
    ui.mark_pending_known();
    ui.permissions = vec![
        super::Permission {
            id: "perm_over".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec!["truncated".into()],
            message: String::new(),
            supported: false,
            can_save: true,
            tool: None,
            diff: None,
        },
        super::Permission {
            id: "perm_ok".into(),
            session_id: String::new(),
            action: "read".into(),
            resources: vec!["README.md".into()],
            message: String::new(),
            supported: true,
            can_save: true,
            tool: None,
            diff: None,
        },
    ];
    ui.selected = "perm_over".into();
    ui.reasons
        .insert("perm_over".into(), rune::edit::TextEdit::new("not safe"));
    ui.reasons
        .insert("perm_ok".into(), rune::edit::TextEdit::new(""));

    // Programmatic approvals on the bounded permission are ignored; reject dispatches.
    ui.reply_permission("perm_over".into(), "once");
    ui.reply_permission("perm_over".into(), "always");
    assert!(perm_rx.try_recv().is_err());

    let mut state = crate::init();
    state.phase = crate::Phase::Ready;
    state.agent = Some(ui);
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || super::view::view(s, cx, None, |_| None)),
        (960.0, 720.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    // Clicking disabled allow_once / allow_always must not dispatch anything.
    for key in ["allow_once", "allow_always"] {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
    assert!(perm_rx.try_recv().is_err());

    // Clicking reject on the bounded permission must dispatch Action::Permission(..., "reject", ...).
    let (x, y) = rt.find("reject").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    match perm_rx.try_recv() {
        Ok(super::PendingJob::Act(super::Action::Permission(id, decision, msg, _, _), _)) => {
            assert_eq!(id, "perm_over");
            assert_eq!(decision, "reject");
            assert_eq!(msg, "not safe");
        }
        other => panic!(
            "expected reject dispatch for bounded permission, got {}",
            other.is_ok()
        ),
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn incomplete_global_form_scan_retains_global_form_and_draft_until_scanned_clean() {
    use crate::files::test_http::{Http, wait};
    use std::sync::Arc;
    crate::platform::block_on(async {
        let http = Http::new().await;
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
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
    let (jobs, _incoming) = super::bounded(4);
    let (stop, _) = super::bounded(1);
    let (out, results) = super::bounded(4);
    let (forms_tx, forms_rx) = super::bounded(1);
    let (mut_tx, mut_rx) = super::bounded(1);
    let mut handle = super::Handle::test(jobs, stop, results);
    handle.forms = forms_tx;
    handle.form_mutations = Some(mut_tx);
    let mut ui = super::Ui::new(handle);
    ui.online = true;
    let generation = ui.forms_lane.generation;
    assert!(
        matches!(forms_rx.try_recv(), Ok(super::PendingJob::Read(g)) if g == generation),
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
                infer_websearch: false,
                owner: agent_api::FormOwner::Global(Some(agent_api::FormLocation {
                    directory: "/repo/.wt/155".into(),
                    workspace_id: None,
                })),
            }]
        } else {
            Vec::new()
        };
        out.try_send(super::Result::Forms(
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
                matches!(forms_rx.try_recv(), Ok(super::PendingJob::Read(g)) if g == generation),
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
        Ok(super::PendingJob::Act(agent_api::Action::Cancel(id, _), g))
            if id == "form_155" && g > stale_gen
    ));
    let active_gen = ui.forms_lane.generation;
    // Superseded background read completing must release `forms_lane.reading` while keeping the
    // active mutation busy and discarding the stale payload.
    out.try_send(super::Result::Forms(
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
    out.try_send(super::Result::ActFormOutcome(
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
        matches!(forms_rx.try_recv(), Ok(super::PendingJob::Read(g)) if g == active_gen),
        "confirmed Ok must trigger separate background reconciliation read"
    );
    out.try_send(super::Result::Forms(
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
        super::PendingJob::Read(g) => g,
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
    out.try_send(super::Result::Forms(
        Some(agent_api::FormsSnapshot::complete(Vec::new())),
        first_reconcile_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(
        matches!(forms_rx.try_recv(), Ok(super::PendingJob::Read(g)) if g == second_reconcile_gen),
        "superseded reconciliation read must release lane and dispatch trailing read"
    );
    out.try_send(super::Result::Forms(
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
    let (sf_tx, sf_rx) = super::bounded::<u64>(1);
    ui.handle.session_forms = Some(sf_tx);
    ui.refresh_forms();
    let stall_gen = ui.forms_lane.generation;
    assert_eq!(sf_rx.try_recv().ok(), Some(stall_gen));
    assert!(matches!(forms_rx.try_recv(), Ok(super::PendingJob::Read(g)) if g == stall_gen));
    assert!(ui.forms_lane.reading);
    assert!(ui.session_forms_reading);
    // While `handle.forms` is STILL occupied with the slow global sweep, an SSE hint triggers
    // a fresh `session_forms` read that completes immediately and makes the new session Form
    // visible and actionable without waiting for the stalled global sweep!
    out.try_send(super::Result::SessionForms(Some(Vec::new()), stall_gen))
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
    out.try_send(super::Result::SessionForms(
        Some(vec![Form {
            id: "form_urgent_session".into(),
            title: "Urgent session form".into(),
            fields: vec![],
            tool: None,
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

#[test]
fn global_only_sweep_preserves_mission_question_reveal_and_retires_covered_external_items() {
    let (jobs, _jobs_rx) = super::bounded(4);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let (forms_tx, forms_rx) = super::bounded(2);
    let (sf_tx, sf_rx) = super::bounded(2);
    let mut handle = super::Handle::test(jobs, stop, results);
    handle.session_id = "ses_active".into();
    handle.forms = forms_tx;
    handle.session_forms = Some(sf_tx);
    let mut ui = super::Ui::new(handle);
    ui.online = true;
    ui.dock_collapsed = true;

    // Drain initial reads and request a Mission question reveal before SessionForms arrives.
    let _ = forms_rx.try_recv();
    let _ = sf_rx.try_recv();
    ui.forms_lane.reading = false;
    ui.session_forms_reading = false;
    ui.reveal_mission_question(codenomad_client::missions::RequestIdentity {
        session_id: "worker".into(),
        id: "frm_mission_target".into(),
        form: true,
    });
    let gen_after = ui.forms_lane.generation;
    assert!(matches!(forms_rx.try_recv(), Ok(super::PendingJob::Read(g)) if g == gen_after));
    assert_eq!(sf_rx.try_recv().ok(), Some(gen_after));

    // 1. GlobalForms arrives FIRST (empty for session forms) while SessionForms is still in flight.
    //    It must NOT dismiss `mission_question` or mark session forms known!
    out.try_send(super::Result::GlobalForms(
        agent_api::FormsSnapshot {
            forms: vec![Form {
                id: "frm_other_wt".into(),
                title: "Other session form".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::OtherSession("ses_other".into()),
            }],
            global_complete: false,
            scanned_global_directories: vec!["/repo/.wt/200".into()],
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: vec!["/repo/.wt/200".into()],
            external_item_directories: vec![
                ("frm_other_wt".into(), "/repo/.wt/200".into()),
                ("perm_other_wt".into(), "/repo/.wt/200".into()),
            ],
            external_permissions: vec![super::Permission {
                id: "perm_other_wt".into(),
                session_id: "ses_other".into(),
                action: "bash".into(),
                resources: vec!["ls".into()],
                message: String::new(),
                supported: true,
                can_save: true,
                tool: None,
                diff: None,
            }],
            external_permissions_known: true,
            external_permissions_complete: false,
        },
        gen_after,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(
        !ui.forms_lane.known,
        "GlobalForms must not mark session forms known before SessionForms completes"
    );
    assert!(ui.forms.iter().any(|f| f.id == "frm_other_wt"));
    assert!(ui.permissions.iter().any(|p| p.id == "perm_other_wt"));

    // Drive `idle_markers::Tracker` alongside the dock to verify Needs Permission / Needs Input
    // session and tab badges follow partial directory coverage without leaking stale badges.
    let mut tracker = crate::workspace::Tracker::default();
    assert!(tracker.reconcile_agent_pending(&ui, 1.0, true));
    assert_eq!(
        tracker.row_status("ses_other", 1.0, true),
        Some(crate::workspace::SessionRowStatus::NeedsPermission),
        "discovered external permission must light up NeedsPermission badge"
    );
    assert!(tracker.any_needs_input());
    // Also track an item in an uncovered failing worktree (`/repo/.wt/failing`) that must survive.
    tracker.observe_form_created("ses_failing", "frm_failing_wt".into(), None, 1.0, true);
    tracker.record_request_dir(true, "frm_failing_wt", "/repo/.wt/failing");
    tracker.stamp_pending_hint(
        true,
        "ses_failing",
        "frm_failing_wt",
        codenomad_client::stream::pending_observation(),
    );

    // 2. SessionForms now arrives with the Mission question -> dock must open and select it!
    out.try_send(super::Result::SessionForms(
        Some(vec![Form {
            id: "frm_mission_target".into(),
            title: "Mission question".into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
            owner: agent_api::FormOwner::Session,
        }]),
        gen_after,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.forms_lane.known);
    assert_eq!(
        ui.selected, "frm_mission_target",
        "pending Mission question reveal must survive an earlier GlobalForms reply"
    );
    assert!(!ui.dock_collapsed);
    tracker.reconcile_agent_pending(&ui, 2.0, true);
    assert_eq!(
        tracker.row_status("ses_active", 2.0, true),
        Some(crate::workspace::SessionRowStatus::NeedsInput)
    );

    // 3. After a normal `refresh_forms()`, a subsequent partial GlobalForms sweep scans
    //    `/repo/.wt/200` cleanly and returns empty (while `/repo/.wt/failing` stays uncovered):
    //    `external_request_dirs` must have survived `refresh_forms()` so both the dock AND the
    //    tracker badges retire for `/repo/.wt/200`, while a newer SSE permission arriving AFTER
    //    the scan started and the uncovered failing worktree badge are both preserved.
    ui.refresh_forms();
    let gen_pass3 = ui.forms_lane.generation;
    let _ = forms_rx.try_recv();
    let _ = sf_rx.try_recv();
    // Simulate a brand-new SSE event arriving in `/repo/.wt/200` AFTER pass 3 started.
    let newer_sse_obs = codenomad_client::stream::pending_observation();
    tracker.observe_permission_asked("ses_newer_sse", "perm_newer_sse".into(), None, 3.0, true);
    tracker.record_request_dir(false, "perm_newer_sse", "/repo/.wt/200");
    tracker.stamp_pending_hint(false, "ses_newer_sse", "perm_newer_sse", newer_sse_obs);

    out.try_send(super::Result::GlobalForms(
        agent_api::FormsSnapshot {
            forms: Vec::new(),
            global_complete: false,
            scanned_global_directories: vec!["/repo/.wt/200".into()],
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: vec!["/repo/.wt/200".into()],
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: true,
            external_permissions_complete: false,
        },
        gen_pass3,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(
        !ui.forms.iter().any(|f| f.id == "frm_other_wt"),
        "settled OtherSession form must retire when its owning directory is scanned clean"
    );
    assert!(
        !ui.permissions.iter().any(|p| p.id == "perm_other_wt"),
        "settled external permission must retire when its owning directory is scanned clean"
    );
    assert!(
        ui.forms.iter().any(|f| f.id == "frm_mission_target"),
        "active session form must remain intact across partial global sweep"
    );
    assert!(tracker.reconcile_agent_pending(&ui, 4.0, true));
    assert_eq!(
        tracker.row_status("ses_other", 4.0, true),
        None,
        "partial clean scan of /repo/.wt/200 must clear both NeedsPermission and NeedsInput badges for ses_other"
    );
    assert_eq!(
        tracker.row_status("ses_newer_sse", 4.0, true),
        Some(crate::workspace::SessionRowStatus::NeedsPermission),
        "newer SSE event observed after the partial scan started must not be pruned"
    );
    assert_eq!(
        tracker.row_status("ses_failing", 4.0, true),
        Some(crate::workspace::SessionRowStatus::NeedsInput),
        "pending form in an uncovered failing worktree must remain lit"
    );
}

#[test]
fn form_badge_pruning_is_independent_of_dock_cap_and_arrival_order() {
    for global_first in [true, false] {
        let (jobs, _jobs_rx) = super::bounded(4);
        let (stop, _stop_rx) = super::bounded(2);
        let (out, results) = super::bounded(16);
        let (forms_tx, forms_rx) = super::bounded(4);
        let (sf_tx, sf_rx) = super::bounded(4);
        let mut handle = super::Handle::test(jobs, stop, results);
        handle.session_id = "ses_active".into();
        handle.forms = forms_tx;
        handle.session_forms = Some(sf_tx);
        let mut ui = super::Ui::new(handle);
        ui.online = true;
        let _ = forms_rx.try_recv();
        let _ = sf_rx.try_recv();
        ui.forms_lane.reading = false;
        ui.session_forms_reading = false;

        let mut tracker = crate::workspace::Tracker::default();
        // Pre-seed badges for all 127 live external sessions + 1 genuinely settled external session.
        for i in 0..127 {
            tracker.observe_form_created(
                &format!("ses_ext_{i}"),
                format!("frm_ext_{i}"),
                None,
                1.0,
                true,
            );
        }
        tracker.observe_form_created("ses_settled", "frm_settled".into(), None, 1.0, true);

        ui.refresh_forms();
        let generation = ui.forms_lane.generation;
        let _ = forms_rx.try_recv();
        let _ = sf_rx.try_recv();

        let global_forms: Vec<Form> = (0..127)
            .map(|i| Form {
                id: format!("frm_ext_{i}"),
                title: format!("External {i}"),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::OtherSession(format!("ses_ext_{i}")),
            })
            .collect();
        let session_forms = vec![
            Form {
                id: "frm_own_0".into(),
                title: "Own 0".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::Session,
            },
            Form {
                id: "frm_own_1".into(),
                title: "Own 1".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::Session,
            },
        ];
        let global_result = super::Result::GlobalForms(
            agent_api::FormsSnapshot {
                forms: global_forms,
                global_complete: true,
                scanned_global_directories: vec!["/repo".into()],
                scanned_unscoped_global: false,
                scanned_other_sessions: Vec::new(),
                attempted_global_directories: vec!["/repo".into()],
                external_item_directories: Vec::new(),
                external_permissions: Vec::new(),
                external_permissions_known: true,
                external_permissions_complete: true,
            },
            generation,
        );
        let session_result = super::Result::SessionForms(Some(session_forms), generation);

        if global_first {
            out.try_send(global_result).unwrap();
            out.try_send(session_result).unwrap();
        } else {
            out.try_send(session_result).unwrap();
            out.try_send(global_result).unwrap();
        }
        // Drain both replies in a single poll, mirroring concurrent worker completion.
        assert!(ui.poll());
        assert_eq!(
            ui.forms.len(),
            128,
            "dock display list stays capped at 128 rows (global_first={global_first})"
        );
        assert!(
            ui.forms_complete_rev != 0,
            "global completeness must not be withdrawn by dock display truncation (global_first={global_first})"
        );

        tracker.reconcile_agent_pending(&ui, 2.0, true);
        for i in 0..127 {
            assert_eq!(
                tracker.row_status(&format!("ses_ext_{i}"), 2.0, true),
                Some(crate::workspace::SessionRowStatus::NeedsInput),
                "still-pending external form #{i} must keep its badge regardless of dock cap or arrival order (global_first={global_first})"
            );
        }
        assert_eq!(
            tracker.row_status("ses_settled", 2.0, true),
            None,
            "genuinely settled external form must still be pruned in both arrival orders (global_first={global_first})"
        );
        assert_eq!(
            tracker.row_status("ses_active", 2.0, true),
            Some(crate::workspace::SessionRowStatus::NeedsInput)
        );
    }
}

#[test]
fn permission_badge_pruning_is_independent_of_dock_cap_across_partial_scans() {
    let (jobs, _jobs_rx) = super::bounded(4);
    let (stop, _stop_rx) = super::bounded(2);
    let (out, results) = super::bounded(16);
    let (forms_tx, forms_rx) = super::bounded(4);
    let (sf_tx, sf_rx) = super::bounded(4);
    let mut handle = super::Handle::test(jobs, stop, results);
    handle.session_id = "ses_active".into();
    handle.forms = forms_tx;
    handle.session_forms = Some(sf_tx);
    let mut ui = super::Ui::new(handle);
    ui.online = true;
    let _ = forms_rx.try_recv();
    let _ = sf_rx.try_recv();
    ui.forms_lane.reading = false;
    ui.session_forms_reading = false;

    let mut tracker = crate::workspace::Tracker::default();

    let make_perm = |id: &str, sid: &str| super::Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        tool: None,
        diff: None,
        supported: true,
        can_save: true,
    };

    // Scans 1 & 2: partial scan covers worktree A with `perm_a` still pending so
    // `external_perms_dir_coverage[A]` advances past `perm_a`'s observation stamp.
    for tick in [1.0_f64, 2.0_f64] {
        ui.refresh_forms();
        let generation = ui.forms_lane.generation;
        let _ = forms_rx.try_recv();
        let _ = sf_rx.try_recv();
        out.try_send(super::Result::GlobalForms(
            agent_api::FormsSnapshot {
                forms: Vec::new(),
                global_complete: false,
                scanned_global_directories: vec!["/repo/.wt/a".into()],
                scanned_unscoped_global: false,
                scanned_other_sessions: Vec::new(),
                attempted_global_directories: vec!["/repo/.wt/a".into()],
                external_item_directories: vec![("perm_a".into(), "/repo/.wt/a".into())],
                external_permissions: vec![make_perm("perm_a", "ses_a")],
                external_permissions_known: true,
                external_permissions_complete: false,
            },
            generation,
        ))
        .unwrap();
        assert!(ui.poll());
        tracker.reconcile_agent_pending(&ui, tick, true);
    }
    assert_eq!(
        tracker.row_status("ses_a", 2.0, true),
        Some(crate::workspace::SessionRowStatus::NeedsPermission)
    );

    // Scan 3: partial scan covers worktree B returning 128 new external permissions, filling the
    // 128-row dock display cap and evicting `perm_a` from `ui.permissions`.
    ui.refresh_forms();
    let generation = ui.forms_lane.generation;
    let _ = forms_rx.try_recv();
    let _ = sf_rx.try_recv();
    let perms_b: Vec<_> = (0..128)
        .map(|i| make_perm(&format!("perm_b_{i}"), &format!("ses_b_{i}")))
        .collect();
    let dirs_b: Vec<_> = (0..128)
        .map(|i| (format!("perm_b_{i}"), "/repo/.wt/b".into()))
        .collect();
    out.try_send(super::Result::GlobalForms(
        agent_api::FormsSnapshot {
            forms: Vec::new(),
            global_complete: false,
            scanned_global_directories: vec!["/repo/.wt/b".into()],
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: vec!["/repo/.wt/b".into()],
            external_item_directories: dirs_b,
            external_permissions: perms_b,
            external_permissions_known: true,
            external_permissions_complete: false,
        },
        generation,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(
        !ui.permissions.iter().any(|p| p.id == "perm_a"),
        "perm_a should be evicted from the 128-row dock list once worktree B fills all 128 slots"
    );

    tracker.reconcile_agent_pending(&ui, 3.0, true);
    assert_eq!(
        tracker.row_status("ses_a", 3.0, true),
        Some(crate::workspace::SessionRowStatus::NeedsPermission),
        "perm_a's badge must NOT be pruned when worktree B evicts it from the capped dock list"
    );
    for i in 0..128 {
        assert_eq!(
            tracker.row_status(&format!("ses_b_{i}"), 3.0, true),
            Some(crate::workspace::SessionRowStatus::NeedsPermission)
        );
    }

    // Scan 4: worktree A scans again with `perm_a` genuinely resolved -> badge IS pruned.
    ui.refresh_forms();
    let generation = ui.forms_lane.generation;
    let _ = forms_rx.try_recv();
    let _ = sf_rx.try_recv();
    out.try_send(super::Result::GlobalForms(
        agent_api::FormsSnapshot {
            forms: Vec::new(),
            global_complete: false,
            scanned_global_directories: vec!["/repo/.wt/a".into()],
            scanned_unscoped_global: false,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: vec!["/repo/.wt/a".into()],
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: true,
            external_permissions_complete: false,
        },
        generation,
    ))
    .unwrap();
    assert!(ui.poll());
    tracker.reconcile_agent_pending(&ui, 4.0, true);
    assert_eq!(
        tracker.row_status("ses_a", 4.0, true),
        None,
        "once worktree A scans clean without perm_a, its badge must prune"
    );
}

#[test]
fn transient_session_refresh_failure_keeps_known_session_sendable_and_retries_unknown_or_reconciling()
 {
    let (jobs_tx, jobs_rx) = super::bounded(4);
    let (perm_tx, perm_rx) = super::bounded(4);
    let (forms_tx, forms_rx) = super::bounded(4);
    let (cat_tx, _cat_rx) = super::bounded(4);
    let (stop_tx, _stop_rx) = super::bounded(4);
    let (out, results) = super::bounded(8);
    let handle = super::Handle {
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
    let mut ui = super::Ui::new(handle);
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
    out.try_send(super::Result::Session(
        super::Snapshot {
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
        matches!(jobs_rx.try_recv(), Ok(super::Job::Read(false, _))),
        "unknown session must schedule an automatic read-only retry"
    );

    // Recovery read succeeds and settles permissions/forms -> composer unblocks.
    out.try_send(super::Result::Session(
        super::Snapshot {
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
    out.try_send(super::Result::Permissions(
        Some(vec![]),
        ui.permissions_lane.generation,
    ))
    .unwrap();
    out.try_send(super::Result::Forms(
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
    assert!(matches!(jobs_rx.try_recv(), Ok(super::Job::Read(false, _))));
    out.try_send(super::Result::Session(
        super::Snapshot {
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
    ui.permissions = vec![super::Permission {
        id: "perm_retry".into(),
        session_id: "ses_live".into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        supported: true,
        can_save: true,
        tool: None,
        diff: None,
    }];
    ui.reply_permission("perm_retry".into(), "once");
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::Result::ActPermission(false, None, None, act_gen))
        .unwrap();
    assert!(ui.poll());
    assert!(ui.permissions_lane.reconciling);
    assert!(ui.blocks_prompt(false));

    ui.poll_recovery_reads(20.0, &mut tx);
    assert!(perm_rx.try_recv().is_err());
    ui.poll_recovery_reads(21.1, &mut tx);
    let retry_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Read(g) => g,
        _ => panic!("expected read-only reconciliation retry, never a replayed Act"),
    };
    out.try_send(super::Result::Permissions(Some(vec![]), retry_gen))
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
    let (jobs, _jobs_rx) = super::bounded(8);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle::test(jobs, stop, results));
    ui.online = true;

    // A passing permissions read failure (#1953): shown, retried on its own, locking nothing.
    let generation = ui.permissions_lane.generation;
    assert!(
        out.try_send(super::Result::Permissions(Some(vec![]), generation))
            .is_ok()
    );
    ui.poll();
    assert!(
        out.try_send(super::Result::Permissions(None, generation))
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
        out.try_send(super::Result::Permissions(Some(vec![]), generation))
            .is_ok()
    );
    ui.poll();
    assert!(!ui.error, "the next successful read clears it");

    // A failed action stays shown after a successful read.
    assert!(
        out.try_send(super::Result::Act(false, snapshot(true), None, 0))
            .is_ok()
    );
    ui.poll();
    assert!(ui.error);
    assert!(
        out.try_send(super::Result::Session(snapshot(true), None, false, 0))
            .is_ok()
    );
    ui.poll();
    assert!(ui.error, "a read does not hide a failed action");
}

#[test]
fn external_permission_reconcile_merges_target_session_and_locks_when_owner_read_fails() {
    use crate::agent_api::{FormsSnapshot, Permission};
    let (jobs, _jobs_rx) = super::bounded(8);
    let (permissions, perm_rx) = super::bounded(8);
    let (forms, _form_rx) = super::bounded(8);
    let (catalog, _catalog_rx) = super::bounded(8);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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
        can_save: true,
        tool: None,
        diff: None,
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
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };

    // Owning-session read fails after a failed external permission reply: dock stays locked.
    let rev_before = ui.external_requests_rev;
    out.try_send(super::Result::ActPermission(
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
    out.try_send(super::Result::Permissions(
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
        super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected targeted ReadSession for ses_b"),
    };
    out.try_send(super::Result::ExternalSessionPermissions(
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
fn failed_external_permission_reply_and_refresh_controls_invalidate_stale_deferred_diff() {
    use crate::agent_api::{FormsSnapshot, Permission, PermissionDiff};
    let (jobs, _jobs_rx) = super::bounded(8);
    let (permissions, perm_rx) = super::bounded(8);
    let (forms, _form_rx) = super::bounded(8);
    let (catalog, _catalog_rx) = super::bounded(8);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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

    let deferred_perm = Permission {
        id: "perm_ext".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec!["src/main.rs".into()],
        message: String::new(),
        supported: true,
        can_save: true,
        tool: None,
        diff: Some(PermissionDiff::Deferred),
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
            external_permissions: vec![deferred_perm.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    ui.selected = "perm_ext".into();
    ui.poll();
    let detail_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::PermissionDetail(Some(sid), id, g) => {
            assert_eq!(sid, "ses_b");
            assert_eq!(id, "perm_ext");
            g
        }
        _ => panic!("expected initial PermissionDetail fetch"),
    };
    let stale_diff = PermissionDiff::Source {
        text: "-old\n+v1\n".into(),
        path: Some("src/main.rs".into()),
    };
    out.try_send(super::Result::PermissionDetail(
        "perm_ext".into(),
        detail_gen,
        Some(Permission {
            diff: Some(stale_diff.clone()),
            ..deferred_perm.clone()
        }),
    ))
    .unwrap();
    ui.poll();
    assert_eq!(ui.permissions[0].diff.as_ref(), Some(&stale_diff));

    // User approves with stale diff and server rejects (e.g. 409 permission_diff_changed).
    assert!(ui.reply_permission("perm_ext".into(), "once"));
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::Result::ActPermission(
        false,
        Some((
            "perm_ext".into(),
            "ses_b".into(),
            Some(vec![deferred_perm.clone()]),
        )),
        Some(vec![]),
        act_gen,
    ))
    .unwrap();
    ui.poll();
    assert_eq!(
        ui.permissions[0].diff,
        Some(PermissionDiff::Deferred),
        "failed external permission reply must clear stale cached diff"
    );
    // Subsequent GlobalForms scan must NOT graft back the stale diff.
    ui.apply_forms(
        Some(FormsSnapshot {
            forms: vec![],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![deferred_perm.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    assert_eq!(ui.permissions[0].diff, Some(PermissionDiff::Deferred));
    // And poll() must have queued a fresh PermissionDetail fetch for the updated diff.
    let refetch_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::PermissionDetail(Some(sid), id, g) => {
            assert_eq!(sid, "ses_b");
            assert_eq!(id, "perm_ext");
            g
        }
        _ => panic!("expected fresh PermissionDetail fetch after failed external reply"),
    };
    let fresh_diff = PermissionDiff::Source {
        text: "-old\n+v2\n".into(),
        path: Some("src/main.rs".into()),
    };
    out.try_send(super::Result::PermissionDetail(
        "perm_ext".into(),
        refetch_gen,
        Some(Permission {
            diff: Some(fresh_diff.clone()),
            ..deferred_perm.clone()
        }),
    ))
    .unwrap();
    ui.poll();
    assert_eq!(ui.permissions[0].diff.as_ref(), Some(&fresh_diff));

    // Manual refresh_controls() must also clear cached external permission detail (Source or Unavailable).
    ui.refresh_controls();
    assert_eq!(
        ui.permissions[0].diff,
        Some(PermissionDiff::Deferred),
        "refresh_controls must reset cached external permission diff to Deferred"
    );
    ui.permissions[0].diff = Some(PermissionDiff::Unavailable);
    ui.permission_detail_loaded = Some("perm_ext".into());
    ui.refresh_controls();
    assert_eq!(
        ui.permissions[0].diff,
        Some(PermissionDiff::Deferred),
        "refresh_controls must also reset cached Unavailable permission diff to Deferred"
    );
}

#[test]
fn external_permission_reconcile_handles_own_session_events_and_reject_while_unknown() {
    use crate::agent_api::{FormsSnapshot, Permission};
    let (jobs, _jobs_rx) = super::bounded(8);
    let (permissions, perm_rx) = super::bounded(8);
    let (forms, _form_rx) = super::bounded(8);
    let (catalog, _catalog_rx) = super::bounded(8);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(16);
    let mut ui = super::Ui::new(super::Handle {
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
        can_save: true,
        tool: None,
        diff: None,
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
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    // SSE resolves `perm_own_old` and announces `perm_own_new` while ActPermission is in flight.
    ui.resolve_request(false, "perm_own_old");
    ui.notice_request(false, "perm_own_new".into());
    out.try_send(super::Result::ActPermission(
        false,
        Some(("perm_ext".into(), "ses_b".into(), None)),
        Some(vec![perm_own_old.clone()]),
        act_gen,
    ))
    .unwrap();
    ui.poll();
    let read_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected trailing ReadSession carrying both active and target snapshots"),
    };
    out.try_send(super::Result::ExternalSessionPermissions(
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
    out.try_send(super::Result::Permissions(None, failed_gen))
        .unwrap();
    ui.poll();
    assert!(!ui.permissions_lane.known);
    assert!(ui.permissions_lane.read_failed);

    assert!(ui.reply_permission("perm_ext".into(), "reject"));
    let reject_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected external reject act"),
    };
    out.try_send(super::Result::ActPermission(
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
        super::PendingJob::Read(g) => g,
        _ => panic!("expected passive active-session PendingJob::Read retry"),
    };
    out.try_send(super::Result::Permissions(Some(vec![]), recover_gen))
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
        let (wake_tx, wake_rx) = super::bounded::<()>(16);
        let wake = Arc::new(move || {
            let _ = wake_tx.try_send(());
        });
        let mut ui = super::Ui::new(super::start(http.backend.clone(), wake));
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
            can_save: true,
            tool: None,
            diff: None,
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

#[test]
fn external_permission_reconcile_clears_error_on_recovery_unlocks_on_exhausted_retries_and_cleans_aux_state()
 {
    use crate::agent_api::{FormsSnapshot, Permission};
    let (jobs, _jobs_rx) = super::bounded(8);
    let (permissions, perm_rx) = super::bounded(16);
    let (forms, form_rx) = super::bounded(16);
    let (catalog, _catalog_rx) = super::bounded(8);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(32);
    let mut ui = super::Ui::new(super::Handle {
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
    while form_rx.try_recv().is_ok() {}

    let mk_perm = |id: &str, sid: &str| Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec!["git status".into()],
        message: String::new(),
        supported: true,
        can_save: true,
        tool: None,
        diff: None,
    };
    let perm_b = mk_perm("perm_b", "ses_b");
    let perm_c = mk_perm("perm_c", "ses_c");

    ui.apply_forms(
        Some(FormsSnapshot {
            forms: vec![],
            global_complete: true,
            scanned_global_directories: vec![],
            scanned_unscoped_global: false,
            scanned_other_sessions: vec![],
            attempted_global_directories: vec![],
            external_item_directories: vec![],
            external_permissions: vec![perm_b.clone(), perm_c.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    ui.reasons.get_mut("perm_b").unwrap().insert("deny b");
    ui.reasons.get_mut("perm_c").unwrap().insert("keep c");
    assert!(
        ui.external_permission_ids
            .get("ses_b")
            .is_some_and(|s| s.contains("perm_b"))
    );
    assert!(
        ui.external_permission_ids
            .get("ses_c")
            .is_some_and(|s| s.contains("perm_c"))
    );

    // 1. A failed retry keeps error=true; a subsequent successful ReadSession retry clears
    //    permissions_lane.error and cleans up retired ses_b's external_permission_ids & reasons
    //    while preserving ses_c.
    assert!(ui.reply_permission("perm_b".into(), "once"));
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::Result::ActPermission(
        false,
        Some(("perm_b".into(), "ses_b".into(), None)),
        Some(vec![]),
        act_gen,
    ))
    .unwrap();
    ui.poll();
    assert!(ui.permissions_lane.error);
    assert!(ui.permissions_lane.reconciling);

    let mut tx = rune::Tx::default();
    ui.poll_recovery_reads(10.0, &mut tx);
    ui.poll_recovery_reads(11.1, &mut tx);
    let retry1 = match perm_rx.try_recv().unwrap() {
        super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected ReadSession retry 1"),
    };
    out.try_send(super::Result::ExternalSessionPermissions(
        "ses_b".into(),
        Some(vec![]),
        None,
        retry1,
    ))
    .unwrap();
    ui.poll();
    assert!(ui.permissions_lane.error);
    assert!(ui.permissions_lane.reconciling);

    ui.poll_recovery_reads(20.0, &mut tx);
    ui.poll_recovery_reads(25.0, &mut tx);
    let retry2 = match perm_rx.try_recv().unwrap() {
        super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected ReadSession retry 2"),
    };
    out.try_send(super::Result::ExternalSessionPermissions(
        "ses_b".into(),
        Some(vec![]),
        Some(vec![]),
        retry2,
    ))
    .unwrap();
    ui.poll();
    assert!(
        !ui.permissions_lane.error,
        "successful ExternalSessionPermissions retry must clear stuck permissions_lane.error"
    );
    assert!(!ui.permissions_lane.reconciling);
    assert!(!ui.external_permission_ids.contains_key("ses_b"));
    assert!(!ui.reasons.contains_key("perm_b"));
    assert!(
        ui.external_permission_ids
            .get("ses_c")
            .is_some_and(|s| s.contains("perm_c"))
    );
    assert_eq!(
        ui.reasons.get("perm_c").map(|e| e.text.as_str()),
        Some("keep c")
    );
    // Clear unsaved reason draft before verifying navigation_blocked() reflects only reconciling.
    ui.reasons.get_mut("perm_c").unwrap().text.clear();
    // Reset reconcile_retry_attempts via poll_recovery_reads while not reconciling.
    ui.poll_recovery_reads(30.0, &mut tx);

    // 2. Exhausting MAX_RECOVERY_ATTEMPTS (5) failed ReadSession retries releases the lock
    //    back to dev's active-session read path instead of stranding the dock/prompt/navigation.
    assert!(ui.reply_permission("perm_c".into(), "once"));
    let act_gen2 = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::Result::ActPermission(
        false,
        Some(("perm_c".into(), "ses_c".into(), None)),
        Some(vec![]),
        act_gen2,
    ))
    .unwrap();
    ui.poll();
    assert!(ui.permissions_lane.reconciling);
    assert!(ui.permissions_locked());
    assert!(ui.navigation_blocked());
    assert!(ui.blocks_prompt(false));

    let mut clock = 100.0;
    for _ in 0..5 {
        ui.poll_recovery_reads(clock, &mut tx);
        clock += 20.0;
        ui.poll_recovery_reads(clock, &mut tx);
        let rgen = match perm_rx.try_recv().unwrap() {
            super::PendingJob::ReadSession(sid, g) => {
                assert_eq!(sid, "ses_c");
                g
            }
            _ => panic!("expected ReadSession retry"),
        };
        out.try_send(super::Result::ExternalSessionPermissions(
            "ses_c".into(),
            Some(vec![]),
            None,
            rgen,
        ))
        .unwrap();
        ui.poll();
        assert!(ui.permissions_lane.reconciling);
    }

    while form_rx.try_recv().is_ok() {}
    ui.forms_lane.reading = false;
    clock += 20.0;
    ui.poll_recovery_reads(clock, &mut tx);
    assert!(
        !ui.permissions_lane.reconciling,
        "exhausted external permission retries must release reconciling lock"
    );
    assert!(!ui.navigation_blocked());
    assert!(!ui.blocks_prompt(false));
    let fallback_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Read(g) => g,
        _ => panic!("bounded fallback must return to active-session PendingJob::Read"),
    };
    out.try_send(super::Result::Permissions(Some(vec![]), fallback_gen))
        .unwrap();
    ui.poll();
    assert!(!ui.permissions_locked());
    assert!(matches!(form_rx.try_recv(), Ok(super::PendingJob::Read(_))));
}

#[test]
fn failed_own_permission_reply_invalidates_only_acted_loaded_detail() {
    use crate::agent_api::{FormsSnapshot, Permission, PermissionDiff};
    let (jobs, _jobs_rx) = super::bounded(8);
    let (permissions, perm_rx) = super::bounded(8);
    let (forms, _form_rx) = super::bounded(8);
    let (catalog, _catalog_rx) = super::bounded(8);
    let (stop, _stop_rx) = super::bounded(1);
    let (out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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

    let own_diff = PermissionDiff::Source {
        text: "-a\n+b\n".into(),
        path: Some("src/own.rs".into()),
    };
    let ext_diff = PermissionDiff::Source {
        text: "-x\n+y\n".into(),
        path: Some("src/ext.rs".into()),
    };
    let perm_own = Permission {
        id: "perm_own".into(),
        session_id: "ses_active".into(),
        action: "edit".into(),
        resources: vec!["src/own.rs".into()],
        message: String::new(),
        supported: true,
        can_save: true,
        tool: None,
        diff: Some(PermissionDiff::Deferred),
    };
    let perm_ext = Permission {
        id: "perm_ext".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec!["src/ext.rs".into()],
        message: String::new(),
        supported: true,
        can_save: true,
        tool: None,
        diff: Some(ext_diff.clone()),
    };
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
            external_permissions: vec![perm_ext],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    ui.selected = "perm_own".into();
    ui.poll();
    let detail_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::PermissionDetail(None, id, g) => {
            assert_eq!(id, "perm_own");
            g
        }
        _ => panic!("expected own PermissionDetail fetch"),
    };
    out.try_send(super::Result::PermissionDetail(
        "perm_own".into(),
        detail_gen,
        Some(Permission {
            diff: Some(own_diff.clone()),
            ..perm_own
        }),
    ))
    .unwrap();
    ui.poll();
    assert_eq!(
        ui.permissions
            .iter()
            .find(|p| p.id == "perm_own")
            .and_then(|p| p.diff.as_ref()),
        Some(&own_diff)
    );

    // Own permission reply fails AND post-reply snapshot fails (`None`):
    // only `perm_own`'s loaded detail resets to Deferred, while `perm_ext` stays intact.
    assert!(ui.reply_permission("perm_own".into(), "once"));
    let act_gen = match perm_rx.try_recv().unwrap() {
        super::PendingJob::Act(_, g) => g,
        _ => panic!("expected own permission act"),
    };
    out.try_send(super::Result::ActPermission(false, None, None, act_gen))
        .unwrap();
    ui.poll();
    assert_eq!(
        ui.permissions
            .iter()
            .find(|p| p.id == "perm_own")
            .and_then(|p| p.diff.as_ref()),
        Some(&PermissionDiff::Deferred),
        "failed own permission reply must invalidate its own loaded diff"
    );
    assert_eq!(
        ui.permissions
            .iter()
            .find(|p| p.id == "perm_ext")
            .and_then(|p| p.diff.as_ref()),
        Some(&ext_diff),
        "failed own permission reply must not disturb unrelated external permission diff"
    );
}

#[test]
fn bounded_one_full_channels_preserve_trailing_refreshes_and_verify_idle() {
    let (jobs, jobs_rx) = super::bounded(1);
    let (permissions, perm_rx) = super::bounded(1);
    let (forms, forms_rx) = super::bounded(1);
    let (catalog, catalog_rx) = super::bounded(2);
    let (stop, _stop_rx) = super::bounded(1);
    let (_out, results) = super::bounded(8);
    let mut ui = super::Ui::new(super::Handle {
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
    ui.handle
        .permissions
        .try_send(super::PendingJob::PermissionDetail(
            None,
            "perm_1".into(),
            0,
        ))
        .unwrap();
    ui.refresh_permissions();
    assert!(!ui.permissions_lane.reading);
    assert!(ui.permissions_lane.trailing);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(super::PendingJob::PermissionDetail(..))
    ));
    ui.poll();
    assert!(ui.permissions_lane.reading);
    assert!(!ui.permissions_lane.trailing);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(super::PendingJob::Read(generation)) if generation == ui.permissions_lane.generation
    ));

    // Full `handle.jobs` (e.g. a queued VerifyIdle) marks session trailing instead of dropping.
    ui.handle
        .jobs
        .try_send(super::Job::VerifyIdle("idle_1".into(), "/repo".into()))
        .unwrap();
    ui.refresh_session(true);
    assert!(!ui.reading);
    assert_eq!(ui.trailing, Some(true));
    assert!(matches!(jobs_rx.try_recv(), Ok(super::Job::VerifyIdle(..))));
    ui.poll();
    assert!(ui.reading);
    assert!(ui.trailing.is_none());
    assert!(matches!(jobs_rx.try_recv(), Ok(super::Job::Read(true, _))));

    // Full `handle.jobs` while dispatching VerifyIdle requeues instead of losing the check.
    ui.reading = false;
    ui.busy = false;
    ui.trailing = None;
    ui.attention.observe_session(true, Some("/repo"));
    ui.attention.execution(Some("exec_2".into()));
    ui.handle
        .jobs
        .try_send(super::Job::VerifyIdle("exec_1".into(), "/repo".into()))
        .unwrap();
    ui.poll();
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::Job::VerifyIdle(id, _)) if id == "exec_1"
    ));
    ui.poll();
    assert!(matches!(
        jobs_rx.try_recv(),
        Ok(super::Job::VerifyIdle(id, dir)) if id == "exec_2" && dir == "/repo"
    ));

    // Full `handle.catalog` marks catalog_trailing instead of dropping model refresh.
    ui.handle
        .catalog
        .try_send(super::CatalogJob::Agents("/repo".into(), 0))
        .unwrap();
    ui.handle
        .catalog
        .try_send(super::CatalogJob::Providers("/repo".into(), 0))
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
        Ok(super::CatalogJob::Models(dir, _)) if dir == "/repo"
    ));
}
