use super::*;
use crate::{layout, test_ui::find_node as find};

#[test]
fn playbook_button_announces_the_visible_scenario() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                playbook_chip::<()>("Débogage", "Scénario", |_, _| {})
            })
        },
        (320.0, 100.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let button = rt
        .elements()
        .into_iter()
        .find(|e| e.role == "button")
        .unwrap();
    assert_eq!(button.label.as_deref(), Some("Débogage"));
}

#[test]
fn mission_and_task_rows_expose_treeitem_aria_and_isolate_nested_controls() {
    #[derive(Default)]
    struct App {
        expanded: bool,
        mission_selected: usize,
        task_selected: usize,
        task_acked: usize,
    }

    let mut rt = rune::Runtime::new(
        App::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let chevron = crate::shell::notices::sidebar::row_expander(
                    "mission-expand-1",
                    s.expanded,
                    None,
                    "Expand mission",
                    "Expand mission",
                    None,
                    |s: &mut App, _| s.expanded = !s.expanded,
                );
                let unseen =
                    unseen_task_mark("task-ack-1".to_string(), "Mark read", |s: &mut App, _| {
                        s.task_acked += 1;
                    });
                column()
                    .role("tree")
                    .label("Missions")
                    .child(mission_row_indented(
                        "mission-box-1".into(),
                        "mission-row-1".into(),
                        1,
                        Some(s.expanded),
                        Some((2, 3)),
                        true,
                        Some(chevron),
                        &FLAG,
                        "Sub-mission",
                        "Running",
                        Some("Sub-mission"),
                        StatusTone::Running,
                        None,
                        |s: &mut App, _| s.mission_selected += 1,
                    ))
                    .child(task_row(
                        "task-box-1".into(),
                        "task-select-1".into(),
                        Some((1, 4)),
                        false,
                        false,
                        &CHECK_CIRCLE,
                        StatusTone::Completed,
                        "Verify tree ARIA",
                        "Done",
                        None,
                        Some(unseen),
                        |s: &mut App, _| s.task_selected += 1,
                    ))
            })
        },
        (360.0, 160.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let mission = find(&tree, "mission-row-1").expect("mission treeitem");
    assert_eq!(mission["role"], "tree-item");
    assert_eq!(mission["level"], 2);
    assert_eq!(mission["position"], 2);
    assert_eq!(mission["setSize"], 3);
    let m_states = mission["states"].as_array().unwrap();
    assert!(m_states.iter().any(|s| s == "selected"));
    assert!(m_states.iter().any(|s| s == "collapsed"));

    let task = find(&tree, "task-select-1").expect("task treeitem");
    assert_eq!(task["role"], "tree-item");
    assert_eq!(task["level"], 1);
    assert_eq!(task["position"], 1);
    assert_eq!(task["setSize"], 4);

    // Nested expander and unseen-task acknowledgement never trigger parent row selection.
    let (mx, my) = rt.find("mission-expand-1").expect("mission expander");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(0.016);
    assert!(rt.state.expanded);
    assert_eq!(rt.state.mission_selected, 0);

    let (tx, ty) = rt.find("task-ack-1").expect("task ack");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(0.016);
    assert_eq!(rt.state.task_acked, 1);
    assert_eq!(rt.state.task_selected, 0);

    let after = rt.accessibility_json();
    let mission_after = find(&after, "mission-row-1").expect("mission after expand");
    assert!(
        mission_after["states"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v == "expanded"))
    );
}

#[test]
fn node_view_rtl_keeps_column_zero_on_the_right_without_double_mirroring() {
    use crate::layout::Layout;
    struct State {
        rtl: bool,
        hits: usize,
    }
    let build = |rtl: bool| {
        let mut rt = rune::Runtime::new(
            State { rtl, hits: 0 },
            |s, cx| {
                layout::render(cx, |_| {
                    let node_a = task_node(
                        "node-a".into(),
                        &CHECK_CIRCLE,
                        StatusTone::Completed,
                        false,
                        "First",
                        "Done",
                        "Done",
                        "Open First",
                        |s: &mut State, _| s.hits += 1,
                    );
                    let node_b = task_node(
                        "node-b".into(),
                        &CIRCLE_DOT,
                        StatusTone::Running,
                        false,
                        "Second",
                        "Running",
                        "Running",
                        "Open Second",
                        |_: &mut State, _| {},
                    );
                    let view = node_view(
                        "Tasks",
                        vec![([0.0, 0.0], node_a), ([1.0, 0.0], node_b)],
                        &[],
                        [2, 1],
                        s.rtl,
                    );
                    let root = rune::col().full_width().full_height().child(view);
                    if s.rtl {
                        root.dir(rune::Direction::Rtl)
                    } else {
                        root
                    }
                })
            },
            (640.0, 240.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt
    };

    let ltr = build(false);
    let (ltr_a, _) = ltr.find("node-a").expect("ltr node-a");
    let (ltr_b, _) = ltr.find("node-b").expect("ltr node-b");
    assert!(ltr_a < ltr_b, "LTR column 0 must stay left of column 1");

    let mut rtl = build(true);
    let (rtl_a, rtl_a_y) = rtl.find("node-a").expect("rtl node-a");
    let (rtl_b, _) = rtl.find("node-b").expect("rtl node-b");
    assert!(
        rtl_a > rtl_b,
        "RTL column 0 must sit right of column 1 (got a={rtl_a}, b={rtl_b})"
    );
    rtl.pointer_down(rtl_a, rtl_a_y);
    rtl.pointer_up(rtl_a, rtl_a_y);
    rtl.frame(0.016);
    assert_eq!(rtl.state.hits, 1);
}

#[test]
fn task_rail_gutter_rtl_connects_horizontal_arm_toward_the_status_icon() {
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                let rail = RowRail {
                    width: MISSION_GRAPH_WIDTH,
                    lanes: vec![RailLane {
                        x: FIRST_LANE,
                        span: RailVertical::TopToAnchor,
                    }],
                    horizontal_from: Some(FIRST_LANE),
                    omitted_up: false,
                    omitted_down: false,
                };
                rune::row()
                    .dir(rune::Direction::Rtl)
                    .w(200.0)
                    .h(32.0)
                    .child(task_rail_gutter("rail-rtl".into(), &rail, true))
                    .child(rune::el().key("status-after-rail").w(16.0).h(16.0))
            })
        },
        (240.0, 64.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let elements = rt.elements();
    let gutter = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("rail-rtl"))
        .expect("rail gutter");
    let status = elements
        .iter()
        .find(|e| e.key.as_deref() == Some("status-after-rail"))
        .expect("status slot");
    // In RTL the gutter sits to the right of the status icon.
    assert!(gutter.rect[0] >= status.rect[0] + status.rect[2] - 0.5);

    let expected_arm_w = MISSION_GRAPH_WIDTH - FIRST_LANE;
    let arm = elements
        .iter()
        .find(|e| (e.rect[2] - expected_arm_w).abs() < 0.5 && e.rect[3] <= 1.5)
        .expect("horizontal rail arm");
    assert!(
        (arm.rect[0] - gutter.rect[0]).abs() < 0.5,
        "RTL arm must meet the status icon at the gutter's left edge (arm.x={}, gutter.x={})",
        arm.rect[0],
        gutter.rect[0]
    );
}
