use super::*;
use rune::rune_json::Value;
use rune::{Env, Key, KeyEvent, Mods, Runtime, col};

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

#[test]
fn checkbox_cell_and_row_cell_handle_space_enter_locked_disabled_and_indeterminate() {
    #[derive(Default)]
    struct App {
        cell: bool,
        row_cell: bool,
        disabled_hits: usize,
        locked_hits: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |s, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        Checkbox::cell("Notify desktop", s.cell)
                            .description("Desktop banner")
                            .on_toggle(|s: &mut App| s.cell = !s.cell)
                            .build()
                            .key("cb-cell"),
                    )
                    .child(
                        Checkbox::row_cell("Select session", s.row_cell)
                            .indeterminate(!s.row_cell)
                            .on_toggle(|s: &mut App| s.row_cell = !s.row_cell)
                            .build()
                            .key("cb-row-cell"),
                    )
                    .child(
                        Checkbox::cell("Disabled cell", true)
                            .disabled(true)
                            .on_toggle(|s: &mut App| s.disabled_hits += 1)
                            .build()
                            .key("cb-cell-disabled"),
                    )
                    .child(
                        Checkbox::row_cell("Locked row cell", true)
                            .locked(true)
                            .on_toggle(|s: &mut App| s.locked_hits += 1)
                            .build()
                            .key("cb-row-locked"),
                    )
            })
        },
        (320.0, 220.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let cell = find_a11y(&tree, "cb-cell").expect("cb-cell");
    assert_eq!(cell["role"], "check-box");
    assert_eq!(cell["name"], "Notify desktop");
    assert_eq!(cell["description"], "Desktop banner");
    assert!(has_state(cell, "unchecked"));

    let row_cell = find_a11y(&tree, "cb-row-cell").expect("cb-row-cell");
    assert_eq!(row_cell["role"], "check-box");
    assert!(has_state(row_cell, "mixed"));

    let dis = find_a11y(&tree, "cb-cell-disabled").expect("cb-cell-disabled");
    assert!(has_state(dis, "disabled"));
    assert!(has_state(dis, "checked"));

    let locked = find_a11y(&tree, "cb-row-locked").expect("cb-row-locked");
    assert!(has_state(locked, "disabled"));
    assert!(has_state(locked, "checked"));

    // Space and Enter toggle kit-backed cell and row_cell checkboxes.
    rt.update(|_, tx| tx.focus("cb-cell", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Text(" ".into()));
    assert!(rt.state.cell, "Space must toggle Checkbox::cell");
    send_key(&mut rt, Key::Enter);
    assert!(!rt.state.cell, "Enter must toggle Checkbox::cell");

    rt.update(|_, tx| tx.focus("cb-row-cell", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Enter);
    assert!(rt.state.row_cell, "Enter must toggle Checkbox::row_cell");
    let post = rt.accessibility_json();
    let row_after = find_a11y(&post, "cb-row-cell").expect("cb-row-cell");
    assert!(has_state(row_after, "checked"));
    assert!(!has_state(row_after, "mixed"));

    // Locked row_cell stays focusable yet ignores Space, Enter, and pointer click.
    rt.update(|_, tx| tx.focus("cb-row-locked", true));
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("cb-row-locked")),
        "locked row_cell must remain focusable"
    );
    send_key(&mut rt, Key::Text(" ".into()));
    send_key(&mut rt, Key::Enter);
    let (lx, ly) = rt.find("cb-row-locked").expect("cb-row-locked");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.locked_hits, 0);

    // Disabled cell ignores pointer click.
    let (dx, dy) = rt.find("cb-cell-disabled").expect("cb-cell-disabled");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.disabled_hits, 0);
}

#[test]
fn radio_group_explicit_commit_exposes_a11y_without_arrow_auto_select() {
    #[derive(Default)]
    struct App {
        selected: usize,
        disabled_hits: usize,
        delete_hits: usize,
    }

    let mut rt = Runtime::new(
        App::default(),
        |s, _| {
            layout::with_appearance(true, || {
                col()
                    .w_full()
                    .h_full()
                    .child(
                        RadioGroup::new("preset-group", "Preset")
                            .roving(false)
                            .description("Choose a preset")
                            .item(
                                Radio::new("compact", "Compact", s.selected == 0)
                                    .key("preset-0")
                                    .on_select(|s: &mut App| s.selected = 0),
                            )
                            .item(
                                Radio::new("balanced", "Balanced", s.selected == 1)
                                    .key("preset-1")
                                    .on_select(|s: &mut App| s.selected = 1),
                            )
                            .item(
                                Radio::new("locked", "Locked", s.selected == 2)
                                    .disabled(true)
                                    .key("preset-2")
                                    .on_select(|s: &mut App| s.disabled_hits += 1),
                            )
                            .build(),
                    )
                    .child(
                        RadioGroup::new("profile-list", "Next launch")
                            .roving(false)
                            .children([rune::row()
                                .w_full()
                                .child(
                                    Radio::custom_content(
                                        "prof-a",
                                        "Default",
                                        true,
                                        rune::text("Default").a11y_hidden(),
                                    )
                                    .key("prof-a")
                                    .build(),
                                )
                                .child(
                                    rune::el()
                                        .key("prof-a-delete")
                                        .size(24.0, 24.0)
                                        .role("button")
                                        .label("Delete Default")
                                        .focusable(true)
                                        .press_on_return()
                                        .on_press(|s: &mut App| s.delete_hits += 1),
                                )])
                            .build(),
                    )
            })
        },
        (360.0, 260.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_json();
    let group = find_a11y(&tree, "preset-group").expect("preset-group");
    assert_eq!(group["role"], "radio-group");
    assert_eq!(group["name"], "Preset");
    assert_eq!(group["description"], "Choose a preset");

    let p0 = find_a11y(&tree, "preset-0").expect("preset-0");
    assert_eq!(p0["role"], "radio-button");
    assert_eq!(p0["position"], 1);
    assert!(has_state(p0, "checked"));
    let p1 = find_a11y(&tree, "preset-1").expect("preset-1");
    assert_eq!(p1["position"], 2);
    let p2 = find_a11y(&tree, "preset-2").expect("preset-2");
    assert_eq!(p2["position"], 3);
    assert!(has_state(p2, "disabled"));

    let plist = find_a11y(&tree, "profile-list").expect("profile-list");
    assert_eq!(plist["role"], "radio-group");
    assert_eq!(plist["name"], "Next launch");

    // Arrow keys in explicit-commit mode must not auto-select; Enter selects the focused item.
    rt.update(|_, tx| tx.focus("preset-0", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Down);
    send_key(&mut rt, Key::Right);
    assert_eq!(
        rt.state.selected, 0,
        "explicit-commit RadioGroup must not auto-select on arrow keys"
    );

    rt.update(|_, tx| tx.focus("preset-1", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected, 1, "Enter must select focused radio");

    // Disabled radio ignores pointer click.
    let (dx, dy) = rt.find("preset-2").expect("preset-2");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.disabled_hits, 0);

    // Sibling action button inside explicit-commit row list stays in Tab order and activates.
    rt.update(|_, tx| tx.focus("prof-a", true));
    rt.frame(0.0);
    send_key(&mut rt, Key::Tab);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.key.as_deref() == Some("prof-a-delete")),
        "sibling delete button must remain a Tab stop"
    );
    send_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.delete_hits, 1);
}
