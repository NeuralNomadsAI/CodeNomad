use std::collections::{HashMap, HashSet};

use super::super::{
    doc::PluginConfigEntry,
    order::{AppliedEntry, AppliedSequence, control_id_cmp, is_exact_selector, matches_selector, valid_plugin_id},
    spec::plugin_package_identities,
};
use super::{
    ActivationControl, ConfigDocumentView, ConfigScope, ConfiguredRule, ConfiguredSource, ConfiguredSummary,
    EvalContext, Evaluated, Overlay, ResolvedTarget, RuntimeEntry, RuntimeSource, ScopeRuleState, Snapshot,
    SnapshotBase,
    base::{apply_overlay, configured_local_target, discovery_child, discovery_folders},
};

fn runtime_id_for_configured_target(
    ctx: &EvalContext<'_>,
    document: &ConfigDocumentView,
    target: &str,
    direct: &HashMap<String, String>,
) -> Option<String> {
    let local_target = configured_local_target(ctx.style, &ctx.location.directory, document.path.as_deref(), target);
    let Some(local_target) = local_target else {
        return direct.get(target).cloned();
    };
    ctx.local_identities.get(&local_target).map(|ident| ident.id.clone())
}

pub(in crate::plugin_controls) fn another_loader(
    ctx: &EvalContext<'_>,
    sources: &[ConfiguredSource],
    runtime: &[RuntimeEntry],
    id: &str,
    except_idx: Option<usize>,
) -> bool {
    let except = except_idx.and_then(|i| sources.get(i));
    let identities: HashSet<String> =
        except.map(|s| plugin_package_identities(&s.target).into_iter().collect()).unwrap_or_default();
    if sources.iter().enumerate().any(|(idx, other)| {
        if except_idx == Some(idx) {
            return false;
        }
        other.plugin_id.is_none()
            || other.plugin_id.as_deref() == Some(id)
            || except.is_some_and(|ex| {
                other.target == ex.target
                    || plugin_package_identities(&other.target).iter().any(|k| identities.contains(k))
            })
    }) {
        return true;
    }
    let local = except
        .and_then(|ex| configured_local_target(ctx.style, &ctx.location.directory, ex.path.as_deref(), &ex.target));
    let accounted = |entry: &RuntimeEntry| -> bool {
        let Some(ex) = except else { return false };
        match &entry.source {
            RuntimeSource::Package { target, .. } => *target == ex.target,
            RuntimeSource::Local { path } => local
                .as_ref()
                .and_then(|l| ctx.local_identities.get(l))
                .is_some_and(|ident| ident.paths.iter().any(|p| p == path)),
            _ => false,
        }
    };
    if runtime.iter().any(|entry| entry.id.as_deref() == Some(id) && !accounted(entry)) {
        return true;
    }
    match ctx.discovery_loaders {
        None => true,
        Some(loaders) => loaders.iter().any(|ids| ids.is_empty() || ids.iter().any(|candidate| candidate == id)),
    }
}

fn state_for_rule(rule: Option<&ConfiguredRule>) -> ScopeRuleState {
    match rule {
        None => ScopeRuleState::Default,
        Some(r) if r.enabled => ScopeRuleState::Enabled,
        Some(_) => ScopeRuleState::Disabled,
    }
}

pub(in crate::plugin_controls) fn evaluate_documents(
    base: &SnapshotBase,
    ctx: &EvalContext<'_>,
    overlay: Option<&Overlay<'_>>,
) -> Evaluated {
    let documents = overlay.map_or_else(|| base.documents.clone(), |ov| apply_overlay(base, ctx, ov));
    let discovery = discovery_folders(ctx.entries, ctx.style);
    let mut start_ids: HashSet<String> = HashSet::new();
    for entry in &base.runtime {
        let Some(ref id) = entry.id else { continue };
        let defined_at_start = match &entry.source {
            RuntimeSource::Builtin | RuntimeSource::Sdk => true,
            RuntimeSource::Local { path } => {
                discovery_child(ctx.style, &discovery, path).is_some()
                    && ctx.existing_entrypoints.is_none_or(|existing| existing.contains(path))
            }
            RuntimeSource::Package { .. } => false,
        };
        if defined_at_start {
            start_ids.insert(id.clone());
        }
    }
    let mut known_definitions = start_ids.clone();
    let reported_targets: HashSet<&str> = base
        .runtime
        .iter()
        .filter_map(|e| match &e.source {
            RuntimeSource::Package { target, .. } => Some(target.as_str()),
            _ => None,
        })
        .collect();
    let mut declared_targets: HashSet<String> = HashSet::new();
    let mut rules: Vec<ConfiguredRule> = Vec::new();
    let mut sources: Vec<ConfiguredSource> = Vec::new();
    let mut applied: Vec<AppliedEntry> = Vec::new();

    for document in &documents {
        for (entry_index, entry) in document.plugins.iter().enumerate() {
            match entry {
                PluginConfigEntry::Obj { package, .. } => {
                    let runtime_id = runtime_id_for_configured_target(ctx, document, package, &base.runtime_source_ids);
                    applied.push(AppliedEntry {
                        document: document.order,
                        entry_index,
                        remove: false,
                        target: package.clone(),
                        plugin_id: runtime_id.clone(),
                    });
                    sources.push(ConfiguredSource {
                        target: package.clone(),
                        scope: document.scope,
                        path: document.path.clone(),
                        entry_index,
                        has_options: entry.has_options(),
                        plugin_id: runtime_id.clone(),
                    });
                    let is_first = (runtime_id.is_some() || reported_targets.contains(package.as_str()))
                        && !declared_targets.contains(package);
                    let selects =
                        package.starts_with("opencode.") || (!is_first && known_definitions.contains(package));
                    if selects {
                        rules.push(ConfiguredRule {
                            selector: package.clone(),
                            enabled: true,
                            scope: document.scope,
                            path: document.path.clone(),
                            order: document.order,
                            entry_index,
                        });
                    } else if let Some(ref rid) = runtime_id
                        && rules.iter().any(|r| !r.enabled && matches_selector(&r.selector, rid))
                    {
                        rules.push(ConfiguredRule {
                            selector: rid.clone(),
                            enabled: true,
                            scope: document.scope,
                            path: document.path.clone(),
                            order: document.order,
                            entry_index,
                        });
                    }
                    declared_targets.insert(package.clone());
                    if let Some(rid) = runtime_id {
                        known_definitions.insert(rid);
                    }
                }
                PluginConfigEntry::Str(s) => {
                    let (disabled, selector) = match s.strip_prefix('-') {
                        Some(rest) => (true, rest),
                        None => (false, s.as_str()),
                    };
                    if disabled {
                        applied.push(AppliedEntry {
                            document: document.order,
                            entry_index,
                            remove: true,
                            target: selector.to_owned(),
                            plugin_id: None,
                        });
                        rules.push(ConfiguredRule {
                            selector: selector.to_owned(),
                            enabled: false,
                            scope: document.scope,
                            path: document.path.clone(),
                            order: document.order,
                            entry_index,
                        });
                        continue;
                    }
                    let runtime_source_id =
                        runtime_id_for_configured_target(ctx, document, selector, &base.runtime_source_ids);
                    let is_first = (runtime_source_id.is_some() || reported_targets.contains(selector))
                        && !declared_targets.contains(selector);
                    let selects = selector == "*"
                        || selector.ends_with(".*")
                        || selector.starts_with("opencode.")
                        || (!is_first && known_definitions.contains(selector));
                    if !selects {
                        applied.push(AppliedEntry {
                            document: document.order,
                            entry_index,
                            remove: false,
                            target: selector.to_owned(),
                            plugin_id: runtime_source_id.clone(),
                        });
                        sources.push(ConfiguredSource {
                            target: selector.to_owned(),
                            scope: document.scope,
                            path: document.path.clone(),
                            entry_index,
                            has_options: false,
                            plugin_id: runtime_source_id.clone(),
                        });
                        declared_targets.insert(selector.to_owned());
                        if let Some(rid) = runtime_source_id {
                            if rules.iter().any(|r| !r.enabled && matches_selector(&r.selector, &rid)) {
                                rules.push(ConfiguredRule {
                                    selector: rid.clone(),
                                    enabled: true,
                                    scope: document.scope,
                                    path: document.path.clone(),
                                    order: document.order,
                                    entry_index,
                                });
                            }
                            known_definitions.insert(rid);
                        }
                    } else {
                        applied.push(AppliedEntry {
                            document: document.order,
                            entry_index,
                            remove: false,
                            target: selector.to_owned(),
                            plugin_id: None,
                        });
                        rules.push(ConfiguredRule {
                            selector: selector.to_owned(),
                            enabled: true,
                            scope: document.scope,
                            path: document.path.clone(),
                            order: document.order,
                            entry_index,
                        });
                    }
                }
            }
        }
    }

    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut sorted_ids: Vec<String> = Vec::new();
    let mut push_id = |id: &str| {
        if valid_plugin_id(id) && seen_ids.insert(id.to_owned()) {
            sorted_ids.push(id.to_owned());
        }
    };
    for entry in &base.runtime {
        if let Some(id) = entry.id.as_deref() {
            push_id(id);
        }
    }
    for rule in &rules {
        if is_exact_selector(&rule.selector) {
            push_id(&rule.selector);
        }
    }
    sorted_ids.sort_by(|a, b| control_id_cmp(a, b));

    let controls: Vec<ActivationControl> = sorted_ids
        .into_iter()
        .map(|id| {
            let matching: Vec<&ConfiguredRule> = rules.iter().filter(|r| matches_selector(&r.selector, &id)).collect();
            let controlling_rule = matching.last().copied().cloned();
            let runtime_entry = base.runtime_by_id.get(&id).cloned();
            let builtin = runtime_entry.as_ref().is_some_and(|e| matches!(e.source, RuntimeSource::Builtin))
                || id.starts_with("opencode.");
            let orphan =
                (runtime_entry.is_none() && !builtin && !another_loader(ctx, &sources, &base.runtime, &id, None))
                    .then_some(true);
            let global = state_for_rule(matching.iter().rev().find(|r| r.scope == ConfigScope::Global).copied());
            let project = state_for_rule(matching.iter().rev().find(|r| r.scope == ConfigScope::Project).copied());
            ActivationControl {
                id,
                runtime: runtime_entry,
                builtin,
                effective: state_for_rule(controlling_rule.as_ref()),
                global,
                project,
                controlling_rule,
                orphan,
            }
        })
        .collect();

    Evaluated {
        snapshot: Snapshot {
            location: ctx.location.clone(),
            runtime: base.runtime.clone(),
            configured: ConfiguredSummary { rules, sources },
            controls,
            targets: ctx.targets.iter().map(ResolvedTarget::public).collect(),
        },
        sequence: AppliedSequence { entries: applied, start_ids },
        documents,
    }
}
