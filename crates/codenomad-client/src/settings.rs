//! Host-owned configuration and appearance, independent of any project location.
pub mod config_files;
pub mod images;
pub mod info;
pub mod integrations;
pub mod memory;
pub mod missions;
mod opencode_actions;
mod opencode_status;
mod owner;
pub mod provider_auth;
mod providers;
pub mod remote;
pub mod server_admin;
pub mod servers;
pub mod speech;
pub mod stats;
mod watch;
pub mod websearch;

use crate::{
    backend::{Backend, read_json},
    history::Result,
};
pub use opencode_actions::{
    BinaryValidation, InstallError, LoginStartError, LoginStartState, OpenCodeLogs,
    install_opencode, install_opencode_checked, local_opencode_offer, opencode_local,
    opencode_login_start, opencode_logs, opencode_offer, set_opencode_login_start,
    validate_opencode_binary,
};
pub use opencode_status::{
    LegacyReplacement, OpenCodeStatus, opencode_status, parse_legacy_replacement,
};
pub use owner::{Owner, PatchOutcome, mutate_recent_folders};
pub use providers::{Provider, providers};
pub(crate) use providers::{mission_catalog_change, provider_change};
pub use watch::PreferencesWatch;

async fn session_directory(backend: &Backend, workspace: &str, session: &str) -> Result<String> {
    if !crate::history::valid_id(workspace) || !crate::history::valid_id(session) {
        return Err("Invalid session Location".into());
    }
    let url = format!(
        "{}workspaces/{workspace}/instance/api/session/{session}",
        backend.base
    );
    let value = read_json(backend.client.get(url).send().await?.error_for_status()?).await?;
    let record = &value["data"];
    let location = &record["location"];
    if record["id"] != session || location.get("workspaceID").is_some() {
        return Err("Invalid session Location".into());
    }
    location["directory"]
        .as_str()
        .filter(|path| crate::absolute_server_path(path))
        .map(str::to_owned)
        .ok_or_else(|| "Invalid session directory".into())
}
