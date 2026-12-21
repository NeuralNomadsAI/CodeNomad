use crate::{
    agent_api::Form,
    agent_forms::{self, Draft},
};
use serde_json::json;

#[test]
fn native_questions_keep_typed_defaults_conditions_and_validation() {
    let form = Form {
        tool: None,
        kind: None,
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
fn composer_stays_blocked_until_reconciliation_read_after_superseded_pending_reply() {
    use crate::agent_api::Permission;
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (permissions, perm_rx) = super::super::bounded(4);
    let (forms, form_rx) = super::super::bounded(4);
    let (catalog, _catalog_rx) = super::super::bounded(4);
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
    ui.known = true;
    ui.reading = false;
    let _ = perm_rx.try_recv();
    let _ = form_rx.try_recv();
    let initial_perm_gen = ui.permissions_lane.generation;
    out.try_send(super::super::Result::Permissions(
        Some(vec![Permission {
            id: "perm_1".into(),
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
        super::super::PendingJob::Read(generation) => generation,
        _ => panic!("expected passive permission read"),
    };
    out.try_send(super::super::Result::Permissions(
        Some(vec![Permission {
            id: "perm_1".into(),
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
        super::super::PendingJob::Act(_, generation) => generation,
        _ => panic!("expected permission act"),
    };

    // 2. SSE resolution arrives BEFORE the worker's post-POST HTTP response finishes.
    ui.resolve_request(false, "perm_1");
    let reconcile_gen = ui.permissions_lane.generation;
    assert_ne!(reconcile_gen, act_gen);
    assert!(ui.blocked());

    // 3. Worker's post-POST HTTP result returns with superseded act_gen: dock still shows perm_1
    // while the trailing reconciliation read is dispatched -> composer MUST stay blocked!
    out.try_send(super::super::Result::ActPermission(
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
        Ok(super::super::PendingJob::Read(generation)) if generation == reconcile_gen
    ));

    // 4. If the reconciliation read fails, composer & navigation stay blocked and the reply
    // button stays locked; user retries via refresh_controls (read only, never replaying POST).
    out.try_send(super::super::Result::Permissions(None, reconcile_gen))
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
        super::super::PendingJob::Read(generation) => generation,
        _ => panic!("refresh_controls must retry with a read, never replaying the reply"),
    };
    out.try_send(super::super::Result::Permissions(Some(vec![]), retry_gen))
        .unwrap();
    assert!(ui.poll());
    assert!(ui.permissions.is_empty());
    assert!(!ui.blocked());
    assert!(!ui.navigation_blocked());
}

#[test]
fn uncertain_reply_failure_without_sse_keeps_lock_until_read_and_unblocks_on_missing_scope() {
    use crate::agent_api::{Form, Permission};
    let (jobs, jobs_rx) = super::super::bounded(4);
    let (permissions, perm_rx) = super::super::bounded(4);
    let (forms, form_rx) = super::super::bounded(4);
    let (catalog, _catalog_rx) = super::super::bounded(4);
    let (stop, _) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let mut ui = super::super::Ui::new(super::super::Handle {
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
    out.try_send(super::super::Result::Permissions(
        Some(vec![Permission {
            id: "perm_1".into(),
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
        }]),
        perm_gen,
    ))
    .unwrap();
    out.try_send(super::super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![Form {
            id: "form_1".into(),
            title: String::new(),
            fields: vec![],
            tool: None,
            kind: None,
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
        super::super::PendingJob::Act(_, generation) => generation,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::super::Result::ActPermission(
        false, None, None, act_gen,
    ))
    .unwrap();
    assert!(ui.poll());
    assert!(ui.error);
    assert!(ui.blocked());
    assert!(ui.navigation_blocked());
    assert!(ui.permissions_locked());

    ui.refresh_controls();
    let retry_perm_gen = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::Read(generation) => generation,
        _ => panic!("expected read-only retry on permission lane"),
    };
    let retry_form_gen = match form_rx.try_recv().unwrap() {
        super::super::PendingJob::Read(generation) => generation,
        _ => panic!("expected read-only retry on form lane"),
    };
    out.try_send(super::super::Result::Permissions(
        Some(vec![]),
        retry_perm_gen,
    ))
    .unwrap();
    out.try_send(super::super::Result::Forms(
        Some(crate::agent_api::FormsSnapshot::complete(vec![Form {
            id: "form_1".into(),
            title: String::new(),
            fields: vec![],
            tool: None,
            kind: None,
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
        super::super::PendingJob::Act(_, generation) => generation,
        _ => panic!("expected form cancel act"),
    };
    out.try_send(super::super::Result::ActForm(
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
    out.try_send(super::super::Result::ActPermission(
        false, None, None, act_gen,
    ))
    .unwrap();
    out.try_send(super::super::Result::ActForm(
        crate::agent_api::FormReplyOutcome::Failed,
        None,
        None,
        form_act_gen,
    ))
    .unwrap();
    out.try_send(super::super::Result::Stop(false)).unwrap();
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
    let perm_gen_now = ui.permissions_lane.generation;
    let form_gen_now = ui.forms_lane.generation;
    out.try_send(super::super::Result::Permissions(
        Some(vec![]),
        perm_gen_now,
    ))
    .unwrap();
    out.try_send(super::super::Result::Forms(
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

    let (jobs_tx, _jobs_rx) = super::super::bounded(4);
    let (perm_tx, perm_rx) = super::super::bounded(4);
    let (forms_tx, _forms_rx) = super::super::bounded(4);
    let (cat_tx, _cat_rx) = super::super::bounded(4);
    let (stop_tx, _stop_rx) = super::super::bounded(4);
    let (_out, results) = super::super::bounded(8);
    let handle = super::super::Handle {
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
    let mut ui = super::super::Ui::new(handle);
    while perm_rx.try_recv().is_ok() {}
    ui.permissions_lane.reading = false;
    ui.fixture_ready();
    ui.mark_pending_known();
    ui.permissions = vec![
        super::super::Permission {
            id: "perm_over".into(),
            session_id: String::new(),
            action: "bash".into(),
            resources: vec!["truncated".into()],
            message: String::new(),
            supported: false,
            save: vec!["*".into()],
            can_save: true,
            tool: None,
            diff: None,
            detail: None,
            review_v2: false,
        },
        super::super::Permission {
            id: "perm_ok".into(),
            session_id: String::new(),
            action: "read".into(),
            resources: vec!["README.md".into()],
            message: String::new(),
            supported: true,
            save: vec!["*".into()],
            can_save: true,
            tool: None,
            diff: None,
            detail: None,
            review_v2: false,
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
        |s, cx| {
            crate::strings::with_locale("en", || super::super::view::view(s, cx, None, |_| None))
        },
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
        Ok(super::super::PendingJob::Act(
            super::super::Action::Permission(id, decision, msg, _, _),
            _,
        )) => {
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
