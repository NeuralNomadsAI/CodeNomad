use super::*;
use crate::{
    layout::Layout,
    missions::{CHECK_CIRCLE, CIRCLE_SLASH, WORKFLOW},
};
use rune::{Direction, Env, Runtime};

fn sample_scene(expanded_sub: bool) -> WorkflowScene {
    let mut nodes = vec![
        WorkflowNode {
            id: "root".into(),
            position: [200.0, 24.0],
            size: [WORKFLOW_METRICS.root_width, WORKFLOW_METRICS.root_height],
            parent: None,
            title: "Ship nodal workflow".into(),
            help: Some("Root mission".into()),
            kind: WorkflowNodeKind::Root {
                status_label: "Running".into(),
                status_tone: StatusTone::Running,
                playbook_label: Some("Delivery".into()),
                revision_label: Some("r4".into()),
            },
        },
        WorkflowNode {
            id: "task-a".into(),
            position: [40.0, 148.0],
            size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
            parent: None,
            title: "Audit API".into(),
            help: None,
            kind: WorkflowNodeKind::Task {
                glyph: &CHECK_CIRCLE,
                status_label: "Completed".into(),
                status_tone: StatusTone::Completed,
                verdict_label: Some("Pass".into()),
                verdict_tone: Some(StatusTone::Completed),
                role_model: "specialist · model-a".into(),
                retired: false,
                changed_badge: None,
            },
        },
        WorkflowNode {
            id: "loop-1".into(),
            position: [320.0, 148.0],
            size: [
                WORKFLOW_METRICS.loop_width,
                WORKFLOW_METRICS.collapsed_loop_height(2),
            ],
            parent: None,
            title: "Fix and review".into(),
            help: None,
            kind: WorkflowNodeKind::CollapsedLoop {
                subtitle: "2 rounds".into(),
                status_tone: StatusTone::Running,
                rows: vec![
                    WorkflowLoopRow {
                        step_id: "step-r1".into(),
                        round_label: "#1".into(),
                        title: "Initial review".into(),
                        glyph: &CIRCLE_SLASH,
                        status_label: "Completed".into(),
                        status_tone: StatusTone::Completed,
                        verdict_label: Some("Changes required".into()),
                        verdict_tone: Some(StatusTone::Blocked),
                        retired: true,
                        selected: false,
                    },
                    WorkflowLoopRow {
                        step_id: "step-r2".into(),
                        round_label: "#2".into(),
                        title: "Follow-up fix".into(),
                        glyph: &WORKFLOW,
                        status_label: "Running".into(),
                        status_tone: StatusTone::Running,
                        verdict_label: None,
                        verdict_tone: None,
                        retired: false,
                        selected: true,
                    },
                ],
            },
        },
    ];
    let mut edges = vec![
        WorkflowEdge {
            id: "e-root-a".into(),
            from: "root".into(),
            to: "task-a".into(),
            label: None,
            tone: WorkflowEdgeTone::Default,
            dashed: false,
        },
        WorkflowEdge {
            id: "e-root-loop".into(),
            from: "root".into(),
            to: "loop-1".into(),
            label: Some("blocked by".into()),
            tone: WorkflowEdgeTone::Active,
            dashed: true,
        },
    ];
    if expanded_sub {
        nodes.push(WorkflowNode {
            id: "sub-1".into(),
            position: [40.0, 300.0],
            size: WORKFLOW_METRICS.group_min_size,
            parent: None,
            title: "Sub-mission".into(),
            help: None,
            kind: WorkflowNodeKind::SubMissionGroup {
                glyph: &WORKFLOW,
                status_label: "Running".into(),
                status_tone: StatusTone::Running,
                collapse_label: "Collapse".into(),
                open_label: "Open".into(),
            },
        });
        nodes.push(WorkflowNode {
            id: "sub-child".into(),
            position: [20.0, 44.0],
            size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
            parent: Some("sub-1".into()),
            title: "Child step".into(),
            help: None,
            kind: WorkflowNodeKind::Task {
                glyph: &CHECK_CIRCLE,
                status_label: "Ready".into(),
                status_tone: StatusTone::Prepared,
                verdict_label: None,
                verdict_tone: None,
                role_model: "specialist".into(),
                retired: false,
                changed_badge: Some("Updated".into()),
            },
        });
        edges.push(WorkflowEdge {
            id: "e-a-child".into(),
            from: "task-a".into(),
            to: "sub-child".into(),
            label: None,
            tone: WorkflowEdgeTone::Muted,
            dashed: false,
        });
    } else {
        nodes.push(WorkflowNode {
            id: "sub-1".into(),
            position: [40.0, 300.0],
            size: [
                WORKFLOW_METRICS.sub_mission_width,
                WORKFLOW_METRICS.sub_mission_height,
            ],
            parent: None,
            title: "Sub-mission".into(),
            help: None,
            kind: WorkflowNodeKind::SubMissionCard {
                glyph: &WORKFLOW,
                status_label: "Running".into(),
                status_tone: StatusTone::Running,
                summary: "1 task".into(),
                expand_label: "Expand".into(),
                open_label: "Open".into(),
            },
        });
    }
    WorkflowScene { nodes, edges }
}

fn find_key(rt: &mut Runtime<App>, key: &str) -> (f32, f32) {
    rt.find(key).unwrap_or_else(|| panic!("missing key: {key}"))
}

fn find_a11y<'a>(v: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
    if v["key"] == key {
        return Some(v);
    }
    v["children"]
        .as_array()?
        .iter()
        .find_map(|c| find_a11y(c, key))
}

#[derive(Default)]
struct App {
    graph: WorkflowGraphState,
    scene: WorkflowScene,
    selected_nodes: Vec<Option<String>>,
    activated_nodes: Vec<String>,
    activated_steps: Vec<String>,
    expanded: Vec<String>,
    collapsed: Vec<String>,
    opened: Vec<String>,
    breadcrumbs_clicked: Vec<String>,
    split_ratio: f32,
}

#[test]
fn workflow_state_syncs_camera_and_replaces_stale_nodes_and_edges() {
    let mut app = App {
        scene: sample_scene(false),
        split_ratio: WORKFLOW_METRICS.default_split_ratio,
        ..App::default()
    };
    app.graph.sync_scene(&app.scene);
    assert_eq!(app.graph.node_count(), 4);
    assert_eq!(app.graph.edge_count(), 2);
    assert!(!app.graph.is_group("sub-1"));

    let mut rt = Runtime::new(
        app,
        |s, _| {
            WorkflowCanvas::new(|s: &mut App| &mut s.graph).build(
                &s.graph,
                &s.scene,
                [900.0, 600.0],
            )
        },
        (900.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    rt.update(|s, tx| s.graph.fit_graph(tx));
    rt.frame(0.0);
    let fitted = rt.state.graph.scale();

    rt.update(|s, tx| s.graph.zoom_in(tx));
    assert!(rt.state.graph.scale() > fitted);
    rt.update(|s, tx| s.graph.zoom_out(tx));
    let before_sync = rt.state.graph.scale();

    rt.update(|s, tx| {
        s.scene = sample_scene(true);
        s.graph.sync_scene(&s.scene);
        s.graph.zoom_to_rect([0.0, 0.0, 300.0, 200.0], tx);
    });
    assert_eq!(rt.state.graph.node_count(), 5);
    assert_eq!(rt.state.graph.edge_count(), 3);
    assert!(rt.state.graph.is_group("sub-1"));
    assert!(rt.state.graph.scale() != before_sync);

    rt.update(|s, _| {
        s.scene = sample_scene(false);
        s.graph.sync_scene(&s.scene);
        assert!(s.graph.toggle_box_zoom_mode());
        assert!(s.graph.box_zoom_mode());
        assert!(!s.graph.toggle_box_zoom_mode());
        assert!(!s.graph.box_zoom_mode());
        s.graph.select_node(Some("task-a"));
        assert_eq!(s.graph.selected_node(), Some("task-a"));
        s.graph.select_node(None);
        assert_eq!(s.graph.selected_node(), None);
    });
    assert_eq!(rt.state.graph.node_count(), 4);
    assert_eq!(rt.state.graph.edge_count(), 2);
    assert!(!rt.state.graph.is_group("sub-1"));
}

#[test]
fn workflow_canvas_activates_nodes_loop_steps_and_sub_mission_actions() {
    let mut app = App {
        scene: sample_scene(false),
        split_ratio: WORKFLOW_METRICS.default_split_ratio,
        ..App::default()
    };
    app.graph.sync_scene(&app.scene);
    let mut rt = Runtime::new(
        app,
        |s, _| {
            WorkflowCanvas::new(|s: &mut App| &mut s.graph)
                .on_node_select(|s: &mut App, id, _| s.selected_nodes.push(id))
                .on_node_activate(|s: &mut App, id, _| s.activated_nodes.push(id))
                .on_step_activate(|s: &mut App, id, _| s.activated_steps.push(id))
                .on_sub_mission_expand(|s: &mut App, id, _| s.expanded.push(id))
                .on_sub_mission_collapse(|s: &mut App, id, _| s.collapsed.push(id))
                .on_sub_mission_open(|s: &mut App, id, _| s.opened.push(id))
                .build(&s.graph, &s.scene, [960.0, 640.0])
        },
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|s, tx| s.graph.fit_graph(tx));
    rt.frame(0.0);

    let (rx, ry) = find_key(&mut rt, "workflow-loop-step-step-r1");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.0);
    assert_eq!(rt.state.activated_steps, vec!["step-r1"]);
    assert!(rt.state.selected_nodes.is_empty());

    let (ex, ey) = find_key(&mut rt, "workflow-sub-expand-sub-1");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.0);
    assert_eq!(rt.state.expanded, vec!["sub-1"]);
    assert!(rt.state.selected_nodes.is_empty());

    let (ox, oy) = find_key(&mut rt, "workflow-sub-open-sub-1");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.0);
    assert_eq!(rt.state.opened, vec!["sub-1"]);
    assert!(rt.state.selected_nodes.is_empty());

    rt.update(|s, tx| {
        s.scene = sample_scene(true);
        s.graph.sync_scene(&s.scene);
        s.graph.fit_graph(tx);
    });
    rt.frame(0.0);

    let (cx, cy) = find_key(&mut rt, "workflow-sub-collapse-sub-1");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.0);
    assert_eq!(rt.state.collapsed, vec!["sub-1"]);
    assert!(rt.state.selected_nodes.is_empty());

    rt.update(|_, tx| tx.focus("workflow-loop-step-step-r1", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::NONE,
    });
    rt.frame(0.0);
    assert_eq!(rt.state.activated_steps, vec!["step-r1", "step-r1"]);
    assert!(rt.state.selected_nodes.is_empty());

    let (tx_pos, ty_pos) = find_key(
        &mut rt,
        &workflow_node_key("mission-workflow-graph", "task-a"),
    );
    rt.pointer_down(tx_pos, ty_pos);
    rt.pointer_up(tx_pos, ty_pos);
    rt.frame(0.0);
    assert_eq!(rt.state.selected_nodes, vec![Some("task-a".into())]);
    assert_eq!(rt.state.graph.selected_node(), Some("task-a"));

    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::NONE,
    });
    rt.frame(0.0);
    assert_eq!(rt.state.activated_nodes, vec!["task-a"]);

    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::NONE,
    });
    rt.frame(0.0);
    assert_eq!(rt.state.selected_nodes, vec![Some("task-a".into()), None]);
    assert_eq!(rt.state.graph.selected_node(), None);

    rt.update(|s, _| s.graph.select_node(Some("loop-1")));
    rt.frame(0.0);
    let (r2x, r2y) = find_key(&mut rt, "workflow-loop-step-step-r2");
    rt.pointer_down(r2x, r2y);
    rt.pointer_up(r2x, r2y);
    rt.frame(0.0);
    assert_eq!(
        rt.state.activated_steps,
        vec!["step-r1", "step-r1", "step-r2"]
    );
    assert_eq!(rt.state.selected_nodes, vec![Some("task-a".into()), None]);
    assert_eq!(rt.state.graph.selected_node(), Some("loop-1"));
}

#[test]
fn readonly_loop_row_omits_button_role_and_empty_sub_mission_card_renders() {
    let mut app = App {
        scene: sample_scene(false),
        split_ratio: WORKFLOW_METRICS.default_split_ratio,
        ..App::default()
    };
    app.graph.sync_scene(&app.scene);
    let mut rt = Runtime::new(
        app,
        |s, _| {
            WorkflowCanvas::new(|s: &mut App| &mut s.graph).build(
                &s.graph,
                &s.scene,
                [960.0, 640.0],
            )
        },
        (960.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|s, tx| s.graph.fit_graph(tx));
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let row_node = find_a11y(&tree, "workflow-loop-step-step-r1");
    assert!(
        row_node.is_none_or(|v| v["role"] != "button"),
        "read-only loop row must not advertise button role: {row_node:?}"
    );
    assert!(rt.find("workflow-sub-expand-sub-1").is_none());
    assert!(rt.find("workflow-sub-open-sub-1").is_none());
}

#[test]
fn sync_scene_preserves_multi_child_group_coordinates_across_resyncs() {
    let scene = WorkflowScene {
        nodes: vec![
            WorkflowNode {
                id: "grp".into(),
                position: [40.0, 300.0],
                size: WORKFLOW_METRICS.group_min_size,
                parent: None,
                title: "Multi-child group".into(),
                help: None,
                kind: WorkflowNodeKind::SubMissionGroup {
                    glyph: &WORKFLOW,
                    status_label: "Running".into(),
                    status_tone: StatusTone::Running,
                    collapse_label: "Collapse".into(),
                    open_label: "Open".into(),
                },
            },
            WorkflowNode {
                id: "child-offset".into(),
                position: [140.0, 44.0],
                size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
                parent: Some("grp".into()),
                title: "Offset top child".into(),
                help: None,
                kind: WorkflowNodeKind::Task {
                    glyph: &CHECK_CIRCLE,
                    status_label: "Ready".into(),
                    status_tone: StatusTone::Prepared,
                    verdict_label: None,
                    verdict_tone: None,
                    role_model: "specialist".into(),
                    retired: false,
                    changed_badge: None,
                },
            },
            WorkflowNode {
                id: "child-left".into(),
                position: [20.0, 174.0],
                size: [WORKFLOW_METRICS.task_width, WORKFLOW_METRICS.task_height],
                parent: Some("grp".into()),
                title: "Left lower child".into(),
                help: None,
                kind: WorkflowNodeKind::Task {
                    glyph: &CHECK_CIRCLE,
                    status_label: "Ready".into(),
                    status_tone: StatusTone::Prepared,
                    verdict_label: None,
                    verdict_tone: None,
                    role_model: "specialist".into(),
                    retired: false,
                    changed_badge: None,
                },
            },
        ],
        edges: Vec::new(),
    };

    let mut state = WorkflowGraphState::new();
    state.sync_scene(&scene);
    let grp_first = state.node_rect("grp").expect("grp rect");
    let c1_first = state.node_rect("child-offset").expect("child-offset rect");
    let c2_first = state.node_rect("child-left").expect("child-left rect");
    assert_eq!(grp_first, [40.0, 300.0, 408.0, 276.0]);
    assert_eq!(c1_first, [140.0, 44.0, 248.0, 82.0]);
    assert_eq!(c2_first, [20.0, 174.0, 248.0, 82.0]);

    state.sync_scene(&scene);
    assert_eq!(state.node_rect("grp"), Some(grp_first));
    assert_eq!(state.node_rect("child-offset"), Some(c1_first));
    assert_eq!(state.node_rect("child-left"), Some(c2_first));
}

fn rtl_labels() -> WorkflowGraphLabels {
    WorkflowGraphLabels {
        canvas: "תרשים זרימה".into(),
        canvas_role: "גרף משימה".into(),
        nodes_count: "{count} שלבים".into(),
        edges_count: "{count} תלויות".into(),
        selected_count: "נבחרו {count} פריטים".into(),
        node_role: "שלב".into(),
        group_role: "תת-משימה".into(),
        edge_role: "תלות".into(),
        selected: "נבחר".into(),
        pan_hint: "גרור להזזה".into(),
        box_zoom_hint: "Shift+גרירה לזום".into(),
        wheel_pan_hint: "Ctrl+גלילה לזום".into(),
        wheel_zoom_hint: "גלילה לזום".into(),
        arrow_focus_hint: "חצים למעבר בין שלבים.".into(),
        box_zoom_exited: "יציאה ממצב זום".into(),
        interaction_cancelled: "בוטל".into(),
        selection_cleared: "הבחירה נוקתה".into(),
    }
}

#[test]
fn workflow_canvas_works_under_rtl_and_applies_localized_aria_labels() {
    let mut app = App {
        scene: sample_scene(false),
        split_ratio: WORKFLOW_METRICS.default_split_ratio,
        ..App::default()
    };
    app.graph.sync_scene(&app.scene);
    let labels_fn = rtl_labels().into_labels_fn();
    assert_eq!(
        labels_fn(rune_kit::NodeGraphLabel::AnnounceSelectedCount { count: 4 }).as_deref(),
        Some("נבחרו 4 פריטים")
    );
    assert_eq!(
        labels_fn(rune_kit::NodeGraphLabel::EdgeLabelRole).as_deref(),
        Some("תלות")
    );

    let mut rt = Runtime::new(
        app,
        |s, _| {
            WorkflowCanvas::new(|s: &mut App| &mut s.graph)
                .labels(rtl_labels())
                .on_node_select(|s: &mut App, id, _| s.selected_nodes.push(id))
                .on_node_activate(|s: &mut App, id, _| s.activated_nodes.push(id))
                .build(&s.graph, &s.scene, [900.0, 600.0])
                .dir(Direction::Rtl)
        },
        (900.0, 600.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|s, tx| s.graph.fit_graph(tx));
    rt.frame(0.0);

    let json = rt.accessibility_json().to_string();
    assert!(json.contains("גרף משימה"), "{json}");
    assert!(json.contains("4 שלבים"), "{json}");
    assert!(json.contains("2 תלויות"), "{json}");
    assert!(json.contains("גרור להזזה"), "{json}");
    assert!(json.contains("חצים למעבר בין שלבים."), "{json}");
    assert!(!json.contains("Delete to remove"), "{json}");
    assert!(!json.contains("ports"), "{json}");

    let (rx, ry) = find_key(
        &mut rt,
        &workflow_node_key("mission-workflow-graph", "root"),
    );
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(0.0);
    assert_eq!(rt.state.selected_nodes, vec![Some("root".into())]);

    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::NONE,
    });
    rt.frame(0.0);
    assert_eq!(rt.state.activated_nodes, vec!["root"]);
}

#[test]
fn workflow_shell_and_header_handle_wide_narrow_drawer_breadcrumbs_and_plan_note() {
    let app = App {
        scene: sample_scene(false),
        split_ratio: WORKFLOW_METRICS.default_split_ratio,
        ..App::default()
    };
    let wide = WORKFLOW_METRICS.canvas_viewport([1100.0, 640.0], true, 0.62);
    let narrow = WORKFLOW_METRICS.canvas_viewport([420.0, 720.0], true, 0.62);
    let tight = WORKFLOW_METRICS.canvas_viewport([800.0, 320.0], true, 0.62);
    let tight_narrow = WORKFLOW_METRICS.canvas_viewport([420.0, 320.0], true, 0.62);
    assert!(WORKFLOW_METRICS.is_wide([1100.0, 640.0]));
    assert!(!WORKFLOW_METRICS.is_wide([420.0, 720.0]));
    assert!((wide[0] - 1099.0 * 0.62).abs() < 1e-3 && wide[1] == 640.0);
    assert!(narrow[0] == 420.0 && (narrow[1] - 719.0 * 0.62).abs() < 1e-3);
    assert_eq!(tight[1], 320.0);
    assert!((tight_narrow[1] - 319.0 * 0.5).abs() < 1e-3);

    let mut rt = Runtime::new(
        app,
        |s, _| {
            let crumbs = [
                WorkflowBreadcrumb {
                    id: "root".into(),
                    label: "Main mission".into(),
                    current: false,
                },
                WorkflowBreadcrumb {
                    id: "sub-1".into(),
                    label: "Sub-mission".into(),
                    current: true,
                },
            ];
            let cam_labels = WorkflowCameraLabels {
                toolbar: "Camera".into(),
                zoom_out: "Zoom out".into(),
                zoom_in: "Zoom in".into(),
                fit: "Fit".into(),
                box_zoom: "Box zoom".into(),
            };
            let header = workflow_header(
                &crumbs,
                Some("Added review round 2"),
                [],
                [workflow_camera_bar(
                    &cam_labels,
                    s.graph.zoom_percent(),
                    s.graph.box_zoom_mode(),
                    |s: &mut App, tx| s.graph.zoom_out(tx),
                    |s: &mut App, tx| s.graph.zoom_in(tx),
                    |s: &mut App, tx| s.graph.fit_graph(tx),
                    |s: &mut App, _| {
                        s.graph.toggle_box_zoom_mode();
                    },
                )],
                |s: &mut App, id, _| s.breadcrumbs_clicked.push(id),
            );
            let wide = WORKFLOW_METRICS.canvas_viewport([1100.0, 640.0], true, s.split_ratio);
            let canvas =
                WorkflowCanvas::new(|s: &mut App| &mut s.graph).build(&s.graph, &s.scene, wide);
            let shell = workflow_shell(
                canvas,
                Some(rune::text("Inspector body").key("inspector-body")),
                [1100.0, 640.0],
                s.split_ratio,
                "Resize inspector",
                |s: &mut App, ratio, _| s.split_ratio = ratio,
            );
            rune::col()
                .full_width()
                .full_height()
                .child(header)
                .child(shell)
        },
        (1100.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let (bx, by) = find_key(&mut rt, "workflow-crumb-root");
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(0.0);
    assert_eq!(rt.state.breadcrumbs_clicked, vec!["root"]);
    assert!(rt.find("mission-workflow-plan-note").is_some());
    assert!(rt.find("inspector-body").is_some());

    rt.update(|_, tx| tx.focus("workflow-crumb-root", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::NONE,
    });
    rt.frame(0.0);
    assert_eq!(rt.state.breadcrumbs_clicked, vec!["root", "root"]);

    let before_ratio = rt.state.split_ratio;
    rt.update(|_, tx| tx.focus("mission-workflow-split-handle", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Left,
        mods: rune::Mods::NONE,
    });
    rt.frame(0.0);
    assert!(rt.state.split_ratio < before_ratio);

    let (zx, zy) = find_key(&mut rt, "workflow-box-zoom");
    rt.pointer_down(zx, zy);
    rt.pointer_up(zx, zy);
    rt.frame(0.0);
    assert!(rt.state.graph.box_zoom_mode());

    let before_zoom = rt.state.graph.scale();
    let (ix, iy) = find_key(&mut rt, "workflow-zoom-in");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.0);
    assert!(rt.state.graph.scale() > before_zoom);

    let mut narrow_rt = Runtime::new(
        App {
            scene: sample_scene(false),
            split_ratio: WORKFLOW_METRICS.default_split_ratio,
            ..App::default()
        },
        |s, _| {
            let vp = WORKFLOW_METRICS.canvas_viewport([420.0, 720.0], true, s.split_ratio);
            let canvas =
                WorkflowCanvas::new(|s: &mut App| &mut s.graph).build(&s.graph, &s.scene, vp);
            workflow_shell(
                canvas,
                Some(rune::text("Narrow inspector").key("narrow-inspector")),
                [420.0, 720.0],
                s.split_ratio,
                "Resize inspector",
                |s: &mut App, ratio, _| s.split_ratio = ratio,
            )
        },
        (420.0, 720.0),
        Env::new(true, 1.0),
    );
    narrow_rt.frame(0.0);
    assert!(narrow_rt.find("narrow-inspector").is_some());

    let mut closed_rt = Runtime::new(
        App {
            scene: sample_scene(false),
            split_ratio: WORKFLOW_METRICS.default_split_ratio,
            ..App::default()
        },
        |s, _| {
            let canvas = WorkflowCanvas::new(|s: &mut App| &mut s.graph).build(
                &s.graph,
                &s.scene,
                [800.0, 600.0],
            );
            workflow_shell(
                canvas,
                None,
                [800.0, 600.0],
                s.split_ratio,
                "Resize inspector",
                |s: &mut App, ratio, _| s.split_ratio = ratio,
            )
        },
        (800.0, 600.0),
        Env::new(true, 1.0),
    );
    closed_rt.frame(0.0);
    assert!(closed_rt.find("mission-workflow-shell").is_some());
    assert!(closed_rt.find("mission-workflow-split-handle").is_none());
}

#[test]
fn workflow_header_wraps_controls_on_narrow_viewport_and_keeps_single_row_when_wide() {
    fn build(s: &App, width: f32) -> rune::El {
        let cam_labels = WorkflowCameraLabels {
            toolbar: "Caméra".into(),
            zoom_out: "Dézoomer".into(),
            zoom_in: "Zoomer".into(),
            fit: "Ajuster".into(),
            box_zoom: "Zone".into(),
        };
        let header = workflow_header(
            &[],
            None,
            [workflow_loop_switch(
                "Boucles",
                ["Repliées", "Dépliées"],
                0,
                "fr",
                |_: &mut App, _, _| {},
            )],
            [workflow_camera_bar(
                &cam_labels,
                s.graph.zoom_percent(),
                s.graph.box_zoom_mode(),
                |s: &mut App, tx| s.graph.zoom_out(tx),
                |s: &mut App, tx| s.graph.zoom_in(tx),
                |s: &mut App, tx| s.graph.fit_graph(tx),
                |s: &mut App, _| {
                    s.graph.toggle_box_zoom_mode();
                },
            )],
            |_: &mut App, _, _| {},
        );
        rune::col().w(width).full_height().child(header)
    }

    let mut narrow = Runtime::new(
        App::default(),
        |s, _| build(s, 280.0),
        (280.0, 640.0),
        Env::new(true, 1.0),
    );
    narrow.frame(0.0);
    let (loop_x, loop_y) = find_key(&mut narrow, "mission-workflow-loop-mode");
    let (_, cam_y) = find_key(&mut narrow, "mission-workflow-camera-bar");
    assert!(
        cam_y > loop_y + 12.0,
        "expected camera bar below loop switch on narrow viewport: loop_y={loop_y}, cam_y={cam_y}"
    );
    assert!(loop_x > 0.0 && loop_x < 280.0);
    for key in [
        "workflow-zoom-out",
        "workflow-zoom-in",
        "workflow-zoom-fit",
        "workflow-box-zoom",
    ] {
        let (x, _) = find_key(&mut narrow, key);
        assert!(x > 0.0 && x < 280.0, "{key} clipped at x={x}");
    }

    let mut wide = Runtime::new(
        App::default(),
        |s, _| build(s, 1100.0),
        (1100.0, 640.0),
        Env::new(true, 1.0),
    );
    wide.frame(0.0);
    let (w_loop_x, w_loop_y) = find_key(&mut wide, "mission-workflow-loop-mode");
    let (w_cam_x, w_cam_y) = find_key(&mut wide, "mission-workflow-camera-bar");
    assert!(
        (w_cam_y - w_loop_y).abs() < 4.0,
        "expected single row on wide viewport: loop_y={w_loop_y}, cam_y={w_cam_y}"
    );
    assert!(w_cam_x > w_loop_x);

    let mut trailing_only = Runtime::new(
        App::default(),
        |s, _| {
            let cam_labels = WorkflowCameraLabels {
                toolbar: "Caméra".into(),
                zoom_out: "Dézoomer".into(),
                zoom_in: "Zoomer".into(),
                fit: "Ajuster".into(),
                box_zoom: "Zone".into(),
            };
            let header = workflow_header(
                &[],
                None,
                [],
                [workflow_camera_bar(
                    &cam_labels,
                    s.graph.zoom_percent(),
                    s.graph.box_zoom_mode(),
                    |s: &mut App, tx| s.graph.zoom_out(tx),
                    |s: &mut App, tx| s.graph.zoom_in(tx),
                    |s: &mut App, tx| s.graph.fit_graph(tx),
                    |s: &mut App, _| {
                        s.graph.toggle_box_zoom_mode();
                    },
                )],
                |_: &mut App, _, _| {},
            );
            rune::col().w(1100.0).full_height().child(header)
        },
        (1100.0, 640.0),
        Env::new(true, 1.0),
    );
    trailing_only.frame(0.0);
    let (t_cam_x, _) = find_key(&mut trailing_only, "mission-workflow-camera-bar");
    assert!(
        t_cam_x > 800.0,
        "expected camera bar aligned right: x={t_cam_x}"
    );
}

#[test]
fn mermaid_svg_renders_flowchart_with_subgraph_and_rejects_invalid_or_oversized_input() {
    let source = "flowchart TD\n    n0([\"Root\"])\n    subgraph n1[\"Sub\"]\n        n2[\"Task\"]\n    end\n    n0 -.-> n2\n";
    let svg = mermaid_svg(source).expect("valid flowchart should render to SVG");
    assert!(svg.contains("<svg"), "missing <svg> start: {svg}");
    assert!(svg.contains("</svg>"), "missing </svg> end: {svg}");

    assert_eq!(mermaid_svg(""), Err(MermaidSvgError::Failed));
    assert_eq!(mermaid_svg("kanban\n  todo"), Err(MermaidSvgError::Failed));

    let mut oversized = String::from("flowchart TD\n");
    for i in 0..501 {
        oversized.push_str(&format!("    a{i} --> b{i}\n"));
    }
    assert_eq!(mermaid_svg(&oversized), Err(MermaidSvgError::TooLarge));
}
