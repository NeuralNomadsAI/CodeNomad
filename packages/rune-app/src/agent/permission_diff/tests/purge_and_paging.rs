use super::*;
use crate::{
    agent::{PendingJob, Result},
    agent_api::{
        Action, ArtifactPublishReview, ArtifactVisibility, AutomationPayload, AutomationTrigger,
        Form, FormOwner, FormsSnapshot, PermissionDiff, PermissionList, PermissionReviewDetail,
    },
};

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
    let secret_diff = "+SECRET_GUARDED_DIFF";
    let make_loaded = |id: &str, sid: &str| {
        let mut perm = loaded_auto(
            id,
            sid,
            "shell",
            AutomationTrigger::Every {
                every: "30m".into(),
                tz: Some("UTC".into()),
            },
            AutomationPayload::Command(secret.into()),
        );
        perm.diff = Some(PermissionDiff::Source {
            text: secret_diff.into(),
            path: Some("nightly.sh".into()),
        });
        perm
    };

    // 1. Collapse, refresh, and visiting another request purge loaded detail and guarded diff.
    let queue_rows = || {
        vec![
            deferred_shell_auto("a1", "ses_own"),
            base_permission("a2", "ses_own", "read"),
        ]
    };
    let (mut rt, perm_rx, out) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(queue_rows()));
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
    let loaded_a11y = rt.accessibility_json().to_string();
    assert!(loaded_a11y.contains(secret) && loaded_a11y.contains(secret_diff));
    click(&mut rt, "pending-toggle");
    click(&mut rt, "pending-toggle");
    let after_collapse = rt.accessibility_json().to_string();
    assert!(!after_collapse.contains(secret) && !after_collapse.contains(secret_diff));
    click(&mut rt, "permission-review-load");
    let (gen_ref, req_ref, _) = recv_detail(&perm_rx, None, "a1");
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.apply_permission_detail(
            "a1".into(),
            gen_ref,
            req_ref,
            Some(make_loaded("a1", "ses_own")),
        );
        ui.refresh_permissions();
        assert_eq!(
            ui.permissions[0].detail,
            Some(PermissionReviewDetail::Deferred)
        );
        assert_eq!(ui.permissions[0].diff, None);
    });
    complete_permissions_read(&mut rt, &perm_rx, &out, queue_rows());
    let after_refresh = rt.accessibility_json().to_string();
    assert!(!after_refresh.contains(secret) && !after_refresh.contains(secret_diff));
    click(&mut rt, "permission-review-load");
    let (gen_v, req_v, _) = recv_detail(&perm_rx, None, "a1");
    apply_detail(
        &mut rt,
        "a1",
        gen_v,
        req_v,
        Some(make_loaded("a1", "ses_own")),
    );
    click(&mut rt, "pending-next");
    click(&mut rt, "pending-prev");
    let after_visit = rt.accessibility_json().to_string();
    assert!(!after_visit.contains(secret) && !after_visit.contains(secret_diff));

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
            Some(PermissionReviewDetail::Deferred)
        );
        assert_eq!(ui.permissions[0].diff, None);
        ui.stream_opened();
    });
    rt.frame(0.02);
    let after_offline = rt.accessibility_json().to_string();
    assert!(!after_offline.contains(secret) && !after_offline.contains(secret_diff));

    complete_permissions_read(&mut rt, &perm_rx, &out, queue_rows());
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
    poll_agent(&mut rt);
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

    // Approval waits until both the command and the diff are read.
    click(&mut rt, "allow_once");
    assert!(perm_rx.try_recv().is_err());
    click(&mut rt, "permission-review-next");
    click(&mut rt, "allow_once");
    assert!(perm_rx.try_recv().is_err());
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
    assert!(matches!(
        perm_rx.try_recv(),
        Ok(PendingJob::Act(Action::Permission(id, decision, _, Some(_), _), _))
            if id == "both_1" && decision == "once"
    ));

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

#[test]
fn tab_stash_revokes_guarded_detail_and_rendered_identity_without_affecting_park_or_drafts() {
    let secret = "echo SECRET_STASH_CMD";
    let secret_diff = "+SECRET_STASH_DIFF";
    let make_loaded = || {
        let mut perm = loaded_auto(
            "g1",
            "ses_own",
            "shell",
            AutomationTrigger::Every {
                every: "30m".into(),
                tz: Some("UTC".into()),
            },
            AutomationPayload::Command(secret.into()),
        );
        perm.diff = Some(PermissionDiff::Source {
            text: secret_diff.into(),
            path: Some("nightly.sh".into()),
        });
        perm
    };
    let mut ord = base_permission("ord1", "ses_own", "edit");
    ord.diff = Some(PermissionDiff::Source {
        text: "+ordinary_diff".into(),
        path: Some("lib.rs".into()),
    });
    let form = Form {
        id: "frm_1".into(),
        title: "Confirm target".into(),
        fields: vec![serde_json::json!({
            "key": "note",
            "type": "string",
            "title": "Note",
            "required": true
        })],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::default(),
    };

    let (mut rt, perm_rx, out) = runtime_for_session("ses_own", |ui| {
        ui.apply_permissions(Some(vec![deferred_shell_auto("g1", "ses_own"), ord]));
        ui.apply_forms(Some(FormsSnapshot::complete(vec![form])), None);
        ui.drafts
            .get_mut(&("frm_1".into(), "note".into()))
            .unwrap()
            .edit
            .text = "keep-form-draft".into();
        ui.reasons.get_mut("g1").unwrap().text = "keep-reason".into();
    });
    rt.update(|s, _| {
        let mut ws = crate::workspace::Ui::new();
        ws.fixture_ready();
        s.workspace = Some(ws);
    });
    rt.frame(0.02);

    click(&mut rt, "permission-review-load");
    let (generation, request_id, _) = recv_detail(&perm_rx, None, "g1");
    apply_detail(&mut rt, "g1", generation, request_id, Some(make_loaded()));
    let loaded_a11y = rt.accessibility_json().to_string();
    assert!(loaded_a11y.contains(secret) && loaded_a11y.contains(secret_diff));
    {
        let ui = rt.state.agent.as_ref().unwrap();
        assert!(ui.rendered_permission_matches(&ui.permissions[0]));
    }

    // 1. Temporary observation Cache::park preserves loaded guarded detail and rendered identity.
    rt.update(|s, _| {
        let parked = crate::workspace::Cache::park_for_test(s);
        parked.apply(s);
    });
    let ui = rt.state.agent.as_ref().unwrap();
    assert!(matches!(
        ui.permissions[0].detail,
        Some(PermissionReviewDetail::Automation(_))
    ));
    assert!(matches!(
        ui.permissions[0].diff,
        Some(PermissionDiff::Source { .. })
    ));
    assert!(ui.rendered_permission_matches(&ui.permissions[0]));

    // 2. Real tab stash (new_tab -> tabs::stash -> Cache::take -> agent::Ui::suspend_for_stash)
    //    purges loaded v2 content & rendered identity, even on return to the reused session, while
    //    preserving ordinary diff, Forms, and drafts.
    rt.update(|s, tx| crate::workspace::new_tab(s, tx));
    assert!(rt.state.agent.is_none());
    rt.update(|s, tx| crate::workspace::select(s, "tab-0", tx));
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        assert_eq!(
            ui.permissions[0].detail,
            Some(PermissionReviewDetail::Deferred)
        );
        assert_eq!(ui.permissions[0].diff, None);
        assert!(!ui.has_rendered_request());
        assert!(!ui.rendered_permission_matches(&ui.permissions[0]));
        let pre_mount_target = load_target_for(ui, "g1");
        assert!(!ui.request_permission_review_detail(&pre_mount_target));
        assert!(matches!(
            ui.permissions[1].diff,
            Some(PermissionDiff::Source { ref text, .. }) if text.as_ref() == "+ordinary_diff"
        ));
        assert_eq!(ui.forms.len(), 1);
        assert_eq!(
            ui.drafts[&("frm_1".into(), "note".into())].edit.text,
            "keep-form-draft"
        );
        assert_eq!(ui.reasons["g1"].text, "keep-reason");
    });
    assert!(perm_rx.try_recv().is_err());
    rt.frame(0.02);
    let after_return = rt.accessibility_json().to_string();
    assert!(!after_return.contains(secret) && !after_return.contains(secret_diff));
    assert!(rt.find("permission-review-load").is_some());
    {
        let ui = rt.state.agent.as_ref().unwrap();
        assert!(ui.rendered_permission_matches(&ui.permissions[0]));
    }

    // 3. In-flight guarded detail read is cancelled on stash and cannot settle in background or on return.
    click(&mut rt, "permission-review-load");
    let (gen_flight, req_flight, cancel_flight) = recv_detail(&perm_rx, None, "g1");
    rt.update(|s, tx| crate::workspace::select(s, "tab-1", tx));
    assert!(
        cancel_flight.is_closed(),
        "tab stash must cancel in-flight guarded detail read"
    );
    assert!(
        out.try_send(Result::PermissionDetail(
            "g1".into(),
            gen_flight,
            req_flight,
            Some(make_loaded()),
        ))
        .is_ok()
    );
    rt.update(|s, tx| crate::workspace::select(s, "tab-0", tx));
    poll_agent(&mut rt);
    {
        let ui = rt.state.agent.as_ref().unwrap();
        assert_eq!(
            ui.permissions[0].detail,
            Some(PermissionReviewDetail::Deferred)
        );
        assert_eq!(ui.permissions[0].diff, None);
    }
    assert!(!rt.accessibility_json().to_string().contains(secret));

    // 4. Offscreen purge (mark_offline) also forgets displayed permission identity before repaint.
    click(&mut rt, "permission-review-load");
    let (gen_off, req_off, _) = recv_detail(&perm_rx, None, "g1");
    apply_detail(&mut rt, "g1", gen_off, req_off, Some(make_loaded()));
    {
        let ui = rt.state.agent.as_ref().unwrap();
        assert!(ui.rendered_permission_matches(&ui.permissions[0]));
    }
    rt.update(|s, _| {
        let ui = s.agent.as_mut().unwrap();
        ui.mark_offline();
        assert!(!ui.has_rendered_request());
        assert!(!ui.rendered_permission_matches(&ui.permissions[0]));
    });
}
