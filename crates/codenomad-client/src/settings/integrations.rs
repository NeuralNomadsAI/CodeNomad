//! OpenCode integrations catalog, host installation and per-session attachment client.
mod api;
mod events;
mod parse;
#[cfg(test)]
mod tests;
mod transport;

pub use api::{
    attach_host, detach_host, install_catalog, install_host, list_hosts, load, load_display,
    read_binding, resolve_directory,
};
pub(crate) use events::{change_event, session_stream_event};
pub use events::{is_integration_refresh_event, valid_docs_url, valid_integration_id};
pub use parse::parse_binding;
#[cfg(target_arch = "wasm32")]
pub use transport::post_web_receipt;

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegrationFamily {
    Native,
    VendorMcp,
    Api,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogState {
    Fresh,
    Stale,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogStatus {
    Preview,
    Stable,
    Deprecated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegrationScope {
    Global,
    Project,
}

impl IntegrationScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginRuntime {
    Loaded,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeState {
    Absent,
    Inactive,
    Failed,
    Unsupported,
    NonConforming,
    Unknown,
    Ok,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostState {
    Absent,
    Incompatible,
    Outdated,
    Ok,
    Unknown,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostAction {
    Install,
    Update,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostStatus {
    pub state: HostState,
    pub part_version: Option<String>,
    pub expected_range: Option<String>,
    pub app_version: Option<String>,
    pub action: Option<HostAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    None,
    Connected,
    SignedOut,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionView {
    pub offers: Option<u32>,
    pub state: Option<ConnectionState>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationStatus {
    pub version: String,
    pub host: Option<HostStatus>,
    pub connection: Option<ConnectionView>,
    pub notices: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationApp {
    pub name: String,
    pub versions: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationPlugin {
    pub declared: bool,
    pub runtime: Option<PluginRuntime>,
    pub runtime_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfiguredSourceRef {
    pub scope: IntegrationScope,
    pub entry_index: usize,
    pub expected_revision: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationView {
    pub id: String,
    pub display_name: String,
    pub family: IntegrationFamily,
    pub summary: BTreeMap<String, String>,
    pub app: IntegrationApp,
    pub docs: Option<String>,
    pub catalog_status: CatalogStatus,
    pub configured: bool,
    pub plugin: IntegrationPlugin,
    pub ambiguous: bool,
    pub scopes: Vec<IntegrationScope>,
    pub configured_sources: Vec<ConfiguredSourceRef>,
    pub configured_rules: Vec<ConfiguredSourceRef>,
    pub version: Option<String>,
    pub outdated: bool,
    pub state: RuntimeState,
    pub status: Option<IntegrationStatus>,
}

impl IntegrationView {
    pub fn installable(&self) -> bool {
        !self.ambiguous && !self.plugin.declared && self.plugin.runtime.is_none()
    }

    pub fn recognized(&self) -> bool {
        self.configured || self.plugin.declared || self.plugin.runtime.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationsSnapshot {
    pub directory: String,
    pub catalog_state: CatalogState,
    pub fetched_at: Option<String>,
    pub integrations: Vec<IntegrationView>,
    pub ambiguous_sources: Vec<ConfiguredSourceRef>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostOffer {
    pub offer_id: String,
    pub label: String,
    pub document: Option<String>,
    pub app_version: Option<String>,
    pub protocol_ok: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingState {
    None,
    Unknown,
    Attached(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed,
    Updated,
    Unchanged,
    Refused,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachOutcome {
    Attached,
    Busy,
    Gone,
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetachOutcome {
    Detached,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationError {
    RouteUnsupported,
    Code(String),
    Failed,
}

pub type IntegrationResult<T> = std::result::Result<T, IntegrationError>;
