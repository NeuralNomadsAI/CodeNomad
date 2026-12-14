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
