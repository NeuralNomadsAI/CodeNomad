//! Saved remote CodeNomad server profiles (`Owner::State.remoteServers`) and relay operations.
mod links;
mod profiles;
mod relay;
#[cfg(test)]
pub(crate) mod tests;

use crate::{backend::Backend, pairing::TlsPin};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use links::{
    carries_credentials, classify_link, display_name, id_ok, link_default_name, valid_ssh_host,
};
pub use profiles::{
    append_profile, forget, list_ssh_hosts, mutate_profiles, new_server_id, parse_profiles,
    probe_with_pin,
};
pub use relay::{
    admit_profile, check_relayed_response, open_profile, relay_error, relay_response_failure,
    relay_status_failure, save_paired_profile, save_paired_profile_auto_named,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshConfig {
    pub host: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServerProfile {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub skip_tls_verify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tls_pin: Option<TlsPin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshConfig>,
    #[serde(flatten, default)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeNomadLink {
    Pairing {
        base_url: String,
        entry_url: String,
        tls_pin: Option<TlsPin>,
    },
    Address {
        base_url: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerError {
    Required,
    Credentials,
    Invalid,
    SecretEntryForbidden,
    TlsError,
    PinMismatch,
    Auth,
    PairingExpired,
    PairingLinkInvalid,
    PairingRateLimited,
    PairingUnavailable,
    PairingFull,
    InUse,
    Save,
    Conflict,
    Unreachable,
    SshUnavailable,
    SshHostKey,
    SshAuth,
    Identity,
}

impl ServerError {
    pub fn error_key(self) -> &'static str {
        match self {
            Self::Required => "settings.servers.dialog.errorRequired",
            Self::Credentials => "folderSelection.browseMenu.errorCredentials",
            Self::Invalid => "folderSelection.browseMenu.errorInvalid",
            Self::SecretEntryForbidden => "remoteBrowse.secretEntryForbidden",
            Self::TlsError => "remoteBrowse.tlsError",
            Self::PinMismatch => "remoteBrowse.tlsPinMismatch",
            Self::Auth => "authRecovery.credentials",
            Self::PairingExpired => "remoteBrowse.pairingExpired",
            Self::PairingLinkInvalid => "remoteBrowse.pairingLinkInvalid",
            Self::PairingRateLimited => "remoteBrowse.pairingRateLimited",
            Self::PairingUnavailable => "remoteBrowse.pairingUnavailable",
            Self::PairingFull => "remoteControl.approval.full",
            Self::InUse => "remoteRestore.inUse",
            Self::Save => "settings.preferenceSaveFailed",
            Self::Conflict => "settings.servers.saveConflict",
            Self::Unreachable => "remoteBrowse.unreachable",
            Self::SshUnavailable => "rune.servers.sshUnavailable",
            Self::SshHostKey => "rune.servers.sshHostKey",
            Self::SshAuth => "rune.servers.sshAuth",
            Self::Identity => "rune.servers.identityChanged",
        }
    }

    fn from_code(code: Option<&str>) -> Self {
        match code {
            Some("save") => Self::Save,
            Some("secret_entry_forbidden") => Self::SecretEntryForbidden,
            Some("required") => Self::Required,
            Some("credentials") => Self::Credentials,
            Some("invalid") => Self::Invalid,
            Some("tls_error") => Self::TlsError,
            Some("tls_pin_mismatch") => Self::PinMismatch,
            Some("auth" | "needs_credentials") => Self::Auth,
            Some("pairing_expired") => Self::PairingExpired,
            Some("pairing_link_invalid") => Self::PairingLinkInvalid,
            Some("pairing_rate_limited") => Self::PairingRateLimited,
            Some("pairing_unavailable") => Self::PairingUnavailable,
            Some("approval_full" | "invitation_full") => Self::PairingFull,
            Some("in_use") => Self::InUse,
            Some("invalid_server") => Self::Unreachable,
            Some("ssh_unavailable") => Self::SshUnavailable,
            Some("ssh_host_key") => Self::SshHostKey,
            Some("ssh_auth") => Self::SshAuth,
            Some("unknown_server") => Self::Identity,
            _ => Self::Unreachable,
        }
    }
}

pub fn same_destination(a: &RemoteServerProfile, b: &RemoteServerProfile) -> bool {
    a.id == b.id
        && a.base_url == b.base_url
        && a.skip_tls_verify == b.skip_tls_verify
        && a.tls_pin == b.tls_pin
        && a.ssh == b.ssh
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteAdmissionError {
    Refused,
    Unauthorized,
    Unreachable,
    PinMismatch,
}

impl std::fmt::Display for RemoteAdmissionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str("remote backend refused"),
            Self::Unauthorized => f.write_str("remote backend unauthorized"),
            Self::Unreachable => f.write_str("remote backend unreachable"),
            Self::PinMismatch => {
                f.write_str("Server certificate changed. Pair again with a new link.")
            }
        }
    }
}

impl std::error::Error for RemoteAdmissionError {}

fn with_local_origin(
    builder: crate::http::RequestBuilder,
    backend: &Backend,
) -> crate::http::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(origin) = crate::http::strict_loopback_origin(&backend.base) {
        return builder.header(reqwest::header::ORIGIN, origin);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = backend;
    builder
}
