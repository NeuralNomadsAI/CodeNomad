use crate::agent_api::{self, Form};

#[test]
fn global_only_sweep_preserves_mission_question_reveal_and_retires_covered_external_items() {
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(8);
    let (forms_tx, forms_rx) = super::super::bounded(2);
    let (sf_tx, sf_rx) = super::super::bounded(2);
    let mut handle = super::super::Handle::test(jobs, stop, results);
    handle.session_id = "ses_active".into();
    handle.forms = forms_tx;
    handle.session_forms = Some(sf_tx);
    let mut ui = super::super::Ui::new(handle);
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
    assert!(matches!(forms_rx.try_recv(), Ok(super::super::PendingJob::Read(g)) if g == gen_after));
    assert_eq!(sf_rx.try_recv().ok(), Some(gen_after));

    // 1. GlobalForms arrives FIRST (empty for session forms) while SessionForms is still in flight.
    //    It must NOT dismiss `mission_question` or mark session forms known!
    out.try_send(super::super::Result::GlobalForms(
        agent_api::FormsSnapshot {
            forms: vec![Form {
                id: "frm_other_wt".into(),
                title: "Other session form".into(),
                fields: vec![],
                tool: None,
                kind: None,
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
            external_permissions: vec![super::super::Permission {
                id: "perm_other_wt".into(),
                session_id: "ses_other".into(),
                action: "bash".into(),
                resources: vec!["ls".into()],
                message: String::new(),
                supported: true,
                save: vec!["*".into()],
                can_save: true,
                tool: None,
                diff: None,
                detail: None,
                review_v2: false,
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
    out.try_send(super::super::Result::SessionForms(
        Some(vec![Form {
            id: "frm_mission_target".into(),
            title: "Mission question".into(),
            fields: vec![],
            tool: None,
            kind: None,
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

    out.try_send(super::super::Result::GlobalForms(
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
        let (jobs, _jobs_rx) = super::super::bounded(4);
        let (stop, _stop_rx) = super::super::bounded(2);
        let (out, results) = super::super::bounded(16);
        let (forms_tx, forms_rx) = super::super::bounded(4);
        let (sf_tx, sf_rx) = super::super::bounded(4);
        let mut handle = super::super::Handle::test(jobs, stop, results);
        handle.session_id = "ses_active".into();
        handle.forms = forms_tx;
        handle.session_forms = Some(sf_tx);
        let mut ui = super::super::Ui::new(handle);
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
                kind: None,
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
                kind: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::Session,
            },
            Form {
                id: "frm_own_1".into(),
                title: "Own 1".into(),
                fields: vec![],
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: agent_api::FormOwner::Session,
            },
        ];
        let global_result = super::super::Result::GlobalForms(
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
        let session_result = super::super::Result::SessionForms(Some(session_forms), generation);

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
    let (jobs, _jobs_rx) = super::super::bounded(4);
    let (stop, _stop_rx) = super::super::bounded(2);
    let (out, results) = super::super::bounded(16);
    let (forms_tx, forms_rx) = super::super::bounded(4);
    let (sf_tx, sf_rx) = super::super::bounded(4);
    let mut handle = super::super::Handle::test(jobs, stop, results);
    handle.session_id = "ses_active".into();
    handle.forms = forms_tx;
    handle.session_forms = Some(sf_tx);
    let mut ui = super::super::Ui::new(handle);
    ui.online = true;
    let _ = forms_rx.try_recv();
    let _ = sf_rx.try_recv();
    ui.forms_lane.reading = false;
    ui.session_forms_reading = false;

    let mut tracker = crate::workspace::Tracker::default();

    let make_perm = |id: &str, sid: &str| super::super::Permission {
        id: id.into(),
        session_id: sid.into(),
        action: "bash".into(),
        resources: vec![],
        message: String::new(),
        tool: None,
        diff: None,
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        detail: None,
        review_v2: false,
    };

    // Scans 1 & 2: partial scan covers worktree A with `perm_a` still pending so
    // `external_perms_dir_coverage[A]` advances past `perm_a`'s observation stamp.
    for tick in [1.0_f64, 2.0_f64] {
        ui.refresh_forms();
        let generation = ui.forms_lane.generation;
        let _ = forms_rx.try_recv();
        let _ = sf_rx.try_recv();
        out.try_send(super::super::Result::GlobalForms(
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
    out.try_send(super::super::Result::GlobalForms(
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
    out.try_send(super::super::Result::GlobalForms(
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
