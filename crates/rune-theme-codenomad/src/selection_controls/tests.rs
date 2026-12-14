use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col};
use serde_json::Value;

fn find_a11y<'a>(tree: &'a Value, key: &str) -> Option<&'a Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|c| find_a11y(c, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node["states"]
        .as_array()
        .is_some_and(|states| states.iter().any(|s| s == state))
}

fn send_key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(1.0 / 60.0);
}

#[test]
fn switch_toggles_with_space_enter_and_exposes_a11y_states() {
    #[derive(Default)]
    struct App {
        regular: bool,
        disabled_hits: usize,
    }

    let mut rt = Runtime::new(
        App {
            regular: true,
            disabled_hits: 0,
        },
        |s, cx| {
            layout::render_with_dark(cx, true, |_| {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        Switch::new("Auto save", s.regular)
                            .on_toggle(|s: &mut App| s.regular = !s.regular)
                            .build()
                            .key("sw-regular"),
                    )
                    .child(
                        Switch::new("Locked", true)
                            .compact()
                            .disabled(true)
                            .on_toggle(|s: &mut App| s.disabled_hits += 1)
                            .build()
                            .key("sw-disabled"),
                    )
            })
        },
        (320.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let reg = find_a11y(&tree, "sw-regular").expect("sw-regular");
    assert_eq!(reg["role"], "switch");
    assert!(has_state(reg, "checked"));
    let dis = find_a11y(&tree, "sw-disabled").expect("sw-disabled");
    assert_eq!(dis["role"], "switch");
    assert!(has_state(dis, "disabled"));

    // Space and Enter toggle focused switch; disabled switch stays inert.
    rt.update(|_, tx| tx.focus("sw-regular", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.regular, "Space must toggle switch");
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.regular, "Enter must toggle switch");

    let (dx, dy) = rt.find("sw-disabled").expect("sw-disabled");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.disabled_hits, 0);
}

#[test]
fn checkbox_handles_space_enter_disabled_and_locked() {
    #[derive(Default)]
    struct App {
        checked: bool,
        disabled_hits: usize,
        locked_hits: usize,
    }

    let mut rt = Runtime::new(
        App {
            checked: true,
            disabled_hits: 0,
            locked_hits: 0,
        },
        |s, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        Checkbox::new("Remember choice", s.checked)
                            .on_toggle(|s: &mut App| s.checked = !s.checked)
                            .build()
                            .key("cb-main"),
                    )
                    .child(
                        Checkbox::cell("Cell", false)
                            .indeterminate(true)
                            .build()
                            .key("cb-mixed"),
                    )
                    .child(
                        Checkbox::compact("Disabled", false)
                            .disabled(true)
                            .on_toggle(|s: &mut App| s.disabled_hits += 1)
                            .build()
                            .key("cb-disabled"),
                    )
                    .child(
                        Checkbox::compact("Locked", true)
                            .locked(true)
                            .on_toggle(|s: &mut App| s.locked_hits += 1)
                            .build()
                            .key("cb-locked"),
                    )
            })
        },
        (320.0, 220.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let main = find_a11y(&tree, "cb-main").expect("cb-main");
    assert_eq!(main["role"], "check-box");
    assert!(has_state(main, "checked"));
    let mixed = find_a11y(&tree, "cb-mixed").expect("cb-mixed");
    assert!(has_state(mixed, "mixed"));
    let dis = find_a11y(&tree, "cb-disabled").expect("cb-disabled");
    assert!(has_state(dis, "disabled"));
    let locked = find_a11y(&tree, "cb-locked").expect("cb-locked");
    assert!(has_state(locked, "disabled"));

    // Space and Enter toggle enabled checkbox.
    rt.update(|_, tx| tx.focus("cb-main", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(!rt.state.checked, "Space must toggle checkbox");
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.checked, "Enter must toggle checkbox");

    // Locked checkbox stays focusable yet ignores Space, Enter, and click.
    rt.update(|_, tx| tx.focus("cb-locked", true));
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("cb-locked")),
        "locked checkbox must remain focusable"
    );
    send_key(&mut rt, Key::Text(" ".into()));
    send_key(&mut rt, Key::Enter);
    let (lx, ly) = rt.find("cb-locked").expect("cb-locked");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.locked_hits, 0);

    // Disabled checkbox ignores click.
    let (dx, dy) = rt.find("cb-disabled").expect("cb-disabled");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.disabled_hits, 0);
}

#[test]
fn radio_group_handles_roving_keyboard_selection() {
    #[derive(Default)]
    struct App {
        selected: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |s, _| {
            layout::with_appearance(true, || {
                RadioGroup::new("scope-group", "Scope")
                    .horizontal()
                    .item(Radio::new("global", "Global", s.selected == 0).key("radio-global"))
                    .item(
                        Radio::new("locked", "Locked", s.selected == 1)
                            .disabled(true)
                            .key("radio-locked"),
                    )
                    .item(Radio::new("project", "Project", s.selected == 2).key("radio-project"))
                    .on_select(|s: &mut App, index, _| s.selected = index)
                    .build()
            })
        },
        (360.0, 120.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let group = find_a11y(&tree, "scope-group").expect("scope-group");
    assert_eq!(group["role"], "radio-group");
    let r0 = find_a11y(&tree, "radio-global").expect("radio-global");
    assert_eq!(r0["role"], "radio-button");
    assert!(has_state(r0, "checked"));
    assert_eq!(r0["position"], 1);

    // ArrowRight skips disabled radio-locked and selects radio-project.
    rt.update(|_, tx| tx.focus("radio-global", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Right);
    assert_eq!(rt.state.selected, 2);
    send_key(&mut rt, Key::Home);
    assert_eq!(rt.state.selected, 0);
}
