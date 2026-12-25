use super::{Handle, PendingJob, Result, Ui, bounded};
use crate::agent_api::{Form, FormLocation, FormOwner, FormReplyOutcome, FormsSnapshot};
use serde_json::json;

struct Harness {
    ui: Ui,
    forms_rx: codenomad_client::Receiver<PendingJob>,
    fm_rx: codenomad_client::Receiver<PendingJob>,
    sf_rx: codenomad_client::Receiver<u64>,
    out: codenomad_client::Sender<Result>,
}

fn harness(workspace_id: Option<&str>) -> Harness {
    let (jobs, _jobs_rx) = bounded(8);
    let (permissions, _perm_rx) = bounded(8);
    let (forms, forms_rx) = bounded(16);
    let (form_mutations, fm_rx) = bounded(8);
    let (session_forms, sf_rx) = bounded(16);
    let (catalog, _catalog_rx) = bounded(8);
    let (stop, _stop_rx) = bounded(1);
    let (out, results) = bounded(32);
    let mut ui = Ui::new(Handle {
        connection: None,
        workspace_id: workspace_id.map(str::to_owned),
        session_id: "ses_active".into(),
        jobs,
        permissions,
        permission_mutations: None,
        form_mutations: Some(form_mutations),
        session_forms: Some(session_forms),
        forms,
        catalog,
        stop,
        results,
    });
    ui.test_mark_ready();
    ui.permissions_lane.reading = false;
    ui.forms_lane.reading = false;
    ui.session_forms_reading = false;
    while forms_rx.try_recv().is_ok() {}
    while sf_rx.try_recv().is_ok() {}
    Harness {
        ui,
        forms_rx,
        fm_rx,
        sf_rx,
        out,
    }
}

fn empty_global_snapshot(scanned_dirs: Vec<String>) -> FormsSnapshot {
    FormsSnapshot {
        forms: vec![],
        global_complete: false,
        scanned_global_directories: scanned_dirs.clone(),
        scanned_unscoped_global: false,
        scanned_other_sessions: vec![],
        attempted_global_directories: scanned_dirs,
        external_item_directories: vec![],
        external_permissions: vec![],
        external_permissions_known: false,
        external_permissions_complete: false,
    }
}

fn edited_question(owner: FormOwner) -> Ui {
    let mut ui = Ui::new(Handle::test_for_session("ses_active"));
    ui.test_apply_forms(vec![Form {
        id: "frm_note".into(),
        title: "Note".into(),
        fields: vec![json!({"key": "note", "type": "string"})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner,
    }]);
    ui.drafts
        .get_mut(&("frm_note".into(), "note".into()))
        .unwrap()
        .edit
        .insert("unfinished");
    ui
}

#[test]
fn restored_session_answer_survives_global_scan_before_session_read() {
    let previous = edited_question(FormOwner::Session);
    let mut saved = super::SavedDrafts::default();
    saved.save("base", "ws", "ses_active", &previous);
    let (drafts, reasons) = saved.take("base", "ws", "ses_active").unwrap();
    let mut h = harness(Some("ws"));
    h.ui.mark_offline();
    h.ui.restore_saved_drafts(drafts, reasons);
    h.ui.stream_opened();
    let generation = h.sf_rx.try_recv().unwrap();
    h.out
        .try_send(Result::GlobalForms(
            FormsSnapshot::complete(vec![]),
            generation,
        ))
        .unwrap();
    h.out
        .try_send(Result::SessionForms(Some(previous.forms), generation))
        .unwrap();
    h.ui.poll();
    assert_eq!(
        h.ui.drafts[&("frm_note".into(), "note".into())].edit.text,
        "unfinished"
    );
}

#[test]
fn review_input_restored_answer_releases_close_guard_on_empty_owner_read() {
    let ui = restored_after_partial_scan(FormOwner::Session);
    assert!(!ui.navigation_blocked());
}

#[test]
fn review_input_restored_answer_survives_without_owner_coverage() {
    let mut ui = restored_after_partial_scan(FormOwner::OtherSession("ses_unavailable".into()));
    assert_eq!(
        ui.drafts[&("frm_note".into(), "note".into())].edit.text,
        "unfinished"
    );
    assert!(ui.navigation_blocked());
    let mut scan = empty_global_snapshot(vec![]);
    scan.scanned_other_sessions.push("ses_unavailable".into());
    ui.apply_forms_with_authority(Some(scan), None, false);
    assert!(!ui.navigation_blocked());
}

#[test]
fn review_input_restored_global_answer_needs_its_own_directory() {
    let mut ui = restored_after_partial_scan(FormOwner::Global(Some(FormLocation {
        directory: "/repo/unavailable".into(),
        workspace_id: None,
    })));
    assert!(ui.navigation_blocked());
    let scan = empty_global_snapshot(vec!["/repo/unavailable".into()]);
    ui.apply_forms_with_authority(Some(scan), None, false);
    assert!(!ui.navigation_blocked());
}

fn restored_after_partial_scan(owner: FormOwner) -> Ui {
    let mut saved = super::SavedDrafts::default();
    saved.save("base", "ws", "ses_active", &edited_question(owner));
    let mut other = Ui::new(Handle::test_for_session("ses_other"));
    let (drafts, reasons) = saved.take("base", "ws", "ses_other").unwrap();
    other.restore_saved_drafts(drafts, reasons);
    saved.save("base", "ws", "ses_other", &other);

    let mut h = harness(Some("ws"));
    let (drafts, reasons) = saved.take("base", "ws", "ses_active").unwrap();
    h.ui.mark_offline();
    h.ui.restore_saved_drafts(drafts, reasons);
    h.ui.stream_opened();
    let generation = h.sf_rx.try_recv().unwrap();
    let mut scan = empty_global_snapshot(vec!["/repo".into()]);
    scan.attempted_global_directories
        .push("/repo/unavailable".into());
    h.out
        .try_send(Result::GlobalForms(scan, generation))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.navigation_blocked());
    h.out
        .try_send(Result::SessionForms(Some(vec![]), generation))
        .unwrap();
    h.ui.poll();
    h.ui
}

#[test]
fn partial_scan_releases_close_guard_only_when_edited_form_owner_is_covered() {
    let mut ui = edited_question(FormOwner::Global(Some(FormLocation {
        directory: "/repo/wt".into(),
        workspace_id: None,
    })));
    let scan = |dir: &str| Some(empty_global_snapshot(vec![dir.into()]));
    ui.apply_forms_with_authority(scan("/repo/other"), None, false);
    assert_eq!(ui.forms.len(), 1);
    assert!(ui.navigation_blocked());
    ui.apply_forms_with_authority(scan("/repo/wt"), None, false);
    assert!(ui.forms.is_empty());
    assert!(!ui.navigation_blocked());
}

#[test]
fn global_forms_never_clears_read_failed_when_session_forms_fails_before_or_after() {
    let mut h = harness(None);
    let glob_form = Form {
        id: "frm_glob".into(),
        title: "Global".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(Some(FormLocation {
            directory: "/repo/wt2".into(),
            workspace_id: None,
        })),
    };
    h.ui.apply_forms(Some(FormsSnapshot::complete(vec![glob_form])), None);

    // 1. SessionForms fails BEFORE GlobalForms covers the global owner:
    //    GlobalForms must unlock reconciling without clearing read_failed while known == false.
    h.ui.cancel_form("frm_glob".into());
    let act_gen = match h.fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected form cancel act"),
    };
    h.out
        .try_send(Result::ActFormOutcome(FormReplyOutcome::Failed, act_gen))
        .unwrap();
    h.out
        .try_send(Result::ActFormSnapshot(None, act_gen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.reconciling);
    assert!(h.ui.forms_locked());
    assert!(h.ui.navigation_blocked());
    assert!(h.ui.blocks_prompt(false));

    h.ui.refresh_forms();
    let sf_gen = h.sf_rx.try_recv().unwrap();
    let _owner_job = h.forms_rx.try_recv().unwrap();

    // SessionForms fails first -> known=false, read_failed=true.
    h.out.try_send(Result::SessionForms(None, sf_gen)).unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_lane.known);
    assert!(h.ui.forms_lane.read_failed);

    // Covered GlobalForms clears reconciling, but MUST preserve read_failed so SessionForms retries!
    h.out
        .try_send(Result::GlobalForms(
            empty_global_snapshot(vec!["/repo/wt2".into()]),
            sf_gen,
        ))
        .unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_lane.reconciling);
    assert!(!h.ui.forms_lane.known);
    assert!(
        h.ui.forms_lane.read_failed,
        "GlobalForms must not clear read_failed when own SessionForms has not succeeded"
    );

    let mut tx = rune::Tx::default();
    h.ui.poll_recovery_reads(10.0, &mut tx);
    h.ui.poll_recovery_reads(11.1, &mut tx);
    let retry_sf = h
        .sf_rx
        .try_recv()
        .expect("passive SessionForms retry must run after read_failed is preserved");
    h.out
        .try_send(Result::SessionForms(Some(vec![]), retry_sf))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.known);
    assert!(!h.ui.forms_lane.read_failed);
    assert!(!h.ui.forms_locked());
    assert!(!h.ui.navigation_blocked());
    assert!(!h.ui.blocks_prompt(false));

    // 2. SessionForms fails AFTER GlobalForms clears reconciling -> read_failed triggers retry.
    let glob_form2 = Form {
        id: "frm_glob2".into(),
        title: "Global 2".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(None),
    };
    h.ui.apply_forms(Some(FormsSnapshot::complete(vec![glob_form2])), None);
    h.ui.cancel_form("frm_glob2".into());
    let act_gen2 = match h.fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected form cancel act"),
    };
    h.out
        .try_send(Result::ActFormOutcome(FormReplyOutcome::Failed, act_gen2))
        .unwrap();
    h.out
        .try_send(Result::ActFormSnapshot(None, act_gen2))
        .unwrap();
    h.ui.poll();
    h.ui.refresh_forms();
    let sf_gen2 = h.sf_rx.try_recv().unwrap();
    let _owner_job2 = h.forms_rx.try_recv().unwrap();

    // Global(None) covered snapshot arrives while SessionForms is still reading.
    let mut unscoped = empty_global_snapshot(vec![]);
    unscoped.scanned_unscoped_global = true;
    h.out
        .try_send(Result::GlobalForms(unscoped, sf_gen2))
        .unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_lane.reconciling);
    // SessionForms then fails -> known=false, read_failed=true, retry recovers it.
    h.out.try_send(Result::SessionForms(None, sf_gen2)).unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_lane.known);
    assert!(h.ui.forms_lane.read_failed);
    h.ui.poll_recovery_reads(20.0, &mut tx);
    h.ui.poll_recovery_reads(21.1, &mut tx);
    let retry_sf2 = h.sf_rx.try_recv().expect("SessionForms must retry");
    h.out
        .try_send(Result::SessionForms(Some(vec![]), retry_sf2))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.known);
    assert!(!h.ui.forms_locked());
}

#[test]
fn targeted_owner_recovery_handles_missing_dirs_404_and_bounded_fallback() {
    let mut h = harness(None);
    // External form with NO external_request_dirs entry (e.g. partial scan / removed worktree).
    let ext_form = Form {
        id: "frm_no_dir".into(),
        title: "External without dir".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::OtherSession("ses_other".into()),
    };
    h.ui.apply_forms(Some(FormsSnapshot::complete(vec![ext_form.clone()])), None);
    assert!(h.ui.external_request_dirs.is_empty());

    // 1. Targeted owner retry succeeds (including 404 = confirmed empty with scanned_other_sessions)
    //    even without external_request_dirs or a complete global sweep.
    h.ui.cancel_form("frm_no_dir".into());
    let act_gen = match h.fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected form cancel act"),
    };
    h.out
        .try_send(Result::ActFormOutcome(FormReplyOutcome::Failed, act_gen))
        .unwrap();
    h.out
        .try_send(Result::ActFormSnapshot(None, act_gen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.reconciling);
    assert!(h.ui.forms_locked());

    let mut tx = rune::Tx::default();
    h.ui.poll_recovery_reads(10.0, &mut tx);
    h.ui.poll_recovery_reads(11.1, &mut tx);
    let sf_gen = h.sf_rx.try_recv().unwrap();
    let owner_gen = match h.forms_rx.try_recv().unwrap() {
        PendingJob::ReconcileFormOwner(FormOwner::OtherSession(sid), g) => {
            assert_eq!(sid, "ses_other");
            g
        }
        _ => panic!("recovery must dispatch targeted ReconcileFormOwner for ses_other"),
    };
    assert_eq!(sf_gen, owner_gen);

    // SessionForms finishes first and must NOT unlock while targeted owner read is in flight.
    h.out
        .try_send(Result::SessionForms(Some(vec![]), sf_gen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.reconciling);
    assert!(h.ui.forms_locked());

    // Targeted owner read confirms ses_other empty (e.g. HTTP 404) -> retires form and unlocks!
    let mut confirmed_404 = empty_global_snapshot(vec![]);
    confirmed_404.scanned_other_sessions = vec!["ses_other".into()];
    h.out
        .try_send(Result::FormOwnerReconcile(Some(confirmed_404), owner_gen))
        .unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_lane.reconciling);
    assert!(!h.ui.forms_locked());
    assert!(h.ui.forms.is_empty());
    // Trailing normal background GlobalForms sweep is queued after targeted reconciliation succeeds.
    assert!(matches!(h.forms_rx.try_recv(), Ok(PendingJob::Read(_))));
    h.ui.forms_lane.reading = false;

    // 2. Persistent targeted owner read failure hits MAX_RECOVERY_ATTEMPTS bounded fallback:
    //    unlocks dock, prompt, and navigation while keeping the form visible and error shown.
    h.ui.apply_forms(Some(FormsSnapshot::complete(vec![ext_form])), None);
    h.ui.cancel_form("frm_no_dir".into());
    let fail_gen = match h.fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected form cancel act"),
    };
    h.out
        .try_send(Result::ActFormOutcome(FormReplyOutcome::Failed, fail_gen))
        .unwrap();
    h.out
        .try_send(Result::ActFormSnapshot(None, fail_gen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.reconciling);
    assert!(h.ui.forms_locked());
    assert!(h.ui.navigation_blocked());
    assert!(h.ui.blocks_prompt(false));

    let mut clock = 100.0;
    for _ in 0..4 {
        h.ui.poll_recovery_reads(clock, &mut tx);
        clock += 20.0;
        h.ui.poll_recovery_reads(clock, &mut tx);
        let sf = h.sf_rx.try_recv().unwrap();
        let owner_retry = match h.forms_rx.try_recv().unwrap() {
            PendingJob::ReconcileFormOwner(FormOwner::OtherSession(_), g) => g,
            _ => panic!("expected targeted ReconcileFormOwner retry"),
        };
        h.out
            .try_send(Result::SessionForms(Some(vec![]), sf))
            .unwrap();
        h.out
            .try_send(Result::FormOwnerReconcile(None, owner_retry))
            .unwrap();
        h.ui.poll();
        assert!(h.ui.forms_lane.reconciling);
    }

    // Next recovery tick hits the bound and falls back to dev's unlock behavior.
    clock += 20.0;
    h.ui.poll_recovery_reads(clock, &mut tx);
    assert!(
        !h.ui.forms_lane.reconciling,
        "bounded fallback must release external-form reconciling lock after MAX_RECOVERY_ATTEMPTS"
    );
    assert!(!h.ui.forms_locked());
    assert!(!h.ui.navigation_blocked());
    assert!(!h.ui.blocks_prompt(false));
    assert!(h.ui.forms_lane.error);
    assert_eq!(h.ui.forms.len(), 1);
    assert_eq!(h.ui.forms[0].id, "frm_no_dir");
    assert!(matches!(h.forms_rx.try_recv(), Ok(PendingJob::Read(_))));
}

#[test]
fn external_form_validation_rejected_offline_reopen_and_workspace_stopped() {
    let mut h = harness(Some("ws_target"));
    let ext_form = Form {
        id: "frm_ans".into(),
        title: "Answer me".into(),
        fields: vec![json!({"key": "name", "type": "string", "required": true})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::OtherSession("ses_child".into()),
    };
    h.ui.apply_forms(Some(FormsSnapshot::complete(vec![ext_form.clone()])), None);
    h.ui.drafts
        .get_mut(&("frm_ans".into(), "name".into()))
        .unwrap()
        .edit
        .insert("alice");

    // 1. ValidationRejected unlocks draft editing immediately (`!forms_mutating()`) while
    //    holding Answer/Cancel locked until targeted owner snapshot arrives.
    h.ui.answer_form("frm_ans");
    let ans_gen = match h.fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected answer act"),
    };
    h.out
        .try_send(Result::ActFormOutcome(
            FormReplyOutcome::ValidationRejected(Some("invalid name".into())),
            ans_gen,
        ))
        .unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_mutating());
    assert!(h.ui.forms_locked());

    // 2. Offline + reopen while reconciling an external form recovers via ReconcileFormOwner.
    h.out
        .try_send(Result::ActFormSnapshot(None, ans_gen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.reconciling);
    h.ui.mark_offline();
    assert!(!h.ui.online);
    assert!(h.ui.forms_locked());

    h.ui.stream_opened();
    assert!(h.ui.online);
    let sf_reopen = h.sf_rx.try_recv().unwrap();
    let owner_reopen = match h.forms_rx.try_recv().unwrap() {
        PendingJob::ReconcileFormOwner(FormOwner::OtherSession(sid), g) => {
            assert_eq!(sid, "ses_child");
            g
        }
        _ => panic!("reopen must retry targeted ReconcileFormOwner"),
    };
    h.out
        .try_send(Result::SessionForms(Some(vec![]), sf_reopen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_locked());
    let mut covered = FormsSnapshot {
        forms: vec![ext_form.clone()],
        global_complete: false,
        scanned_global_directories: vec![],
        scanned_unscoped_global: false,
        scanned_other_sessions: vec!["ses_child".into()],
        attempted_global_directories: vec![],
        external_item_directories: vec![],
        external_permissions: vec![],
        external_permissions_known: false,
        external_permissions_complete: false,
    };
    h.out
        .try_send(Result::FormOwnerReconcile(
            Some(covered.clone()),
            owner_reopen,
        ))
        .unwrap();
    h.ui.poll();
    assert!(!h.ui.forms_lane.reconciling);
    assert!(!h.ui.forms_locked());
    let _ = h.forms_rx.try_recv();
    h.ui.forms_lane.reading = false;

    // 3. Workspace stopped while reconciling an external form clears reconciling and unblocks
    //    navigation & composer (scope_missing).
    h.ui.cancel_form("frm_ans".into());
    let stop_gen = match h.fm_rx.try_recv().unwrap() {
        PendingJob::Act(_, g) => g,
        _ => panic!("expected cancel act"),
    };
    h.out
        .try_send(Result::ActFormOutcome(FormReplyOutcome::Failed, stop_gen))
        .unwrap();
    h.out
        .try_send(Result::ActFormSnapshot(None, stop_gen))
        .unwrap();
    h.ui.poll();
    assert!(h.ui.forms_lane.reconciling);
    assert!(h.ui.navigation_blocked());
    assert!(h.ui.workspace_stopped("ws_target"));
    assert!(h.ui.is_scope_missing());
    assert!(!h.ui.forms_lane.reconciling);
    assert!(!h.ui.navigation_blocked());
    assert!(h.ui.blocks_prompt(false));
    let _ = covered.forms.pop();
}

fn assert_external_draft_reconciled_after_renewal(
    reason: bool,
    rebind: bool,
    live_again: bool,
    restore: bool,
) {
    use crate::agent_api::Permission;

    let mut ui = Ui::new(Handle::test_for_session("own"));
    let mut live = FormsSnapshot::complete(vec![]);
    let key = ("q".to_string(), "note".to_string());
    live.scanned_global_directories.push("/wt/sub".into());
    live.external_permissions_known = true;
    live.external_permissions_complete = true;
    live.external_item_directories
        .push((if reason { "p" } else { "q" }.into(), "/wt/sub".into()));
    if reason {
        live.external_permissions.push(Permission {
            id: "p".into(),
            session_id: "child".into(),
            action: "read".into(),
            resources: vec![],
            message: String::new(),
            tool: None,
            diff: None,
            save: vec!["*".into()],
            can_save: true,
            supported: true,
            detail: None,
            review_v2: false,
        });
    } else {
        live.forms.push(Form {
            id: "q".into(),
            title: "Q".into(),
            owner: FormOwner::OtherSession("child".into()),
            fields: vec![json!({"key": "note", "type": "string"})],
            tool: None,
            kind: None,
            infer_websearch: false,
        });
    }
    ui.apply_forms_with_authority(Some(live.clone()), None, false);
    if reason {
        ui.reasons.get_mut("p").unwrap().insert("unfinished");
    } else {
        ui.drafts.get_mut(&key).unwrap().edit.insert("unfinished");
    }

    if restore {
        let mut saved = super::SavedDrafts::default();
        saved.save("base", "ws", "own", &ui);
        let (fields, reasons) = saved.take("base", "ws", "next").unwrap();
        ui = Ui::new(Handle::test_for_session("next"));
        ui.restore_saved_drafts(fields, reasons);
    }

    let handle = Handle::test_for_session(ui.session_id());
    if rebind {
        ui.rebind(handle);
    } else {
        ui.reauthenticate(handle, false);
    }
    assert!(ui.forms.is_empty() && ui.permissions.is_empty());
    assert!(ui.external_form_ids.is_empty() && ui.external_permission_ids.is_empty());

    let mut unrelated = FormsSnapshot::complete(vec![]);
    unrelated.scanned_global_directories.push("/repo".into());
    unrelated.external_permissions_known = true;
    unrelated.external_permissions_complete = true;
    ui.apply_permissions(Some(vec![]));
    ui.apply_forms_with_authority(Some(unrelated), None, false);

    let edit_text = |ui: &Ui| {
        if reason {
            ui.reasons.get("p").map(|v| v.text.clone())
        } else {
            ui.drafts.get(&key).map(|d| d.edit.text.clone())
        }
    };
    assert_eq!(
        edit_text(&ui).as_deref(),
        Some("unfinished"),
        "edited external draft must survive an unrelated directory sweep after renewal"
    );
    assert!(ui.navigation_blocked());

    if live_again {
        ui.apply_forms_with_authority(Some(live.clone()), None, false);
        assert_eq!(
            edit_text(&ui).as_deref(),
            Some("unfinished"),
            "returning item must preserve the edited draft after renewal"
        );
    }

    live.forms.clear();
    live.external_permissions.clear();
    live.external_item_directories.clear();
    ui.apply_forms_with_authority(Some(live), None, false);
    assert!(
        !ui.navigation_blocked() && edit_text(&ui).is_none(),
        "exact empty directory scan after renewal must retire the external draft"
    );
}

#[test]
fn external_draft_survives_unrelated_scan_and_retires_on_exact_coverage_after_reauthenticate() {
    assert_external_draft_reconciled_after_renewal(false, false, false, false);
    assert_external_draft_reconciled_after_renewal(true, false, false, false);
    assert_external_draft_reconciled_after_renewal(true, false, false, true);
}

#[test]
fn external_draft_survives_unrelated_scan_and_retires_on_exact_coverage_after_rebind() {
    assert_external_draft_reconciled_after_renewal(false, true, false, false);
    assert_external_draft_reconciled_after_renewal(true, true, false, false);
}

#[test]
fn restored_external_draft_survives_renewal_and_item_return_before_exact_retirement() {
    for rebind in [false, true] {
        assert_external_draft_reconciled_after_renewal(false, rebind, true, true);
        assert_external_draft_reconciled_after_renewal(true, rebind, true, true);
    }
}
