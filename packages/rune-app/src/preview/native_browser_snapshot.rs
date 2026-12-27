//! A bounded readout of the current native preview's accessibility tree.
use std::{
    collections::{HashMap, HashSet},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use serde_json::{Value, json};

const TREE_BYTES: usize = 8 * 1024 * 1024;
const MAX_NODES: usize = 20_000;

/// Host-issued refs never reuse a numeric node ID from a retired document. The second field
/// is the file input of the last chooser: hidden or detached, no tree lists it.
#[derive(Default)]
pub(super) struct Refs(HashMap<u64, u64>, Option<u64>);

impl Refs {
    /// The node's ref, kept across snapshots until the next pin or document.
    pub(super) fn pin(&mut self, node: u64) -> Option<String> {
        let reference = self.issue(node)?;
        self.1 = Some(node);
        Some(format!("e{reference}"))
    }

    fn issue(&mut self, node: u64) -> Option<u64> {
        static NEXT: OnceLock<Option<AtomicU64>> = OnceLock::new();
        let next = NEXT
            .get_or_init(|| {
                let nonce = codenomad_client::http::random_uuid_v4().ok()?;
                Some(AtomicU64::new(
                    u64::from_str_radix(&nonce[..8], 16).ok()? << 20,
                ))
            })
            .as_ref()?;
        Some(
            *self
                .0
                .entry(node)
                .or_insert_with(|| next.fetch_add(1, Ordering::Relaxed) + 1),
        )
    }

    pub(super) fn resolve(&self, reference: &str) -> Option<u64> {
        let wanted = reference
            .trim_start_matches('@')
            .strip_prefix('e')?
            .parse::<u64>()
            .ok()?;
        self.0
            .iter()
            .find_map(|(&node, &reference)| (reference == wanted).then_some(node))
    }
}

pub(super) fn receive(
    raw: &str,
    command: &Value,
    document: &mut super::native_browser_bridge::Document,
) -> Result<Value, String> {
    receive_at(raw, command, document, cfg!(target_os = "windows"))
}

fn receive_at(
    raw: &str,
    command: &Value,
    document: &mut super::native_browser_bridge::Document,
    cdp: bool,
) -> Result<Value, String> {
    let unavailable = || String::from("The native preview accessibility tree is unavailable");
    if raw.len() > TREE_BYTES {
        return Err("The native preview accessibility tree is too large".into());
    }
    let tree: Value = serde_json::from_str(&document.text(raw)).map_err(|_| unavailable())?;
    if !cdp {
        let token = tree["document"]
            .as_str()
            .filter(|token| !token.is_empty() && token.len() <= 128)
            .ok_or_else(unavailable)?;
        match document.read_token.replace(token.to_owned()) {
            Some(previous) if previous != token => {
                document.revision += 1;
                document.refs = Refs::default();
                return Err("The browser document changed; take a new snapshot".into());
            }
            None if command["ref"].is_string() => {
                return Err("Unknown or stale ref in this preview".into());
            }
            _ => {}
        }
    }
    render(&tree, command, &document.url, cdp, &mut document.refs)
}

fn render(
    tree: &Value,
    command: &Value,
    url: &str,
    cdp: bool,
    refs: &mut Refs,
) -> Result<Value, String> {
    let unavailable = || String::from("The native preview accessibility tree is unavailable");
    let nodes = if cdp {
        &tree["nodes"]
    } else {
        &tree["result"]["nodes"]
    };
    let nodes = nodes
        .as_array()
        .filter(|nodes| nodes.len() <= MAX_NODES)
        .ok_or_else(unavailable)?;
    let (id, children, ref_id) = if cdp {
        ("nodeId", "childIds", "backendDOMNodeId")
    } else {
        ("id", "children", "node")
    };
    let live: HashSet<_> = nodes
        .iter()
        .filter_map(|node| node[ref_id].as_u64())
        .collect();
    let pinned = refs.1;
    refs.0
        .retain(|node, _| live.contains(node) || pinned == Some(*node));
    let by_id: HashMap<_, _> = nodes
        .iter()
        .filter_map(|node| Some((node[id].as_str()?, node)))
        .collect();
    let subordinates: HashSet<_> = nodes
        .iter()
        .filter_map(|node| node[children].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let query = command["query"].as_str().map(str::to_lowercase);
    let mut budget = command["budget"]
        .as_u64()
        .unwrap_or(20_000)
        .clamp(128, 100_000) as usize;
    let mut roots: Vec<_> = nodes
        .iter()
        .filter(|node| {
            node[id]
                .as_str()
                .is_some_and(|id| !subordinates.contains(id))
        })
        .collect();
    if let Some(raw) = command["ref"].as_str() {
        let wanted = refs.resolve(raw);
        let root = nodes
            .iter()
            .find(|node| {
                wanted.is_some() && node[ref_id].as_u64() == wanted && node["ignored"] != true
            })
            .ok_or("Unknown or stale ref in this preview")?;
        roots = vec![root];
    }
    let mut pending: Vec<_> = roots
        .into_iter()
        .rev()
        .map(|node| (node, 0_usize))
        .collect();
    let mut visited = HashSet::new();
    let mut output = String::new();
    let mut collapsed = false;
    while let Some((node, depth)) = pending.pop() {
        if !node[id].as_str().is_some_and(|id| visited.insert(id)) {
            continue;
        }
        let text = |attribute: &str| {
            let raw = &node[attribute];
            if cdp {
                raw["value"].as_str().unwrap_or("")
            } else {
                raw.as_str().unwrap_or("")
            }
        };
        let role = text("role");
        let name = text("name");
        // CDP may expose form values separately from their accessible names.
        // WebKit's shared reader already masks password values.
        let value = if cdp { "" } else { text("value") };
        let states = render_states(node, role, cdp);
        let interactive = matches!(
            role,
            "button"
                | "link"
                | "textbox"
                | "searchbox"
                | "combobox"
                | "checkbox"
                | "radio"
                | "switch"
                | "slider"
                | "spinbutton"
                | "tab"
                | "menuitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "option"
                | "treeitem"
                | "listbox"
        );
        let visible = node["ignored"] != true
            && !matches!(
                role,
                "" | "none" | "generic" | "presentation" | "InlineTextBox"
            )
            && (!name.is_empty()
                || !value.is_empty()
                || interactive
                || !matches!(role, "StaticText" | "paragraph" | "text"));
        let matches = query.as_ref().is_none_or(|query| {
            [role, name, value]
                .iter()
                .any(|text| text.to_lowercase().contains(query))
        });
        if visible && matches {
            let quote = |text: &str| json!(text.chars().take(120).collect::<String>());
            let mut line = format!(
                "{}- {}",
                "  ".repeat(depth.min(24)),
                role.chars().take(80).collect::<String>()
            );
            if !name.is_empty() {
                line.push_str(&format!(" {}", quote(name)));
            }
            if let Some(reference) = node[ref_id].as_u64().and_then(|node| refs.issue(node)) {
                line.push_str(&format!(" [e{reference}]"));
            }
            if !value.is_empty() {
                line.push_str(&format!(" value={}", quote(value)));
            }
            if !states.is_empty() {
                line.push_str(&states);
            }
            let units = line.encode_utf16().count() + 1;
            if units > budget {
                collapsed = true;
                break;
            }
            output.push_str(&line);
            output.push('\n');
            budget -= units;
        }
        if let Some(branch) = node[children].as_array() {
            pending.extend(branch.iter().rev().filter_map(|item| {
                by_id
                    .get(item.as_str()?)
                    .map(|node| (*node, depth + usize::from(visible)))
            }));
        }
    }
    Ok(json!({"snapshot":output.trim_end(), "collapsed":collapsed, "url":url}))
}

fn render_states(node: &Value, role: &str, cdp: bool) -> String {
    let Some(properties) = node["properties"].as_array() else {
        return String::new();
    };
    let get = |wanted: &str| -> Option<&Value> {
        properties.iter().find_map(|prop| {
            if prop["name"].as_str() != Some(wanted) {
                return None;
            }
            if cdp {
                prop["value"].get("value")
            } else {
                prop.get("value")
            }
        })
    };
    let is_true =
        |value: Option<&Value>| value.is_some_and(|v| v == true || v.as_str() == Some("true"));
    let mut out = String::new();
    if matches!(
        role,
        "checkbox" | "radio" | "switch" | "menuitemcheckbox" | "menuitemradio"
    ) && let Some(checked) = get("checked")
    {
        if checked == true || checked.as_str() == Some("true") {
            out.push_str(" checked");
        } else if checked.as_str() == Some("mixed") {
            out.push_str(" checked=mixed");
        } else {
            out.push_str(" unchecked");
        }
    }
    if let Some(pressed) = get("pressed") {
        if pressed == true || pressed.as_str() == Some("true") {
            out.push_str(" pressed");
        } else if pressed.as_str() == Some("mixed") {
            out.push_str(" pressed=mixed");
        }
    }
    if let Some(expanded) = get("expanded") {
        if expanded == true || expanded.as_str() == Some("true") {
            out.push_str(" expanded");
        } else {
            out.push_str(" collapsed");
        }
    }
    if is_true(get("selected")) {
        out.push_str(" selected");
    }
    for state in [
        "disabled",
        "focused",
        "required",
        "readonly",
        "multiselectable",
        "modal",
        "busy",
    ] {
        if is_true(get(state)) {
            out.push(' ');
            out.push_str(state);
        }
    }
    if get("invalid")
        .and_then(Value::as_str)
        .is_some_and(|v| v != "false")
    {
        out.push_str(" invalid");
    }
    if !matches!(
        role,
        "textbox" | "searchbox" | "spinbutton" | "Date" | "DateTime" | "InputTime"
    ) && get("editable")
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty())
    {
        out.push_str(" editable");
    }
    if role == "heading"
        && let Some(level) = get("level").and_then(Value::as_u64)
    {
        out.push_str(&format!(" level={level}"));
    }
    if role == "link"
        && let Some(url) = get("url").and_then(Value::as_str).filter(|u| !u.is_empty())
    {
        let clipped: String = url.chars().take(120).collect();
        out.push_str(&format!(" url={}", json!(clipped)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_reads_visible_labels_and_scopes_an_exact_ref() {
        let doc = json!({"nodes":[
            {"nodeId":"1", "role":{"value":"RootWebArea"}, "childIds":["2","3"]},
            {"nodeId":"2", "backendDOMNodeId":41, "role":{"value":"button"}, "name":{"value":"Increment"}},
            {"nodeId":"3", "backendDOMNodeId":42, "role":{"value":"textbox"}, "name":{"value":"Name"}, "value":{"value":"unpublished"}},
        ]});
        let mut refs = Refs::default();
        let result = render(&doc, &json!({}), "https://example.test/", true, &mut refs).unwrap();
        let text = result["snapshot"].as_str().unwrap();
        assert!(text.contains(r#"button "Increment" [e"#));
        assert!(!text.contains("unpublished"));
        let id = format!("e{}", refs.0[&41]);
        let scoped = render(
            &doc,
            &json!({"ref":id}),
            "https://example.test/",
            true,
            &mut refs,
        )
        .unwrap();
        assert_eq!(
            scoped["snapshot"],
            format!(r#"- button "Increment" [{id}]"#)
        );
    }

    #[test]
    fn a_file_chooser_ref_survives_snapshots_until_navigation() {
        let mut document = super::super::native_browser_bridge::Document::default();
        let reference = document.refs.pin(7).unwrap();
        let tree = json!({"nodes":[{"nodeId":"1", "role":{"value":"RootWebArea"}}]}).to_string();
        receive_at(&tree, &json!({}), &mut document, true).unwrap();
        assert_eq!(document.refs.resolve(&reference), Some(7));
        let url = "https://example.test/".into();
        document.observe(&super::super::WebViewEvent::NavigationStarting(url));
        assert_eq!(document.refs.resolve(&reference), None);
    }

    #[test]
    fn replaced_webkit_document_cannot_reuse_old_numeric_refs() {
        let mut document = super::super::native_browser_bridge::Document::default();
        let tree = |token, name| {
            json!({"document":token,"result":{"nodes":[
                {"id":"1","node":1,"role":"button","name":name}
            ]}})
            .to_string()
        };
        let first = receive_at(&tree("old", "First"), &json!({}), &mut document, false).unwrap();
        let old = format!("e{}", document.refs.0[&1]);
        assert!(first["snapshot"].as_str().unwrap().contains(&old));
        let error = receive_at(
            &tree("new", "Second"),
            &json!({"ref":old}),
            &mut document,
            false,
        )
        .unwrap_err();
        assert!(error.contains("document changed"));
        assert_eq!(document.revision, 1);
        let retry = || json!({"ref":old});
        assert!(receive_at(&tree("new", "Second"), &retry(), &mut document, false).is_err());
        let next = receive_at(&tree("new", "Second"), &json!({}), &mut document, false).unwrap();
        assert!(!next["snapshot"].as_str().unwrap().contains(&old));
        assert!(receive_at(&tree("new", "Second"), &retry(), &mut document, false).is_err());
    }

    #[test]
    fn snapshot_renders_checked_disabled_and_selected_states_and_resolves_at_refs() {
        let doc = json!({"nodes":[
            {"nodeId":"1", "role":{"value":"RootWebArea"}, "childIds":["2","3","4"]},
            {"nodeId":"2", "backendDOMNodeId":51, "role":{"value":"checkbox"}, "name":{"value":"Agree"},
             "properties":[{"name":"checked","value":{"value":"true"}}]},
            {"nodeId":"3", "backendDOMNodeId":52, "role":{"value":"radio"}, "name":{"value":"Choice B"},
             "properties":[{"name":"checked","value":{"value":"false"}},{"name":"disabled","value":{"value":true}}]},
            {"nodeId":"4", "backendDOMNodeId":53, "role":{"value":"option"}, "name":{"value":"US"},
             "properties":[{"name":"selected","value":{"value":true}}]}
        ]});
        let mut refs = Refs::default();
        let result = render(&doc, &json!({}), "https://example.test/", true, &mut refs).unwrap();
        let text = result["snapshot"].as_str().unwrap();
        let id = format!("e{}", refs.0[&51]);
        assert!(
            text.contains(&format!(r#"- checkbox "Agree" [{id}] checked"#)),
            "{text}"
        );
        assert!(text.contains("unchecked disabled"), "{text}");
        assert!(text.contains("selected"), "{text}");
        assert_eq!(refs.resolve(&format!("@{id}")), Some(51));
    }
}
