use rune::rune_json::Value;

/// Depth-first search for the first accessibility node matching `key` (root before children).
pub(crate) fn find_node<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    if node.get("key").and_then(Value::as_str) == Some(key) {
        return Some(node);
    }
    node.get("children")?
        .as_array()?
        .iter()
        .find_map(|child| find_node(child, key))
}
