//! Outline view-tree construction, ARIA state formatting, and query filtering.
use super::{
    RawNode, RefTarget,
    format::{
        clip, is_decorative_role, is_field_role, is_interactive_role, is_name_from_contents,
        is_transparent_role, normalize, quote,
    },
};

#[derive(Clone, Debug)]
pub(super) struct ViewNode {
    pub(super) head: String,
    pub(super) tail: String,
    role: String,
    searchable: String,
    pub(super) identity: String,
    pub(super) target: RefTarget,
    pub(super) children: Vec<ViewNode>,
    pub(super) node_count: usize,
    pub(super) own: usize,
    pub(super) full: usize,
}

#[derive(Default)]
pub(super) struct BuildContext {
    name: String,
    from_contents: bool,
}

pub(super) fn build_views(node: &RawNode, context: &BuildContext) -> Vec<ViewNode> {
    let role = node.role.as_str();
    if matches!(
        role,
        "inline-text-box" | "list-marker" | "line-break" | "text-run"
    ) {
        return Vec::new();
    }

    let name = clip(&node.name);
    let value = clip(&node.value);
    if role == "text" {
        let normalized = normalize(&node.name);
        if normalized.is_empty()
            || (!context.name.is_empty()
                && (context.name == normalized
                    || (context.from_contents && context.name.contains(&normalized))))
        {
            return Vec::new();
        }
        let target = node.to_ref_target();
        return vec![ViewNode {
            head: format!("text {}", quote(&name)),
            tail: String::new(),
            role: "text".to_owned(),
            searchable: normalized,
            identity: node.identity.clone(),
            target,
            children: Vec::new(),
            node_count: 1,
            own: 0,
            full: 0,
        }];
    }

    let editable = is_field_role(role) || node.actions.iter().any(|action| action == "set-value");
    if is_transparent_role(role) && name.is_empty() && value.is_empty() && !editable {
        return node
            .children
            .iter()
            .flat_map(|child| build_views(child, context))
            .collect();
    }
    if is_decorative_role(role) && name.is_empty() {
        return Vec::new();
    }

    let field = is_field_role(role) || editable;
    let children = if field {
        Vec::new()
    } else {
        let child_ctx = BuildContext {
            name: normalize(&node.name),
            from_contents: is_name_from_contents(role),
        };
        node.children
            .iter()
            .flat_map(|child| build_views(child, &child_ctx))
            .collect()
    };

    let target = node.to_ref_target();
    if name.is_empty()
        && value.is_empty()
        && children.is_empty()
        && !target.focusable
        && !is_interactive_role(role)
    {
        return Vec::new();
    }

    let description = clip(&node.description);
    let mut tail = String::new();
    if !value.is_empty() && value != name {
        tail.push_str(&format!(" value={}", quote(&value)));
    }
    if !description.is_empty() && normalize(&description) != normalize(&name) {
        tail.push_str(&format!(" description={}", quote(&description)));
    }
    append_states(node, editable && !is_field_role(role), &mut tail);

    let head = if name.is_empty() {
        role.to_owned()
    } else {
        format!("{role} {}", quote(&name))
    };
    let searchable = normalize(&format!(
        "{} {} {}",
        node.name, node.value, node.description
    ));

    vec![ViewNode {
        head,
        tail,
        role: normalize(role),
        searchable,
        identity: node.identity.clone(),
        target,
        children,
        node_count: 1,
        own: 0,
        full: 0,
    }]
}

fn append_states(node: &RawNode, editable_flag: bool, tail: &mut String) {
    let checkable = matches!(
        node.role.as_str(),
        "checkbox" | "radio" | "switch" | "menuitemcheckbox" | "menuitemradio"
    );
    for state in &node.states {
        match state.as_str() {
            "checked" if checkable => tail.push_str(" checked"),
            "unchecked" if checkable => tail.push_str(" unchecked"),
            "mixed" if checkable => tail.push_str(" checked=mixed"),
            "checked" => tail.push_str(" pressed"),
            "mixed" => tail.push_str(" pressed=mixed"),
            "expanded" => tail.push_str(" expanded"),
            "collapsed" => tail.push_str(" collapsed"),
            "selected" => tail.push_str(" selected"),
            "disabled" => tail.push_str(" disabled"),
            "focused" => tail.push_str(" focused"),
            "required" => tail.push_str(" required"),
            "read-only" => tail.push_str(" readonly"),
            "multiselectable" => tail.push_str(" multiselectable"),
            "modal" => tail.push_str(" modal"),
            "invalid" => tail.push_str(" invalid"),
            _ => {}
        }
    }
    if editable_flag {
        tail.push_str(" editable");
    }
    if node.role == "heading"
        && let Some(level) = node.level
    {
        tail.push_str(&format!(" level={level}"));
    }
    if node.role == "link"
        && let Some(ref url) = node.url
    {
        tail.push_str(&format!(" url={}", quote(&clip(url))));
    }
}

pub(super) fn filter_view(mut item: ViewNode, query: &str) -> Vec<ViewNode> {
    if item.role == query || item.searchable.contains(query) {
        return vec![item];
    }
    let children: Vec<ViewNode> = item
        .children
        .into_iter()
        .flat_map(|child| filter_view(child, query))
        .collect();
    if children.is_empty() {
        Vec::new()
    } else {
        item.children = children;
        vec![item]
    }
}
