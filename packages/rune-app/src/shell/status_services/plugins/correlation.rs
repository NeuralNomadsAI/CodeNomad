use super::PluginsPanel;
use codenomad_client::{
    plugins::{self, ActivationControl, ConfigScope, Scope, Snapshot},
    settings::integrations::{
        self, CatalogState, ConfiguredSourceRef, IntegrationFamily, IntegrationScope,
        IntegrationView,
    },
};
use std::collections::HashSet;

impl PluginsPanel {
    pub(in crate::shell::status_services) fn recognized_integration_for_control<'a>(
        &'a self,
        snap: &Snapshot,
        control: &ActivationControl,
    ) -> Option<&'a IntegrationView> {
        let integrations = self.integrations.as_ref()?;
        integrations
            .integrations
            .iter()
            .find(|entry| !entry.ambiguous && integration_matches_control(snap, entry, control))
    }

    pub(in crate::shell::status_services) fn recognized_integration_for_target<'a>(
        &'a self,
        snap: &Snapshot,
        target: &str,
    ) -> Option<&'a IntegrationView> {
        let integrations = self.integrations.as_ref()?;
        integrations
            .integrations
            .iter()
            .find(|entry| !entry.ambiguous && integration_matches_target(snap, entry, target))
    }

    pub(in crate::shell::status_services) fn project_locked(
        &self,
        control: &ActivationControl,
        entry: Option<&IntegrationView>,
    ) -> bool {
        if control.managed_by_codenomad {
            return false;
        }
        if entry.is_some_and(|entry| entry.family == IntegrationFamily::Native) {
            return true;
        }
        if !self.catalog_supported() {
            return false;
        }
        if self.integrations_dirty
            || self.integrations_handoff
            || self.integrations_catalog_stamp.is_some()
        {
            return true;
        }
        // A passive refresh keeps the family already identified for this control.
        if entry.is_some() {
            return false;
        }
        if self.catalog_reading() {
            return true;
        }
        if self.integrations_failed
            || self
                .integrations
                .as_ref()
                .is_some_and(|s| s.catalog_state == CatalogState::Unavailable)
        {
            // The server catalogue admits only neuralnomads.<integration-id> plugin IDs.
            // This excludes ordinary controls without assigning a family to a candidate.
            return control
                .id
                .strip_prefix("neuralnomads.")
                .is_some_and(integrations::valid_integration_id);
        }
        self.integrations.is_none()
    }
}

fn scope_matches(config_scope: ConfigScope, int_scope: IntegrationScope) -> bool {
    matches!(
        (config_scope, int_scope),
        (ConfigScope::Global, IntegrationScope::Global)
            | (ConfigScope::Project, IntegrationScope::Project)
    )
}

fn ref_correlates(
    snap: &Snapshot,
    scope: ConfigScope,
    path: Option<&str>,
    entry_index: u64,
    refs: &[ConfiguredSourceRef],
) -> bool {
    refs.iter().any(|assoc| {
        scope_matches(scope, assoc.scope)
            && u64::try_from(assoc.entry_index).ok() == Some(entry_index)
            && assoc
                .expected_revision
                .as_deref()
                .is_some_and(|rev| !rev.is_empty())
            && snap.targets.iter().any(|target| {
                scope_matches(
                    match target.scope {
                        Scope::Global => ConfigScope::Global,
                        Scope::Project => ConfigScope::Project,
                    },
                    assoc.scope,
                ) && path.is_some_and(|p| codenomad_client::same_server_path(&target.path, p))
                    && target.expected_revision.as_deref() == assoc.expected_revision.as_deref()
            })
    })
}

fn integration_matches_control(
    snap: &Snapshot,
    entry: &IntegrationView,
    control: &ActivationControl,
) -> bool {
    let mut ids = HashSet::new();
    let mut matched_sources = false;
    for source in &snap.configured_sources {
        if integration_matches_source(snap, entry, source) {
            matched_sources = true;
            if let Some(pid) = &source.plugin_id {
                ids.insert(pid.as_str());
            }
        }
    }
    for rule in &snap.configured_rules {
        if ref_correlates(
            snap,
            rule.scope,
            rule.path.as_deref(),
            rule.entry_index,
            &entry.configured_rules,
        ) {
            ids.insert(rule.selector.as_str());
        }
    }
    if ids.len() == 1 {
        return ids.contains(control.id.as_str());
    }
    if !ids.is_empty() || matched_sources {
        return false;
    }
    if let Some(runtime_id) = entry.plugin.runtime_id.as_deref() {
        let matches: Vec<_> = snap
            .runtime
            .iter()
            .filter(|rt| rt.id.as_deref() == Some(runtime_id))
            .collect();
        if matches.len() == 1 {
            return control.id == runtime_id
                && control
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt.key == matches[0].key);
        }
    }
    false
}

fn integration_matches_target(snap: &Snapshot, entry: &IntegrationView, target: &str) -> bool {
    snap.configured_sources
        .iter()
        .any(|source| source.target == target && integration_matches_source(snap, entry, source))
}

pub(in crate::shell::status_services) fn integration_matches_source(
    snap: &Snapshot,
    entry: &IntegrationView,
    source: &plugins::ConfiguredSource,
) -> bool {
    ref_correlates(
        snap,
        source.scope,
        source.path.as_deref(),
        source.entry_index,
        &entry.configured_sources,
    )
}
