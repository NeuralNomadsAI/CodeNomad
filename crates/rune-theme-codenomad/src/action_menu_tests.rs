use super::*;
use crate::{kit, layout};
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};
use rune_kit::Button;

#[derive(Default)]
struct App {
    menu: State<App>,
    events: Vec<String>,
    replacement: bool,
    owner_removed: bool,
    gesture: bool,
    focus_target: bool,
    inline_target: bool,
    many: bool,
    all_disabled: bool,
    hidden: bool,
    dialog: bool,
}
fn at(s: &mut App) -> Option<&mut State<App>> {
    Some(&mut s.menu)
}
fn descriptor(s: &App) -> Rc<Menu<App>> {
    let mut item = Item::new("open", "Open", |s: &mut App, tx| {
        s.events.push(format!("select:{:?}", tx.focused()));
        s.dialog = !s.inline_target;
    });
    item.description = Some("Details".into());
    item.disabled = s.all_disabled;
    item.checked = Some(true);
    item.select_before_close = s.gesture;
    if s.focus_target {
        item.focus_after_select = Some(Rc::new(|_| Some("accept".into())));
    }
    item.on_mouse_enter = Some(Rc::new(|s, _| s.events.push("enter".into())));
    item.on_mouse_leave = Some(Rc::new(|s, _| s.events.push("leave".into())));
    if s.replacement {
        item.on_select = Rc::new(|s, _| s.events.push("replacement".into()));
    }
    let mut disabled = Item::new("disabled", "Disabled", |s: &mut App, _| {
        s.events.push("disabled".into())
    });
    disabled.disabled = true;
    disabled.description = Some("Unavailable while busy".into());
    let mut items = vec![Rc::new(item), Rc::new(disabled)];
    if s.many {
        items.push(Rc::new(Item::new("last", "Last", |_, _| {})));
    }
    if s.hidden {
        items.clear();
    }
    let mut menu = Menu::new("actions", "Actions", items);
    menu.on_open_change = Some(Rc::new(|s, open, _| s.events.push(format!("open:{open}"))));
    menu.on_focus_restored = Some(Rc::new(|s, tx| {
        s.events.push(format!("restored:{:?}", tx.focused()))
    }));
    Rc::new(menu)
}
fn view_app(s: &App, cx: &mut Cx<App>) -> El {
    layout::render(cx, |_| {
        if s.owner_removed {
            return rune::el();
        }
        let (trigger, surface) = view(
            &s.menu,
            at,
            descriptor(s),
            MenuTrigger::compact("Actions"),
            500.0,
        );
        let mut layers: Vec<_> = surface.into_iter().collect();
        if s.dialog {
            layers.push(
                rune::col()
                    .key("dialog")
                    .absolute(150.0, 150.0)
                    .role("dialog")
                    .modal(true, |s: &mut App| s.dialog = false)
                    .child(
                        Button::new("Cancel")
                            .on_press(|s: &mut App| s.dialog = false)
                            .build(&kit(layout::dark()))
                            .key("cancel")
                            .autofocus(),
                    )
                    .child(
                        Button::new("Accept")
                            .build(&kit(layout::dark()))
                            .key("accept"),
                    ),
            );
        }
        rune_kit::root(
            rune::col()
                .w_full()
                .h_full()
                .child(trigger)
                .children(s.inline_target.then(|| {
                    Button::new("Accept")
                        .build(&kit(layout::dark()))
                        .key("accept")
                })),
            layers,
        )
    })
}
fn runtime() -> Runtime<App> {
    let mut rt = Runtime::new(
        App::default(),
        view_app,
        (500.0, 400.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt
}
fn tap(rt: &mut Runtime<App>, key: &str) {
    let (x, y) = rt.find(key).expect(key);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}
fn key(rt: &mut Runtime<App>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(0.0);
}
fn deliver(rt: &mut Runtime<App>) {
    rt.update(|s, tx| {
        poll(s, at, tx);
    });
    rt.frame(0.0);
}
fn focused(rt: &Runtime<App>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key)
}
#[test]
fn short_menu_scrolls_to_last_action() {
    for viewport_width in [None, Some(360.0)] {
        let mut rt = Runtime::new(
            viewport_width,
            |width, cx| {
                layout::render(cx, |_| {
                    let trigger = MenuTrigger::compact("Actions")
                        .build(true, Some("menu"))
                        .key("trigger");
                    let items = (0..6).map(|i| {
                        Item::new(
                            &format!("action-{i}"),
                            "Action",
                            |_: &mut Option<f32>, _| {},
                        )
                    });
                    let menu = surface(
                        "menu".into(),
                        "Actions",
                        "trigger",
                        SurfaceOptions {
                            viewport_width: *width,
                            ..Default::default()
                        },
                        controlled_rows(items, false),
                        |_: &mut Option<f32>, _| panic!("wheel dismissed menu"),
                    );
                    layout::with_overlays(rune::col().pt(50.0).child(trigger), vec![menu])
                })
            },
            (360.0, 140.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let (x, y) = rt.find("menu").unwrap();
        assert!(rt.find("action-5").unwrap().1 > 140.0);
        rt.wheel(x, y, -240.0);
        rt.frame(0.2);
        rt.frame(0.4);
        let [_, top, _, height] = rt.presented("action-5").unwrap().0;
        assert!(top >= 0.0 && top + height <= 140.0, "{viewport_width:?}");
    }
}

#[test]
fn pointer_opened_container_admits_the_first_keyboard_arrow() {
    let mut rt = runtime();
    tap(&mut rt, "actions:trigger");
    let container = rt
        .elements()
        .into_iter()
        .find(|node| node.key.as_deref() == Some("actions:menu"))
        .unwrap();
    println!(
        "MENU_FOCUS opened focused={:?} focusable={}",
        focused(&rt),
        container.focusable
    );
    assert_eq!(focused(&rt).as_deref(), Some("actions:menu"));
    assert!(container.focusable);
    key(&mut rt, Key::Down);
    println!("MENU_FOCUS down focused={:?}", focused(&rt));
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
    key(&mut rt, Key::Enter);
    assert!(!rt.state.menu.is_open("actions"));
    deliver(&mut rt);
    assert!(
        rt.state
            .events
            .iter()
            .any(|event| event.starts_with("select:"))
    );
}
#[test]
fn pointer_container_admits_home_end_and_typeahead() {
    for (entry, target) in [
        (Key::Home, "open"),
        (Key::End, "last"),
        (Key::PageUp, "open"),
        (Key::PageDown, "last"),
        (Key::Text("l".into()), "last"),
    ] {
        let mut rt = runtime();
        rt.state.many = true;
        tap(&mut rt, "actions:trigger");
        assert_eq!(focused(&rt).as_deref(), Some("actions:menu"));
        key(&mut rt, entry);
        assert_eq!(focused(&rt), Some(format!("actions:item:{target}")));
        // Container tab_index(-1) keeps it out of Tab cycling inside the open menu.
        key(&mut rt, Key::Tab);
        assert_eq!(focused(&rt), Some(format!("actions:item:{target}")));
    }
    // Tab directly from the pointer-focused container enters the first item, not the container.
    let mut rt = runtime();
    rt.state.many = true;
    tap(&mut rt, "actions:trigger");
    assert_eq!(focused(&rt).as_deref(), Some("actions:menu"));
    key(&mut rt, Key::Tab);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
}
#[test]
fn selection_runs_after_actual_focus_return_and_captures_original_descriptor() {
    let mut rt = runtime();
    tap(&mut rt, "actions:trigger");
    key(&mut rt, Key::Down);
    key(&mut rt, Key::Enter);
    assert!(!rt.state.menu.is_open("actions"));
    assert_eq!(focused(&rt).as_deref(), Some("actions:trigger"));
    assert!(!rt.state.events.iter().any(|e| e.starts_with("select:")));
    rt.state.replacement = true;
    deliver(&mut rt);
    assert!(
        rt.state
            .events
            .contains(&"select:Some(\"actions:trigger\")".into())
    );
    assert!(!rt.state.events.contains(&"replacement".into()));
    assert_eq!(focused(&rt).as_deref(), Some("cancel"));
    deliver(&mut rt);
    let select = rt
        .state
        .events
        .iter()
        .position(|e| e.starts_with("select:"))
        .unwrap();
    let restored = rt
        .state
        .events
        .iter()
        .position(|e| e.starts_with("restored:"))
        .unwrap();
    assert!(select < restored);
    assert!(
        rt.state
            .events
            .contains(&"restored:Some(\"cancel\")".into())
    );
    // Advance past frame 0 of the dialog's entrance fade so its Cancel button is hittable.
    rt.frame(0.016);
    tap(&mut rt, "cancel");
    assert_eq!(focused(&rt).as_deref(), Some("actions:trigger"));
}
#[test]
fn immediate_action_keeps_gesture_and_precedes_close() {
    let mut rt = runtime();
    rt.state.gesture = true;
    tap(&mut rt, "actions:trigger");
    key(&mut rt, Key::Down);
    key(&mut rt, Key::Enter);
    let select = rt
        .state
        .events
        .iter()
        .position(|e| e.starts_with("select:"))
        .unwrap();
    let close = rt
        .state
        .events
        .iter()
        .position(|e| e == "open:false")
        .unwrap();
    assert!(select < close);
    assert_eq!(focused(&rt).as_deref(), Some("cancel"));
    deliver(&mut rt);
    assert!(rt.state.events.iter().any(|e| e.starts_with("restored:")));
}
#[test]
fn gesture_target_preserves_dialog_focus_but_moves_returned_trigger_focus() {
    for inline in [false, true] {
        let mut rt = runtime();
        rt.state.gesture = true;
        rt.state.focus_target = true;
        rt.state.inline_target = inline;
        tap(&mut rt, "actions:trigger");
        key(&mut rt, Key::Down);
        key(&mut rt, Key::Enter);
        deliver(&mut rt);
        deliver(&mut rt);
        let target = if inline { "accept" } else { "cancel" };
        assert_eq!(focused(&rt).as_deref(), Some(target));
        assert!(
            rt.state
                .events
                .contains(&format!("restored:Some({target:?})"))
        );
    }
}
#[test]
fn trigger_arrows_open_at_edges_and_keep_menu_navigation() {
    let mut rt = runtime();
    rt.update(|s, _| s.many = true);
    rt.frame(0.0);
    key(&mut rt, Key::Tab);
    key(&mut rt, Key::Up);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:last"));
    key(&mut rt, Key::Home);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
    key(&mut rt, Key::Text("l".into()));
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:last"));
    key(&mut rt, Key::Escape);
    deliver(&mut rt);
    key(&mut rt, Key::Down);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
    key(&mut rt, Key::Escape);
    deliver(&mut rt);
    key(&mut rt, Key::Enter);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
    key(&mut rt, Key::Escape);
    deliver(&mut rt);
    key(&mut rt, Key::Text(" ".into()));
    assert!(rt.state.menu.is_open("actions"));
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
    assert_eq!(
        rt.state.events.iter().filter(|e| *e == "open:true").count(),
        4
    );
}
#[test]
fn dropping_below_minimum_releases_hover_and_restores_closed() {
    let mut rt = runtime();
    tap(&mut rt, "actions:trigger");
    let (x, y) = rt.find("actions:item:open").unwrap();
    rt.pointer_move(x, y);
    rt.frame(0.0);
    rt.update(|s, tx| {
        s.hidden = true;
        sync(s, at, &descriptor(s), tx);
    });
    rt.frame(0.0);
    deliver(&mut rt);
    assert!(!rt.state.menu.is_open("actions"));
    assert!(rt.state.events.contains(&"leave".into()));
    assert!(rt.state.events.contains(&"restored:None".into()));
    assert!(!rt.state.events.contains(&"open:false".into()));
    rt.update(|s, tx| {
        s.hidden = false;
        sync(s, at, &descriptor(s), tx);
    });
    rt.frame(0.0);
    assert!(rt.find("actions:trigger").is_some());
    assert!(rt.find("actions:item:open").is_none());
}
#[test]
fn escape_and_outside_dismiss_with_hover_cleanup() {
    let mut rt = runtime();
    tap(&mut rt, "actions:trigger");
    let (x, y) = rt.find("actions:item:open").unwrap();
    rt.pointer_move(x, y);
    rt.frame(0.0);
    assert!(rt.state.events.contains(&"enter".into()));
    key(&mut rt, Key::Escape);
    deliver(&mut rt);
    assert!(!rt.state.menu.is_open("actions"));
    let leave = rt.state.events.iter().position(|e| e == "leave").unwrap();
    let close = rt
        .state
        .events
        .iter()
        .position(|e| e == "open:false")
        .unwrap();
    assert!(leave < close);
    tap(&mut rt, "actions:trigger");
    rt.pointer_down(450.0, 350.0);
    rt.pointer_up(450.0, 350.0);
    rt.frame(0.0);
    assert!(!rt.state.menu.is_open("actions"));
}
#[test]
fn disabled_checked_and_description_match_accessible_contract() {
    let mut rt = runtime();
    tap(&mut rt, "actions:trigger");
    let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    assert!(
        mirror.iter().any(|e| e["o"] == "menuitemcheckbox"
            && e["t"] == "Open"
            && e["c"] == "true"
            && e["d"] == "Details"),
        "{}",
        rt.a11y_json()
    );
    let elements = rt.elements();
    assert!(
        elements
            .iter()
            .find(|e| e.key.as_deref() == Some("actions:item:disabled"))
            .unwrap()
            .focusable
    );
    assert!(
        !elements
            .iter()
            .any(|e| e.text.as_deref() == Some("Details"))
    );
    tap(&mut rt, "actions:item:disabled");
    deliver(&mut rt);
    assert!(rt.state.menu.is_open("actions"));
    assert!(!rt.state.events.contains(&"disabled".into()));
}
#[test]
fn all_disabled_actions_remain_reachable_and_inert() {
    let mut rt = runtime();
    rt.update(|s, _| s.all_disabled = true);
    key(&mut rt, Key::Tab);
    key(&mut rt, Key::Enter);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:open"));
    key(&mut rt, Key::Down);
    assert_eq!(focused(&rt).as_deref(), Some("actions:item:disabled"));
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.focused && e.help.as_deref() == Some("Unavailable while busy"))
    );
    let mirror: serde_json::Value = serde_json::from_str(&rt.a11y_json()).unwrap();
    assert!(
        mirror
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["t"] == "Disabled" && e["d"] == "Unavailable while busy"),
        "{mirror}"
    );
    assert!(
        rt.accessibility_tree()
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Disabled") && node.is_disabled())
    );
    key(&mut rt, Key::Enter);
    key(&mut rt, Key::Text(" ".into()));
    deliver(&mut rt);
    assert!(rt.state.menu.is_open("actions"));
    assert_eq!(rt.state.events, ["open:true"]);
    key(&mut rt, Key::Escape);
    assert_eq!(focused(&rt).as_deref(), Some("actions:trigger"));
}
#[test]
fn removing_visible_owner_preserves_the_admitted_selection() {
    let mut rt = runtime();
    tap(&mut rt, "actions:trigger");
    key(&mut rt, Key::Down);
    key(&mut rt, Key::Enter);
    rt.update(|s, tx| {
        clear(s, at, "actions", tx);
        s.owner_removed = true;
    });
    rt.frame(0.0);
    deliver(&mut rt);
    deliver(&mut rt);
    assert!(rt.state.events.iter().any(|e| e.starts_with("select:")));
    assert!(rt.state.events.iter().any(|e| e.starts_with("restored:")));
}

#[test]
fn menu_trigger_exposes_haspopup_expanded_and_controls_in_native_and_web_a11y() {
    let mut rt = runtime();
    let closed_tree = rt.accessibility_json();
    fn find_node<'a>(
        node: &'a rune::rune_json::Value,
        key: &str,
    ) -> Option<&'a rune::rune_json::Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_node(child, key))
    }
    let closed_trigger = find_node(&closed_tree, "actions:trigger").expect("trigger");
    assert_eq!(closed_trigger["role"], "button");
    assert_eq!(closed_trigger["hasPopup"], "menu");
    assert!(
        closed_trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "collapsed")),
        "{closed_trigger}"
    );
    let closed_mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    assert!(
        closed_mirror
            .iter()
            .any(|e| e["t"] == "Actions" && e["hp"] == "menu" && e["x"] == false),
        "{}",
        rt.a11y_json()
    );

    tap(&mut rt, "actions:trigger");
    let open_tree = rt.accessibility_json();
    let open_trigger = find_node(&open_tree, "actions:trigger").expect("open trigger");
    assert_eq!(open_trigger["hasPopup"], "menu");
    assert!(
        open_trigger["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "expanded")),
        "{open_trigger}"
    );
    assert!(
        open_trigger["controls"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == "actions:menu")),
        "{open_trigger}"
    );
    let open_mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    assert!(
        open_mirror
            .iter()
            .any(|e| e["t"] == "Actions" && e["hp"] == "menu" && e["x"] == true),
        "{}",
        rt.a11y_json()
    );
}

#[test]
fn radio_item_exposes_menuitemradio_and_checked_state() {
    let mut rt = Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                let trigger = MenuTrigger::compact("Mode")
                    .build(true, Some("radio-menu"))
                    .key("radio-trigger");
                let mut active = Item::new("auto", "Auto", |_: &mut (), _| {});
                active.checked = Some(true);
                active.radio = true;
                let mut manual = Item::new("manual", "Manual", |_: &mut (), _| {});
                manual.checked = Some(false);
                manual.radio = true;
                let menu = surface(
                    "radio-menu".into(),
                    "Mode",
                    "radio-trigger",
                    SurfaceOptions::default(),
                    controlled_rows([active, manual], true),
                    |_: &mut (), _| {},
                );
                layout::with_overlays(rune::col().child(trigger), vec![menu])
            })
        },
        (400.0, 240.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);

    let mirror: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
    assert!(
        mirror
            .iter()
            .any(|e| e["o"] == "menuitemradio" && e["t"] == "Auto" && e["c"] == "true"),
        "{}",
        rt.a11y_json()
    );
    assert!(
        mirror
            .iter()
            .any(|e| e["o"] == "menuitemradio" && e["t"] == "Manual" && e["c"] == "false"),
        "{}",
        rt.a11y_json()
    );
}

#[test]
fn touch_surface_dismisses_on_escape_and_outside_tap_with_focus_return() {
    #[derive(Default)]
    struct TouchApp {
        open: bool,
        picked: usize,
    }

    let mut rt = Runtime::new(
        TouchApp {
            open: false,
            picked: 0,
        },
        |s, cx| {
            layout::render(cx, |_| {
                let trigger = MenuTrigger::compact("Actions")
                    .build(s.open, Some("touch-menu"))
                    .key("touch-trigger");
                let mut layers = Vec::new();
                if s.open {
                    let item = Item::new("run", "Run", |s: &mut TouchApp, _| {
                        s.picked += 1;
                        s.open = false;
                    });
                    layers.push(surface(
                        "touch-menu".into(),
                        "Actions",
                        "touch-trigger",
                        SurfaceOptions {
                            touch: true,
                            ..Default::default()
                        },
                        controlled_rows([item], true),
                        |s: &mut TouchApp, _| s.open = false,
                    ));
                }
                layout::with_overlays(
                    rune::col().w_full().h_full().padding(16.0).child(trigger),
                    layers,
                )
            })
        },
        (400.0, 240.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    rt.update(|_, tx| tx.focus("touch-trigger", true));
    rt.frame(0.016);
    rt.update(|s, _| s.open = true);
    rt.frame(0.032);

    // Escape via headless::escape_dismiss_tx dismisses touch surface and returns focus to trigger.
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.048);
    assert!(!rt.state.open, "Escape must dismiss touch action menu");
    let focused_key = rt
        .elements()
        .into_iter()
        .find(|e| e.focused)
        .and_then(|e| e.key);
    assert_eq!(focused_key.as_deref(), Some("touch-trigger"));

    // Reopen, then tap outside both surface and trigger to dismiss.
    rt.update(|s, _| s.open = true);
    rt.frame(0.016);
    assert!(rt.find("run").is_some());
    rt.pointer_down(360.0, 200.0);
    rt.pointer_up(360.0, 200.0);
    rt.frame(0.016);
    assert!(!rt.state.open, "outside press must dismiss touch menu");
    assert_eq!(rt.state.picked, 0);
}
