use super::*;
use crate::icons::PLUS;
use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime, col};

fn find_a11y_node<'a>(
    node: &'a rune::rune_json::Value,
    key: &str,
) -> Option<&'a rune::rune_json::Value> {
    if node["key"] == key {
        return Some(node);
    }
    node["children"]
        .as_array()?
        .iter()
        .find_map(|child| find_a11y_node(child, key))
}

#[test]
fn intents_expose_only_their_own_accessible_state() {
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
        let node = find_a11y_node(&tree, key).unwrap_or_else(|| panic!("missing {key}: {tree}"));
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

#[test]
fn disabled_and_focusable_disabled_stay_inert_and_keep_semantics() {
    fn view(_: &usize, _: &mut Cx<usize>) -> El {
        col()
            .child(
                IconButton::action(&PLUS, "Plain")
                    .key("plain")
                    .disabled(true)
                    .disabled_opacity(0.35)
                    .on_press_tx(|hits: &mut usize, _| *hits += 1)
                    .build_for(true),
            )
            .child(
                IconButton::action(&PLUS, "Locked")
                    .key("locked")
                    .help("Locked reason")
                    .disabled(true)
                    .focusable_when_disabled(true)
                    .disabled_opacity(0.45)
                    .on_press_tx(|hits: &mut usize, _| *hits += 1)
                    .build_for(true),
            )
            .child(
                IconButton::toggle(&PLUS, "Muted", true)
                    .key("muted")
                    .disabled(true)
                    .on_press_tx(|hits: &mut usize, _| *hits += 1)
                    .build_for(true),
            )
    }
    let mut rt = Runtime::new(0_usize, view, (240.0, 160.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let els = rt.elements();
    let plain = els
        .iter()
        .find(|e| e.key.as_deref() == Some("plain"))
        .unwrap();
    let locked = els
        .iter()
        .find(|e| e.key.as_deref() == Some("locked"))
        .unwrap();
    assert!(!plain.focusable);
    assert!(locked.focusable);

    let a11y_tree = rt.accessibility_tree();
    for label in ["Plain", "Locked", "Muted"] {
        assert!(
            a11y_tree
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some(label) && node.is_disabled()),
            "missing disabled accessibility node for {label}"
        );
    }

    let json = rt.accessibility_json();
    let muted = find_a11y_node(&json, "muted").expect("muted node");
    assert!(
        muted["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|s| s == "checked")),
        "{muted}"
    );

    for key in ["plain", "locked", "muted"] {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
    }
    rt.update(|_, tx| tx.focus("locked", true));
    rt.frame(0.016);
    for key in [Key::Enter, Key::Text(" ".into())] {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(ev.clone());
        rt.key_up(ev);
    }
    rt.frame(0.016);
    assert_eq!(rt.state, 0);
}
