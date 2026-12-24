//! `settings/service.ts` and `server/routes/settings.ts` for the owners the UI uses: `config.yaml`
//! owners and `state.yaml`'s `ui`, shared with the TypeScript server, and the OpenCode config files.
mod conditional;
pub mod config_files;
mod device_tabs;
pub mod document;
mod migrate;
mod normalize;
mod palette;
mod patches;
pub mod profile;
mod publish;
mod remote_project_history;
pub(crate) mod remote_servers;
mod routes;
pub(crate) mod sound_providers;
mod store;

use std::sync::Mutex;

use axum::http::StatusCode as Status;
#[cfg(test)]
use axum::{
    extract::{Query, State},
    response::IntoResponse,
};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
#[cfg(test)]
use uuid::Uuid;

#[cfg(test)]
use crate::Shared;
use crate::{App, Error, error};
#[cfg(test)]
use document::owner;
use document::{Doc, Location, Unreadable};
#[cfg(test)]
use normalize::{
    assert_voice_conversation_patch, check_conversation_default, host_only, normalize_server, sanitize_server,
    speech_pairing,
};
pub(crate) use normalize::{check_memory_patch, server_log_level};
pub(crate) use publish::publish_with_order;
#[cfg(test)]
use publish::sanitized;
pub use routes::routes;
pub(crate) use routes::{RECENT_FOLDERS_REVISION, forget_device_tabs, notify_device_tabs_changed};
#[cfg(test)]
use routes::{SERVER_PROFILES_REVISION, patch_state, read_state};

pub struct Settings {
    pub location: Location,
    write: Mutex<()>,
    #[cfg(test)]
    write_enter: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    #[cfg(test)]
    write_exit: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    #[cfg(test)]
    desktop_voice_env: Mutex<Option<(Option<String>, String)>>,
    #[cfg(test)]
    speech_env: Mutex<Option<(Option<String>, Option<String>)>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Config,
    State,
}

pub enum Failure {
    Invalid(String),
    Unreadable,
    HostOnly,
    /// `MissionPreferenceConflictError`
    Conflict,
    PaletteConflict,
    ServerProfilesConflict,
    RecentFoldersChanged,
}
impl Failure {
    pub fn message(self) -> String {
        match self {
            Failure::Invalid(message) => message,
            Failure::Unreadable => "Settings document could not be read authoritatively".into(),
            Failure::HostOnly => "This setting can be changed on the host only".into(),
            Failure::Conflict => "Mission preferences changed; reload before saving".into(),
            Failure::PaletteConflict => "Palette presets changed; reload before saving".into(),
            Failure::ServerProfilesConflict => "Saved servers changed; reload before saving".into(),
            Failure::RecentFoldersChanged => "Recent folders changed; reload before saving".into(),
        }
    }
    fn response(self) -> Error {
        let status = match self {
            Failure::Invalid(_) => Status::BAD_REQUEST,
            Failure::Unreadable => Status::SERVICE_UNAVAILABLE,
            Failure::HostOnly => Status::FORBIDDEN,
            Failure::Conflict | Failure::PaletteConflict | Failure::ServerProfilesConflict => Status::CONFLICT,
            Failure::RecentFoldersChanged => Status::PRECONDITION_FAILED,
        };
        error(status, &self.message())
    }
}
impl From<Unreadable> for Failure {
    fn from(_: Unreadable) -> Self {
        Failure::Unreadable
    }
}

/// `mergePatchOwner` for other domains (memory, SideCars, Stats), published like the reference's.
pub fn patch_owner(app: &App, kind: Kind, name: &str, patch: Value) -> Result<Value, Failure> {
    patch_owner_checked(app, kind, name, patch, |_, _| Ok(()), || {})
}

/// `mergePatchOwner` with a pre-commit authorization check and post-commit hook executed under the
/// settings write lock.
pub fn patch_owner_checked(
    app: &App,
    kind: Kind,
    name: &str,
    patch: Value,
    check: impl FnMut(&Doc, &Doc) -> Result<(), Failure>,
    on_committed: impl FnOnce(),
) -> Result<Value, Failure> {
    let (saved, _) = app.settings.patch_checked_committed(kind, name, &patch, &[], check, |saved, order| {
        on_committed();
        publish_with_order(app, kind, name, saved.clone(), order);
    })?;
    Ok(saved)
}

#[cfg(test)]
mod tests;
