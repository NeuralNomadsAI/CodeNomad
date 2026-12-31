//! Pure configuration model, ordering/visibility rules, and extension catalog projection.

use crate::workspace::RightPanelTab;
use codenomad_client::panel_scripts::Package;
use std::collections::HashSet;

pub(crate) const SECTION_GOAL: &str = "goal";
pub(crate) const SECTION_AUTOMATIONS: &str = "automations";
pub(crate) const SECTION_TOKENS: &str = "tokens";
pub(crate) const SECTION_PERMISSIONS: &str = "permissions";
pub(crate) const SECTION_PROVIDER_USAGE: &str = "provider-usage";
pub(crate) const SECTION_BACKGROUND_PROCESSES: &str = "background-processes";
pub(crate) const SECTION_JOBS: &str = "jobs";
pub(crate) const SECTION_MCP: &str = "mcp";
pub(crate) const SECTION_PLUGINS: &str = "plugins";

pub(crate) const CORE_STATUS_SECTION_IDS: [&str; 9] = [
    SECTION_GOAL,
    SECTION_AUTOMATIONS,
    SECTION_TOKENS,
    SECTION_PERMISSIONS,
    SECTION_PROVIDER_USAGE,
    SECTION_BACKGROUND_PROCESSES,
    SECTION_JOBS,
    SECTION_MCP,
    SECTION_PLUGINS,
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct RightPanelCustomization {
    pub tab_order: Vec<String>,
    pub hidden_tab_ids: Vec<String>,
    pub status_section_order: Vec<String>,
    pub hidden_status_section_ids: Vec<String>,
}

impl RightPanelCustomization {
    #[cfg(any(test, target_arch = "wasm32"))]
    pub(crate) fn parse(raw: &str) -> Self {
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) else {
            return Self::default();
        };
        Self::from_json(&parsed)
    }

    pub(crate) fn from_json(value: &serde_json::Value) -> Self {
        Self {
            tab_order: read_string_array(value.get("tabOrder")),
            hidden_tab_ids: read_string_array(value.get("hiddenTabIds")),
            status_section_order: read_status_section_ids(value.get("statusSectionOrder")),
            hidden_status_section_ids: read_status_section_ids(value.get("hiddenStatusSectionIds")),
        }
    }

    /// Parses Solid's `layout["opencode-session-right-panel-customization-v1"]` entry,
    /// which Solid stores as a JSON-encoded string (`JSON.stringify(next)`), or as a JSON object.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn from_layout_value(value: &serde_json::Value) -> Option<Self> {
        match value {
            serde_json::Value::String(raw) => serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .filter(serde_json::Value::is_object)
                .map(|parsed| Self::from_json(&parsed)),
            serde_json::Value::Object(_) => Some(Self::from_json(value)),
            _ => None,
        }
    }

    pub(crate) fn to_json_string(&self) -> Option<String> {
        serde_json::to_string(&serde_json::json!({
            "tabOrder": self.tab_order,
            "hiddenTabIds": self.hidden_tab_ids,
            "statusSectionOrder": self.status_section_order,
            "hiddenStatusSectionIds": self.hidden_status_section_ids,
        }))
        .ok()
    }

    pub(crate) fn ordered_all_tabs(&self, available: &[RightPanelTab]) -> Vec<RightPanelTab> {
        sort_by_order(available, &self.tab_order, tab_id)
    }

    pub(crate) fn ordered_visible_tabs(&self, available: &[RightPanelTab]) -> Vec<RightPanelTab> {
        let sorted = self.ordered_all_tabs(available);
        let hidden: HashSet<&str> = self.hidden_tab_ids.iter().map(String::as_str).collect();
        let visible: Vec<RightPanelTab> = sorted
            .iter()
            .copied()
            .filter(|tab| *tab == RightPanelTab::Status || !hidden.contains(tab_id(*tab)))
            .collect();
        if visible.is_empty() {
            sorted.into_iter().take(1).collect()
        } else {
            visible
        }
    }

    pub(crate) fn ordered_all_sections(&self, available: &[&'static str]) -> Vec<&'static str> {
        sort_by_order(available, &self.status_section_order, |id| id)
    }

    pub(crate) fn ordered_visible_sections(&self, available: &[&'static str]) -> Vec<&'static str> {
        let sorted = self.ordered_all_sections(available);
        let hidden: HashSet<&str> = self
            .hidden_status_section_ids
            .iter()
            .map(String::as_str)
            .collect();
        let visible: Vec<&'static str> = sorted
            .iter()
            .copied()
            .filter(|id| !hidden.contains(*id))
            .collect();
        if visible.is_empty() {
            sorted.into_iter().take(1).collect()
        } else {
            visible
        }
    }

    pub(crate) fn is_tab_hidden(&self, id: &str) -> bool {
        id != "status" && self.hidden_tab_ids.iter().any(|entry| entry == id)
    }

    pub(crate) fn is_section_hidden(&self, id: &str) -> bool {
        self.hidden_status_section_ids
            .iter()
            .any(|entry| entry == id)
    }

    pub(crate) fn set_tab_hidden(&mut self, id: &str, hidden: bool) -> bool {
        if id == "status" {
            return false;
        }
        set_hidden(&mut self.hidden_tab_ids, id, hidden)
    }

    pub(crate) fn set_section_hidden(
        &mut self,
        available: &[&'static str],
        id: &str,
        hidden: bool,
    ) -> bool {
        if hidden {
            let visible = self.ordered_visible_sections(available);
            if visible.len() <= 1 && visible.contains(&id) {
                return false;
            }
        }
        set_hidden(&mut self.hidden_status_section_ids, id, hidden)
    }

    pub(crate) fn reorder_tab(
        &mut self,
        displayed: &[&str],
        source_id: &str,
        target_id: &str,
        after: bool,
    ) -> bool {
        let next = reorder_items_at(&self.tab_order, displayed, source_id, target_id, after);
        if next == self.tab_order {
            return false;
        }
        self.tab_order = next;
        true
    }

    pub(crate) fn move_tab(&mut self, displayed: &[&str], id: &str, delta: i8) -> bool {
        let Some(index) = displayed.iter().position(|entry| *entry == id) else {
            return false;
        };
        let target_index = if delta < 0 {
            index.checked_sub(1)
        } else {
            (index + 1 < displayed.len()).then_some(index + 1)
        };
        let Some(target) = target_index.and_then(|idx| displayed.get(idx)).copied() else {
            return false;
        };
        self.reorder_tab(displayed, id, target, delta > 0)
    }

    pub(crate) fn order_tab_entries<T>(&self, entries: Vec<(String, T)>) -> Vec<(String, T)> {
        if self.tab_order.is_empty()
            || !entries
                .iter()
                .any(|(id, _)| self.tab_order.iter().any(|saved| saved == id))
        {
            return entries;
        }
        let mut ranked: Vec<(usize, (String, T))> = Vec::new();
        let mut unranked: Vec<(String, T)> = Vec::new();
        for entry in entries {
            if let Some(pos) = self.tab_order.iter().position(|saved| saved == &entry.0) {
                ranked.push((pos, entry));
            } else {
                unranked.push(entry);
            }
        }
        ranked.sort_by_key(|(pos, _)| *pos);
        let mut result: Vec<(String, T)> = ranked.into_iter().map(|(_, entry)| entry).collect();
        result.extend(unranked);
        result
    }

    pub(crate) fn reorder_status_section(
        &mut self,
        displayed: &[&str],
        source_id: &str,
        target_id: &str,
    ) -> bool {
        let next = reorder_items(&self.status_section_order, displayed, source_id, target_id);
        if next == self.status_section_order {
            return false;
        }
        self.status_section_order = next;
        true
    }

    pub(crate) fn move_status_section(&mut self, displayed: &[&str], id: &str, delta: i8) -> bool {
        let Some(index) = displayed.iter().position(|entry| *entry == id) else {
            return false;
        };
        let target_index = if delta < 0 {
            index.checked_sub(1)
        } else {
            (index + 1 < displayed.len()).then_some(index + 1)
        };
        let Some(target) = target_index.and_then(|idx| displayed.get(idx)).copied() else {
            return false;
        };
        self.reorder_status_section(displayed, id, target)
    }
}

pub(crate) fn tab_id(tab: RightPanelTab) -> &'static str {
    match tab {
        RightPanelTab::Status => "status",
        RightPanelTab::Files => "files",
        RightPanelTab::Missions => "missions",
    }
}

pub(super) struct ExtensionRow<'a> {
    pub(super) package: &'a Package,
    pub(super) offer: Option<&'a Package>,
    pub(super) is_installed: bool,
}

impl<'a> ExtensionRow<'a> {
    pub(super) fn actionable_offer(&self) -> Option<&'a Package> {
        self.offer
            .filter(|entry| !self.is_installed || entry.digest != self.package.digest)
    }

    pub(super) fn description(&self) -> &'a str {
        self.offer.map_or("", |entry| entry.description.as_str())
    }
}

/// Projects the unified Extensions list: installed rows take precedence over offers with the
/// same package ID, while uninstalled offers remain individually searchable.
pub(super) fn filter_extension_rows<'a>(
    installed: &'a [Package],
    offered: &'a [Package],
    query: &str,
) -> Vec<ExtensionRow<'a>> {
    let wanted = query.trim().to_lowercase();
    installed
        .iter()
        .map(|package| {
            let offer = offered.iter().find(|entry| entry.id == package.id);
            ExtensionRow {
                package,
                offer,
                is_installed: true,
            }
        })
        .chain(
            offered
                .iter()
                .filter(|package| !installed.iter().any(|row| row.id == package.id))
                .map(|package| ExtensionRow {
                    package,
                    offer: Some(package),
                    is_installed: false,
                }),
        )
        .filter(|row| {
            if wanted.is_empty() {
                true
            } else if !wanted.contains(' ') {
                codenomad_client::contains_lowercased(&row.package.name, &wanted)
                    || codenomad_client::contains_lowercased(&row.package.id, &wanted)
                    || codenomad_client::contains_lowercased(row.description(), &wanted)
            } else {
                let combined = format!(
                    "{} {} {}",
                    row.package.name,
                    row.package.id,
                    row.description()
                );
                codenomad_client::contains_lowercased(&combined, &wanted)
            }
        })
        .collect()
}

/// Every package reads `session.context`: the heading says so, no line repeats it.
pub(super) fn review_permission_keys(permissions: &[String]) -> Vec<String> {
    permissions
        .iter()
        .filter(|name| *name != "session.context")
        .map(|name| format!("panelExtensions.api4.{name}"))
        .collect()
}

fn read_string_array(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn read_status_section_ids(value: Option<&serde_json::Value>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in read_string_array(value) {
        let normalized = if raw == "yolo-mode" {
            SECTION_PERMISSIONS.to_owned()
        } else {
            raw
        };
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    }
    out
}

fn sort_by_order<T: Copy>(
    items: &[T],
    ordered_ids: &[String],
    id_of: fn(T) -> &'static str,
) -> Vec<T> {
    let has_rank = items
        .iter()
        .any(|item| ordered_ids.iter().any(|id| id == id_of(*item)));
    if !has_rank {
        return items.to_vec();
    }
    let mut ranked: Vec<(usize, T)> = Vec::new();
    let mut unranked: Vec<T> = Vec::new();
    for &item in items {
        let key = id_of(item);
        if let Some(pos) = ordered_ids.iter().position(|id| id == key) {
            ranked.push((pos, item));
        } else {
            unranked.push(item);
        }
    }
    ranked.sort_by_key(|(pos, _)| *pos);
    let mut result: Vec<T> = ranked.into_iter().map(|(_, item)| item).collect();
    result.extend(unranked);
    result
}

fn materialize_order(ordered_ids: &[String], displayed: &[&str]) -> Vec<String> {
    let mut order = Vec::new();
    for id in ordered_ids {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    for (idx, &id) in displayed.iter().enumerate() {
        if order.iter().any(|entry| entry == id) {
            continue;
        }
        let insert_at = displayed[..idx]
            .iter()
            .rev()
            .find_map(|prev| order.iter().position(|entry| entry == *prev).map(|p| p + 1))
            .unwrap_or(0);
        order.insert(insert_at, id.to_owned());
    }
    order
}

fn reorder_items_at(
    ordered_ids: &[String],
    displayed: &[&str],
    source_id: &str,
    target_id: &str,
    after: bool,
) -> Vec<String> {
    let order = materialize_order(ordered_ids, displayed);
    if !displayed.contains(&source_id) || !displayed.contains(&target_id) || source_id == target_id
    {
        return order;
    }
    let mut next: Vec<String> = order
        .into_iter()
        .filter(|entry| entry != source_id)
        .collect();
    let Some(at) = next.iter().position(|entry| entry == target_id) else {
        return next;
    };
    let insert_at = if after { at + 1 } else { at };
    next.insert(insert_at, source_id.to_owned());
    next
}

fn reorder_items(
    ordered_ids: &[String],
    displayed: &[&str],
    source_id: &str,
    target_id: &str,
) -> Vec<String> {
    let order = materialize_order(ordered_ids, displayed);
    let Some(source_idx) = displayed.iter().position(|entry| *entry == source_id) else {
        return order;
    };
    let Some(target_idx) = displayed.iter().position(|entry| *entry == target_id) else {
        return order;
    };
    if source_id == target_id {
        return order;
    }
    let mut next: Vec<String> = order
        .into_iter()
        .filter(|entry| entry != source_id)
        .collect();
    let Some(at) = next.iter().position(|entry| entry == target_id) else {
        return next;
    };
    let insert_at = if source_idx < target_idx { at + 1 } else { at };
    next.insert(insert_at, source_id.to_owned());
    next
}

fn set_hidden(hidden_ids: &mut Vec<String>, id: &str, hidden: bool) -> bool {
    let present = hidden_ids.iter().any(|entry| entry == id);
    if hidden && !present {
        hidden_ids.push(id.to_owned());
        true
    } else if !hidden && present {
        hidden_ids.retain(|entry| entry != id);
        true
    } else {
        false
    }
}
