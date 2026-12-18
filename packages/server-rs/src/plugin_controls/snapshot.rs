//! Pure snapshot & applied-order evaluation (`opencode/plugin-controls.ts` lines 698-1271).

mod base;
mod evaluate;
mod mutation;

use std::collections::{HashMap, HashSet};

use serde::Serialize;
use serde_json::Value;

use crate::{fs_util::node_path::Style, opencode_settings::Scope};

use super::{discovery::ManagedDesktopPlugin, doc::PluginConfigEntry, order::AppliedSequence};

pub(super) use base::{config_documents, configured_local_target, discovery_child, discovery_folders, snapshot_base};
pub(super) use evaluate::{another_loader, evaluate_documents};
pub(super) use mutation::{mutation_target_plugins, replaceable_rule_indexes};

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ControlLocation {
    pub(crate) directory: String,
    #[serde(rename = "workspaceID", skip_serializing_if = "Option::is_none")]
    pub(crate) workspace_id: Option<String>,
    /// Raw JSON `location.directory` contained an unpaired UTF-16 surrogate (never substituted).
    #[serde(skip)]
    pub(super) unrepresentable_directory: bool,
    /// Raw JSON `location.workspaceID` was present and contained an unpaired UTF-16 surrogate.
    #[serde(skip)]
    pub(super) unrepresentable_workspace_id: bool,
}

impl ControlLocation {
    pub(crate) fn new(directory: String, workspace_id: Option<String>) -> Self {
        Self { directory, workspace_id, unrepresentable_directory: false, unrepresentable_workspace_id: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ConfigScope {
    Global,
    Project,
    Other,
    Virtual,
}

impl From<Scope> for ConfigScope {
    fn from(scope: Scope) -> Self {
        match scope {
            Scope::Global => Self::Global,
            Scope::Project => Self::Project,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum RuntimeSource {
    Builtin,
    Sdk,
    Local {
        path: String,
    },
    Package {
        target: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        version: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        revision: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        outdated: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        updating: Option<bool>,
    },
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct RuntimeFeatures {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) server: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tui: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) rpc: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) gui: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub(crate) enum RuntimeState {
    Active,
    Failed {
        error: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[serde(rename = "ref")]
        reference: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct RuntimeEntry {
    pub(crate) key: String,
    #[serde(rename = "managedBy", skip_serializing_if = "Option::is_none")]
    pub(crate) managed_by: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) id: Option<String>,
    pub(crate) source: RuntimeSource,
    pub(crate) features: RuntimeFeatures,
    pub(crate) state: RuntimeState,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConfiguredRule {
    pub(crate) selector: String,
    pub(crate) enabled: bool,
    pub(crate) scope: ConfigScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    pub(crate) order: usize,
    #[serde(rename = "entryIndex")]
    pub(crate) entry_index: usize,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConfiguredSource {
    pub(crate) target: String,
    #[serde(rename = "managedBy", skip_serializing_if = "Option::is_none")]
    pub(crate) managed_by: Option<&'static str>,
    pub(crate) scope: ConfigScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    #[serde(rename = "entryIndex")]
    pub(crate) entry_index: usize,
    #[serde(rename = "hasOptions")]
    pub(crate) has_options: bool,
    #[serde(rename = "pluginId", skip_serializing_if = "Option::is_none")]
    pub(crate) plugin_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ScopeRuleState {
    Default,
    Enabled,
    Disabled,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ActivationControl {
    pub(crate) id: String,
    #[serde(rename = "managedBy", skip_serializing_if = "Option::is_none")]
    pub(crate) managed_by: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) runtime: Option<RuntimeEntry>,
    pub(crate) builtin: bool,
    pub(crate) effective: ScopeRuleState,
    pub(crate) global: ScopeRuleState,
    pub(crate) project: ScopeRuleState,
    #[serde(rename = "controllingRule", skip_serializing_if = "Option::is_none")]
    pub(crate) controlling_rule: Option<ConfiguredRule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) orphan: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ControlTarget {
    pub(crate) scope: &'static str,
    pub(crate) path: String,
    pub(crate) exists: bool,
    #[serde(rename = "expectedRevision", skip_serializing_if = "Option::is_none")]
    pub(crate) expected_revision: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConfiguredSummary {
    pub(crate) rules: Vec<ConfiguredRule>,
    pub(crate) sources: Vec<ConfiguredSource>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Snapshot {
    pub(crate) location: ControlLocation,
    pub(crate) runtime: Vec<RuntimeEntry>,
    pub(crate) configured: ConfiguredSummary,
    pub(crate) controls: Vec<ActivationControl>,
    pub(crate) targets: Vec<ControlTarget>,
}

#[derive(Clone, Debug)]
pub(super) struct ConfigDocumentView {
    pub(super) path: Option<String>,
    pub(super) scope: ConfigScope,
    pub(super) plugins: Vec<PluginConfigEntry>,
    pub(super) order: usize,
}

#[derive(Clone, Debug)]
pub(super) struct LocalIdentity {
    pub(super) id: String,
    pub(super) paths: Vec<String>,
}

#[derive(Clone, Debug)]
pub(super) struct PackageVersionInfo {
    pub(super) revision: String,
    pub(super) version: String,
}

#[derive(Clone, Debug)]
pub(super) struct ResolvedTarget {
    pub(super) scope: Scope,
    pub(super) path: String,
    pub(super) io_path: String,
    pub(super) requested_io_path: String,
    pub(super) exists: bool,
}

impl ResolvedTarget {
    pub(super) fn public(&self) -> ControlTarget {
        ControlTarget {
            scope: self.scope.as_str(),
            path: self.path.clone(),
            exists: self.exists,
            expected_revision: None,
        }
    }
}

pub(super) struct EvalContext<'a> {
    pub(super) location: &'a ControlLocation,
    pub(super) entries: &'a [Value],
    pub(super) runtime: &'a [Value],
    pub(super) style: Style,
    pub(super) global_dir: &'a str,
    pub(super) targets: &'a [ResolvedTarget],
    pub(super) managed_plugins: &'a [ManagedDesktopPlugin],
    pub(super) package_versions: &'a HashMap<String, PackageVersionInfo>,
    pub(super) existing_entrypoints: Option<&'a HashSet<String>>,
    pub(super) discovery_loaders: Option<&'a [Vec<String>]>,
    pub(super) local_identities: &'a HashMap<String, LocalIdentity>,
}

pub(super) struct SnapshotBase {
    pub(super) runtime: Vec<RuntimeEntry>,
    pub(super) runtime_source_ids: HashMap<String, String>,
    pub(super) runtime_by_id: HashMap<String, RuntimeEntry>,
    pub(super) documents: Vec<ConfigDocumentView>,
    pub(super) source_orders: Vec<f64>,
}

pub(super) struct Overlay<'a> {
    pub(super) service_path: &'a str,
    pub(super) plugins: &'a [PluginConfigEntry],
    pub(super) scope: Scope,
}

pub(super) struct Evaluated {
    pub(super) snapshot: Snapshot,
    pub(super) sequence: AppliedSequence,
    pub(super) documents: Vec<ConfigDocumentView>,
}
