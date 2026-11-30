//! Accessibility outline rendering, ref assignment, and budget collapsing matching
//! `packages/server/src/automation/page/snapshot.ts`.
use serde_json::Value;
use std::collections::HashMap;

pub(crate) const DEFAULT_SNAPSHOT_BUDGET: usize = 32_000;
const STRING_LIMIT: usize = 120;
const REF_COST: usize = 10;

/// Metadata retained per issued ref inside the active document.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RefTarget {
    pub(crate) ref_id: String,
    pub(crate) identity: String,
    pub(crate) key: Option<String>,
    pub(crate) key_ambiguous: bool,
    pub(crate) role: String,
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) focusable: bool,
    pub(crate) editable: bool,
    pub(crate) disabled: bool,
    pub(crate) read_only: bool,
    pub(crate) expanded: Option<bool>,
    pub(crate) multiselectable: bool,
    pub(crate) in_modal: bool,
    pub(crate) controls: Vec<String>,
    pub(crate) scroll: Option<[f32; 3]>,
    pub(crate) scroll_ancestor_key: Option<(String, [f32; 3], bool)>,
    pub(crate) bounds: Option<[f32; 4]>,
}

/// Stable per-document mapping between element identities and refs.
#[derive(Default)]
pub(crate) struct RefStore {
    namespace: String,
    next_id: u64,
    identity_to_ref: HashMap<String, String>,
    targets: HashMap<String, RefTarget>,
}

impl RefStore {
    pub(crate) fn reset(&mut self, document_id: &str) {
        self.clear();
        self.namespace = format!("-{document_id}");
        self.next_id = 0;
    }

    pub(crate) fn clear(&mut self) {
        self.identity_to_ref.clear();
        self.targets.clear();
    }

    pub(crate) fn get(&self, ref_id: &str) -> Option<&RefTarget> {
        self.targets.get(ref_id)
    }

    pub(crate) fn retain_live(&mut self, tree: &CapturedTree) {
        self.identity_to_ref
            .retain(|identity, _| tree.contains_identity(identity));
        self.targets
            .retain(|_, target| tree.contains_identity(&target.identity));
    }

    fn issue(&mut self, identity: &str, mut target: RefTarget) -> String {
        let ref_id = if let Some(existing) = self.identity_to_ref.get(identity) {
            existing.clone()
        } else {
            self.next_id += 1;
            let assigned = format!("e{}{}", self.next_id, self.namespace);
            self.identity_to_ref
                .insert(identity.to_owned(), assigned.clone());
            assigned
        };
        target.ref_id = ref_id.clone();
        self.targets.insert(ref_id.clone(), target);
        ref_id
    }
}

/// Parsed snapshot of one drawn Rune accessibility tree.
#[derive(Clone, Debug)]
pub(crate) struct CapturedTree {
    pub(crate) root: RawNode,
    pub(crate) normalized_text: String,
}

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
        self.root.focused_key()
    }

    pub(crate) fn describe_focused(&self) -> Option<String> {
        self.root.describe_focused()
    }
}

fn count_keys(value: &Value, counts: &mut HashMap<String, usize>) {
    let Some(obj) = value.as_object() else {
        return;
    };
    if let Some(key) = obj
        .get("key")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        *counts.entry(key.to_owned()).or_insert(0) += 1;
    }
    if let Some(list) = obj.get("children").and_then(Value::as_array) {
        for child in list {
            count_keys(child, counts);
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RawNode {
    pub(crate) identity: String,
    pub(crate) role: String,
    pub(crate) key: Option<String>,
    pub(crate) key_ambiguous: bool,
    pub(crate) name: String,
    pub(crate) value: String,
    pub(crate) description: String,
    pub(crate) url: Option<String>,
    pub(crate) level: Option<u64>,
    pub(crate) states: Vec<String>,
    pub(crate) actions: Vec<String>,
    pub(crate) controls: Vec<String>,
    pub(crate) in_modal: bool,
    pub(crate) scroll: Option<[f32; 3]>,
    pub(crate) scroll_ancestor_key: Option<(String, [f32; 3], bool)>,
    pub(crate) bounds: Option<[f32; 4]>,
    pub(crate) children: Vec<RawNode>,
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
        let obj = value.as_object()?;
        let raw_role = obj.get("role")?.as_str()?;
        let role = canonical_role(raw_role).to_owned();
        let key = obj
            .get("key")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let key_ambiguous = key
            .as_deref()
            .is_some_and(|k| key_counts.get(k).copied().unwrap_or(0) > 1);
        let section_header = parent_key.filter(|parent| {
            key.as_deref() == Some("trigger")
                && parent.starts_with("status-section-header-")
                && key_counts.get(*parent) == Some(&1)
        });
        let identity = if let Some(header) = section_header {
            format!(
                "{}{header}",
                rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX
            )
        } else if let Some(ref k) = key
            && !key_ambiguous
        {
            format!("key:{k}")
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
            path_id.push(':');
            path_id.push_str(&role);
            path_id
        };
        let name = clean_text(obj.get("name"));
        let val = clean_text(obj.get("value"));
        let description = clean_text(obj.get("description"));
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let level = obj.get("level").and_then(Value::as_u64);
        let states = string_list(obj.get("states"));
        let actions = string_list(obj.get("actions"));
        let controls = string_list(obj.get("controls"));
        let in_modal = inherited_modal || states.iter().any(|state| state == "modal");
        let scroll = parse_f32_3(obj.get("scroll"));
        let bounds = parse_f32_4(obj.get("bounds"));

        let next_scroller = match (&key, scroll) {
            (Some(k), Some(sc)) => Some((k.clone(), sc, key_ambiguous)),
            _ => inherited_scroller.clone(),
        };

        let mut children = Vec::new();
        if let Some(list) = obj.get("children").and_then(Value::as_array) {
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

    fn find_by_identity(&self, identity: &str) -> Option<&RawNode> {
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

    fn focused_key(&self) -> Option<String> {
        if self.states.iter().any(|state| state == "focused") {
            if self
                .identity
                .starts_with(rune_theme_codenomad::automation::STATUS_TRIGGER_ID_PREFIX)
            {
                return Some(self.identity.clone());
            }
            return self.key.clone();
        }
        for child in &self.children {
            if let Some(found) = child.focused_key() {
                return Some(found);
            }
        }
        None
    }

    fn describe_focused(&self) -> Option<String> {
        if self.states.iter().any(|state| state == "focused") {
            let desc = if !self.name.is_empty() {
                format!("{} {}", self.role, quote(&clip(&self.name)))
            } else if let Some(ref key) = self.key {
                format!("{} {}", self.role, quote(&clip(key)))
            } else {
                self.role.clone()
            };
            return Some(desc);
        }
        for child in &self.children {
            if let Some(found) = child.describe_focused() {
                return Some(found);
            }
        }
        None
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

    fn to_ref_target(&self) -> RefTarget {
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

#[derive(Clone, Debug, Default)]
pub(crate) struct SnapshotOptions<'a> {
    pub(crate) root_ref: Option<&'a str>,
    pub(crate) query: Option<&'a str>,
    pub(crate) budget: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenderedSnapshot {
    pub(crate) text: String,
    pub(crate) collapsed: usize,
    pub(crate) total: usize,
    pub(crate) shown: usize,
}

#[derive(Clone, Debug)]
struct ViewNode {
    head: String,
    tail: String,
    role: String,
    searchable: String,
    identity: String,
    target: RefTarget,
    children: Vec<ViewNode>,
    node_count: usize,
    own: usize,
    full: usize,
}

#[derive(Default)]
struct BuildContext {
    name: String,
    from_contents: bool,
}

enum Emitted<'a> {
    View { view: &'a ViewNode, budget: usize },
    More(usize),
}

pub(crate) fn render_snapshot(
    tree: &CapturedTree,
    refs: &mut RefStore,
    options: SnapshotOptions<'_>,
) -> Result<RenderedSnapshot, String> {
    if options.root_ref.is_none() && options.query.is_none() {
        refs.retain_live(tree);
    }

    let root = if let Some(root_ref) = options.root_ref {
        let Some(target) = refs.get(root_ref) else {
            return Err(format!(
                "{root_ref} is no longer in the page; inspect again"
            ));
        };
        let identity = target.identity.clone();
        tree.root
            .find_by_identity(&identity)
            .ok_or_else(|| format!("{root_ref} is no longer in the page; inspect again"))?
    } else {
        &tree.root
    };

    let mut forest = build_views(root, &BuildContext::default());
    let raw_query = options.query.map(str::trim).filter(|q| !q.is_empty());
    if let Some(query) = raw_query {
        let needle = normalize(query);
        forest = forest
            .into_iter()
            .flat_map(|item| filter_view(item, &needle))
            .collect();
    }

    let total = measure_forest(&mut forest, 0, REF_COST + refs.namespace.len());
    if forest.is_empty() {
        let text = match raw_query {
            Some(query) => format!("No element matches {}", quote(query)),
            None => "No accessible elements found".to_owned(),
        };
        return Ok(RenderedSnapshot {
            text,
            collapsed: 0,
            total: 0,
            shown: 0,
        });
    }

    let budget = options.budget.max(200);
    let mut lines = Vec::new();
    let mut collapsed = 0usize;
    let mut shown = 0usize;

    let top = allocate(&forest, 0, budget).unwrap_or_else(|| {
        let mut fallback = vec![Emitted::View {
            view: &forest[0],
            budget: minimum(&forest[0], 0),
        }];
        if forest.len() > 1 {
            fallback.push(Emitted::More(forest.len() - 1));
        }
        fallback
    });
    emit_list(&top, 0, refs, &mut lines, &mut collapsed, &mut shown);

    Ok(RenderedSnapshot {
        text: lines.join("\n"),
        collapsed,
        total,
        shown,
    })
}

fn build_views(node: &RawNode, context: &BuildContext) -> Vec<ViewNode> {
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
        let normalized = normalize(&name);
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
            name: normalize(&name),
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
    let searchable = normalize(&format!("{name} {value} {description}"));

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

fn filter_view(mut item: ViewNode, query: &str) -> Vec<ViewNode> {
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

fn measure_forest(items: &mut [ViewNode], depth: usize, ref_cost: usize) -> usize {
    let mut total = 0;
    for item in items.iter_mut() {
        let inside = measure_forest(&mut item.children, depth + 1, ref_cost);
        item.node_count = 1 + inside;
        let child_full: usize = item.children.iter().map(|child| child.full).sum();
        item.own = depth * 2 + 3 + utf16_len(&item.head) + utf16_len(&item.tail) + ref_cost;
        item.full = item.own + child_full;
        total += item.node_count;
    }
    total
}

fn minimum(item: &ViewNode, depth: usize) -> usize {
    item.own
        + if item.children.is_empty() {
            0
        } else {
            utf16_len(&hidden_suffix(item.node_count - 1))
        }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn allocate<'a>(items: &'a [ViewNode], depth: usize, budget: usize) -> Option<Vec<Emitted<'a>>> {
    if items.is_empty() {
        return Some(Vec::new());
    }
    let minimums: Vec<usize> = items.iter().map(|item| minimum(item, depth)).collect();
    let floor: usize = minimums.iter().sum();
    if floor <= budget {
        let mut low = 0usize;
        let mut high = items.iter().map(|item| item.full).max().unwrap_or(0);
        while low < high {
            let middle = low + (high - low).div_ceil(2);
            let share: usize = items
                .iter()
                .enumerate()
                .map(|(index, item)| item.full.min(minimums[index].max(middle)))
                .sum();
            if share <= budget {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        return Some(
            items
                .iter()
                .enumerate()
                .map(|(index, item)| Emitted::View {
                    view: item,
                    budget: item.full.min(minimums[index].max(low)),
                })
                .collect(),
        );
    }

    let gap = depth * 2 + 16;
    let mut head = Vec::new();
    let mut tail = Vec::new();
    let mut used = gap;
    let mut front = 0usize;
    let mut back = items.len();
    while front < back {
        let from_front = head.len() <= tail.len();
        let index = if from_front { front } else { back - 1 };
        if used + minimums[index] > budget {
            break;
        }
        used += minimums[index];
        if from_front {
            head.push(front);
            front += 1;
        } else {
            back -= 1;
            tail.push(back);
        }
    }
    if head.is_empty() && tail.is_empty() {
        return None;
    }
    tail.reverse();
    let omitted = items.len() - head.len() - tail.len();
    let mut out = Vec::with_capacity(head.len() + tail.len() + usize::from(omitted > 0));
    for index in head {
        out.push(Emitted::View {
            view: &items[index],
            budget: minimums[index],
        });
    }
    if omitted > 0 {
        out.push(Emitted::More(omitted));
    }
    for index in tail {
        out.push(Emitted::View {
            view: &items[index],
            budget: minimums[index],
        });
    }
    Some(out)
}

fn emit_list(
    items: &[Emitted<'_>],
    depth: usize,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    collapsed: &mut usize,
    shown: &mut usize,
) {
    for item in items {
        match item {
            Emitted::More(count) => {
                lines.push(format!("{}- (+{count} more)", indent(depth)));
                *collapsed += 1;
            }
            Emitted::View { view, budget } => {
                render_view(view, depth, *budget, refs, lines, collapsed, shown);
            }
        }
    }
}

fn render_view(
    item: &ViewNode,
    depth: usize,
    budget: usize,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    collapsed: &mut usize,
    shown: &mut usize,
) {
    if item.full <= budget {
        emit_full(item, depth, refs, lines, shown);
        return;
    }
    let child_budget = budget.saturating_sub(item.own);
    let Some(layout) = allocate(&item.children, depth + 1, child_budget) else {
        emit_line(
            item,
            depth,
            &hidden_suffix(item.node_count - 1),
            refs,
            lines,
            shown,
        );
        *collapsed += 1;
        return;
    };
    emit_line(item, depth, "", refs, lines, shown);
    emit_list(&layout, depth + 1, refs, lines, collapsed, shown);
}

fn emit_full(
    item: &ViewNode,
    depth: usize,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    shown: &mut usize,
) {
    emit_line(item, depth, "", refs, lines, shown);
    for child in &item.children {
        emit_full(child, depth + 1, refs, lines, shown);
    }
}

fn emit_line(
    item: &ViewNode,
    depth: usize,
    suffix: &str,
    refs: &mut RefStore,
    lines: &mut Vec<String>,
    shown: &mut usize,
) {
    let ref_id = refs.issue(&item.identity, item.target.clone());
    lines.push(format!(
        "{}- {} [{ref_id}]{}{suffix}",
        indent(depth),
        item.head,
        item.tail
    ));
    *shown += 1;
}

fn hidden_suffix(count: usize) -> String {
    format!(" (+{count} hidden)")
}

fn indent(depth: usize) -> String {
    "  ".repeat(depth)
}

fn canonical_role(raw: &str) -> &str {
    match raw {
        "label" => "text",
        "default-button" => "button",
        "text-input" | "multiline-text-input" | "password-input" => "textbox",
        "search-input" => "searchbox",
        "check-box" => "checkbox",
        "radio-button" => "radio",
        "list-box" => "listbox",
        "list-box-option" | "menu-list-option" => "option",
        "combo-box" | "editable-combo-box" => "combobox",
        "spin-button" => "spinbutton",
        "progress-indicator" => "progressbar",
        "tab-list" => "tablist",
        "tab-panel" => "tabpanel",
        "menu-item" => "menuitem",
        "menu-item-check-box" => "menuitemcheckbox",
        "menu-item-radio" => "menuitemradio",
        "tree-item" => "treeitem",
        "list-item" => "listitem",
        "grid-cell" => "gridcell",
        "column-header" => "columnheader",
        "row-header" => "rowheader",
        "alert-dialog" => "alertdialog",
        "radio-group" => "radiogroup",
        "row-group" => "rowgroup",
        "tree-grid" => "treegrid",
        "menu-bar" => "menubar",
        "content-info" => "contentinfo",
        "generic-container" => "generic",
        "scroll-view" => "group",
        other => other,
    }
}

fn is_transparent_role(role: &str) -> bool {
    matches!(
        role,
        "window"
            | "root-web-area"
            | "generic"
            | "none"
            | "presentation"
            | "paragraph"
            | "group"
            | "code"
            | "blockquote"
            | "figure"
    )
}

fn is_decorative_role(role: &str) -> bool {
    matches!(role, "image" | "img" | "canvas" | "svg-root")
}

fn is_field_role(role: &str) -> bool {
    matches!(role, "textbox" | "searchbox" | "spinbutton")
}

fn is_interactive_role(role: &str) -> bool {
    matches!(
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
    )
}

fn is_name_from_contents(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "tab"
            | "option"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "treeitem"
            | "heading"
            | "cell"
            | "gridcell"
            | "columnheader"
            | "rowheader"
            | "checkbox"
            | "radio"
            | "switch"
            | "tooltip"
    )
}

fn clean_text(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let raw = if let Some(s) = value.as_str() {
        s.to_owned()
    } else if let Some(n) = value.as_f64().filter(|n| n.is_finite()) {
        n.to_string()
    } else {
        return String::new();
    };
    collapse_whitespace(&raw)
}

fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(value: &str) -> String {
    let mut chars = value.chars();
    let collected: String = chars.by_ref().take(STRING_LIMIT).collect();
    if chars.next().is_some() {
        let mut prefix: String = collected.chars().take(STRING_LIMIT - 1).collect();
        prefix.push('…');
        prefix
    } else {
        collected
    }
}

pub(crate) fn normalize(value: &str) -> String {
    collapse_whitespace(value).to_lowercase()
}

fn quote(value: &str) -> String {
    Value::from(value).to_string()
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
