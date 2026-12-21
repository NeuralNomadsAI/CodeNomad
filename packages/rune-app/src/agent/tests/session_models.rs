use crate::agent_api::{self, Form};
use serde_json::json;

#[test]
fn terminal_event_fences_only_activity_in_a_pending_control_response() {
    let (jobs, incoming) = super::super::bounded(1);
    let (stop, _) = super::super::bounded(1);
    let (out, results) = super::super::bounded(1);
    let mut ui = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::super::Job::Read(true, 0))
    ));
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
        out.try_send(super::super::Result::Read(
            snapshot(vec![Form {
                tool: None,
                kind: None,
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
        Ok(super::super::Job::Read(false, 0))
    ));
    assert!(
        out.try_send(super::super::Result::Read(snapshot(vec![]), false, 0))
            .is_ok()
    );
    assert!(ui.poll());
    assert!(ui.running);
}

#[test]
fn observed_running_false_during_initial_unknown_read_fences_stale_running_session_result() {
    let (jobs, incoming) = super::super::bounded(1);
    let (stop, _) = super::super::bounded(1);
    let (out, results) = super::super::bounded(1);
    let mut ui = super::super::Ui::new(super::super::Handle::test(jobs, stop, results));
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::super::Job::Read(true, 0))
    ));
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
        out.try_send(super::super::Result::Session(stale, None, false, 0))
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
    use super::super::{Handle, Job, Result, Ui, bounded};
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
    let (jobs, incoming) = super::super::bounded(4);
    let (permissions, perm_incoming) = super::super::bounded(4);
    let (forms, form_incoming) = super::super::bounded(4);
    let (catalog, _catalog_incoming) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
    let (_, results) = super::super::bounded(1);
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
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::super::Job::Read(true, 0))
    ));
    assert!(matches!(
        perm_incoming.try_recv(),
        Ok(super::super::PendingJob::Read(1))
    ));
    assert!(matches!(
        form_incoming.try_recv(),
        Ok(super::super::PendingJob::Read(1))
    ));
    ui.reading = false;
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.mark_pending_known();
    ui.online = true;
    let model = super::super::Model {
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
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: None,
        detail: None,
        review_v2: false,
    });
    ui.reply_permission("live_perm".into(), "once");
    assert!(matches!(
        perm_incoming.try_recv(),
        Ok(super::super::PendingJob::Act(agent_api::Action::Permission(id, decision, _, _, _), 2))
            if id == "live_perm" && decision == "once"
    ));
    assert!(ui.permissions_lane.busy);
    ui.forms.push(Form {
        id: "live_form".into(),
        title: "Confirm".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: Default::default(),
    });
    ui.cancel_form("live_form".into());
    assert!(matches!(
        form_incoming.try_recv(),
        Ok(super::super::PendingJob::Act(agent_api::Action::Cancel(id, _), 2)) if id == "live_form"
    ));
    assert!(ui.forms_lane.busy);
    ui.models.push(model.clone());
    ui.choose_model(model.reference);
    assert!(matches!(
        incoming.try_recv(),
        Ok(super::super::Job::Act(agent_api::Action::Model(_), 0))
    ));
    assert!(ui.busy);
    assert!(!ui.picker);
}

#[test]
fn model_selection_survives_running_turn_events_and_the_idle_session_refresh() {
    use super::super::{Handle, Job, Result, Ui, bounded};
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
    let (handle, jobs, _keep) = super::super::Handle::test_with_jobs();
    let mut previous_session = super::super::Ui::new(handle);
    assert!(matches!(jobs.try_recv(), Ok(super::super::Job::Read(..))));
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
    let Ok(super::super::Job::PickModel(_, _, receipt)) = jobs.try_recv() else {
        panic!("model pick must dispatch");
    };
    drop(previous_session);
    s.renew_scope();
    let (new_handle, new_jobs, _keep) = super::super::Handle::test_with_jobs();
    let mut reopened = super::super::Ui::new(new_handle);
    assert!(matches!(
        new_jobs.try_recv(),
        Ok(super::super::Job::Read(..))
    ));
    reopened.fixture_ready();
    s.agent = Some(reopened);
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert!(s.agent.as_ref().unwrap().blocks_prompt(false));

    receipt.try_send(true).unwrap();
    crate::composer::recall::remember_confirmed_model_picks(&mut s);
    assert!(matches!(
        new_jobs.try_recv(),
        Ok(super::super::Job::Read(false, 0))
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

#[test]
fn stale_catalog_response_for_previous_directory_or_generation_is_discarded() {
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (permissions, _perm_rx) = super::super::bounded(4);
    let (forms, _form_rx) = super::super::bounded(4);
    let (catalog, catalog_rx) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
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
    let model = |id: &str| super::super::Model {
        reference: json!({"id": id, "providerID": "p"}),
        label: id.into(),
        included: false,
        limit: None,
    };

    ui.refresh_catalog("/repo-a".into());
    let super::super::CatalogJob::Models(dir_a, gen_a) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_a, "/repo-a");
    // A newer directory refresh starts while /repo-a is still in flight.
    ui.refresh_catalog("/repo-b".into());
    let gen_b = ui.catalog_generation;
    assert_ne!(gen_a, gen_b);

    // Late response for /repo-a (stale generation and directory) must be ignored completely.
    out.try_send(super::super::Result::Catalog(
        Some(vec![model("stale-model")]),
        "/repo-a".into(),
        gen_a,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(!ui.error);

    // The trailing /repo-b read was dispatched with gen_b; its response publishes cleanly.
    let super::super::CatalogJob::Models(dir_b, dispatched_gen) = catalog_rx.try_recv().unwrap()
    else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_b, "/repo-b");
    assert_eq!(dispatched_gen, gen_b);
    out.try_send(super::super::Result::Catalog(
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
    let (jobs, jobs_rx) = super::super::bounded(4);
    let (permissions, _perm_rx) = super::super::bounded(4);
    let (forms, _form_rx) = super::super::bounded(4);
    let (catalog, catalog_rx) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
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
    let _ = jobs_rx.try_recv();
    let model = |id: &str| super::super::Model {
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
    out.try_send(super::super::Result::Session(
        snap("/repo-a"),
        Some("/repo-a".into()),
        true,
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    let super::super::CatalogJob::Models(dir_a, gen_a) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_a, "/repo-a");
    assert!(ui.model_locked());
    out.try_send(super::super::Result::Catalog(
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
    out.try_send(super::super::Result::Session(
        snap("/repo-b"),
        Some("/repo-b".into()),
        false,
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    let super::super::CatalogJob::Models(dir_b, gen_b) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_b, "/repo-b");
    // Stale /repo-a catalog cannot overwrite /repo-b.
    out.try_send(super::super::Result::Catalog(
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
    out.try_send(super::super::Result::Catalog(
        Some(vec![model("model-b")]),
        "/repo-b".into(),
        gen_b,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.model_locked());
    assert_eq!(ui.models[0].label, "model-b");

    // Action result discovers directory changed to /repo-c: clears /repo-b and dispatches /repo-c catalog.
    out.try_send(super::super::Result::Act(
        true,
        snap("/repo-c"),
        Some("/repo-c".into()),
        0,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    let super::super::CatalogJob::Models(dir_c, gen_c) = catalog_rx.try_recv().unwrap() else {
        panic!("expected models catalog job");
    };
    assert_eq!(dir_c, "/repo-c");
    out.try_send(super::super::Result::Catalog(
        Some(vec![model("model-c")]),
        "/repo-c".into(),
        gen_c,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(!ui.model_locked());
    assert_eq!(ui.models[0].label, "model-c");

    // Rebinding clears previously published models immediately so old binding's rows cannot be picked.
    let (jobs2, _) = super::super::bounded(4);
    let (stop2, _) = super::super::bounded(1);
    let (_, results2) = super::super::bounded(4);
    ui.test_apply_forms(vec![Form {
        id: "form-old-workspace".into(),
        owner: crate::agent_api::FormOwner::OtherSession("ses_old".into()),
        title: "Question".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
    }]);
    ui.rebind(super::super::Handle::test(jobs2, stop2, results2));
    assert!(ui.models.is_empty());
    assert!(ui.model_locked());
    assert!(ui.forms.is_empty());
    assert!(!ui.has_session_form("ses_old"));
}
