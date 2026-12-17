use super::super::super::catalogue::families::exact_key;
use super::super::{TabScope, Tracker};
use std::collections::HashSet;

#[test]
fn children_index_tracks_add_reparent_remove_and_clear() {
    let mut tracker = Tracker::default();
    assert_eq!(tracker.parent_version(), 0);
    tracker.observe_working("child-1", Some(Some("root-a")), 1.0, true);
    tracker.observe_working("child-2", Some(Some("root-a")), 1.0, true);
    let v1 = tracker.parent_version();
    assert!(v1 >= 2);
    let mut kids = tracker.children_of("root-a");
    kids.sort();
    assert_eq!(kids, vec!["child-1", "child-2"]);

    // No-op repeat keeps version unchanged.
    tracker.observe_working("child-1", Some(Some("root-a")), 2.0, true);
    assert_eq!(tracker.parent_version(), v1);

    // Reparenting updates both old and new parent lists and bumps version.
    tracker.observe_working("child-2", Some(Some("root-b")), 3.0, true);
    assert!(tracker.parent_version() > v1);
    assert_eq!(tracker.children_of("root-a"), vec!["child-1"]);
    assert_eq!(tracker.children_of("root-b"), vec!["child-2"]);

    // Removing a child removes it from the index and bumps version.
    let v2 = tracker.parent_version();
    tracker.remove("child-1");
    assert!(tracker.parent_version() > v2);
    assert!(tracker.children_of("root-a").is_empty());

    // Clear drops remaining edges and bumps version.
    let v3 = tracker.parent_version();
    tracker.clear();
    assert!(tracker.parent_version() > v3);
    assert!(tracker.children_of("root-b").is_empty());
}

#[test]
fn descendant_ids_traverses_multi_level_bfs_and_handles_cycles() {
    let mut tracker = Tracker::default();
    tracker.set_known_parent("c1", Some("root".into()));
    tracker.set_known_parent("c2", Some("root".into()));
    tracker.set_known_parent("gc1", Some("c1".into()));
    tracker.set_known_parent("gc2", Some("c2".into()));
    tracker.set_known_parent("ggc1", Some("gc1".into()));

    let ids = tracker.descendant_ids("root");
    // BFS visits depth 1 before depth 2 before depth 3, never including root itself.
    assert_eq!(ids, vec!["c1", "c2", "gc1", "gc2", "ggc1"]);

    // Introduce a cycle (`root` -> `c1` -> `gc1` -> `ggc1` -> `root`, plus `c2` -> `c1`)
    // directly in the adjacency index and verify BFS terminates without duplicates.
    tracker
        .children_by_parent
        .entry("ggc1".into())
        .or_default()
        .push("root".into());
    tracker
        .children_by_parent
        .entry("c2".into())
        .or_default()
        .push("c1".into());
    let cyclic = tracker.descendant_ids("root");
    assert_eq!(cyclic, vec!["c1", "c2", "gc1", "gc2", "ggc1"]);
}

#[test]
fn confirmed_absent_removes_marker_and_bumps_status_version() {
    let mut tracker = Tracker::default();
    tracker.observe_working("ses_gone", None, 1.0, true);
    let before = tracker.status_version();
    tracker.apply_parent_outcome(
        "ses_gone",
        super::super::ParentLookupOutcome::ConfirmedAbsent,
        2.0,
    );
    assert!(
        tracker.status_version() > before,
        "ConfirmedAbsent removing a live marker must bump status_version"
    );
    assert!(!tracker.is_working("ses_gone"));

    // Confirming an already-absent session is a no-op on status_version.
    let after = tracker.status_version();
    tracker.apply_parent_outcome(
        "ses_gone",
        super::super::ParentLookupOutcome::ConfirmedAbsent,
        3.0,
    );
    assert_eq!(tracker.status_version(), after);
}

#[test]
fn status_version_only_bumps_when_visual_status_changes() {
    let mut tracker = Tracker::default();

    // First observe_working transitions into Working -> bumps.
    tracker.observe_working("ses_bg", Some(None), 1.0, true);
    let v_working = tracker.status_version();
    assert_eq!(v_working, 1);

    // Repeated session.step.started / observe_working while already Working -> no bump.
    tracker.observe_working("ses_bg", Some(None), 2.0, true);
    tracker.observe_bound_working("ses_bg", Some(None), true, 3.0, true);
    assert_eq!(
        tracker.status_version(),
        v_working,
        "redundant working updates must not invalidate ProjectionCache via status_version"
    );

    // Transition Working -> Compacting -> bumps, repeat Compacting -> no bump.
    tracker.observe_compacting("ses_bg", Some(None), 4.0, true);
    let v_compacting = tracker.status_version();
    assert!(v_compacting > v_working);
    tracker.observe_compacting("ses_bg", Some(None), 5.0, true);
    assert_eq!(tracker.status_version(), v_compacting);

    // Transition Compacting -> Working -> bumps.
    tracker.observe_working("ses_bg", Some(None), 6.0, true);
    let v_working2 = tracker.status_version();
    assert!(v_working2 > v_compacting);

    // Transition Working -> Retrying -> bumps; identical retry -> no bump; new attempt -> bumps.
    tracker.observe_retrying(
        "ses_bg",
        20.0,
        1,
        "rate limit".into(),
        Some(None),
        10.0,
        true,
    );
    let v_retry1 = tracker.status_version();
    assert!(v_retry1 > v_working2);
    tracker.observe_retrying(
        "ses_bg",
        20.0,
        1,
        "rate limit".into(),
        Some(None),
        10.0,
        true,
    );
    assert_eq!(tracker.status_version(), v_retry1);
    tracker.observe_retrying(
        "ses_bg",
        30.0,
        2,
        "rate limit".into(),
        Some(None),
        10.0,
        true,
    );
    let v_retry2 = tracker.status_version();
    assert!(v_retry2 > v_retry1);

    // Transition Retrying -> Interrupted -> bumps; repeat Interrupted -> no bump.
    tracker.observe_interrupted("ses_bg", Some(None), 11.0, true);
    let v_interrupted = tracker.status_version();
    assert!(v_interrupted > v_retry2);
    tracker.observe_interrupted("ses_bg", Some(None), 12.0, true);
    assert_eq!(tracker.status_version(), v_interrupted);

    // Pending permission insert -> bumps; duplicate permission ID -> no bump.
    tracker.observe_permission_asked("ses_bg", "perm-1".into(), Some(None), 13.0, true);
    let v_perm = tracker.status_version();
    assert!(v_perm > v_interrupted);
    tracker.observe_permission_asked("ses_bg", "perm-1".into(), Some(None), 14.0, true);
    assert_eq!(tracker.status_version(), v_perm);

    // Removing an untracked session does not bump status_version.
    tracker.remove("ses_never_tracked");
    assert_eq!(tracker.status_version(), v_perm);
}

#[test]
fn nested_subproject_activity_stays_out_of_parent_tab_scope() {
    let mut tracker = Tracker::default();
    tracker.observe_working("ses_sub", Some(None), 1.0, true);
    tracker.set_directory("ses_sub", "/parent/sub-repo".into());
    tracker.observe_permission_asked("ses_sub", "perm-sub".into(), Some(None), 1.5, true);

    let listed = HashSet::new();
    let mut live_nested = Tracker::default();
    live_nested.observe_working("ses_sub", Some(None), 1.0, true);
    let nested_open_without_perm = TabScope {
        project_root: exact_key("/parent"),
        owned_directories: None,
        nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
        nested_live_tabs: vec![super::super::NestedLiveTab {
            project_root: exact_key("/parent/sub-repo"),
            owned_directories: None,
            tracker: &live_nested,
            active_session: None,
            active_has_own_input: false,
        }],
        listed_sessions: &listed,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    // Working is suppressed on the parent, but pending input stays visible until the live
    // nested tab itself surfaces it so permissions are never lost across the tab strip.
    assert!(!tracker.any_working_in_scope(&nested_open_without_perm));
    assert!(tracker.any_needs_input_in_scope(&nested_open_without_perm));

    live_nested.observe_permission_asked("ses_sub", "perm-sub".into(), Some(None), 1.5, true);
    let nested_open = TabScope {
        project_root: exact_key("/parent"),
        owned_directories: None,
        nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
        nested_live_tabs: vec![super::super::NestedLiveTab {
            project_root: exact_key("/parent/sub-repo"),
            owned_directories: None,
            tracker: &live_nested,
            active_session: None,
            active_has_own_input: false,
        }],
        listed_sessions: &listed,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    assert!(!tracker.any_working_in_scope(&nested_open));
    assert!(!tracker.any_needs_input_in_scope(&nested_open));

    // A live nested tab suppresses WSL/service-directory sessions even before owned_directories loads,
    // and suppresses permissions only once the nested tab itself holds pending input.
    let mut wsl_parent = Tracker::default();
    wsl_parent.observe_working("ses_wsl", Some(None), 1.0, true);
    wsl_parent.set_directory("ses_wsl", "/mnt/d/parent/sub-repo".into());
    wsl_parent.observe_permission_asked("ses_wsl", "perm-wsl".into(), Some(None), 1.5, true);
    let mut wsl_nested = Tracker::default();
    wsl_nested.observe_working("ses_wsl", Some(None), 1.0, true);
    let wsl_scope_no_perm = TabScope {
        project_root: exact_key(r"D:\parent"),
        owned_directories: None,
        nested_open_tabs: vec![exact_key(r"D:\parent\sub-repo").unwrap()],
        nested_live_tabs: vec![super::super::NestedLiveTab {
            project_root: exact_key(r"D:\parent\sub-repo"),
            owned_directories: None,
            tracker: &wsl_nested,
            active_session: None,
            active_has_own_input: false,
        }],
        listed_sessions: &listed,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    assert!(!wsl_parent.any_working_in_scope(&wsl_scope_no_perm));
    assert!(wsl_parent.any_needs_input_in_scope(&wsl_scope_no_perm));

    wsl_nested.observe_permission_asked("ses_wsl", "perm-wsl".into(), Some(None), 1.5, true);
    let wsl_scope_with_perm = TabScope {
        project_root: exact_key(r"D:\parent"),
        owned_directories: None,
        nested_open_tabs: vec![exact_key(r"D:\parent\sub-repo").unwrap()],
        nested_live_tabs: vec![super::super::NestedLiveTab {
            project_root: exact_key(r"D:\parent\sub-repo"),
            owned_directories: None,
            tracker: &wsl_nested,
            active_session: None,
            active_has_own_input: false,
        }],
        listed_sessions: &listed,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    assert!(!wsl_parent.any_working_in_scope(&wsl_scope_with_perm));
    assert!(!wsl_parent.any_needs_input_in_scope(&wsl_scope_with_perm));

    // An unopened/stopped nested tab must not suppress permissions on the parent tab.
    let nested_unopened = TabScope {
        project_root: exact_key("/parent"),
        owned_directories: None,
        nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
        nested_live_tabs: Vec::new(),
        listed_sessions: &listed,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    assert!(!tracker.any_working_in_scope(&nested_unopened));
    assert!(tracker.any_needs_input_in_scope(&nested_unopened));

    // When no nested tab is open and exact owned directories are loaded, working/idle stay
    // suppressed on the parent tab while pending permissions remain visible so nothing is lost.
    let owned: HashSet<_> = [
        exact_key("/parent").unwrap(),
        exact_key("/parent/.codenomad/worktrees/wt1").unwrap(),
    ]
    .into_iter()
    .collect();
    let no_nested_tab = TabScope {
        project_root: exact_key("/parent"),
        owned_directories: Some(&owned),
        nested_open_tabs: Vec::new(),
        nested_live_tabs: Vec::new(),
        listed_sessions: &listed,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    assert!(!tracker.any_working_in_scope(&no_nested_tab));
    assert!(tracker.any_needs_input_in_scope(&no_nested_tab));

    // A session in a registered worktree of the parent stays in scope.
    tracker.observe_working("ses_wt", Some(None), 2.0, true);
    tracker.set_directory("ses_wt", "/parent/.codenomad/worktrees/wt1".into());
    assert!(tracker.any_working_in_scope(&no_nested_tab));

    // A child spawned under a parent-owned root stays in scope even if it runs in a subfolder.
    let mut child_tracker = Tracker::default();
    child_tracker.observe_working("ses_child", Some(Some("ses_root")), 3.0, true);
    child_tracker.set_directory("ses_child", "/parent/sub-repo".into());
    let mut child_nested = Tracker::default();
    child_nested.observe_working("ses_child", Some(Some("ses_root")), 3.0, true);
    let listed_root: HashSet<String> = ["ses_root".into()].into_iter().collect();
    let with_root = TabScope {
        project_root: exact_key("/parent"),
        owned_directories: Some(&owned),
        nested_open_tabs: vec![exact_key("/parent/sub-repo").unwrap()],
        nested_live_tabs: vec![super::super::NestedLiveTab {
            project_root: exact_key("/parent/sub-repo"),
            owned_directories: None,
            tracker: &child_nested,
            active_session: None,
            active_has_own_input: false,
        }],
        listed_sessions: &listed_root,
        linked_rows: &[],
        active_session: None,
        backend: None,
        project_id: None,
    };
    assert!(child_tracker.any_working_in_scope(&with_root));
}
