mod purge_and_paging;

use super::super::{Handle, PendingJob, Result, Ui, focused_control_key};
use super::ReviewLoadTarget;
use crate::{
    State,
    agent_api::{
        Action, ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationReview,
        AutomationTrigger, FormsSnapshot, Permission, PermissionDiff, PermissionReviewDetail,
    },
    test_ui::find_node,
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
    let target = if key.starts_with("reason-") {
        format!("{key}/scroll/input")
    } else {
        key.to_owned()
    };
    rt.update(|_, tx| {
        tx.scroll_into_view(key.to_owned());
        tx.instant();
    });
    rt.frame(0.02);
    rt.click(&target);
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
        _ => panic!("expected PermissionDetail({expected_session:?}, {expected_id})"),
    }
}

fn complete_permissions_read(
    rt: &mut Runtime<State>,
    perm_rx: &Receiver<PendingJob>,
    out: &Sender<Result>,
    rows: Vec<Permission>,
) {
    let expected_gen = rt.state.agent.as_ref().unwrap().permissions_lane.generation;
    let Ok(PendingJob::Read(generation)) = perm_rx.try_recv() else {
        panic!("expected PendingJob::Read({expected_gen})");
    };
    assert_eq!(generation, expected_gen);
    assert!(
        out.try_send(Result::PermissionRead(
            Some(crate::agent_api::PermissionList {
                rows,
                truncated: false,
            }),
            generation,
        ))
        .is_ok()
    );
    poll_agent(rt);
    assert!(perm_rx.try_recv().is_err());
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

fn poll_agent(rt: &mut Runtime<State>) {
    rt.update(|s, _| {
        s.agent.as_mut().unwrap().poll();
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
    poll_agent(&mut rt);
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
    assert!(!a11y.contains(old_cmd) && a11y.contains(new_cmd));

    // Same ID + identical payload text on another target session also invalidates stale copy.
    let (cx2, cy2) = rt.find("permission-review-copy").expect("copy button");
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permissions(Some(vec![]));
        ui.apply_forms(
            Some(external_snapshot(vec![loaded_auto(
                "copy_id",
                "ses_other",
                "shell",
                AutomationTrigger::Every {
                    every: "10m".into(),
                    tz: None,
                },
                AutomationPayload::Command(new_cmd.into()),
            )])),
            None,
        );
        ui.open_request("copy_id".into());
    });
    rt.pointer_down(cx2, cy2);
    rt.pointer_up(cx2, cy2);
    rt.frame(0.02);
    assert_eq!(clipboard.text().as_deref().map(String::as_str), None);
}

#[test]
fn loaded_details_open_approval_and_missing_details_keep_only_reject() {
    let cases = [deferred_shell_auto("g_def", "ses_own"), {
        let mut perm = base_permission("g_unavail", "ses_own", "shell");
        perm.detail = Some(PermissionReviewDetail::Unavailable);
        perm
    }];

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

    // Once displayed, either kind can be approved, and the reply carries what was shown.
    let loaded = [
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
    for perm in loaded {
        for (button, expected) in [("allow_once", "once"), ("allow_always", "always")] {
            let shown = perm.clone();
            let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
                ui.apply_permissions(Some(vec![shown]));
            });
            click(&mut rt, button);
            assert!(matches!(
                perm_rx.try_recv(),
                Ok(PendingJob::Act(Action::Permission(pid, decision, _, Some(review), None), _))
                    if pid == perm.id && decision == expected && review.detail == perm.detail
            ));
        }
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
fn guarded_review_load_anchors_focus_preserves_modality_and_respects_refusal_and_typing() {
    use rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR;

    let focus_state = |rt: &mut Runtime<State>| {
        let mut state = (None, false);
        rt.update(|_, tx| state = (tx.focused().map(str::to_owned), tx.focus_visible()));
        state
    };
    let press = |rt: &mut Runtime<State>, key: Key, mods: Mods| {
        rt.key(KeyEvent { key, mods });
        rt.frame(0.02);
    };

    let loaded = loaded_auto(
        "per_code",
        "ses_own",
        "code",
        AutomationTrigger::Every {
            every: "1h".into(),
            tz: Some("UTC".into()),
        },
        AutomationPayload::Code {
            code: "await tools.check()\n".repeat(1_000).into(),
            tools: vec!["read".into()],
        },
    );
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_code_auto("per_code", "ses_own")]));
    });

    // Authority refusal keeps focus on the button without dispatching a read.
    rt.update(|s, tx| {
        s.agent.as_mut().unwrap().permissions_lane.trailing = true;
        tx.focus("permission-review-load", true);
    });
    rt.frame(0.02);
    press(&mut rt, Key::Enter, Mods::default());
    assert!(perm_rx.try_recv().is_err());
    assert_eq!(
        focus_state(&mut rt),
        (Some("permission-review-load".into()), true)
    );
    rt.update(|s, tx| {
        s.agent.as_mut().unwrap().permissions_lane.trailing = false;
        rune_theme_codenomad::layout::clear_focus(tx);
    });
    rt.frame(0.02);

    // Pointer launch anchors on the title with pointer modality; keys on the anchor never decide.
    click(&mut rt, "permission-review-load");
    let (gen1, req1, _) = recv_detail(&perm_rx, None, "per_code");
    assert_eq!(
        focus_state(&mut rt),
        (Some(FORM_FOCUS_ANCHOR.into()), false)
    );
    assert!(!rt.state.agent.as_ref().unwrap().reasons["per_code"].focused);
    for (key, mods) in [
        (Key::Enter, Mods::default()),
        (Key::Text(" ".into()), Mods::default()),
        (
            Key::Enter,
            Mods {
                ctrl: true,
                ..Mods::default()
            },
        ),
    ] {
        press(&mut rt, key, mods);
        assert!(perm_rx.try_recv().is_err());
    }

    // Keyboard Retry preserves focus-visible on the anchor and keeps reading controls reachable.
    apply_detail(&mut rt, "per_code", gen1, req1, None);
    rt.update(|_, tx| tx.focus("permission-review-retry", true));
    rt.frame(0.02);
    press(&mut rt, Key::Enter, Mods::default());
    let (gen2, req2, _) = recv_detail(&perm_rx, None, "per_code");
    assert_eq!(focus_state(&mut rt), (Some(FORM_FOCUS_ANCHOR.into()), true));
    apply_detail(&mut rt, "per_code", gen2, req2, Some(loaded.clone()));
    rt.frame(0.02);
    assert_eq!(focus_state(&mut rt), (Some(FORM_FOCUS_ANCHOR.into()), true));
    assert!(rt.find("permission-review-next").is_some());
    press(&mut rt, Key::Tab, Mods::default());
    assert_eq!(
        focus_state(&mut rt),
        (Some("permission-review-copy".into()), true)
    );

    // A late detail response never steals focus from a reject-reason field being typed into.
    rt.update(|s, _| s.agent.as_mut().unwrap().set_dock_collapsed(true));
    rt.frame(0.02);
    rt.update(|s, _| s.agent.as_mut().unwrap().set_dock_collapsed(false));
    rt.frame(0.02);
    rt.frame(0.02);
    click(&mut rt, "permission-review-load");
    let (gen3, req3, _) = recv_detail(&perm_rx, None, "per_code");
    click(&mut rt, "reason-per_code");
    press(&mut rt, Key::Text("x".into()), Mods::default());
    assert!(rt.state.agent.as_ref().unwrap().reasons["per_code"].focused);
    apply_detail(&mut rt, "per_code", gen3, req3, Some(loaded));
    assert!(rt.state.agent.as_ref().unwrap().reasons["per_code"].focused);
    assert_eq!(
        rt.state.agent.as_ref().unwrap().reasons["per_code"].text,
        "x"
    );
}

fn a11y_scroll(rt: &Runtime<State>, key: &str) -> (f64, f64) {
    let tree = rt.accessibility_json();
    let node = find_node(&tree, key).unwrap_or_else(|| panic!("missing a11y node {key}"));
    let scroll = &node["scroll"];
    (
        scroll[1]
            .as_f64()
            .unwrap_or_else(|| panic!("missing scroll y for {key}: {scroll}")),
        scroll[2]
            .as_f64()
            .unwrap_or_else(|| panic!("missing scroll max for {key}: {scroll}")),
    )
}

#[test]
fn permission_source_and_long_tools_panes_support_keyboard_focus_and_scrolling() {
    use rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR;

    let focus_key = |rt: &mut Runtime<State>| {
        let mut key = None;
        rt.update(|_, tx| key = tx.focused().map(str::to_owned));
        key
    };
    let press = |rt: &mut Runtime<State>, key: Key| {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.settle_all();
        rt.frame(0.02);
    };
    let assert_region = |rt: &Runtime<State>, key: &str, name: &str, pending_id: &str| {
        let tree = rt.accessibility_json();
        let node = find_node(&tree, key).unwrap_or_else(|| panic!("missing region {key}"));
        assert_eq!(node["role"], "region");
        assert_eq!(node["name"], name);
        assert_eq!(
            focused_control_key(&rt.state, Some(key)),
            Some((key.into(), Some(format!("pending-content-{pending_id}"))))
        );
        let (y, max) = a11y_scroll(rt, key);
        assert_eq!(y, 0.0);
        assert!(max > 0.0);
        max
    };

    let perm = loaded_auto(
        "per_keys",
        "ses_own",
        "code",
        AutomationTrigger::Every {
            every: "1h".into(),
            tz: Some("UTC".into()),
        },
        AutomationPayload::Code {
            code: "await tools.check()\n".repeat(1_000).into(),
            tools: (1..=24).map(|i| format!("tool_{i}")).collect(),
        },
    );
    let (mut rt, perm_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![perm]));
    });

    let tools_max = assert_region(&rt, "permission-review-tools", "Tools", "per_keys");
    let code_max = assert_region(&rt, "permission-review-source-per_keys", "Code", "per_keys");

    rt.update(|_, tx| tx.focus(FORM_FOCUS_ANCHOR, true));
    rt.frame(0.02);
    press(&mut rt, Key::Tab);
    assert_eq!(
        focus_key(&mut rt).as_deref(),
        Some("permission-review-tools")
    );
    press(&mut rt, Key::PageDown);
    let tools_paged = a11y_scroll(&rt, "permission-review-tools").0;
    assert!(tools_paged > 0.0);
    press(&mut rt, Key::End);
    assert_eq!(a11y_scroll(&rt, "permission-review-tools").0, tools_max);
    press(&mut rt, Key::Home);
    assert_eq!(a11y_scroll(&rt, "permission-review-tools").0, 0.0);

    for expected in [
        "permission-review-copy",
        "permission-review-next",
        "permission-review-source-per_keys",
    ] {
        press(&mut rt, Key::Tab);
        assert_eq!(focus_key(&mut rt).as_deref(), Some(expected));
    }
    press(&mut rt, Key::PageDown);
    let paged = a11y_scroll(&rt, "permission-review-source-per_keys").0;
    assert!(paged > 0.0);
    press(&mut rt, Key::Down);
    let stepped = a11y_scroll(&rt, "permission-review-source-per_keys").0;
    assert!(stepped > paged);
    press(&mut rt, Key::End);
    let bottom = a11y_scroll(&rt, "permission-review-source-per_keys").0;
    assert_eq!(bottom, code_max);
    assert!(bottom > stepped);
    press(&mut rt, Key::PageUp);
    assert!(a11y_scroll(&rt, "permission-review-source-per_keys").0 < bottom);
    press(&mut rt, Key::Home);
    assert_eq!(a11y_scroll(&rt, "permission-review-source-per_keys").0, 0.0);
    assert!(perm_rx.try_recv().is_err());

    press(&mut rt, Key::Tab);
    assert!(rt.state.agent.as_ref().unwrap().reasons["per_keys"].focused);

    let mut diff_perm = base_permission("diff_keys", "ses_own", "edit");
    diff_perm.diff = Some(PermissionDiff::Source {
        text: "-old\n+new\n".repeat(1_500).into(),
        path: Some("src/main.rs".into()),
    });
    let (mut drt, diff_rx, _) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![diff_perm]));
    });
    let diff_max = assert_region(
        &drt,
        "permission-diff-source-diff_keys",
        "Requested diff · main.rs",
        "diff_keys",
    );
    drt.update(|_, tx| tx.focus("permission-diff-next", true));
    drt.frame(0.02);
    press(&mut drt, Key::Tab);
    assert_eq!(
        focus_key(&mut drt).as_deref(),
        Some("permission-diff-source-diff_keys")
    );
    press(&mut drt, Key::End);
    assert_eq!(
        a11y_scroll(&drt, "permission-diff-source-diff_keys").0,
        diff_max
    );
    press(&mut drt, Key::Home);
    assert_eq!(a11y_scroll(&drt, "permission-diff-source-diff_keys").0, 0.0);
    assert!(diff_rx.try_recv().is_err());
    press(&mut drt, Key::Tab);
    assert!(drt.state.agent.as_ref().unwrap().reasons["diff_keys"].focused);
}
