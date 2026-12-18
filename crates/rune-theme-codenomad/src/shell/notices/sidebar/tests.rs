use super::*;
use crate::layout;
use rune::{Env, Runtime, col};

#[test]
fn hover_actions_leave_nested_session_expander_clickable() {
    #[derive(Default)]
    struct App {
        hover: bool,
        hit: Option<&'static str>,
    }
    let mut rt = Runtime::new(
        App::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let expand = row_expander(
                    "expand",
                    false,
                    None,
                    "Expand",
                    "Expand",
                    None,
                    |s: &mut App, _| s.hit = Some("expand"),
                );
                let actions =
                    ["rename", "copy", "reload", "archive", "delete", "favorite"].map(|key| {
                        row_action(
                            key,
                            &crate::icons::COPY,
                            key,
                            false,
                            RowActionTone::Default,
                            move |s: &mut App, _| s.hit = Some(key),
                        )
                    });
                col().w_full().h_full().child(
                    session_row(
                        "session",
                        "Alpha",
                        false,
                        s.hover,
                        false,
                        true,
                        true,
                        false,
                        SessionRowSlots {
                            depth: 5,
                            expander: Some(expand),
                            inline_actions: actions.into(),
                            ..Default::default()
                        },
                        |s: &mut App, _| s.hit = Some("session"),
                    )
                    .on_hover_change(|s: &mut App, inside, _| s.hover = inside),
                )
            })
        },
        (crate::shell::PANEL_MIN[0], 100.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("expand").unwrap();
    rt.pointer_move(x, y);
    rt.frame(0.016);
    rt.frame(0.016);
    assert!(rt.state.hover);
    for (key, (x, y)) in [("expand", (x, y)), ("rename", rt.find("rename").unwrap())] {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.hit, Some(key));
    }
}

#[test]
fn select_all_exposes_none_partial_and_all() {
    use SelectAllState::*;
    let mut rt = Runtime::new(
        SelectAllState::None,
        |state, cx| {
            layout::render(cx, |_| {
                select_all_button(
                    "all",
                    *state,
                    false,
                    "Select all sessions",
                    "Select all",
                    |state: &mut SelectAllState, _| *state = if *state == All { None } else { All },
                )
            })
        },
        (100.0, 80.0),
        Env::new(false, 1.0),
    );
    for (state, native_state, checked) in [
        (None, "unchecked", "false"),
        (Partial, "mixed", "mixed"),
        (All, "checked", "true"),
    ] {
        rt.update(|s, _| *s = state);
        rt.frame(0.016);
        let native = rt.accessibility_json();
        let checkbox = native["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["key"] == "all")
            .unwrap();
        assert_eq!(checkbox["role"], "check-box");
        assert!(
            checkbox["states"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s == native_state)
        );
        let web: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        let button = web
            .iter()
            .find(|e| e["t"] == "Select all sessions")
            .unwrap();
        assert_eq!(button["c"], checked);
    }
    let (x, y) = rt.find("all").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert_eq!(rt.state, None);
    rt.update(|_, tx| tx.focus("all", true));
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state, All);
}

#[test]
fn focus_group_exposes_sidebar_rows_and_activates_them_with_enter() {
    let mut rt = Runtime::new(
        0_usize,
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .w_full()
                    .h_full()
                    .role("tree")
                    .focus_group()
                    .child(session_row(
                        "session-a",
                        "A",
                        false,
                        false,
                        false,
                        true,
                        false,
                        false,
                        SessionRowSlots::default(),
                        |count: &mut usize, _| *count += 1,
                    ))
            })
        },
        (crate::shell::PANEL_MIN[0], 100.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("session-a", true));
    rt.frame(0.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.01);
    assert_eq!(rt.state, 1);
}

#[test]
fn favorites_filter_toggle_exposes_pressed_state_and_activates() {
    fn find<'a>(node: &'a rune::rune_json::Value, key: &str) -> Option<&'a rune::rune_json::Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find(child, key))
    }

    let mut rt = Runtime::new(
        false,
        |active, cx| {
            layout::render(cx, |_| {
                filter_favorites_toggle("fav", "Favorites only", *active, |active: &mut bool, _| {
                    *active = !*active
                })
            })
        },
        (240.0, 80.0),
        Env::new(false, 1.0),
    );
    let assert_state = |rt: &Runtime<bool>, expected: &str| {
        let tree = rt.accessibility_json();
        let node = find(&tree, "fav").expect("favorites toggle node");
        assert_eq!(node["role"], "button");
        assert!(
            node["states"]
                .as_array()
                .is_some_and(|states| states.iter().any(|s| s == expected)),
            "{node}"
        );
    };

    rt.frame(0.0);
    assert_state(&rt, "unchecked");

    let (x, y) = rt.find("fav").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert!(rt.state);
    assert_state(&rt, "checked");

    rt.update(|_, tx| tx.focus("fav", true));
    rt.frame(0.016);
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    assert!(!rt.state);
    assert_state(&rt, "unchecked");

    rt.key(rune::KeyEvent {
        key: rune::Key::Text(" ".into()),
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
    assert!(rt.state);
    assert_state(&rt, "checked");
}

#[test]
fn session_row_exposes_treeitem_aria_level_expanded_and_position_while_isolating_expander() {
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
        selected_hits: usize,
        toggle_hits: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let expander = row_expander(
                    "expand-parent",
                    s.expanded,
                    None,
                    "Toggle parent",
                    "Toggle parent",
                    None,
                    |s: &mut App, _| {
                        s.expanded = !s.expanded;
                        s.toggle_hits += 1;
                    },
                );
                col()
                    .w_full()
                    .h_full()
                    .role("tree")
                    .label("Sessions")
                    .child(session_row(
                        "session-parent",
                        "Parent",
                        true,
                        false,
                        false,
                        false,
                        false,
                        false,
                        SessionRowSlots {
                            depth: 0,
                            expanded: Some(s.expanded),
                            pos_in_set: Some((1, 2)),
                            expander: Some(expander),
                            ..Default::default()
                        },
                        |s: &mut App, _| s.selected_hits += 1,
                    ))
                    .child(session_row(
                        "session-child",
                        "Child",
                        false,
                        false,
                        false,
                        true,
                        true,
                        false,
                        SessionRowSlots {
                            depth: 1,
                            expanded: None,
                            pos_in_set: Some((2, 3)),
                            expander: Some(row_expander_spacer()),
                            ..Default::default()
                        },
                        |s: &mut App, _| s.selected_hits += 1,
                    ))
            })
        },
        (crate::shell::PANEL_MIN[0], 140.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let parent = find(&tree, "session-parent").expect("parent treeitem");
    assert_eq!(parent["role"], "tree-item");
    assert_eq!(parent["level"], 1);
    assert_eq!(parent["position"], 1);
    assert_eq!(parent["setSize"], 2);
    let parent_states = parent["states"].as_array().unwrap();
    assert!(parent_states.iter().any(|s| s == "selected"));
    assert!(parent_states.iter().any(|s| s == "collapsed"));

    let child = find(&tree, "session-child").expect("child treeitem");
    assert_eq!(child["role"], "tree-item");
    assert_eq!(child["level"], 2);
    assert_eq!(child["position"], 2);
    assert_eq!(child["setSize"], 3);
    let child_states = child["states"].as_array();
    assert!(!child_states.is_some_and(|s| s.iter().any(|v| v == "expanded" || v == "collapsed")));

    // Clicking the expander toggles expansion without triggering row selection.
    let (ex, ey) = rt.find("expand-parent").expect("expander");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(0.016);
    assert!(rt.state.expanded);
    assert_eq!(rt.state.toggle_hits, 1);
    assert_eq!(rt.state.selected_hits, 0);

    let after = rt.accessibility_json();
    let parent_after = find(&after, "session-parent").expect("parent after expand");
    assert!(
        parent_after["states"]
            .as_array()
            .is_some_and(|s| s.iter().any(|v| v == "expanded"))
    );
}
