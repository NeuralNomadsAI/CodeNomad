use super::super::Tracker;
use crate::agent_api::{Form, FormOwner, FormsSnapshot};
use codenomad_client::{bounded, stream::pending_observation};

#[test]
fn a_settled_relay_is_not_a_viewed_completion() {
    let mut parent = Tracker::default();
    let mut child = Tracker::default();
    child.observe_working("s", Some(None), 1., false);
    parent.inherit(
        true,
        "s",
        "q",
        ("/parent/sub", pending_observation()),
        2.,
        false,
    );
    assert_eq!(
        Tracker::icon_status([&parent, &child].into_iter()).waiting,
        1
    );
    parent.retire_request(true, "q");
    child.observe_idle("s", Some(None), 3.);
    parent.observe_idle("s", Some(None), 3.);
    assert_eq!(
        Tracker::icon_status([&parent, &child].into_iter()).finished,
        1
    );
    parent.mark_viewed("s", false, true);
    assert_eq!(
        Tracker::icon_status([&parent, &child].into_iter()).finished,
        0
    );
}

#[test]
fn coalesced_departure_excludes_only_its_owner_from_the_earlier_scan() {
    let mut tracker = Tracker::default();
    let mut scan = super::PendingRead::default();
    let dir = "/parent/sub";
    for id in ["moved", "settled"] {
        tracker.observe_permission_asked(id, id.into(), None, 1., false);
        tracker.record_request_dir(false, id, dir);
    }
    let key = super::exact_key(dir).unwrap();
    scan.directories.insert(key.clone(), pending_observation());
    scan.departed.insert("moved".into(), pending_observation());
    tracker.apply_coverage(&std::sync::Arc::new(scan), false);
    assert!(tracker.has_pending_input_for("moved"));
    assert!(!tracker.has_pending_input_for("settled"));
    let mut fresh = super::PendingRead::default();
    fresh.directories.insert(key, pending_observation());
    tracker.apply_coverage(&std::sync::Arc::new(fresh), false);
    assert!(!tracker.any_needs_input());
}

#[test]
fn discarded_coverage_cancels_an_older_hydration_and_requests_a_fresh_one() {
    let mut tracker = Tracker::default();
    let ((out, reply), (_cancel, _hold)) = (bounded(1), bounded(1));
    tracker.pending_hydration = Some(super::super::PendingHydration {
        workspace_id: "w".into(),
        backend: None,
        watch_id: 0,
        generation: 0,
        started_at: pending_observation(),
        reply,
        _cancel,
    });
    for i in 0..40 {
        let mut read = super::PendingRead {
            form: true,
            ..Default::default()
        };
        read.sessions
            .insert(format!("session-{i}"), pending_observation());
        read.include("other", "still-live");
        tracker.apply_coverage(&std::sync::Arc::new(read), false);
    }
    assert!(out.try_send(FormsSnapshot::complete(vec![])).is_err());
    assert!(tracker.pending_hydration_needed);
}

#[test]
fn a_first_reply_cannot_revive_input_after_coverage_history_turns_over() {
    let mut tracker = Tracker::default();
    let start = pending_observation();
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/repo/sub".into());
    tracker.apply_pending_snapshot(&scan, pending_observation(), 1., false);
    let mut late = scan.clone();
    late.forms.push(Form {
        id: "q".into(),
        title: "Q".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(Some(crate::agent_api::FormLocation {
            directory: "/repo/sub".into(),
            workspace_id: None,
        })),
    });
    for i in 0..256 {
        scan.scanned_global_directories = vec![format!("/other/{i}")];
        tracker.apply_pending_snapshot(&scan, pending_observation(), 2., false);
    }
    tracker.apply_pending_snapshot(&late, start, 3., false);
    assert!(!tracker.any_needs_input());
    tracker.apply_pending_snapshot(&late, pending_observation(), 4., false);
    assert!(tracker.any_needs_input());
    assert!(tracker.sessions.is_empty());
}

#[test]
fn a_covered_global_form_cannot_fall_back_to_the_parked_dock() {
    let mut tracker = Tracker::default();
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
    agent.test_apply_forms(vec![Form {
        id: "q".into(),
        title: "Q".into(),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
        owner: FormOwner::Global(Some(crate::agent_api::FormLocation {
            directory: "/repo/sub".into(),
            workspace_id: None,
        })),
    }]);
    assert!(tracker.needs_cached_input(&agent));
    tracker.reconcile_agent_pending(&agent, 1., false);
    assert!(tracker.any_needs_input());
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/repo".into());
    tracker.apply_pending_snapshot(&scan, pending_observation(), 2., false);
    assert!(tracker.any_needs_input());
    scan.scanned_global_directories.push("/repo/sub".into());
    tracker.apply_pending_snapshot(&scan, pending_observation(), 3., false);
    assert!(!tracker.any_needs_input());
    assert!(!tracker.needs_cached_input(&agent));
}

#[test]
fn a_partial_refresh_cannot_republish_a_retired_agent_observation() {
    let mut tracker = Tracker::default();
    let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/repo".into());
    agent.test_apply_forms(vec![Form {
        id: "q".into(),
        title: "Q".into(),
        owner: FormOwner::OtherSession("other".into()),
        fields: vec![],
        tool: None,
        kind: None,
        infer_websearch: false,
    }]);
    agent
        .external_request_dirs
        .insert("q".into(), "/repo".into());
    tracker.reconcile_agent_pending(&agent, 1., false);
    assert!(tracker.has_pending_input_for("other"));
    tracker.apply_pending_snapshot(&scan, pending_observation(), 2., false);
    for i in 0..40 {
        scan.scanned_global_directories = vec![format!("/other/{i}")];
        tracker.apply_pending_snapshot(&scan, pending_observation(), 3., false);
    }
    // An unrelated agent revision retains the existing cached ID and its observation.
    agent.external_requests_rev += 1;
    tracker.reconcile_agent_pending(&agent, 4., false);
    assert!(!tracker.has_pending_input_for("other"));
}

#[test]
fn older_form_placement_cannot_redirect_partial_coverage() {
    for cached in [true, false] {
        let mut tracker = Tracker::default();
        let old = pending_observation();
        tracker.observe_form_created("other", "q".into(), None, 1.0, false);
        tracker.stamp_pending_hint(true, "other", "q", pending_observation());
        tracker.record_request_dir(true, "q", "/new");
        let form = Form {
            id: "q".into(),
            owner: FormOwner::OtherSession("other".into()),
            title: "Q".into(),
            fields: vec![],
            tool: None,
            kind: None,
            infer_websearch: false,
        };
        if cached {
            let mut agent = crate::agent::Ui::new(crate::agent::Handle::test_for_session("own"));
            agent.forms.push(form);
            agent
                .external_request_dirs
                .insert("q".into(), "/old".into());
            agent.forms_complete_rev = old;
            tracker.reconcile_agent_pending(&agent, 2.0, false);
        } else {
            let mut stale = FormsSnapshot::complete(vec![form]);
            stale
                .external_item_directories
                .push(("q".into(), "/old".into()));
            tracker.apply_pending_snapshot(&stale, old, 2.0, false);
        }
        let mut scan = FormsSnapshot::complete(vec![]);
        scan.global_complete = false;
        for (dir, pending) in [("/old", true), ("/new", false)] {
            scan.scanned_global_directories = vec![dir.into()];
            tracker.apply_pending_snapshot(&scan, pending_observation(), 3.0, false);
            assert_eq!(
                tracker.has_pending_input_for("other"),
                pending,
                "cached={cached} dir={dir}"
            );
        }
    }
}

#[test]
fn complete_parent_scan_cannot_retire_requests_from_a_closed_subfolder() {
    let mut tracker = Tracker::default();
    for (id, dir) in [("root", "/parent"), ("sub", "/parent/sub")] {
        tracker.observe_permission_asked(id, format!("p{id}"), None, 1.0, false);
        tracker.observe_form_created(id, format!("q{id}"), None, 1.0, false);
        tracker.record_request_dir(false, &format!("p{id}"), dir);
        tracker.record_request_dir(true, &format!("q{id}"), dir);
    }
    tracker.schedule_reconnect_hydration();
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/parent".into());
    scan.external_permissions_known = true;
    scan.external_permissions_complete = true;
    tracker.apply_pending_snapshot(&scan, pending_observation(), 2.0, false);
    assert!(!tracker.has_pending_input_for("root"));
    assert_eq!(
        tracker.row_status("sub", 2.0, false),
        Some(super::super::SessionRowStatus::NeedsPermission)
    );
    tracker.observe_permission_replied("sub", "psub");
    assert!(tracker.has_pending_input_for("sub"));
    tracker.observe_form_resolved("sub", "qsub");
    assert!(!tracker.has_pending_input_for("sub"));
}

#[test]
fn locationless_requests_use_session_placement_before_complete_scan() {
    let mut tracker = Tracker::default();
    tracker.observe_working("other", Some(None), 1.0, false);
    tracker.set_directory("other", "/parent/sub".into());
    tracker.observe_form_created("other", "q".into(), None, 1.0, false);
    tracker.observe_permission_asked("other", "p".into(), None, 1.0, false);
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.external_permissions_known = true;
    scan.external_permissions_complete = true;
    scan.scanned_global_directories.push("/parent".into());
    tracker.apply_pending_snapshot(&scan, pending_observation(), 2.0, false);
    assert_eq!(
        tracker.row_status("other", 2.0, false),
        Some(super::super::SessionRowStatus::NeedsPermission)
    );
    tracker.observe_permission_replied("other", "p");
    assert!(tracker.has_pending_input_for("other"));
    scan.scanned_global_directories.push("/parent/sub".into());
    tracker.apply_pending_snapshot(&scan, pending_observation(), 3.0, false);
    assert!(!tracker.has_pending_input_for("other"));
}
