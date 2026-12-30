use super::{
    WorkflowSelection, WorkflowViewMode,
    labels::build_breadcrumbs,
    layout::{LayoutItem, arrange_dag},
    scene::{SubSnapshotView, build_scene, loop_stages},
};
use crate::missions::detail::Snapshot;
use codenomad_client::missions::{MapHeader, MissionMap, Status, Summary, Task};
use rune_theme_codenomad::missions::{
    StatusTone,
    workflow::{WORKFLOW_METRICS, WorkflowNodeKind},
};
use serde_json::json;
use std::collections::{HashMap, HashSet};

fn make_snap(id: &str, title: &str, tasks: Vec<Task>) -> Snapshot {
    let header: MapHeader = serde_json::from_value(json!({
        "root": {
            "id": id,
            "projectID": "project",
            "projectCanonical": "/fixture",
            "title": title,
            "excerpt": "Fixture objective",
            "template": "custom",
            "status": "active",
            "coordinatorSessionId": "ses_coord",
            "revision": 3
        }
    }))
    .unwrap();
    Snapshot::new(MissionMap {
        header,
        tasks,
        reports: vec![],
        through: 1.0,
    })
}

fn make_task(val: serde_json::Value) -> Task {
    serde_json::from_value(val).unwrap()
}

fn summary(id: &str, parent_id: Option<&str>, title: &str) -> Summary {
    Summary {
        id: id.into(),
        parent_id: parent_id.map(str::to_owned),
        title: Some(title.into()),
        objective: "Objective".into(),
        status: Status::Active,
        run_state: None,
        coordinator_session_id: "ses_coord".into(),
        updated_at: 1.0,
        revision: 3,
        finish_sequence: None,
        task_count: Some(1),
    }
}

#[test]
fn multi_round_stage_collapses_with_separate_verdict_and_expands_while_parallel_stage_stays_flat() {
    let snap = make_snap(
        "msn_1",
        "Main",
        vec![
            make_task(json!({
                "id": "t_r1", "key": "rev-1", "title": "Review 1", "role": "specialist",
                "status": "completed", "retired": true, "verdict": "changes-required",
                "stage": "review", "round": 1, "blockedBy": [], "order": 0,
                "createdAt": 1, "updatedAt": 2, "dependents": 0, "reportCount": 0,
                "outstandingExecution": false
            })),
            make_task(json!({
                "id": "t_r2", "key": "rev-2", "title": "Review 2", "role": "specialist",
                "status": "dispatching", "stage": "review", "round": 2,
                "blockedBy": [], "order": 1, "createdAt": 1, "updatedAt": 3,
                "dependents": 0, "reportCount": 0, "outstandingExecution": true
            })),
            make_task(json!({
                "id": "p_1", "key": "par-1", "title": "Parallel A", "role": "specialist",
                "status": "ready", "stage": "parallel", "round": 1,
                "blockedBy": [], "order": 2, "createdAt": 1, "updatedAt": 3,
                "dependents": 0, "reportCount": 0, "outstandingExecution": false
            })),
            make_task(json!({
                "id": "p_2", "key": "par-2", "title": "Parallel B", "role": "specialist",
                "status": "ready", "stage": "parallel", "round": 1,
                "blockedBy": [], "order": 3, "createdAt": 1, "updatedAt": 3,
                "dependents": 0, "reportCount": 0, "outstandingExecution": false
            })),
        ],
    );
    let loops = loop_stages(snap.tasks.shown());
    assert!(loops.contains("review"));
    assert!(!loops.contains("parallel"));

    let collapsed = crate::strings::with_locale("en", || {
        build_scene(
            &snap,
            &[],
            &HashMap::new(),
            &HashSet::new(),
            WorkflowViewMode::Collapsed,
            Some(&WorkflowSelection::Task {
                mission_id: "msn_1".into(),
                task_key: "rev-2".into(),
            }),
            &HashSet::new(),
            ("Running".into(), StatusTone::Running),
            "en",
        )
    });
    let loop_node = collapsed
        .nodes
        .iter()
        .find(|n| n.id == "loop:review")
        .expect("collapsed loop");
    let WorkflowNodeKind::CollapsedLoop { rows, .. } = &loop_node.kind else {
        panic!("expected CollapsedLoop");
    };
    assert_eq!(rows.len(), 2);
    assert!(rows[0].retired);
    assert_eq!(rows[0].round_label, "#1");
    assert!(rows[0].status_label.contains("Done") && rows[0].status_label.contains("Retired"));
    assert_eq!(rows[0].verdict_label.as_deref(), Some("changes-required"));
    assert_eq!(rows[0].verdict_tone, Some(StatusTone::Blocked));
    assert!(!rows[1].retired);
    assert!(rows[1].selected);
    assert!(collapsed.nodes.iter().any(|n| n.id == "step:par-1"));
    assert!(collapsed.nodes.iter().any(|n| n.id == "step:par-2"));

    let expanded = crate::strings::with_locale("en", || {
        build_scene(
            &snap,
            &[],
            &HashMap::new(),
            &HashSet::new(),
            WorkflowViewMode::Expanded,
            None,
            &HashSet::new(),
            ("Running".into(), StatusTone::Running),
            "en",
        )
    });
    assert!(
        expanded
            .nodes
            .iter()
            .all(|n| !matches!(n.kind, WorkflowNodeKind::CollapsedLoop { .. }))
    );
    assert!(expanded.nodes.iter().any(|n| n.id == "step:rev-1"));
    assert!(expanded.nodes.iter().any(|n| n.id == "step:rev-2"));
    assert!(
        expanded
            .edges
            .iter()
            .any(|e| e.from == "step:rev-1" && e.to == "step:rev-2" && e.dashed)
    );
}

#[test]
fn layout_places_root_above_dependencies_and_bounds_expanded_sub_mission_groups() {
    let (pos, extent) = arrange_dag(
        &[
            LayoutItem {
                dims: [268.0, 76.0],
                root: true,
            },
            LayoutItem {
                dims: [248.0, 82.0],
                root: false,
            },
            LayoutItem {
                dims: [248.0, 82.0],
                root: false,
            },
        ],
        &[(0, 1), (1, 2)],
        &WORKFLOW_METRICS,
        [24.0, 24.0],
        4,
    );
    assert!(pos[0][1] < pos[1][1]);
    assert!(pos[1][1] < pos[2][1]);
    assert!(extent[0] >= 268.0);

    let child_snap = make_snap(
        "msn_child",
        "Child",
        vec![
            make_task(json!({
                "id": "ct_1", "key": "c-task", "title": "Child task", "role": "specialist",
                "status": "ready", "blockedBy": [], "order": 0, "createdAt": 1,
                "updatedAt": 1, "dependents": 0, "reportCount": 0, "outstandingExecution": false
            })),
            make_task(json!({
                "id": "cyc", "key": "cyc", "title": "Back to root", "kind": "mission",
                "childMissionID": "msn_1", "role": "coordinator", "status": "ready",
                "blockedBy": [], "order": 1, "createdAt": 1, "updatedAt": 1,
                "dependents": 0, "reportCount": 0, "outstandingExecution": false
            })),
        ],
    );
    let parent_snap = make_snap(
        "msn_1",
        "Parent",
        vec![make_task(json!({
            "id": "sub_1", "key": "sub", "title": "Sub", "kind": "mission",
            "childMissionID": "msn_child", "role": "coordinator", "status": "dispatching",
            "blockedBy": [], "order": 0, "createdAt": 1, "updatedAt": 1,
            "dependents": 0, "reportCount": 0, "outstandingExecution": true
        }))],
    );
    let mut sub_views = HashMap::new();
    sub_views.insert(
        "msn_child".into(),
        SubSnapshotView {
            snapshot: Some(&child_snap),
            loading: false,
            failed: false,
        },
    );
    sub_views.insert(
        "msn_1".into(),
        SubSnapshotView {
            snapshot: Some(&parent_snap),
            loading: false,
            failed: false,
        },
    );
    let expanded = HashSet::from(["msn_child".to_owned(), "msn_1".to_owned()]);
    let scene = crate::strings::with_locale("en", || {
        build_scene(
            &parent_snap,
            &[],
            &sub_views,
            &expanded,
            WorkflowViewMode::Collapsed,
            None,
            &HashSet::new(),
            ("Running".into(), StatusTone::Running),
            "en",
        )
    });
    let group = scene
        .nodes
        .iter()
        .find(|n| n.id == "step:sub")
        .expect("sub group");
    assert!(matches!(
        group.kind,
        WorkflowNodeKind::SubMissionGroup { .. }
    ));
    assert!(group.dims()[0] >= WORKFLOW_METRICS.group_min_size[0]);
    assert!(group.dims()[1] >= WORKFLOW_METRICS.group_min_size[1]);
    let child = scene
        .nodes
        .iter()
        .find(|n| n.id == "sub:msn_child:step:c-task")
        .expect("nested child");
    assert_eq!(child.parent.as_deref(), Some("step:sub"));
    assert!(child.position[0] >= WORKFLOW_METRICS.group_padding[3]);
    assert!(child.position[1] >= WORKFLOW_METRICS.group_padding[0]);
    let back = scene
        .nodes
        .iter()
        .find(|n| n.id == "sub:msn_child:step:cyc")
        .expect("cycle leaf stays a card");
    assert!(matches!(back.kind, WorkflowNodeKind::SubMissionCard { .. }));
}

#[test]
fn breadcrumbs_hide_single_root_and_walk_parent_chain_without_cycles() {
    let root_snap = make_snap("msn_root", "Root", vec![]);
    let single = build_breadcrumbs(&[], &root_snap);
    assert_eq!(single.len(), 1);
    assert!(single[0].current);

    let child_snap = make_snap("msn_child", "Child", vec![]);
    let summaries = vec![
        summary("msn_root", None, "Root"),
        summary("msn_parent", Some("msn_root"), "Parent"),
        summary("msn_child", Some("msn_parent"), "Child"),
    ];
    let chain = build_breadcrumbs(&summaries, &child_snap);
    let ids: Vec<&str> = chain.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["msn_root", "msn_parent", "msn_child"]);
    assert!(!chain[0].current && !chain[1].current && chain[2].current);

    let cyclic = vec![
        summary("msn_a", Some("msn_b"), "A"),
        summary("msn_b", Some("msn_a"), "B"),
    ];
    let cyc_snap = make_snap("msn_a", "A", vec![]);
    let cyc_chain = build_breadcrumbs(&cyclic, &cyc_snap);
    assert_eq!(cyc_chain.len(), 2);
}
