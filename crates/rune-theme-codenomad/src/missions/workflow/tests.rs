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
            description: "Running".into(),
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
            description: "Completed".into(),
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
            description: "2 rounds".into(),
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
            description: "Expanded".into(),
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
            description: "Ready".into(),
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
            description: "Collapsed".into(),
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

    let (ex, ey) = find_key(&mut rt, "workflow-sub-expand-sub-1");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.0);
    assert_eq!(rt.state.expanded, vec!["sub-1"]);

    let (ox, oy) = find_key(&mut rt, "workflow-sub-open-sub-1");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(0.0);
    assert_eq!(rt.state.opened, vec!["sub-1"]);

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
}

#[test]
fn workflow_canvas_works_under_rtl_and_applies_localized_aria_labels() {
    let mut app = App {
        scene: sample_scene(false),
        split_ratio: WORKFLOW_METRICS.default_split_ratio,
        ..App::default()
    };
    app.graph.sync_scene(&app.scene);
    let mut rt = Runtime::new(
        app,
        |s, _| {
            let labels = WorkflowGraphLabels {
                canvas: "תרשים זרימה".into(),
                canvas_role: "גרף משימה".into(),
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
            };
            WorkflowCanvas::new(|s: &mut App| &mut s.graph)
                .labels(labels)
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
    assert!(WORKFLOW_METRICS.is_wide([1100.0, 640.0]));
    assert!(!WORKFLOW_METRICS.is_wide([420.0, 720.0]));
    assert!(wide[0] < 1100.0 && wide[1] == 640.0);
    assert!(narrow[0] == 420.0 && narrow[1] < 720.0);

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
}
