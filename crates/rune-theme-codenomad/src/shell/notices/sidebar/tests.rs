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
    fn find<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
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
