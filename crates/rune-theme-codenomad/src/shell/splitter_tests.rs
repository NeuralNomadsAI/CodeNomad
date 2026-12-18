use super::*;
use crate::{composer, layout, shell};
use rune::rune_json::Value;
use rune::{Env, Runtime, col, el, row};

fn find_a11y<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

#[test]
fn panel_grip_and_composer_handle_expose_separator_aria_orientation_and_range() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                row()
                    .w(400.0)
                    .h(240.0)
                    .child(el().size(200.0, 240.0).child(shell::panel_grip(
                        "left-grip",
                        "Resize left panel",
                        true,
                        false,
                        false,
                        280.0,
                        220.0,
                        460.0,
                        |_: &mut (), _, _| {},
                    )))
                    .child(col().size(200.0, 240.0).child(el().h(120.0)).child(
                        el().size(200.0, 120.0).child(composer::resize_handle(
                            "Resize composer",
                            false,
                            false,
                            120.0,
                            44.0,
                            320.0,
                            |_: &mut (), _, _| {},
                        )),
                    ))
            })
        },
        (400.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();

    let left = find_a11y(&tree, "left-grip").expect("panel grip node");
    assert_eq!(left["role"], "splitter");
    assert_eq!(left["orientation"], "vertical");
    assert_eq!(
        left["range"],
        rune::rune_json::json!([280.0, 220.0, 460.0, 8.0])
    );
    let left_actions = left["actions"].as_array().expect("panel grip actions");
    for action in ["focus", "increment", "decrement", "set-value"] {
        assert!(
            left_actions.iter().any(|v| v == action),
            "missing action {action}: {left_actions:?}"
        );
    }

    let comp = find_a11y(&tree, "composer-resize-handle").expect("composer handle node");
    assert_eq!(comp["role"], "splitter");
    assert_eq!(comp["orientation"], "horizontal");
    assert_eq!(
        comp["range"],
        rune::rune_json::json!([120.0, 44.0, 320.0, 24.0])
    );
    let comp_actions = comp["actions"].as_array().expect("composer handle actions");
    for action in ["focus", "increment", "decrement", "set-value"] {
        assert!(
            comp_actions.iter().any(|v| v == action),
            "missing action {action}: {comp_actions:?}"
        );
    }
}

#[test]
fn keyboard_steps_coarse_home_end_and_rtl_mirror_direction() {
    #[derive(Default)]
    struct State {
        value: f32,
        resets: usize,
        rtl: bool,
        leading: bool,
    }
    let mut rt = Runtime::new(
        State {
            value: 300.0,
            resets: 0,
            rtl: false,
            leading: true,
        },
        |s, cx| {
            layout::render(cx, |_| {
                el().size(320.0, 120.0).child(shell::panel_grip(
                    "grip",
                    "Resize panel",
                    s.leading,
                    s.rtl,
                    false,
                    s.value,
                    220.0,
                    420.0,
                    |s: &mut State, ev, _| match ev {
                        Resize::Set(v) => s.value = v,
                        Resize::Reset => {
                            s.resets += 1;
                            s.value = 340.0;
                        }
                        _ => {}
                    },
                ))
            })
        },
        (320.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("grip", true));
    rt.frame(0.0);

    // LTR leading: Right widens by fine step (8), Shift+Right by coarse step (32).
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.value, 308.0);

    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(rt.state.value, 340.0);

    // End jumps to max; Home triggers Reset.
    rt.key(KeyEvent {
        key: Key::End,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.value, 420.0);

    rt.key(KeyEvent {
        key: Key::Home,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.resets, 1);
    assert_eq!(rt.state.value, 340.0);

    // RTL leading mirrors arrow direction: Right shrinks, Left widens.
    rt.update(|s, _| s.rtl = true);
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.value, 332.0);
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.value, 340.0);

    // Ctrl+Arrow is ignored.
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(rt.state.value, 340.0);
}

#[test]
fn splitter_drag_clamps_ignores_double_click_press_and_restores_on_cancel() {
    let mut drag = SplitterDrag::default();
    assert!(!drag.is_active());

    // Multi-click press does not start a drag.
    assert!(!drag.start(300.0, 220.0, 420.0, 2));
    assert!(!drag.is_active());

    // Single press starts drag, clamps to bounds, and restores on cancel.
    assert!(drag.start(300.0, 220.0, 420.0, 1));
    assert!(drag.is_active());
    assert_eq!(drag.move_by(500.0), Some(420.0));
    assert_eq!(drag.move_by(600.0), None);
    assert_eq!(drag.move_by(-500.0), Some(220.0));
    assert_eq!(
        drag.end(true),
        Some(SplitDragOutcome::Cancelled {
            restore: 300.0,
            changed: true,
        })
    );
    assert!(!drag.is_active());
}

#[test]
fn disabled_composer_resize_handle_refuses_focus_keys_and_drag() {
    #[derive(Default)]
    struct State {
        events: usize,
    }
    let mut rt = Runtime::new(
        State::default(),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .size(240.0, 180.0)
                    .child(el().h(80.0))
                    .child(el().size(240.0, 100.0).child(composer::resize_handle(
                        "Resize composer",
                        true,
                        false,
                        104.0,
                        44.0,
                        320.0,
                        |s: &mut State, _, _| s.events += 1,
                    )))
            })
        },
        (240.0, 180.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let node = find_a11y(&tree, "composer-resize-handle").expect("disabled handle");
    assert_eq!(node["role"], "splitter");
    assert_eq!(node["orientation"], "horizontal");
    assert!(
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "disabled")),
        "disabled handle must advertise disabled state: {node}"
    );
    assert!(
        node.get("actions").is_none(),
        "disabled handle must not advertise interactive actions: {node}"
    );

    let (x, y) = rt.find("composer-resize-handle").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x, y - 40.0);
    rt.pointer_up(x, y - 40.0);
    rt.frame(0.02);
    assert_eq!(rt.state.events, 0);
}
