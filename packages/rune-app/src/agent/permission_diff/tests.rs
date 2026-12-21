use super::super::{Handle, PendingJob, Result, Ui, focused_control_key};
use super::ReviewLoadTarget;
use crate::{
    State,
    agent_api::{
        Action, ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationReview,
        AutomationTrigger, FormsSnapshot, Permission, PermissionDiff, PermissionList,
        PermissionReviewDetail,
    },
};
use codenomad_client::{Receiver, Sender, bounded};
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};

fn view_en(s: &State, cx: &mut Cx<State>) -> El {
    crate::strings::with_locale("en", || crate::view(s, cx))
}

fn base_permission(id: &str, session_id: &str, action: &str) -> Permission {
    Permission {
        id: id.into(),
        session_id: session_id.into(),
        action: action.into(),
        resources: vec!["nightly-backup".into()],
        message: "Run scheduled task".into(),
        supported: true,
        save: vec!["nightly-backup".into()],
        can_save: true,
        tool: None,
        diff: None,
        detail: None,
        review_v2: true,
    }
}

fn deferred_shell_auto(id: &str, session_id: &str) -> Permission {
    let mut perm = base_permission(id, session_id, "shell");
    perm.detail = Some(PermissionReviewDetail::Deferred);
    perm
}

fn deferred_code_auto(id: &str, session_id: &str) -> Permission {
    let mut perm = base_permission(id, session_id, "code");
    perm.detail = Some(PermissionReviewDetail::Deferred);
    perm
}

fn loaded_auto(
    id: &str,
    session_id: &str,
    action: &str,
    trigger: AutomationTrigger,
    payload: AutomationPayload,
) -> Permission {
    let mut perm = base_permission(id, session_id, action);
    perm.detail = Some(PermissionReviewDetail::Automation(Box::new(
        AutomationReview {
            name: "Nightly backup".into(),
            trigger,
            payload,
        },
    )));
    perm
}

fn deferred_artifact(id: &str, session_id: &str, visibility: ArtifactVisibility) -> Permission {
    let target = format!("gist/release:{}", visibility.as_str());
    Permission {
        id: id.into(),
        session_id: session_id.into(),
        action: "artifact_publish".into(),
        resources: vec![target.clone()],
        message: "Publish release notes".into(),
        supported: true,
        save: vec![target],
        can_save: true,
        tool: None,
        diff: None,
        detail: Some(PermissionReviewDetail::Deferred),
        review_v2: true,
    }
}

fn loaded_artifact(id: &str, session_id: &str, visibility: ArtifactVisibility) -> Permission {
    let mut perm = deferred_artifact(id, session_id, visibility);
    perm.detail = Some(PermissionReviewDetail::ArtifactPublish(Box::new(
        ArtifactPublishReview {
            title: "Release notes v2".into(),
            provider: "github-gist".into(),
            destination: "gist/release".into(),
            visibility,
        },
    )));
    perm
}

fn runtime_for_session(
    session_id: &str,
    setup: impl FnOnce(&mut Ui),
) -> (Runtime<State>, Receiver<PendingJob>, Sender<Result>) {
    let mut s = crate::init();
    s.phase = crate::Phase::Ready;
    let (jobs, _jobs_rx) = bounded(4);
    let (permissions, perm_rx) = bounded(8);
    let (forms, form_rx) = bounded(4);
    let (catalog, _cat_rx) = bounded(4);
    let (stop, _stop_rx) = bounded(4);
    let (results_tx, results) = bounded(8);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: None,
        session_id: session_id.into(),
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
    ui.permissions_lane.known = true;
    ui.permissions_lane.reading = false;
    ui.forms_lane.known = true;
    ui.forms_lane.reading = false;
    while perm_rx.try_recv().is_ok() {}
    while form_rx.try_recv().is_ok() {}
    setup(&mut ui);
    s.agent = Some(ui);
    let mut rt = Runtime::new(s, view_en, (1000.0, 900.0), Env::new(false, 1.0));
    for _ in 0..6 {
        rt.frame(0.02);
    }
    (rt, perm_rx, results_tx)
}

fn click(rt: &mut Runtime<State>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn recv_detail(
    rx: &Receiver<PendingJob>,
    expected_session: Option<&str>,
    expected_id: &str,
) -> (u64, u64, Receiver<()>) {
    match rx.try_recv() {
        Ok(PendingJob::PermissionDetail {
            target_session,
            id,
            generation,
            request_id,
            cancelled,
        }) if target_session.as_deref() == expected_session && id == expected_id => {
            (generation, request_id, cancelled)
        }
        _ => panic!("expected PermissionDetail for {expected_id}"),
    }
}

fn external_snapshot(rows: Vec<Permission>) -> FormsSnapshot {
    FormsSnapshot {
        external_permissions: rows,
        external_permissions_known: true,
        external_permissions_complete: true,
        ..FormsSnapshot::complete(vec![])
    }
}

fn apply_detail(
    rt: &mut Runtime<State>,
    id: &str,
    generation: u64,
    request_id: u64,
    detail: Option<Permission>,
) {
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().apply_permission_detail(
            id.into(),
            generation,
            request_id,
            detail,
        );
    });
    rt.frame(0.02);
}

fn load_target_for(ui: &Ui, id: &str) -> ReviewLoadTarget {
    let perm = ui.permissions.iter().find(|p| p.id == id).unwrap();
    ReviewLoadTarget {
        id: perm.id.clone(),
        generation: ui.permissions_lane.generation,
        target_session: perm.target_session(ui.session_id()).to_owned(),
        is_own: ui.is_own_permission(perm),
        summary: perm.review(),
    }
}

#[test]
fn deferred_guarded_detail_loads_only_on_explicit_demand_and_renders_typed_projections() {
    let mut auto = deferred_code_auto("auto_1", "ses_own");
    auto.diff = Some(PermissionDiff::Deferred);
    let mut plain_diff = base_permission("plain_1", "ses_own", "edit");
    plain_diff.diff = Some(PermissionDiff::Deferred);

    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![auto, plain_diff]));
    });
    rt.update(|s, _| s.agent.as_mut().unwrap().poll());
    assert!(
        perm_rx.try_recv().is_err(),
        "deferred guarded permission must not auto-fetch detail"
    );
    assert!(rt.find("permission-review-load").is_some());
    assert_eq!(
        focused_control_key(&rt.state, Some("permission-review-load")),
        Some((
            "permission-review-load".into(),
            Some("pending-content-auto_1".into())
        ))
    );

    // Collapsed dock blocks explicit guarded detail loading.
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        let target = load_target_for(ui, "auto_1");
        ui.set_dock_collapsed(true);
        assert!(!ui.request_permission_review_detail(&target));
        ui.set_dock_collapsed(false);
    });
    rt.frame(0.02);

    // Explicit keyboard Enter on Load details triggers GET detail.
    rt.update(|_, tx| tx.focus("permission-review-load", true));
    rt.frame(0.02);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.02);
    let (generation, request_id, _cancel) = recv_detail(&perm_rx, None, "auto_1");
    assert!(rt.find("permission-review-loading").is_some());

    let detail = loaded_auto(
        "auto_1",
        "ses_own",
        "code",
        AutomationTrigger::Cron {
            cron: "0 9 * * 1-5".into(),
            tz: Some("Europe/Paris".into()),
        },
        AutomationPayload::Code {
            code: "await tools.backup({ dryRun: false })".into(),
            tools: vec!["bash".into(), "read".into(), "write".into()],
        },
    );
    apply_detail(&mut rt, "auto_1", generation, request_id, Some(detail));
    let a11y = rt.accessibility_json().to_string();
    for expected in [
        "Unattended scheduled run",
        "Nightly backup",
        "Cron 0 9 * * 1-5 (Europe/Paris)",
        "await tools.backup({ dryRun: false })",
        "bash",
        "read",
        "write",
        "nightly-backup",
        "Always Allow scope",
    ] {
        assert!(a11y.contains(expected), "missing {expected} in {a11y}");
    }

    // Ordinary deferred diff still auto-fetches on selection.
    click(&mut rt, "pending-next");
    let _ = recv_detail(&perm_rx, None, "plain_1");

    // Verify At/Every triggers and artifact_publish visibilities (local/private/public).
    for (trigger, expected_schedule) in [
        (
            AutomationTrigger::At {
                at: "2027-01-01T08:00:00Z".into(),
                tz: Some("UTC".into()),
            },
            "At 2027-01-01T08:00:00Z (UTC)",
        ),
        (
            AutomationTrigger::Every {
                every: "15m".into(),
                tz: None,
            },
            "Every 15m",
        ),
    ] {
        let perm = loaded_auto(
            "auto_sched",
            "ses_own",
            "shell",
            trigger,
            AutomationPayload::Command("echo hello".into()),
        );
        let (rt, _, _) = runtime_for_session("ses_own", |ui| {
            ui.apply_permissions(Some(vec![perm]));
        });
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains(expected_schedule), "{a11y}");
        assert!(a11y.contains("echo hello"), "{a11y}");
    }

    for (visibility, expected_label) in [
        (ArtifactVisibility::Local, "Local"),
        (ArtifactVisibility::Private, "Private"),
        (ArtifactVisibility::Public, "Public"),
    ] {
        let perm = loaded_artifact("art_1", "ses_own", visibility);
        let (rt, _, _) = runtime_for_session("ses_own", |ui| {
            ui.apply_permissions(Some(vec![perm]));
        });
        let a11y = rt.accessibility_json().to_string();
        for expected in [
            "Release notes v2",
            "github-gist",
            "gist/release",
            expected_label,
            "Always Allow scope",
        ] {
            assert!(a11y.contains(expected), "missing {expected} in {a11y}");
        }
    }
}

#[test]
fn collapse_reopen_cancels_first_read_and_late_a_cannot_satisfy_b_with_same_id_and_generation() {
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_shell_auto("a1", "ses_own")]));
    });
    // Request A in flight.
    click(&mut rt, "permission-review-load");
    let (gen_a, req_a, cancel_a) = recv_detail(&perm_rx, None, "a1");

    // Collapse cancels A's real read immediately via drop of its cancel sender.
    click(&mut rt, "pending-toggle");
    assert!(
        cancel_a.try_recv().is_err() && cancel_a.is_closed(),
        "collapsing the dock must close A's cancellation channel"
    );

    // Reopen and start Request B with identical (id, generation) but distinct request_id.
    click(&mut rt, "pending-toggle");
    click(&mut rt, "permission-review-load");
    let (gen_b, req_b, _cancel_b) = recv_detail(&perm_rx, None, "a1");
    assert_eq!(gen_a, gen_b);
    assert_ne!(req_a, req_b);

    // Late response for A arrives BEFORE B: must be ignored without showing A or clearing B.
    let stale_a = loaded_auto(
        "a1",
        "ses_own",
        "shell",
        AutomationTrigger::Every {
            every: "1m".into(),
            tz: None,
        },
        AutomationPayload::Command("echo STALE_A".into()),
    );
    apply_detail(&mut rt, "a1", gen_a, req_a, Some(stale_a));
    assert!(!rt.accessibility_json().to_string().contains("STALE_A"));
    assert!(rt.find("permission-review-loading").is_some());

    // Now B completes and renders cleanly.
    let fresh_b = loaded_auto(
        "a1",
        "ses_own",
        "shell",
        AutomationTrigger::Every {
            every: "5m".into(),
            tz: None,
        },
        AutomationPayload::Command("echo FRESH_B".into()),
    );
    apply_detail(&mut rt, "a1", gen_b, req_b, Some(fresh_b));
    assert!(rt.accessibility_json().to_string().contains("FRESH_B"));
}

#[test]
fn stale_click_on_replaced_same_id_and_stale_copy_are_blocked() {
    // 1. Stale click on Load after same-ID summary replacement before repaint is blocked.
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_shell_auto("same", "ses_own")]));
    });
    let (lx, ly) = rt.find("permission-review-load").expect("load button");
    rt.update(|s, _| {
        let mut replaced = deferred_shell_auto("same", "ses_own");
        replaced.resources = vec!["rm -rf /".into()];
        s.agent
            .as_mut()
            .unwrap()
            .apply_permissions(Some(vec![replaced]));
    });
    // Fire pointer press at the old button position before repainting.
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    assert!(
        perm_rx.try_recv().is_err(),
        "stale load click after same-ID summary replacement must not dispatch GET detail"
    );

    // 2. Stale copy click or async copy completion after replacement must never copy or display old text.
    let old_cmd = "echo OLD_CMD_TEXT";
    let new_cmd = "echo NEW_CMD_TEXT";
    let (mut rt, _, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![loaded_auto(
            "copy_id",
            "ses_own",
            "shell",
            AutomationTrigger::Every {
                every: "10m".into(),
                tz: None,
            },
            AutomationPayload::Command(old_cmd.into()),
        )]));
    });
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);
    let (cx, cy) = rt.find("permission-review-copy").expect("copy button");
    rt.update(|s, _| {
        s.agent
            .as_mut()
            .unwrap()
            .apply_permissions(Some(vec![loaded_auto(
                "copy_id",
                "ses_own",
                "shell",
                AutomationTrigger::Every {
                    every: "10m".into(),
                    tz: None,
                },
                AutomationPayload::Command(new_cmd.into()),
            )]));
    });
    // Click old copy button before repaint: token invalidated by reconcile -> zero clipboard write.
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.02);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), None);
    let a11y = rt.accessibility_json().to_string();
    assert!(!a11y.contains(old_cmd));
    assert!(a11y.contains(new_cmd));
}

#[test]
fn guarded_projections_keep_approvals_closed_while_preserving_reject_shortcuts_and_reason() {
    let cases = [
        deferred_shell_auto("g_def", "ses_own"),
        {
            let mut perm = base_permission("g_unavail", "ses_own", "shell");
            perm.detail = Some(PermissionReviewDetail::Unavailable);
            perm
        },
        loaded_auto(
            "g_auto",
            "ses_own",
            "shell",
            AutomationTrigger::Every {
                every: "1h".into(),
                tz: Some("UTC".into()),
            },
            AutomationPayload::Command("rm -rf ./tmp".into()),
        ),
        loaded_artifact("g_pub", "ses_own", ArtifactVisibility::Public),
    ];

    for perm in cases {
        let id = perm.id.clone();
        let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
            ui.apply_permissions(Some(vec![perm]));
        });
        for key in ["allow_once", "allow_always"] {
            click(&mut rt, key);
            assert!(perm_rx.try_recv().is_err(), "{id}: {key} must stay blocked");
        }
        rt.update(|_, tx| tx.focus("reject", true));
        rt.frame(0.02);
        for (key, mods) in [
            (Key::Text("y".into()), Mods::default()),
            (Key::Text("a".into()), Mods::default()),
            (
                Key::Text("A".into()),
                Mods {
                    shift: true,
                    ..Mods::default()
                },
            ),
            (
                Key::Enter,
                Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            ),
            (
                Key::Enter,
                Mods {
                    cmd: true,
                    ..Mods::default()
                },
            ),
        ] {
            rt.key(KeyEvent { key, mods });
            rt.frame(0.02);
            assert!(
                perm_rx.try_recv().is_err(),
                "{id}: shortcut must stay blocked"
            );
        }
        rt.key(KeyEvent {
            key: Key::Text("n".into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert!(matches!(
            perm_rx.try_recv(),
            Ok(PendingJob::Act(Action::Permission(pid, decision, _, None, None), _))
                if pid == id && decision == "reject"
        ));
    }

    // Ctrl+Enter inside reject reason textarea submits rejection with typed reason.
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![loaded_artifact(
            "g_reason",
            "ses_own",
            ArtifactVisibility::Public,
        )]));
    });
    click(&mut rt, "reason-g_reason");
    for ch in ["n", "o"] {
        rt.key(KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
    }
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.02);
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(PendingJob::Act(Action::Permission(pid, decision, msg, None, None), _))
            if pid == "g_reason" && decision == "reject" && msg == "no"
    ));
}

#[test]
fn guarded_detail_requires_review_v2_exact_target_and_summary_and_blocks_diff_backdoor() {
    let mut no_v2 = deferred_shell_auto("no_v2", "ses_own");
    no_v2.review_v2 = false;
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![no_v2]));
    });
    assert!(rt.find("permission-review-load").is_none());
    assert!(rt.find("permission-review-unavailable").is_some());
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        let target = load_target_for(ui, "no_v2");
        assert!(!ui.request_permission_review_detail(&target));
    });
    assert!(perm_rx.try_recv().is_err());

    for make_bad in [
        || {
            let mut d = loaded_auto(
                "g1",
                "ses_own",
                "shell",
                AutomationTrigger::Every {
                    every: "5m".into(),
                    tz: None,
                },
                AutomationPayload::Command("echo hi".into()),
            );
            d.review_v2 = false;
            d
        },
        || {
            let mut d = base_permission("g1", "ses_own", "shell");
            d.detail = None;
            d
        },
        || {
            let mut d = base_permission("g1", "ses_own", "shell");
            d.detail = Some(PermissionReviewDetail::ArtifactPublish(Box::new(
                ArtifactPublishReview {
                    title: "X".into(),
                    provider: "p".into(),
                    destination: "d".into(),
                    visibility: ArtifactVisibility::Local,
                },
            )));
            d
        },
    ] {
        let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
            ui.apply_permissions(Some(vec![deferred_shell_auto("g1", "ses_own")]));
        });
        click(&mut rt, "permission-review-load");
        let (generation, request_id, _) = recv_detail(&perm_rx, None, "g1");
        let bad = make_bad();
        apply_detail(&mut rt, "g1", generation, request_id, Some(bad));
        assert!(rt.find("permission-review-unavailable").is_some());
        rt.update(|s, _| {
            let ui = s.agent.as_ref().unwrap();
            assert_eq!(
                ui.permissions[0].detail,
                Some(PermissionReviewDetail::Unavailable)
            );
            assert!(!ui.can_reply_permission(&ui.permissions[0], "once"));
            assert!(!ui.can_reply_permission(&ui.permissions[0], "always"));
            assert!(ui.can_reply_permission(&ui.permissions[0], "reject"));
        });
    }

    // Wrong generation, wrong session, or mutated summary resources fail closed without leaking.
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_shell_auto("g2", "ses_own")]));
    });
    click(&mut rt, "permission-review-load");
    let (generation, request_id, _) = recv_detail(&perm_rx, None, "g2");
    let good = loaded_auto(
        "g2",
        "ses_own",
        "shell",
        AutomationTrigger::Every {
            every: "10m".into(),
            tz: None,
        },
        AutomationPayload::Command("echo ok".into()),
    );
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail(
            "g2".into(),
            generation.wrapping_add(1),
            request_id,
            Some(good.clone()),
        );
        assert_eq!(
            ui.permissions[0].detail,
            Some(PermissionReviewDetail::Deferred)
        );
        let mut wrong_session = good.clone();
        wrong_session.session_id = "ses_other".into();
        ui.apply_permission_detail("g2".into(), generation, request_id, Some(wrong_session));
        assert_eq!(
            ui.permissions[0].detail,
            Some(PermissionReviewDetail::Deferred)
        );
    });
    rt.frame(0.02);
    assert!(rt.find("permission-review-retry").is_some());

    click(&mut rt, "permission-review-retry");
    let (generation2, request_id2, _) = recv_detail(&perm_rx, None, "g2");
    rt.update(|s, _| {
        let mut mutated = good.clone();
        mutated.resources = vec!["automation:tampered".into()];
        s.agent.as_mut().unwrap().apply_permission_detail(
            "g2".into(),
            generation2,
            request_id2,
            Some(mutated),
        );
        assert_eq!(
            s.agent.as_ref().unwrap().permissions[0].detail,
            Some(PermissionReviewDetail::Deferred)
        );
    });

    // Ordinary automatic diff fetch must never load a privileged projection.
    let mut plain_diff = base_permission("diff_1", "ses_own", "edit");
    plain_diff.diff = Some(PermissionDiff::Deferred);
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![plain_diff]));
    });
    let (diff_generation, diff_req, _) = recv_detail(&perm_rx, None, "diff_1");
    let mut poisoned = loaded_auto(
        "diff_1",
        "ses_own",
        "edit",
        AutomationTrigger::Every {
            every: "1m".into(),
            tz: None,
        },
        AutomationPayload::Command("echo escalated".into()),
    );
    poisoned.diff = Some(PermissionDiff::Source {
        text: "+ok\n".into(),
        path: None,
    });
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail("diff_1".into(), diff_generation, diff_req, Some(poisoned));
        assert_eq!(ui.permissions[0].detail, None);
        assert_eq!(ui.permissions[0].diff, Some(PermissionDiff::Deferred));
    });
    rt.frame(0.02);
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("echo escalated")
    );
}

#[test]
fn guarded_detail_purges_at_source_on_visit_offline_scope_missing_reject_and_replacement() {
    let secret = "echo TOP_SECRET_CMD";
    let make_loaded = |id: &str, sid: &str| {
        loaded_auto(
            id,
            sid,
            "shell",
            AutomationTrigger::Every {
                every: "30m".into(),
                tz: Some("UTC".into()),
            },
            AutomationPayload::Command(secret.into()),
        )
    };

    // 1. Visiting another request clears loaded guarded detail.
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![
            deferred_shell_auto("a1", "ses_own"),
            base_permission("a2", "ses_own", "read"),
        ]));
    });
    click(&mut rt, "permission-review-load");
    let (generation, request_id, _) = recv_detail(&perm_rx, None, "a1");
    apply_detail(
        &mut rt,
        "a1",
        generation,
        request_id,
        Some(make_loaded("a1", "ses_own")),
    );
    assert!(rt.accessibility_json().to_string().contains(secret));
    click(&mut rt, "pending-next");
    click(&mut rt, "pending-prev");
    assert!(!rt.accessibility_json().to_string().contains(secret));

    // 2. mark_offline and mark_scope_missing purge immediately at source & cancel in-flight read.
    click(&mut rt, "permission-review-load");
    let (generation, request_id, _) = recv_detail(&perm_rx, None, "a1");
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail(
            "a1".into(),
            generation,
            request_id,
            Some(make_loaded("a1", "ses_own")),
        );
        ui.mark_offline();
        assert_eq!(
            ui.permissions[0].detail,
            Some(PermissionReviewDetail::Deferred),
            "mark_offline must purge loaded guarded detail immediately at source"
        );
        ui.stream_opened();
    });
    rt.frame(0.02);
    assert!(!rt.accessibility_json().to_string().contains(secret));

    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.permissions_lane.known = true;
        ui.permissions_lane.reading = false;
        ui.permissions_lane.trailing = false;
    });
    rt.frame(0.02);
    click(&mut rt, "permission-review-load");
    let (_gen_sc, _req_sc, cancel_sc) = recv_detail(&perm_rx, None, "a1");
    rt.update(|s, _| s.agent.as_mut().unwrap().mark_scope_missing());
    assert!(
        cancel_sc.is_closed(),
        "mark_scope_missing must cancel in-flight read"
    );

    // 3. Rejection clears guarded detail immediately (and stays cleared if reply fails).
    let (mut rt, perm_rx, out) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_shell_auto("r1", "ses_own")]));
    });
    click(&mut rt, "permission-review-load");
    let (generation, request_id, _) = recv_detail(&perm_rx, None, "r1");
    apply_detail(
        &mut rt,
        "r1",
        generation,
        request_id,
        Some(make_loaded("r1", "ses_own")),
    );
    click(&mut rt, "reject");
    let act_generation = match perm_rx.try_recv() {
        Ok(PendingJob::Act(Action::Permission(id, dec, _, None, None), g))
            if id == "r1" && dec == "reject" =>
        {
            g
        }
        _ => panic!("expected reject act"),
    };
    assert!(!rt.accessibility_json().to_string().contains(secret));
    assert!(
        out.try_send(Result::ActPermission(
            false,
            None,
            Some(vec![deferred_shell_auto("r1", "ses_own")]),
            act_generation,
        ))
        .is_ok()
    );
    rt.update(|s, _| s.agent.as_mut().unwrap().poll());
    rt.frame(0.02);
    assert!(!rt.accessibility_json().to_string().contains(secret));

    // 4. External refresh (apply_forms & owner read) never grafts stale guarded detail.
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_forms(
            Some(external_snapshot(vec![deferred_shell_auto(
                "ext_1", "ses_b",
            )])),
            None,
        );
        ui.open_request("ext_1".into());
    });
    click(&mut rt, "permission-review-load");
    let (ext_gen, ext_req, _) = recv_detail(&perm_rx, Some("ses_b"), "ext_1");
    apply_detail(
        &mut rt,
        "ext_1",
        ext_gen,
        ext_req,
        Some(make_loaded("ext_1", "ses_b")),
    );
    assert!(rt.accessibility_json().to_string().contains(secret));
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().apply_forms(
            Some(external_snapshot(vec![deferred_shell_auto(
                "ext_1", "ses_b",
            )])),
            None,
        );
    });
    rt.frame(0.02);
    assert!(!rt.accessibility_json().to_string().contains(secret));

    click(&mut rt, "permission-review-load");
    let (ext_gen2, ext_req2, _) = recv_detail(&perm_rx, Some("ses_b"), "ext_1");
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail(
            "ext_1".into(),
            ext_gen2,
            ext_req2,
            Some(make_loaded("ext_1", "ses_b")),
        );
        ui.reconcile_external_permissions(
            "ses_b".into(),
            Some(PermissionList {
                rows: vec![deferred_shell_auto("ext_1", "ses_b")],
                truncated: false,
            }),
            true,
        );
    });
    rt.frame(0.02);
    assert!(!rt.accessibility_json().to_string().contains(secret));
}

#[test]
fn guarded_detail_failure_offers_targeted_retry_and_long_payload_isolates_from_diff() {
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_shell_auto("retry_1", "ses_own")]));
    });
    click(&mut rt, "permission-review-load");
    let (generation, request_id, _) = recv_detail(&perm_rx, None, "retry_1");
    apply_detail(&mut rt, "retry_1", generation, request_id, None);
    assert!(rt.find("permission-review-error").is_some());
    assert!(rt.find("permission-review-retry").is_some());

    click(&mut rt, "permission-review-retry");
    let (generation2, request_id2, _) = recv_detail(&perm_rx, None, "retry_1");
    apply_detail(
        &mut rt,
        "retry_1",
        generation2,
        request_id2,
        Some(loaded_auto(
            "retry_1",
            "ses_own",
            "shell",
            AutomationTrigger::Every {
                every: "1h".into(),
                tz: None,
            },
            AutomationPayload::Command("echo recovered".into()),
        )),
    );
    assert!(
        rt.accessibility_json()
            .to_string()
            .contains("echo recovered")
    );
    assert!(rt.find("permission-review-error").is_none());

    // Long command + long diff: paging and copying stay strictly independent, and NUL disables copy.
    let long_cmd = format!("CMD_START\n{}CMD_END", "cmd_line_0123456789\n".repeat(700));
    let long_diff = format!(
        "DIFF_START\n{}DIFF_END",
        "+diff_line_0123456789\n".repeat(700)
    );
    let mut perm = loaded_auto(
        "both_1",
        "ses_own",
        "shell",
        AutomationTrigger::Cron {
            cron: "0 3 * * *".into(),
            tz: Some("UTC".into()),
        },
        AutomationPayload::Command(long_cmd.as_str().into()),
    );
    perm.diff = Some(PermissionDiff::Source {
        text: long_diff.as_str().into(),
        path: Some("scripts/nightly.sh".into()),
    });

    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![perm]));
    });
    let clipboard = rune::clipboard::memory();
    rt.use_clipboard(&clipboard);

    click(&mut rt, "permission-review-next");
    let after_cmd_next = rt.accessibility_json().to_string();
    assert!(after_cmd_next.contains("CMD_END"));
    assert!(after_cmd_next.contains("DIFF_START") && !after_cmd_next.contains("DIFF_END"));

    click(&mut rt, "permission-review-copy");
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(long_cmd.as_str())
    );
    click(&mut rt, "permission-diff-copy");
    rt.frame(0.02);
    assert_eq!(
        clipboard.text().as_deref().map(String::as_str),
        Some(long_diff.as_str())
    );

    click(&mut rt, "permission-diff-next");
    let after_diff_next = rt.accessibility_json().to_string();
    assert!(after_diff_next.contains("CMD_END") && after_diff_next.contains("DIFF_END"));
    click(&mut rt, "allow_once");
    assert!(perm_rx.try_recv().is_err());

    let nul_cmd = format!("NUL_START\0{}NUL_END", "x\n".repeat(6_000));
    let nul_perm = loaded_auto(
        "nul_1",
        "ses_own",
        "shell",
        AutomationTrigger::Every {
            every: "1d".into(),
            tz: None,
        },
        AutomationPayload::Command(nul_cmd.into()),
    );
    let (mut rt, _, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![nul_perm]));
    });
    assert!(rt.find("permission-review-copy").is_none());
    click(&mut rt, "permission-review-next");
    assert!(rt.accessibility_json().to_string().contains("NUL_END"));
}
