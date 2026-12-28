use rune::rune_a11y::{Node, Toggled};
use rune::rune_json::Value;

pub fn is_checked(node: &Node) -> bool {
    node.toggled() == Some(Toggled::True)
}

/// Depth-first search for the first accessibility node matching `key` (root before children).
pub fn find_node<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}
