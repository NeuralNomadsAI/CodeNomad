#[test]
fn failed_external_permission_reply_and_refresh_controls_invalidate_stale_deferred_diff() {
    use crate::agent_api::{FormsSnapshot, Permission, PermissionDiff};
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

    let deferred_perm = Permission {
        id: "perm_ext".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec!["src/main.rs".into()],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: Some(PermissionDiff::Deferred),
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
            external_permissions: vec![deferred_perm.clone()],
            external_permissions_known: true,
            external_permissions_complete: true,
        }),
        None,
    );
    ui.selected = "perm_ext".into();
    ui.poll();
    let (detail_gen, detail_req) = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::PermissionDetail {
            target_session: Some(sid),
            id,
            generation: g,
            request_id: r,
            ..
        } => {
            assert_eq!(sid, "ses_b");
            assert_eq!(id, "perm_ext");
            (g, r)
        }
        _ => panic!("expected initial PermissionDetail fetch"),
    };
    let stale_diff = PermissionDiff::Source {
        text: "-old\n+v1\n".into(),
        path: Some("src/main.rs".into()),
    };
    out.try_send(super::super::Result::PermissionDetail(
        "perm_ext".into(),
        detail_gen,
        detail_req,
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
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::super::Result::ActPermission(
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
    let (refetch_gen, refetch_req) = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::PermissionDetail {
            target_session: Some(sid),
            id,
            generation: g,
            request_id: r,
            ..
        } => {
            assert_eq!(sid, "ses_b");
            assert_eq!(id, "perm_ext");
            (g, r)
        }
        _ => panic!("expected fresh PermissionDetail fetch after failed external reply"),
    };
    let fresh_diff = PermissionDiff::Source {
        text: "-old\n+v2\n".into(),
        path: Some("src/main.rs".into()),
    };
    out.try_send(super::super::Result::PermissionDetail(
        "perm_ext".into(),
        refetch_gen,
        refetch_req,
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
fn external_permission_reconcile_clears_error_on_recovery_unlocks_on_exhausted_retries_and_cleans_aux_state()
 {
    use crate::agent_api::{FormsSnapshot, Permission};
    let (jobs, _jobs_rx) = super::super::bounded(8);
    let (permissions, perm_rx) = super::super::bounded(16);
    let (forms, form_rx) = super::super::bounded(16);
    let (catalog, _catalog_rx) = super::super::bounded(8);
    let (stop, _stop_rx) = super::super::bounded(1);
    let (out, results) = super::super::bounded(32);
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
    while form_rx.try_recv().is_ok() {}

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
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::super::Result::ActPermission(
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
        super::super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected ReadSession retry 1"),
    };
    out.try_send(super::super::Result::ExternalSessionPermissions(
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
        super::super::PendingJob::ReadSession(sid, g) => {
            assert_eq!(sid, "ses_b");
            g
        }
        _ => panic!("expected ReadSession retry 2"),
    };
    out.try_send(super::super::Result::ExternalSessionPermissions(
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
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected permission act"),
    };
    out.try_send(super::super::Result::ActPermission(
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
            super::super::PendingJob::ReadSession(sid, g) => {
                assert_eq!(sid, "ses_c");
                g
            }
            _ => panic!("expected ReadSession retry"),
        };
        out.try_send(super::super::Result::ExternalSessionPermissions(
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
        super::super::PendingJob::Read(g) => g,
        _ => panic!("bounded fallback must return to active-session PendingJob::Read"),
    };
    out.try_send(super::super::Result::Permissions(
        Some(vec![]),
        fallback_gen,
    ))
    .unwrap();
    ui.poll();
    assert!(!ui.permissions_locked());
    assert!(matches!(
        form_rx.try_recv(),
        Ok(super::super::PendingJob::Read(_))
    ));
}

#[test]
fn failed_own_permission_reply_invalidates_only_acted_loaded_detail() {
    use crate::agent_api::{FormsSnapshot, Permission, PermissionDiff};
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
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: Some(PermissionDiff::Deferred),
        detail: None,
        review_v2: false,
    };
    let perm_ext = Permission {
        id: "perm_ext".into(),
        session_id: "ses_b".into(),
        action: "edit".into(),
        resources: vec!["src/ext.rs".into()],
        message: String::new(),
        supported: true,
        save: vec!["*".into()],
        can_save: true,
        tool: None,
        diff: Some(ext_diff.clone()),
        detail: None,
        review_v2: false,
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
    let (detail_gen, detail_req) = match perm_rx.try_recv().unwrap() {
        super::super::PendingJob::PermissionDetail {
            target_session: None,
            id,
            generation: g,
            request_id: r,
            ..
        } => {
            assert_eq!(id, "perm_own");
            (g, r)
        }
        _ => panic!("expected own PermissionDetail fetch"),
    };
    out.try_send(super::super::Result::PermissionDetail(
        "perm_own".into(),
        detail_gen,
        detail_req,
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
        super::super::PendingJob::Act(_, g) => g,
        _ => panic!("expected own permission act"),
    };
    out.try_send(super::super::Result::ActPermission(
        false, None, None, act_gen,
    ))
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
