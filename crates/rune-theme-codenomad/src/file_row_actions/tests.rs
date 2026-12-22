use super::*;
use crate::action_menu;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime};

struct App {
    row: State,
    menus: action_menu::State<App>,
    actions: Rc<Actions<App>>,
    width: f32,
    events: Vec<&'static str>,
    row_clicks: usize,
}
fn at<'a>(s: &'a mut App, key: &str) -> Option<&'a mut State> {
    (key == "files").then_some(&mut s.row)
}
fn menu_at(s: &mut App) -> Option<&mut action_menu::State<App>> {
    Some(&mut s.menus)
}
fn actions() -> Rc<Actions<App>> {
    let mut pin = Item::new("pin", "Preview", |s: &mut App, _| s.events.push("pin"));
    pin.checked = Some(false);
    let open = Item::new("open", "Open", |s: &mut App, _| s.events.push("open"));
    let mut disabled = Item::new("disabled", "Disabled", |s: &mut App, _| {
        s.events.push("disabled")
    });
    disabled.disabled = true;
    Rc::new(Actions::new(Menu::new(
        "files",
        "Actions",
        vec![Rc::new(pin), Rc::new(open), Rc::new(disabled)],
    )))
}
fn update(s: &mut App, tx: &mut Tx) {
    let budget = Budget {
        available: s.width,
        required: 30.0 + natural_width(&s.actions),
    };
    sync(&mut s.row, &s.actions, s.menus.is_open("files"), budget, tx);
}
fn view_app(s: &App, cx: &mut Cx<App>) -> El {
    cx.web_focus();
    layout::render(cx, |_| {
        let (buttons, popup) = view(
            &s.row,
            at,
            &s.menus,
            menu_at,
            s.actions.clone(),
            Visibility {
                coarse_pointer: true,
                focus_within: false,
            },
            400.0,
        );
        rune_kit::root(
            rune::col().w_full().h_full().child(
                rune::row()
                    .key("row")
                    .role("treeitem")
                    .label("File")
                    .w(s.width)
                    .h(30.0)
                    .hover_group()
                    .on_press(|s: &mut App| s.row_clicks += 1)
                    .child(rune::text("File").grow(1.0))
                    .child(buttons),
            ),
            popup,
        )
    })
}
fn runtime(width: f32) -> Runtime<App> {
    let mut rt = Runtime::new(
        App {
            row: State::default(),
            menus: action_menu::State::default(),
            actions: actions(),
            width,
            events: vec![],
            row_clicks: 0,
        },
        view_app,
        (400.0, 180.0),
        Env::new(false, 1.0),
    );
    rt.update(update);
    rt.frame(0.0);
    rt
}
fn deliver(rt: &mut Runtime<App>) {
    rt.update(|s, tx| {
        action_menu::poll(s, menu_at, tx);
        update(s, tx)
    });
    rt.frame(0.0);
}
fn tap(rt: &mut Runtime<App>, key: &str) {
    let (x, y) = rt.find(key).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    deliver(rt)
}
fn focus(rt: &mut Runtime<App>, key: &str) {
    let key = key.to_owned();
    rt.update(move |_, tx| tx.focus(key, true));
    rt.frame(0.0);
    deliver(rt)
}
fn focused(rt: &Runtime<App>) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| !e.exiting && e.focused)
        .and_then(|e| e.key)
}
fn tab(rt: &mut Runtime<App>) {
    let ev = KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(0.0);
}
fn has_live_key(rt: &Runtime<App>, matches: impl Fn(&str) -> bool) -> bool {
    rt.elements()
        .iter()
        .any(|e| !e.exiting && e.key.as_deref().is_some_and(&matches))
}
fn a11y_node<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| a11y_node(child, key))
}

#[test]
fn compact_file_overflow_opens_with_only_an_unavailable_action() {
    let mut rt = runtime(50.0);
    rt.update(|s, tx| {
        let actions = actions();
        let disabled = actions
            .menu
            .items
            .iter()
            .find(|item| item.disabled)
            .unwrap()
            .clone();
        s.actions = Rc::new(Actions::new(Menu::new("files", "Actions", vec![disabled])));
        update(s, tx);
    });
    focus(&mut rt, "files:trigger");
    for key in [Key::Enter, Key::Enter] {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(0.0);
    }
    deliver(&mut rt);
    assert_eq!(focused(&rt).as_deref(), Some("files:item:disabled"));
    assert!(rt.state.menus.is_open("files"));
    assert!(rt.state.events.is_empty());
}

#[test]
fn enter_and_space_activate_independent_inline_buttons_once() {
    for (key, target, expected) in [
        (Key::Enter, "files:pinned:pin", "pin"),
        (Key::Text(" ".into()), "files:pinned:pin", "pin"),
        (Key::Enter, "files:inline:open", "open"),
    ] {
        let mut rt = runtime(220.0);
        focus(&mut rt, target);
        rt.key(KeyEvent {
            key: key.clone(),
            mods: Mods::default(),
        });
        rt.frame(0.0);
        rt.key_up(KeyEvent {
            key,
            mods: Mods::default(),
        });
        deliver(&mut rt);
        assert_eq!(rt.state.events, [expected], "{target}");
        assert_eq!(rt.state.row_clicks, 0);
    }
}

#[test]
fn false_toggle_is_pinned_and_action_strip_consumes_row_clicks() {
    let mut rt = runtime(220.0);
    assert!(
        !rt.state.row.compact(),
        "width={},required={}",
        rt.state.width,
        30.0 + natural_width(&rt.state.actions)
    );
    tap(&mut rt, "files:pinned:pin");
    assert_eq!(rt.state.events, ["pin"]);
    assert_eq!(rt.state.row_clicks, 0);
    let row = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("files:actions"))
        .unwrap();
    let pin = rt
        .elements()
        .into_iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some("files:pinned:pin"))
        .unwrap();
    rt.pointer_down(pin.rect[0] + pin.rect[2] + 1.0, row.rect[1] + 15.0);
    rt.pointer_up(pin.rect[0] + pin.rect[2] + 1.0, row.rect[1] + 15.0);
    rt.frame(0.0);
    assert_eq!(
        rt.state.row_clicks, 0,
        "Action group gaps consume the row activation"
    );
}
#[test]
fn focused_secondary_moves_to_trigger_and_back_while_pin_stays() {
    let mut rt = runtime(220.0);
    focus(&mut rt, "files:inline:open");
    rt.update(|s, tx| {
        s.width = 80.0;
        update(s, tx)
    });
    rt.frame(0.0);
    assert!(
        rt.state.row.compact(),
        "width={} rows={:?}",
        rt.state.width,
        rt.elements()
            .iter()
            .filter(|e| e.key.as_deref() == Some("row"))
            .map(|e| e.rect)
            .collect::<Vec<_>>()
    );
    assert_eq!(focused(&rt).as_deref(), Some("files:trigger"));
    rt.update(|s, tx| {
        s.width = 220.0;
        update(s, tx)
    });
    rt.frame(0.0);
    assert!(
        !rt.state.row.compact(),
        "width={},required={}",
        rt.state.width,
        30.0 + natural_width(&rt.state.actions)
    );
    assert_eq!(focused(&rt).as_deref(), Some("files:inline:open"));
    focus(&mut rt, "files:pinned:pin");
    rt.update(|s, tx| {
        s.width = 80.0;
        update(s, tx)
    });
    rt.frame(0.0);
    assert_eq!(focused(&rt).as_deref(), Some("files:pinned:pin"));
}
#[test]
fn compact_secondaries_are_unmounted_and_hidden_from_accessibility() {
    let mut rt = runtime(80.0);
    assert!(
        rt.state.row.compact(),
        "width={}, required={}",
        rt.state.width,
        30.0 + natural_width(&rt.state.actions)
    );
    let is_inline = |key: &str| key == "files:inline" || key.starts_with("files:inline:");
    assert!(!has_live_key(&rt, is_inline));
    assert!(rt.find("files:inline:open").is_none());
    assert!(has_live_key(&rt, |key| key == "files:trigger"));
    let compact_a11y = rt.accessibility_json();
    assert!(a11y_node(&compact_a11y, "files:inline:open").is_none());
    assert!(a11y_node(&compact_a11y, "files:inline:disabled").is_none());
    assert!(!compact_a11y.to_string().contains("\"name\":\"Open\""));
    assert_eq!(
        a11y_node(&compact_a11y, "files:trigger").unwrap()["name"],
        "Actions"
    );
    focus(&mut rt, "files:inline:open");
    assert_ne!(focused(&rt).as_deref(), Some("files:inline:open"));
    focus(&mut rt, "files:pinned:pin");
    tab(&mut rt);
    assert_eq!(focused(&rt).as_deref(), Some("files:trigger"));
    assert!(!rt.state.events.contains(&"open"));

    rt.update(|s, tx| {
        s.width = 220.0;
        update(s, tx)
    });
    rt.frame(0.0);
    assert!(!rt.state.row.compact());
    assert!(!has_live_key(&rt, |key| key == "files:trigger"));
    assert!(rt.find("files:trigger").is_none());
    assert!(
        rt.elements()
            .iter()
            .filter(|e| e.key.as_deref() == Some("files:trigger"))
            .all(|e| e.exiting && e.inert && !e.focusable)
    );
    assert!(has_live_key(&rt, |key| key == "files:inline:open"));
    let wide_a11y = rt.accessibility_json();
    assert!(a11y_node(&wide_a11y, "files:trigger").is_none());
    assert!(!wide_a11y.to_string().contains("\"name\":\"Actions\""));
    assert_eq!(
        a11y_node(&wide_a11y, "files:inline:open").unwrap()["name"],
        "Open"
    );
    focus(&mut rt, "files:trigger");
    assert_ne!(focused(&rt).as_deref(), Some("files:trigger"));
    focus(&mut rt, "files:pinned:pin");
    tab(&mut rt);
    assert_eq!(focused(&rt).as_deref(), Some("files:inline:open"));

    rt.update(|s, tx| {
        s.width = 80.0;
        update(s, tx)
    });
    rt.frame(0.0);
    assert!(rt.state.row.compact());
    assert!(!has_live_key(&rt, is_inline));
    assert!(rt.find("files:inline:open").is_none());
    assert!(
        rt.elements()
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(is_inline))
            .all(|e| e.exiting && e.inert && !e.focusable)
    );
    assert!(has_live_key(&rt, |key| key == "files:trigger"));
    let returned_a11y = rt.accessibility_json();
    assert!(a11y_node(&returned_a11y, "files:inline:open").is_none());
    assert!(!returned_a11y.to_string().contains("\"name\":\"Open\""));
    assert_eq!(
        a11y_node(&returned_a11y, "files:trigger").unwrap()["name"],
        "Actions"
    );
    focus(&mut rt, "files:inline:open");
    assert_ne!(focused(&rt).as_deref(), Some("files:inline:open"));
    focus(&mut rt, "files:pinned:pin");
    tab(&mut rt);
    assert_eq!(focused(&rt).as_deref(), Some("files:trigger"));
}
#[test]
fn menu_remains_open_on_resize_then_focus_returns_to_inline() {
    let mut rt = runtime(80.0);
    tap(&mut rt, "files:trigger");
    assert!(rt.state.menus.is_open("files"));
    focus(&mut rt, "files:item:open");
    rt.update(|s, tx| {
        s.width = 300.0;
        update(s, tx)
    });
    rt.frame(0.0);
    assert!(
        rt.state.row.compact(),
        "width={}, required={}",
        rt.state.width,
        30.0 + natural_width(&rt.state.actions)
    );
    assert!(rt.state.menus.is_open("files"));
    tap(&mut rt, "files:item:open");
    deliver(&mut rt);
    assert_eq!(rt.state.events, ["open"]);
    assert!(!rt.state.menus.is_open("files"));
    assert!(
        !rt.state.row.compact(),
        "width={},required={}",
        rt.state.width,
        30.0 + natural_width(&rt.state.actions)
    );
    assert_eq!(focused(&rt).as_deref(), Some("files:inline:open"));
}
#[test]
fn disabled_action_is_not_focusable_or_invoked() {
    let mut rt = runtime(220.0);
    tap(&mut rt, "files:inline:disabled");
    assert!(!rt.state.events.contains(&"disabled"));
    assert!(
        rt.elements()
            .iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some("files:inline:disabled"))
            .is_some_and(|e| !e.focusable)
    );
}
