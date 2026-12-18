use super::*;
use crate::layout;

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
    fn find<'a>(node: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find(child, key))
    }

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
