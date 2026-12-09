use super::*;
use crate::icons::PLUS;
use rune::{Cx, Env, Runtime, col};

#[test]
fn intents_expose_only_their_own_accessible_state() {
    fn find<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
        if node["key"] == key {
            return Some(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|child| find(child, key))
    }

    const CASES: [(&str, ButtonIntent, Option<&str>); 7] = [
        ("command", ButtonIntent::Action, None),
        (
            "value",
            ButtonIntent::Toggle(ToggleKind::Value(true)),
            Some("checked"),
        ),
        (
            "favorite",
            ButtonIntent::Toggle(ToggleKind::Favorite(false)),
            Some("unchecked"),
        ),
        (
            "collapsed",
            ButtonIntent::Toggle(ToggleKind::Disclosure(false)),
            Some("collapsed"),
        ),
        (
            "expanded",
            ButtonIntent::Toggle(ToggleKind::Disclosure(true)),
            Some("expanded"),
        ),
        (
            "selected",
            ButtonIntent::Selection(SelectionRole::Option, true),
            Some("selected"),
        ),
        (
            "unselected",
            ButtonIntent::Selection(SelectionRole::Option, false),
            Some("unselected"),
        ),
    ];
    fn view(_: &(), _: &mut Cx<()>) -> El {
        col().children(CASES.iter().map(|&(key, intent, _)| {
            let mut button = IconButton::new(&PLUS, key, intent)
                .key(key)
                .on_press_tx(|_: &mut (), _| {});
            if intent == ButtonIntent::Action {
                button = button.accent_treatment(true);
            }
            button.build_for(true)
        }))
    }
    let mut rt = Runtime::new((), view, (240.0, 360.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    for (key, _, expected) in CASES {
        let node = find(&tree, key).unwrap_or_else(|| panic!("missing {key}: {tree}"));
        let states: Vec<_> = node["states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|state| state.as_str())
            .filter(|state| {
                matches!(
                    *state,
                    "checked" | "unchecked" | "collapsed" | "expanded" | "selected" | "unselected"
                )
            })
            .collect();
        assert_eq!(
            states,
            expected.into_iter().collect::<Vec<_>>(),
            "{key}: {node}"
        );
    }
}

fn icon_color(rt: &Runtime<()>, button_key: &str) -> Color {
    let elements = rt.elements();
    let parent = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(button_key))
        .unwrap_or_else(|| panic!("button {button_key} not found"));
    let prefix = format!("{}/", parent.path);
    elements
        .iter()
        .find(|el| el.key.as_deref() == Some("icon") && el.path.starts_with(&prefix))
        .and_then(|el| el.text_color)
        .unwrap_or_else(|| panic!("icon under {button_key} not found"))
}

fn center(rt: &Runtime<()>, key: &str) -> (f32, f32) {
    let elements = rt.elements();
    let [x, y, w, h] = elements
        .iter()
        .find(|el| el.key.as_deref() == Some(key))
        .unwrap()
        .visible;
    (x + w * 0.5, y + h * 0.5)
}

fn assert_color_eq(actual: Color, expected: Color, context: &str) {
    assert!(
        (actual.r - expected.r).abs() < 1e-4
            && (actual.g - expected.g).abs() < 1e-4
            && (actual.b - expected.b).abs() < 1e-4
            && (actual.a - expected.a).abs() < 1e-4,
        "{context}: expected {expected:?}, got {actual:?}"
    );
}

#[test]
fn action_toggle_and_danger_templates_follow_rollover_and_press_contract() {
    fn view(_: &(), _: &mut Cx<()>) -> El {
        col()
            .padding(8.0)
            .gap(8.0)
            .child(
                IconButton::action(&PLUS, "Action")
                    .key("btn-action")
                    .on_press_tx(|_: &mut (), _| {})
                    .build_for(true),
            )
            .child(
                IconButton::toggle(&PLUS, "Toggle off", false)
                    .key("btn-toggle-off")
                    .on_press_tx(|_: &mut (), _| {})
                    .build_for(true),
            )
            .child(
                IconButton::toggle(&PLUS, "Toggle on", true)
                    .key("btn-toggle-on")
                    .on_press_tx(|_: &mut (), _| {})
                    .build_for(true),
            )
            .child(
                IconButton::danger(&PLUS, "Delete")
                    .key("btn-danger")
                    .on_press_tx(|_: &mut (), _| {})
                    .build_for(true),
            )
            .child(
                row()
                    .key("hover-row")
                    .w(160.0)
                    .h(32.0)
                    .hover_group()
                    .child(rune::el().w(80.0).h(32.0))
                    .child(
                        IconButton::action(&PLUS, "Row action")
                            .key("btn-in-row")
                            .on_press_tx(|_: &mut (), _| {})
                            .build_for(true),
                    ),
            )
    }

    let k = kit(true);
    let mut rt = Runtime::new((), view, (240.0, 260.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // Rest colors
    assert_color_eq(icon_color(&rt, "btn-action"), k.c.icon_muted, "action rest");
    assert_color_eq(
        icon_color(&rt, "btn-toggle-off"),
        k.c.icon_muted,
        "toggle off rest",
    );
    assert_color_eq(
        icon_color(&rt, "btn-toggle-on"),
        k.c.icon_base,
        "toggle on rest",
    );
    assert_color_eq(icon_color(&rt, "btn-danger"), k.c.icon_muted, "danger rest");

    // Action hover + press -> icon_base
    let (ax, ay) = center(&rt, "btn-action");
    rt.pointer_move(ax, ay);
    rt.frame(0.3);
    assert_color_eq(icon_color(&rt, "btn-action"), k.c.icon_base, "action hover");
    rt.pointer_down(ax, ay);
    rt.frame(0.3);
    assert_color_eq(icon_color(&rt, "btn-action"), k.c.icon_base, "action press");
    rt.pointer_up(ax, ay);
    rt.frame(0.3);

    // Toggle off hover + press -> icon_accent
    let (tx, ty) = center(&rt, "btn-toggle-off");
    rt.pointer_move(tx, ty);
    rt.frame(0.3);
    assert_color_eq(
        icon_color(&rt, "btn-toggle-off"),
        k.c.icon_accent,
        "toggle off hover",
    );
    rt.pointer_down(tx, ty);
    rt.frame(0.3);
    assert_color_eq(
        icon_color(&rt, "btn-toggle-off"),
        k.c.icon_accent,
        "toggle off press",
    );
    rt.pointer_up(tx, ty);
    rt.frame(0.3);

    let (dx, dy) = center(&rt, "btn-danger");
    let [_, _, danger_ink] = crate::tokens::danger_icon_colors();
    rt.pointer_move(dx, dy);
    rt.frame(0.3);
    assert_color_eq(icon_color(&rt, "btn-danger"), danger_ink, "danger hover");
    // The hover/press overlay draws over an unchanged transparent fill.
    let danger = |rt: &Runtime<()>| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("btn-danger"))
            .unwrap()
    };
    let hovered = danger(&rt);
    assert!(hovered.hover > 0.0, "danger hover overlay applies");
    assert_color_eq(hovered.fill, Color::TRANSPARENT, "danger hover fill");
    rt.pointer_down(dx, dy);
    rt.frame(0.3);
    assert_color_eq(icon_color(&rt, "btn-danger"), danger_ink, "danger press");
    let pressed = danger(&rt);
    assert!(pressed.press > 0.0, "danger press overlay applies");
    assert_color_eq(pressed.fill, Color::TRANSPARENT, "danger press fill");
    rt.pointer_up(dx, dy);
    rt.frame(0.3);

    // Enclosing hover_group row must NOT light button icon when hovering row outside button
    let [rx, ry, _, rh] = rt
        .elements()
        .iter()
        .find(|el| el.key.as_deref() == Some("hover-row"))
        .unwrap()
        .visible;
    rt.pointer_move(rx + 10.0, ry + rh * 0.5);
    rt.frame(0.3);
    assert_color_eq(
        icon_color(&rt, "btn-in-row"),
        k.c.icon_muted,
        "row hover outside the button keeps the icon muted",
    );
    let (bx, by) = center(&rt, "btn-in-row");
    rt.pointer_move(bx, by);
    rt.frame(0.3);
    assert_color_eq(
        icon_color(&rt, "btn-in-row"),
        k.c.icon_base,
        "hovering the button itself inside a hover_group row lights its icon",
    );
}
