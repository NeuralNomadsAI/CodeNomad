use super::*;
use rune::rune_json::Value;
use rune::{Direction, Env, Runtime, col};

#[derive(Default)]
struct MenuApp {
    open_menu: Option<&'static str>,
    sub_open: bool,
    other_sub_open: bool,
    nested_sub_open: bool,
    selected: usize,
    disabled_selected: usize,
    dismissed: usize,
    activations: Vec<&'static str>,
    nav_dirs: Vec<bool>,
    skip_tab: bool,
    rtl: bool,
}

fn find_a11y<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_a11y(child, key))
}

fn has_state(node: &Value, state: &str) -> bool {
    node.get("states")
        .and_then(Value::as_array)
        .is_some_and(|states| states.iter().any(|s| s.as_str() == Some(state)))
}

fn focused_key(rt: &mut Runtime<MenuApp>) -> Option<String> {
    let mut out = None;
    rt.update(|_, tx| out = tx.focused().map(str::to_owned));
    out
}

fn press_key(rt: &mut Runtime<MenuApp>, key: Key) {
    let ev = KeyEvent {
        key,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.0);
}

#[test]
fn titlebar_menu_rtl_arrows_and_space_activation() {
    let mut rt = Runtime::new(
        MenuApp::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let entries = vec![
                    TitlebarMenuEntry::Item {
                        id: "item-act",
                        label: "Action".into(),
                        enabled: true,
                        checked: None,
                        shortcut: None,
                        on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                    },
                    TitlebarMenuEntry::Submenu {
                        id: "item-sub",
                        label: "More".into(),
                        enabled: true,
                        open: s.sub_open,
                        on_open: Rc::new(|s: &mut MenuApp, open, _| s.sub_open = open),
                        items: vec![TitlebarMenuEntry::Item {
                            id: "sub-first",
                            label: "Nested".into(),
                            enabled: true,
                            checked: None,
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 10),
                        }],
                    },
                ];
                titlebar_menu_popover(
                    "menu-anchor",
                    "menu-anchor",
                    "File",
                    entries,
                    |_: &mut MenuApp, _| {},
                    |s: &mut MenuApp, forward, _| s.nav_dirs.push(forward),
                    &mut layers,
                );
                let mut root = col()
                    .w(400.0)
                    .h(300.0)
                    .dir(Direction::Rtl)
                    .child(anchor_trigger(
                        trigger_key("menu-anchor"),
                        Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                    ));
                for layer in layers {
                    root = root.child(layer);
                }
                root
            })
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Space activates regular menu item once.
    rt.update(|_, tx| tx.focus("item-act", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state.selected, 1, "Space must activate menu item once");

    // In RTL, Left on a non-submenu item navigates to next menu (forward = true).
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert_eq!(rt.state.nav_dirs, vec![true]);

    // In RTL, Left on submenu item opens the submenu and focuses first child; Right closes it.
    rt.update(|_, tx| tx.focus("item-sub", true));
    rt.frame(0.016);
    rt.key(KeyEvent {
        key: Key::Left,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(rt.state.sub_open, "Left in RTL must open submenu");
    assert_eq!(focused_key(&mut rt).as_deref(), Some("sub-first"));

    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods::default(),
    });
    rt.frame(0.016);
    assert!(!rt.state.sub_open, "Right in RTL must close submenu");
    assert_eq!(focused_key(&mut rt).as_deref(), Some("item-sub"));
}

#[test]
fn titlebar_submenu_enter_and_space_open_with_visible_keyboard_focus() {
    let mut rt = Runtime::new(
        MenuApp::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let entries = vec![TitlebarMenuEntry::Submenu {
                    id: "item-sub",
                    label: "More".into(),
                    enabled: true,
                    open: s.sub_open,
                    on_open: Rc::new(|s: &mut MenuApp, open, _| s.sub_open = open),
                    items: vec![TitlebarMenuEntry::Item {
                        id: "sub-first",
                        label: "Nested".into(),
                        enabled: true,
                        checked: None,
                        shortcut: None,
                        on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                    }],
                }];
                titlebar_menu_popover(
                    "menu-anchor",
                    "menu-anchor",
                    "File",
                    entries,
                    |_: &mut MenuApp, _| {},
                    |s: &mut MenuApp, forward, _| s.nav_dirs.push(forward),
                    &mut layers,
                );
                let mut root = col().w(400.0).h(300.0).child(anchor_trigger(
                    trigger_key("menu-anchor"),
                    Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                ));
                for layer in layers {
                    root = root.child(layer);
                }
                root
            })
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let focus_state = |rt: &mut Runtime<MenuApp>| -> (Option<String>, bool) {
        let mut key = None;
        let mut visible = false;
        rt.update(|_, tx| {
            key = tx.focused().map(str::to_owned);
            visible = tx.focus_visible();
        });
        (key, visible)
    };

    for (initial_visible, trigger_key, label) in [
        (false, Key::Enter, "Enter after pointer focus"),
        (true, Key::Enter, "Enter after keyboard focus"),
        (false, Key::Text(" ".into()), "Space after pointer focus"),
        (true, Key::Text(" ".into()), "Space after keyboard focus"),
    ] {
        rt.update(|s, tx| {
            s.sub_open = false;
            tx.focus("item-sub", initial_visible);
        });
        rt.frame(0.016);
        let ev = KeyEvent {
            key: trigger_key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
        rt.frame(0.016);
        rt.frame(0.016);
        assert!(rt.state.sub_open, "{label} must open submenu");
        let (focused, visible) = focus_state(&mut rt);
        assert_eq!(
            focused.as_deref(),
            Some("sub-first"),
            "{label} must focus first submenu item"
        );
        assert!(
            visible,
            "{label} must show visible keyboard focus highlight on first submenu item"
        );
    }
}

#[test]
fn titlebar_menu_adopts_kit_divider_and_keybind_shortcut_semantics() {
    let mut rt = Runtime::new(
        MenuApp::default(),
        |_, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let entries = vec![
                    TitlebarMenuEntry::Item {
                        id: "item-cmd",
                        label: "Command Palette".into(),
                        enabled: true,
                        checked: None,
                        shortcut: Some("Ctrl+Shift+P".into()),
                        on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                    },
                    TitlebarMenuEntry::Separator,
                    TitlebarMenuEntry::Item {
                        id: "item-quit",
                        label: "Quit".into(),
                        enabled: true,
                        checked: None,
                        shortcut: None,
                        on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                    },
                ];
                titlebar_menu_popover(
                    "menu-anchor",
                    "menu-anchor",
                    "File",
                    entries,
                    |_: &mut MenuApp, _| {},
                    |_: &mut MenuApp, _, _| {},
                    &mut layers,
                );
                let mut root = col().w(400.0).h(300.0).child(anchor_trigger(
                    trigger_key("menu-anchor"),
                    Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                ));
                for layer in layers {
                    root = root.child(layer);
                }
                root
            })
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let elements = rt.elements();

    let sep = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("titlebar-sep-1"))
        .expect("menu separator present");
    assert_eq!(sep.role, "separator");

    let shortcut = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("shortcut"))
        .expect("keybind shortcut child present");
    assert_eq!(shortcut.role, "group");
    assert_eq!(shortcut.label.as_deref(), Some("Ctrl+Shift+P"));

    let a11y = rt.accessibility_json();
    assert!(
        find_a11y(&a11y, "titlebar-sep-1").is_none(),
        "decorative menu separator must stay hidden from AT"
    );
    let item_node = find_a11y(&a11y, "item-cmd").expect("menu item in AT tree");
    assert_eq!(
        item_node.get("shortcut").and_then(Value::as_str),
        Some("Ctrl+Shift+P")
    );
}

#[test]
fn titlebar_submenu_returns_focus_to_parent_item_on_unmount() {
    let mut rt = Runtime::new(
        MenuApp {
            sub_open: true,
            ..MenuApp::default()
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                let entries = vec![TitlebarMenuEntry::Submenu {
                    id: "item-sub",
                    label: "More".into(),
                    enabled: true,
                    open: s.sub_open,
                    on_open: Rc::new(|s: &mut MenuApp, open, _| s.sub_open = open),
                    items: vec![TitlebarMenuEntry::Item {
                        id: "sub-first",
                        label: "Nested".into(),
                        enabled: true,
                        checked: None,
                        shortcut: None,
                        on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                    }],
                }];
                titlebar_menu_popover(
                    "menu-anchor",
                    "menu-anchor",
                    "File",
                    entries,
                    |_: &mut MenuApp, _| {},
                    |_: &mut MenuApp, _, _| {},
                    &mut layers,
                );
                let mut root = col().w(400.0).h(300.0).child(anchor_trigger(
                    trigger_key("menu-anchor"),
                    Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                ));
                for layer in layers {
                    root = root.child(layer);
                }
                root
            })
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("sub-first", true));
    rt.frame(0.016);

    rt.update(|s, _| s.sub_open = false);
    rt.frame(0.016);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("item-sub"));
}

#[test]
fn titlebar_menubar_roving_keyboard_navigation_single_activation_and_aria() {
    let mut rt = Runtime::new(
        MenuApp::default(),
        |s, cx| {
            layout::render(cx, |_| {
                let bar = titlebar_menubar("Application menu")
                    .child(titlebar_menu_button(
                        "menu-file",
                        "File",
                        s.open_menu == Some("menu-file"),
                        s.skip_tab,
                        |s: &mut MenuApp, _| s.activations.push("menu-file"),
                        |_: &mut MenuApp, _, _| {},
                    ))
                    .child(titlebar_menu_button(
                        "menu-edit",
                        "Edit",
                        s.open_menu == Some("menu-edit"),
                        s.skip_tab,
                        |s: &mut MenuApp, _| s.activations.push("menu-edit"),
                        |_: &mut MenuApp, _, _| {},
                    ))
                    .child(titlebar_menu_button(
                        "menu-view",
                        "View",
                        s.open_menu == Some("menu-view"),
                        s.skip_tab,
                        |s: &mut MenuApp, _| s.activations.push("menu-view"),
                        |_: &mut MenuApp, _, _| {},
                    ));
                let mut root = col().w(480.0).h(240.0).child(bar).child(
                    el().key("after-bar")
                        .role("button")
                        .label("After")
                        .size(60.0, 24.0)
                        .focusable(true),
                );
                if s.rtl {
                    root = root.dir(Direction::Rtl);
                }
                root
            })
        },
        (480.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Direct accessible children under role="menubar" with honest popup/expanded semantics.
    let a11y = rt.accessibility_json();
    let menubar = find_a11y(&a11y, "titlebar-menubar").expect("menubar in AT");
    assert_eq!(menubar["role"], "menu-bar");
    let children = menubar["children"].as_array().expect("menubar children");
    let child_keys: Vec<_> = children
        .iter()
        .filter_map(|c| c.get("key").and_then(Value::as_str))
        .collect();
    assert_eq!(
        child_keys,
        vec!["menu-file", "menu-edit", "menu-view"],
        "role=none anchor wrappers must expose menuitems directly under menubar"
    );
    let file_node = find_a11y(&a11y, "menu-file").expect("file menuitem");
    assert_eq!(file_node["role"], "menu-item");
    assert_eq!(file_node["hasPopup"], "menu");
    assert!(has_state(file_node, "collapsed"));

    // Roving keyboard navigation across closed triggers (Right/Left wrap + Home/End).
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-file"));
    press_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-edit"));
    press_key(&mut rt, Key::End);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-view"));
    press_key(&mut rt, Key::Right);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-file"));
    press_key(&mut rt, Key::Left);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-view"));
    press_key(&mut rt, Key::Home);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-file"));

    // Tab leaves the roving menubar as a single Tab stop.
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("after-bar"));

    // Closed trigger activates once on Down, Up, Enter, and Space (no double-fire).
    rt.update(|_, tx| tx.focus("menu-edit", true));
    rt.frame(0.016);
    for trigger_key in [Key::Down, Key::Up, Key::Enter, Key::Text(" ".into())] {
        rt.state.activations.clear();
        press_key(&mut rt, trigger_key);
        assert_eq!(
            rt.state.activations,
            vec!["menu-edit"],
            "each menubar open key must fire once"
        );
    }

    // skip_tab removes all menubar triggers from Tab order.
    rt.update(|s, tx| {
        s.skip_tab = true;
        tx.blur();
    });
    rt.frame(0.016);
    press_key(&mut rt, Key::Tab);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("after-bar"));
}

#[test]
fn titlebar_menu_single_fire_disabled_checked_and_escape_focus_return() {
    let mut rt = Runtime::new(
        MenuApp {
            open_menu: Some("menu-anchor"),
            ..MenuApp::default()
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                if s.open_menu.is_some() {
                    let entries = vec![
                        TitlebarMenuEntry::Item {
                            id: "item-plain",
                            label: "Plain".into(),
                            enabled: true,
                            checked: None,
                            shortcut: Some("Ctrl+N".into()),
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                        },
                        TitlebarMenuEntry::Item {
                            id: "item-disabled",
                            label: "Disabled".into(),
                            enabled: false,
                            checked: None,
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.disabled_selected += 1),
                        },
                        TitlebarMenuEntry::Item {
                            id: "item-checked",
                            label: "Left Panel".into(),
                            enabled: true,
                            checked: Some(true),
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 10),
                        },
                        TitlebarMenuEntry::Item {
                            id: "item-unchecked",
                            label: "Right Panel".into(),
                            enabled: true,
                            checked: Some(false),
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 100),
                        },
                    ];
                    titlebar_menu_popover(
                        "menu-anchor",
                        "return-target",
                        "View",
                        entries,
                        |s: &mut MenuApp, _| {
                            s.open_menu = None;
                            s.dismissed += 1;
                        },
                        |_: &mut MenuApp, _, _| {},
                        &mut layers,
                    );
                }
                let mut root = col()
                    .w(400.0)
                    .h(300.0)
                    .child(anchor_trigger(
                        trigger_key("menu-anchor"),
                        Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                    ))
                    .child(el().key("return-target").size(40.0, 24.0).focusable(true));
                for layer in layers {
                    root = root.child(layer);
                }
                root
            })
        },
        (400.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let a11y = rt.accessibility_json();
    let plain = find_a11y(&a11y, "item-plain").expect("plain item");
    assert_eq!(plain["role"], "menu-item");
    let disabled = find_a11y(&a11y, "item-disabled").expect("disabled item");
    assert!(has_state(disabled, "disabled"));
    let checked = find_a11y(&a11y, "item-checked").expect("checked item");
    assert_eq!(checked["role"], "menu-item-check-box");
    assert!(has_state(checked, "checked"));
    let unchecked = find_a11y(&a11y, "item-unchecked").expect("unchecked item");
    assert_eq!(unchecked["role"], "menu-item-check-box");
    assert!(has_state(unchecked, "unchecked"));

    // Disabled item stays inert on pointer click and is skipped by Down arrow.
    if let Some((x, y)) = rt.find("item-disabled") {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
    }
    assert_eq!(rt.state.disabled_selected, 0);

    rt.update(|_, tx| tx.focus("item-plain", true));
    rt.frame(0.016);
    press_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected, 1, "Enter must activate once");
    press_key(&mut rt, Key::Down);
    assert_eq!(
        focused_key(&mut rt).as_deref(),
        Some("item-checked"),
        "Down must skip disabled item"
    );

    // Escape dismisses root menu and returns focus to explicit return_focus target.
    press_key(&mut rt, Key::Escape);
    rt.frame(0.016);
    assert!(rt.state.open_menu.is_none());
    assert_eq!(rt.state.dismissed, 1);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("return-target"));
}

#[test]
fn titlebar_submenu_escape_closes_only_innermost_and_supports_nested_submenus() {
    let mut rt = Runtime::new(
        MenuApp {
            open_menu: Some("menu-anchor"),
            sub_open: true,
            nested_sub_open: true,
            ..MenuApp::default()
        },
        |s, cx| {
            layout::render(cx, |_| {
                let mut layers = Vec::new();
                if s.open_menu.is_some() {
                    let entries = vec![
                        TitlebarMenuEntry::Submenu {
                            id: "sub-a",
                            label: "Open In".into(),
                            enabled: true,
                            open: s.sub_open,
                            on_open: Rc::new(|s: &mut MenuApp, open, _| {
                                s.sub_open = open;
                                if !open {
                                    s.nested_sub_open = false;
                                }
                            }),
                            items: vec![TitlebarMenuEntry::Submenu {
                                id: "sub-nested",
                                label: "More Editors".into(),
                                enabled: true,
                                open: s.nested_sub_open,
                                on_open: Rc::new(|s: &mut MenuApp, open, _| {
                                    s.nested_sub_open = open;
                                }),
                                items: vec![TitlebarMenuEntry::Item {
                                    id: "nested-leaf",
                                    label: "Zed".into(),
                                    enabled: true,
                                    checked: None,
                                    shortcut: None,
                                    on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                                }],
                            }],
                        },
                        TitlebarMenuEntry::Submenu {
                            id: "sub-b",
                            label: "Share".into(),
                            enabled: true,
                            open: s.other_sub_open,
                            on_open: Rc::new(|s: &mut MenuApp, open, _| s.other_sub_open = open),
                            items: vec![TitlebarMenuEntry::Item {
                                id: "share-copy",
                                label: "Copy Path".into(),
                                enabled: true,
                                checked: None,
                                shortcut: None,
                                on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 10),
                            }],
                        },
                    ];
                    titlebar_menu_popover(
                        "menu-anchor",
                        "menu-anchor",
                        "File",
                        entries,
                        |s: &mut MenuApp, _| {
                            s.open_menu = None;
                            s.sub_open = false;
                            s.other_sub_open = false;
                            s.nested_sub_open = false;
                            s.dismissed += 1;
                        },
                        |_: &mut MenuApp, _, _| {},
                        &mut layers,
                    );
                }
                let mut root = col().w(640.0).h(360.0).child(anchor_trigger(
                    trigger_key("menu-anchor"),
                    Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                ));
                for layer in layers {
                    root = root.child(layer);
                }
                root
            })
        },
        (640.0, 360.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Nested 2nd-level submenu renders and activates once via Enter.
    assert!(rt.find("nested-leaf").is_some());
    rt.update(|_, tx| tx.focus("nested-leaf", true));
    rt.frame(0.016);
    press_key(&mut rt, Key::Enter);
    assert_eq!(rt.state.selected, 1);

    // First Escape closes only the innermost nested submenu and focuses its parent row.
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.nested_sub_open);
    assert!(rt.state.sub_open);
    assert!(rt.state.open_menu.is_some());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("sub-nested"));

    // Hovering sibling submenu closes sub-a and opens sub-b.
    let (bx, by) = rt.find("sub-b").expect("sibling submenu");
    rt.pointer_move(bx, by);
    rt.frame(0.016);
    assert!(!rt.state.sub_open, "hovering sibling must close open sub-a");
    assert!(rt.state.other_sub_open, "hovering sibling must open sub-b");

    // Escape closes hover-opened sub-b without closing root menu, returning focus to sub-b.
    press_key(&mut rt, Key::Escape);
    assert!(!rt.state.other_sub_open);
    assert!(rt.state.open_menu.is_some());
    assert_eq!(focused_key(&mut rt).as_deref(), Some("sub-b"));

    // Next Escape dismisses the root menu and returns focus to menu-anchor.
    press_key(&mut rt, Key::Escape);
    rt.frame(0.016);
    assert!(rt.state.open_menu.is_none());
    assert_eq!(rt.state.dismissed, 1);
    assert_eq!(focused_key(&mut rt).as_deref(), Some("menu-anchor"));
}
