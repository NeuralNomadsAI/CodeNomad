use std::collections::HashSet;

use crate::{fs_util::node_path::Style, opencode_settings::Scope};

use super::super::{
    doc::{PluginConfigEntry, contains_config_variable_entry},
    order::matches_selector,
};
use super::{ConfigDocumentView, ConfigScope, Snapshot};

/// `mutationTargetPlugins` (`plugin-controls.ts:860-897`).
pub(in crate::plugin_controls) fn mutation_target_plugins(
    documents: &[ConfigDocumentView],
    style: Style,
    service_path: &str,
    raw_plugins: &[PluginConfigEntry],
    authorized_ids: &[String],
) -> (Vec<PluginConfigEntry>, bool) {
    let normalized: &[PluginConfigEntry] = documents
        .iter()
        .rev()
        .find(|d| d.path.as_deref().is_some_and(|p| style.same(p, service_path)))
        .map_or(&[], |d| d.plugins.as_slice());
    let mut no_op_safe = !raw_plugins.iter().any(contains_config_variable_entry);
    let mut normalized_index = 0usize;
    let mut pending_rules: Vec<PluginConfigEntry> = Vec::new();
    for entry in raw_plugins {
        if contains_config_variable_entry(entry) {
            if normalized_index < normalized.len() {
                normalized_index += 1;
            }
            continue;
        }
        if normalized_index < normalized.len() {
            if entry == &normalized[normalized_index] {
                normalized_index += 1;
            } else {
                no_op_safe = false;
            }
            continue;
        }
        let Some(s) = entry.as_str() else {
            no_op_safe = false;
            continue;
        };
        let selector = s.strip_prefix('-').unwrap_or(s);
        if selector.is_empty() || !authorized_ids.iter().any(|id| matches_selector(selector, id)) {
            no_op_safe = false;
            continue;
        }
        pending_rules.push(entry.clone());
    }
    let mut plugins = normalized.to_vec();
    plugins.extend(pending_rules);
    (plugins, no_op_safe && normalized_index == normalized.len())
}

/// `replaceableRuleIndexes` (`plugin-controls.ts:905-921`).
pub(in crate::plugin_controls) fn replaceable_rule_indexes(
    raw_plugins: &[PluginConfigEntry],
    projected: &[PluginConfigEntry],
    snapshot: &Snapshot,
    service_path: &str,
    scope: Scope,
    plugin_id: &str,
    style: Style,
) -> Vec<usize> {
    if raw_plugins.len() != projected.len() || raw_plugins != projected {
        return Vec::new();
    }
    let scope_cfg: ConfigScope = scope.into();
    let sources: HashSet<usize> = snapshot
        .configured
        .sources
        .iter()
        .filter(|s| s.scope == scope_cfg && s.path.as_deref().is_some_and(|p| style.same(p, service_path)))
        .map(|s| s.entry_index)
        .collect();
    let disable_rule = format!("-{plugin_id}");
    raw_plugins
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let s = entry.as_str()?;
            ((s == plugin_id || s == disable_rule) && projected[index] == *entry && !sources.contains(&index))
                .then_some(index)
        })
        .collect()
}
