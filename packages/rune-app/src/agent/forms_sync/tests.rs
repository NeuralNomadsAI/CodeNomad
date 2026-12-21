use super::super::{Handle, PendingJob, Result, Ui};
use crate::agent_api::{Form, FormOwner, FormsSnapshot};

#[test]
fn edited_answer_survives_a_sweep_that_omits_its_worktree() {
    let mut agent = Ui::new(Handle::test_for_session("own"));
    let mut live = FormsSnapshot::complete(vec![Form {
        id: "q".into(),
        title: "Q".into(),
        fields: vec![serde_json::json!({"key":"note","type":"string"})],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(Some(crate::agent_api::FormLocation {
            directory: "/wt/sub".into(),
            workspace_id: None,
        })),
    }]);
    live.scanned_global_directories.push("/wt/sub".into());
    agent.apply_forms_with_authority(Some(live.clone()), None, false);
    let key = ("q".into(), "note".into());
    agent
        .drafts
        .get_mut(&key)
        .unwrap()
        .edit
        .insert("unfinished");
    let mut other = FormsSnapshot::complete(vec![]);
    other.scanned_global_directories.push("/repo/sub".into());
    agent.apply_forms_with_authority(Some(other), None, false);
    assert!(agent.navigation_blocked());
    agent.apply_forms_with_authority(Some(live.clone()), None, false);
    assert_eq!(agent.drafts[&key].edit.text, "unfinished");
    live.forms.clear();
    agent.apply_forms_with_authority(Some(live), None, false);
    assert!(!agent.navigation_blocked());
}

#[test]
fn older_first_project_read_retries_once_for_all_unverified_rows() {
    let mut handle = Handle::test_for_session("own");
    let (tx, requests) = codenomad_client::bounded(4);
    let (out, results) = codenomad_client::bounded(4);
    handle.forms = tx;
    handle.results = results;
    let mut agent = Ui::new(handle);
    agent.online = true;
    let mut tracker = crate::workspace::Tracker::default();
    let mut other = Ui::new(Handle::test_for_session("other"));
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/other".into());
    scan.external_permissions_known = true;
    scan.external_permissions_complete = true;
    for _ in 0..16 {
        other.apply_forms_with_authority(Some(scan.clone()), None, false);
        tracker.reconcile_agent_pending(&other, 1., false);
    }
    scan.scanned_global_directories = vec!["/repo".into()];
    for id in ["q", "r"] {
        scan.forms.push(Form {
            id: id.into(),
            owner: FormOwner::OtherSession("child".into()),
            title: id.into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
        });
        scan.external_item_directories
            .push((id.into(), "/repo".into()));
    }
    for tick in [2., 3.] {
        let PendingJob::Read(generation) = requests.try_recv().unwrap() else {
            panic!("expected project read")
        };
        assert!(
            out.try_send(Result::GlobalForms(scan.clone(), generation))
                .is_ok()
        );
        agent.poll();
        tracker.reconcile_agent_pending(&agent, tick, false);
        agent.poll();
    }
    assert!(tracker.row_status("child", 3., false).is_some());
    assert!(requests.try_recv().is_err());
}

#[test]
fn partial_read_dates_new_rows_without_renewing_retained_ones() {
    use crate::workspace::{SessionRowStatus, Tracker};
    let mut agent = Ui::new(Handle::test_for_session("own"));
    let mut tracker = Tracker::default();
    let mut empty = FormsSnapshot::complete(vec![]);
    empty.scanned_global_directories.push("/repo".into());
    agent.apply_forms_with_authority(Some(empty.clone()), None, false);
    tracker.reconcile_agent_pending(&agent, 1.0, false);
    let mut partial = FormsSnapshot::complete(vec![Form {
        id: "q".into(),
        owner: FormOwner::OtherSession("s".into()),
        title: "Q".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
    }]);
    partial.global_complete = false;
    partial
        .external_item_directories
        .push(("q".into(), "/repo".into()));
    agent.apply_forms_with_authority(Some(partial), None, false);
    tracker.reconcile_agent_pending(&agent, 2.0, false);
    assert_eq!(
        tracker.row_status("s", 2.0, false),
        Some(SessionRowStatus::NeedsInput)
    );
    let mut fresh = Ui::new(Handle::test_for_session("own"));
    fresh.apply_forms_with_authority(Some(empty.clone()), None, false);
    tracker.reconcile_agent_pending(&fresh, 3.0, false);
    empty.global_complete = false;
    empty.scanned_global_directories = vec!["/other".into()];
    agent.apply_forms_with_authority(Some(empty), None, false);
    tracker.reconcile_agent_pending(&agent, 4.0, false);
    assert_eq!(tracker.row_status("s", 4.0, false), None);
}

#[test]
fn complete_scan_and_confirmed_answers_retire_only_their_own_requests() {
    use crate::workspace::{SessionRowStatus, Tracker};
    let mut tracker = Tracker::default();
    for (id, dir) in [("root", "/parent"), ("sub", "/parent/sub")] {
        tracker.observe_permission_asked(id, format!("p{id}"), None, 1.0, false);
        tracker.observe_form_created(id, format!("q{id}"), None, 1.0, false);
        tracker.record_request_dir(false, &format!("p{id}"), dir);
        tracker.record_request_dir(true, &format!("q{id}"), dir);
    }
    let mut agent = Ui::new(Handle::test_for_session("own"));
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/parent".into());
    scan.external_permissions_known = true;
    scan.external_permissions_complete = true;
    agent.apply_forms_with_authority(Some(scan), None, false);
    tracker.reconcile_agent_pending(&agent, 2.0, false);
    assert_eq!(tracker.row_status("root", 2.0, false), None);
    assert_eq!(
        tracker.row_status("sub", 2.0, false),
        Some(SessionRowStatus::NeedsPermission)
    );
    agent.resolve_external_request(false, "psub");
    tracker.reconcile_agent_pending(&agent, 3.0, false);
    assert_eq!(
        tracker.row_status("sub", 3.0, false),
        Some(SessionRowStatus::NeedsInput)
    );
    agent.resolve_external_request(true, "qsub");
    tracker.reconcile_agent_pending(&agent, 4.0, false);
    assert_eq!(tracker.row_status("sub", 4.0, false), None);
}
