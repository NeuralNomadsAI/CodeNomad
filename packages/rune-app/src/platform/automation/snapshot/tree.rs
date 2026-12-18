//! Accessibility tree parsing and lookup queries over captured Rune snapshots.
use super::{
    CapturedTree, RawNode, RefTarget,
    format::{clean_text, clip, is_field_role, is_interactive_role, normalize, quote},
};
use rune::rune_json::Value;
use rune_theme_codenomad::automation::canonical_role;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
};

impl CapturedTree {
    pub(crate) fn from_accessibility_json(value: &Value) -> Option<Self> {
        let mut key_counts = HashMap::new();
        count_keys(value, &mut key_counts);
        let root = RawNode::parse(value, &[], None, false, &key_counts, None)?;
        let mut text_parts = Vec::new();
        root.collect_searchable_text(&mut text_parts);
        let normalized_text = normalize(&text_parts.join(" "));
        Some(Self {
            root,
            normalized_text,
        })
    }

    /// Find the nearest unambiguous scrollable node with a key (preferring one with `max_y > 0`).
    pub(crate) fn first_scrollable_key(&self) -> Option<(String, [f32; 3])> {
        self.root.first_scrollable_key()
    }

    /// Centre point `[x, y]` of the first scrollable container (preferring one with `max_y > 0`),
    /// used when `scroll` omits `ref`.
    pub(crate) fn first_scrollable_center(&self) -> Option<[f32; 2]> {
        self.root.first_scrollable_center()
    }

    /// Find the listbox (or menu) owned by a select/combobox trigger, or the topmost open modal
    /// listbox when `controls` is absent.
    pub(crate) fn find_select_listbox(&self, trigger: &RefTarget) -> Option<&RawNode> {
        if trigger.role == "listbox" {
            return self.root.find_by_identity(&trigger.identity);
        }
        for control_key in &trigger.controls {
            if let Some(node) = self.root.find_by_key(control_key)
                && matches!(node.role.as_str(), "listbox" | "menu")
            {
                return Some(node);
            }
        }
        let mut listboxes = Vec::new();
        self.root.collect_listboxes(&mut listboxes);
        listboxes
            .iter()
            .rev()
            .copied()
            .find(|node| node.in_modal)
            .or_else(|| listboxes.last().copied())
    }

    pub(crate) fn contains_text(&self, needle: &str) -> bool {
        let normalized = normalize(needle);
        !normalized.is_empty() && self.normalized_text.contains(&normalized)
    }

    pub(crate) fn contains_identity(&self, identity: &str) -> bool {
        self.root.find_by_identity(identity).is_some()
    }

    pub(crate) fn resolve_ref_target(&self, ref_id: &str, identity: &str) -> Option<RefTarget> {
        let mut target = self.root.find_by_identity(identity)?.to_ref_target();
        target.ref_id = ref_id.to_owned();
        Some(target)
    }

    pub(crate) fn focused_key(&self) -> Option<String> {
        let node = self.root.focused_node()?;
        if node
            .identity
            .starts_with(rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX)
        {
            return Some(node.identity.clone());
        }
        node.key.clone()
    }

    pub(crate) fn describe_focused(&self) -> Option<String> {
        let node = self.root.focused_node()?;
        Some(if !node.name.is_empty() {
            format!("{} {}", node.role, quote(&clip(&node.name)))
        } else if let Some(ref key) = node.key {
            format!("{} {}", node.role, quote(&clip(key)))
        } else {
            node.role.clone()
        })
    }
}

fn count_keys(value: &Value, counts: &mut HashMap<String, usize>) {
    if !value.is_object() {
        return;
    }
    if let Some(key) = value
        .get("key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        *counts.entry(key.to_owned()).or_insert(0) += 1;
    }
    if let Some(list) = value.get("children").and_then(Value::as_array) {
        for child in list {
            count_keys(child, counts);
        }
    }
}

impl RawNode {
    fn parse(
        value: &Value,
        path: &[usize],
        inherited_scroller: Option<(String, [f32; 3], bool)>,
        inherited_modal: bool,
        key_counts: &HashMap<String, usize>,
        parent_key: Option<&str>,
    ) -> Option<Self> {
        if !value.is_object() {
            return None;
        }
        let raw_role = value.get("role")?.as_str()?;
        let role = canonical_role(raw_role).to_owned();
        let key = value
            .get("key")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let key_ambiguous = key
            .as_deref()
            .is_some_and(|k| key_counts.get(k).copied().unwrap_or(0) > 1);
        // Only the Status disclosure button borrows its header's key for focus.
        let section_header = parent_key.filter(|parent| {
            role == "button"
                && key.as_deref() == Some("trigger")
                && parent.starts_with("status-section-header-")
                && key_counts.get(*parent) == Some(&1)
        });
        let name = clean_text(value.get("name"));
        let identity = if let Some(header) = section_header {
            format!(
                "{}{header}",
                rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX
            )
        } else if let Some(ref k) = key
            && !key_ambiguous
        {
            format!("key:{}:{role}:{k}", role.len())
        } else {
            let mut path_id = String::from(if key.is_some() { "dup:" } else { "path:" });
            for (index, segment) in path.iter().enumerate() {
                if index > 0 {
                    path_id.push('/');
                }
                path_id.push_str(&segment.to_string());
            }
            if let Some(ref k) = key {
                path_id.push(':');
                path_id.push_str(k);
            }
            // A path identifies a slot. Bind it to the full accessible name, without
            // duplicating potentially long text or tying a field to its mutable value.
            let mut witness = DefaultHasher::new();
            name.hash(&mut witness);
            format!("{path_id}:{role}:{:x}", witness.finish())
        };
        let val = clean_text(value.get("value"));
        let description = clean_text(value.get("description"));
        let url = value
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let level = value.get("level").and_then(Value::as_u64);
        let states = string_list(value.get("states"));
        let actions = string_list(value.get("actions"));
        let controls = string_list(value.get("controls"));
        let in_modal = inherited_modal || states.iter().any(|state| state == "modal");
        let scroll = parse_f32_3(value.get("scroll"));
        let bounds = parse_f32_4(value.get("bounds"));

        let next_scroller = match (&key, scroll) {
            (Some(k), Some(sc)) => Some((k.clone(), sc, key_ambiguous)),
            _ => inherited_scroller.clone(),
        };

        let mut children = Vec::new();
        if let Some(list) = value.get("children").and_then(Value::as_array) {
            let mut child_path = path.to_vec();
            for (index, child) in list.iter().enumerate() {
                child_path.push(index);
                if let Some(parsed) = RawNode::parse(
                    child,
                    &child_path,
                    next_scroller.clone(),
                    in_modal,
                    key_counts,
                    key.as_deref(),
                ) {
                    children.push(parsed);
                }
                child_path.pop();
            }
        }

        Some(Self {
            identity,
            role,
            key,
            key_ambiguous,
            name,
            value: val,
            description,
            url,
            level,
            states,
            actions,
            controls,
            in_modal,
            scroll,
            scroll_ancestor_key: inherited_scroller,
            bounds,
            children,
        })
    }

    pub(in super::super) fn find_by_identity(&self, identity: &str) -> Option<&RawNode> {
        if self.identity == identity {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.find_by_identity(identity) {
                return Some(found);
            }
        }
        None
    }

    fn find_by_key(&self, key: &str) -> Option<&RawNode> {
        if self.key.as_deref() == Some(key) {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.find_by_key(key) {
                return Some(found);
            }
        }
        None
    }

    fn collect_listboxes<'a>(&'a self, out: &mut Vec<&'a RawNode>) {
        if matches!(self.role.as_str(), "listbox" | "menu") {
            out.push(self);
        }
        for child in &self.children {
            child.collect_listboxes(out);
        }
    }

    pub(crate) fn collect_options(&self, out: &mut Vec<RefTarget>) {
        if matches!(
            self.role.as_str(),
            "option" | "menuitem" | "menuitemradio" | "menuitemcheckbox"
        ) {
            let mut target = self.to_ref_target();
            if target.ref_id.is_empty() {
                target.ref_id = if !target.name.is_empty() {
                    format!("option {}", quote(&target.name))
                } else {
                    target.role.clone()
                };
            }
            out.push(target);
            return;
        }
        for child in &self.children {
            child.collect_options(out);
        }
    }

    fn first_scrollable_center(&self) -> Option<[f32; 2]> {
        self.first_scrollable_center_matching(|[_, _, max_y]| max_y > 0.0)
            .or_else(|| self.first_scrollable_center_matching(|_| true))
    }

    fn first_scrollable_center_matching(
        &self,
        pred: impl Fn([f32; 3]) -> bool + Copy,
    ) -> Option<[f32; 2]> {
        if let (Some(scroll), Some([x, y, w, h])) = (self.scroll, self.bounds)
            && pred(scroll)
            && w > 0.0
            && h > 0.0
        {
            return Some([x + w * 0.5, y + h * 0.5]);
        }
        for child in &self.children {
            if let Some(found) = child.first_scrollable_center_matching(pred) {
                return Some(found);
            }
        }
        None
    }

    fn first_scrollable_key(&self) -> Option<(String, [f32; 3])> {
        self.first_scrollable_key_matching(|[_, _, max_y]| max_y > 0.0)
            .or_else(|| self.first_scrollable_key_matching(|_| true))
    }

    fn first_scrollable_key_matching(
        &self,
        pred: impl Fn([f32; 3]) -> bool + Copy,
    ) -> Option<(String, [f32; 3])> {
        if !self.key_ambiguous
            && let (Some(key), Some(scroll)) = (&self.key, self.scroll)
            && pred(scroll)
        {
            return Some((key.clone(), scroll));
        }
        for child in &self.children {
            if let Some(found) = child.first_scrollable_key_matching(pred) {
                return Some(found);
            }
        }
        None
    }

    pub(in super::super) fn focused_node(&self) -> Option<&RawNode> {
        if self.states.iter().any(|state| state == "focused") {
            return Some(self);
        }
        self.children.iter().find_map(Self::focused_node)
    }

    fn collect_searchable_text(&self, out: &mut Vec<String>) {
        if !self.name.is_empty() {
            out.push(self.name.clone());
        }
        if !self.value.is_empty() && self.value != self.name {
            out.push(self.value.clone());
        }
        if !self.description.is_empty() {
            out.push(self.description.clone());
        }
        for child in &self.children {
            child.collect_searchable_text(out);
        }
    }

    pub(super) fn to_ref_target(&self) -> RefTarget {
        let editable =
            is_field_role(&self.role) || self.actions.iter().any(|action| action == "set-value");
        let focusable = editable
            || is_interactive_role(&self.role)
            || self.actions.iter().any(|action| action == "focus")
            || self.states.iter().any(|state| state == "focused");
        let disabled = self.states.iter().any(|state| state == "disabled");
        let read_only = self.states.iter().any(|state| state == "read-only");
        let expanded = if self.states.iter().any(|state| state == "expanded") {
            Some(true)
        } else if self.states.iter().any(|state| state == "collapsed") {
            Some(false)
        } else {
            None
        };
        let multiselectable = self.states.iter().any(|state| state == "multiselectable");
        RefTarget {
            ref_id: String::new(),
            identity: self.identity.clone(),
            key: self.key.clone(),
            key_ambiguous: self.key_ambiguous,
            role: self.role.clone(),
            name: self.name.clone(),
            value: self.value.clone(),
            focusable,
            editable,
            disabled,
            read_only,
            expanded,
            multiselectable,
            in_modal: self.in_modal,
            controls: self.controls.clone(),
            scroll: self.scroll,
            scroll_ancestor_key: self.scroll_ancestor_key.clone(),
            bounds: self.bounds,
        }
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_f32_3(value: Option<&Value>) -> Option<[f32; 3]> {
    let items = value?.as_array()?;
    if items.len() < 3 {
        return None;
    }
    Some([
        items[0].as_f64()? as f32,
        items[1].as_f64()? as f32,
        items[2].as_f64()? as f32,
    ])
}

fn parse_f32_4(value: Option<&Value>) -> Option<[f32; 4]> {
    let items = value?.as_array()?;
    if items.len() < 4 {
        return None;
    }
    Some([
        items[0].as_f64()? as f32,
        items[1].as_f64()? as f32,
        items[2].as_f64()? as f32,
        items[3].as_f64()? as f32,
    ])
}
