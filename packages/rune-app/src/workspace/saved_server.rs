use crate::{backend::Backend, catalog::Project};
use codenomad_client::settings::servers::RemoteServerProfile;
use rune::edit::TextEdit;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateOffer {
    pub version: String,
    pub url: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct VersionMeta {
    pub server_version: Option<String>,
    pub ui_version: Option<String>,
    pub ui_source: Option<String>,
    pub update: Option<UpdateOffer>,
    pub update_feed: Option<String>,
    pub update_pending: bool,
    pub servers_usable: Option<bool>,
    pub servers_manageable: Option<bool>,
    pub secret_entry_allowed: Option<bool>,
    pub saved_profile_open: bool,
    pub sidecars_allowed: bool,
    /// The server saw this client on its own machine (`localRequest`).
    pub local_request: Option<bool>,
}

impl VersionMeta {
    #[cfg(test)]
    pub(crate) fn fixture_local_servers() -> Self {
        Self {
            servers_usable: Some(true),
            servers_manageable: Some(true),
            secret_entry_allowed: Some(true),
            saved_profile_open: true,
            local_request: Some(true),
            ..Default::default()
        }
    }

    pub(crate) fn allows_servers(&self) -> bool {
        self.servers_usable.unwrap_or(false)
    }

    pub(crate) fn allows_saved_profile_open(&self) -> bool {
        self.allows_servers() && self.saved_profile_open
    }

    pub(crate) fn allows_server_add(&self) -> bool {
        self.allows_servers() && self.servers_manageable.unwrap_or(false)
    }

    pub(crate) fn allows_secret_entry(&self) -> bool {
        self.allows_servers() && self.secret_entry_allowed.unwrap_or(false)
    }

    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let non_empty = |v: &Value| {
            v.as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        let ui_source = non_empty(&value["ui"]["source"])
            .filter(|source| !source.eq_ignore_ascii_case("missing"));
        let update_feed = non_empty(&value["updateFeed"]);
        // Rune offers arrive in `update` (marked `rune: true` or legacy `channel: "alpha"`)
        // or in `runeUpdate` (on `stable`, isolated from Tauri's `update: null` contract).
        // Non-Rune preview/stable offers target Tauri and are ignored here.
        let rune_offer = if value["update"]["rune"].as_bool() == Some(true)
            || value["update"]["channel"].as_str() == Some("alpha")
        {
            Some(&value["update"])
        } else if value["runeUpdate"]["rune"].as_bool() == Some(true) {
            Some(&value["runeUpdate"])
        } else {
            None
        };
        let update = rune_offer.and_then(|offer| {
            non_empty(&offer["version"])
                .zip(
                    non_empty(&offer["url"])
                        .and_then(|url| codenomad_client::settings::info::release_link(&url)),
                )
                .map(|(version, url)| UpdateOffer { version, url })
        });
        let update_pending = update_feed.as_deref().is_some_and(|feed| {
            feed.eq_ignore_ascii_case("preview") || feed.eq_ignore_ascii_case("alpha")
        }) && value.get("update").is_none();
        let local_request = value.get("localRequest").map(|v| v.as_bool() == Some(true));
        let local = local_request == Some(true);
        let servers_usable_bool = value
            .get("serversUsable")
            .and_then(Value::as_bool)
            .unwrap_or(local);
        let servers_manageable_bool = servers_usable_bool
            && value
                .get("serversManageable")
                .and_then(Value::as_bool)
                .unwrap_or(local);
        let secret_entry_allowed_bool = servers_usable_bool
            && value
                .get("secretEntryAllowed")
                .and_then(Value::as_bool)
                .unwrap_or(local);
        let saved_profile_open = value["capabilities"]
            .as_array()
            .is_some_and(|items| items.iter().any(|cap| cap == "saved-profile-open"));
        let has_policy = value.get("localRequest").is_some()
            || value.get("sidecarsAllowed").is_some()
            || value.get("serversUsable").is_some()
            || value.get("serversManageable").is_some()
            || value.get("secretEntryAllowed").is_some()
            || value.get("capabilities").is_some();
        let meta = Self {
            server_version: non_empty(&value["serverVersion"]),
            ui_version: non_empty(&value["ui"]["version"]),
            ui_source,
            update,
            update_feed,
            update_pending,
            servers_usable: Some(servers_usable_bool),
            servers_manageable: Some(servers_manageable_bool),
            secret_entry_allowed: Some(secret_entry_allowed_bool),
            saved_profile_open,
            sidecars_allowed: value["sidecarsAllowed"] == true,
            local_request,
        };
        (meta.server_version.is_some()
            || meta.ui_version.is_some()
            || meta.ui_source.is_some()
            || meta.update.is_some()
            || meta.update_feed.is_some()
            || meta.update_pending
            || has_policy)
            .then_some(meta)
    }
}

#[derive(Default, PartialEq)]
pub(crate) struct RemoteRecentsSnapshot {
    pub(crate) folders: Vec<Value>,
    pub(crate) sidecars: HashMap<String, u64>,
    pub(crate) devices: Value,
}

// Tab captures of a connection share the result of writes completed while another tab is active.
pub(crate) type RecentFolders = std::sync::Arc<std::sync::Mutex<Option<RemoteRecentsSnapshot>>>;

#[derive(Clone)]
pub(crate) struct Connection {
    pub(crate) backend: Backend,
    pub(crate) server: String,
    pub(crate) projects: Vec<Project>,
    pub(crate) version_meta: Option<VersionMeta>,
}

#[derive(Clone)]
pub(crate) struct Selection {
    pub(crate) profile: RemoteServerProfile,
    pub(crate) connection: Option<Connection>,
    pub(crate) allow_secrets: bool,
    pub(crate) expected_server: Option<String>,
    pub(crate) recent_folders: RecentFolders,
    pub(crate) username: TextEdit,
    pub(crate) pairing: TextEdit,
    pub(crate) info_open: bool,
}

#[cfg(test)]
impl Selection {
    pub(crate) fn allows_secrets(&self) -> bool {
        self.allow_secrets
    }

    pub(crate) fn fixture_connected(
        profile: RemoteServerProfile,
        backend: Backend,
        server: String,
    ) -> Self {
        Self {
            profile,
            connection: Some(Connection {
                backend,
                server: server.clone(),
                projects: Vec::new(),
                version_meta: None,
            }),
            allow_secrets: false,
            expected_server: Some(server),
            recent_folders: Default::default(),
            username: TextEdit::default(),
            pairing: TextEdit::default(),
            info_open: false,
        }
    }
}

pub(crate) fn now_epoch_ms() -> u64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now().max(0.0) as u64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    }
}

pub(crate) fn same_remote_server(a: &Backend, b: &Backend) -> bool {
    // Closing a Settings observer expires its live attestation, not the relay identity.
    if a.client.relayed() || b.client.relayed() {
        return a.client.same_relay_generation(&b.client)
            && a.client.server_identity() == b.client.server_identity();
    }
    a.base == b.base
        && !a.client.attestation_revoked()
        && !b.client.attestation_revoked()
        && a.client.server_identity() == b.client.server_identity()
}

pub(crate) fn device_tab_key(profile: &str, server: &str, path: &str, sidecar: bool) -> String {
    let path = if sidecar {
        path.to_owned()
    } else {
        codenomad_client::server_path_comparison_key(path)
            .map(|p| p.into_owned())
            .unwrap_or_else(|| path.to_owned())
    };
    codenomad_client::speech::sha256_bytes_hex(
        json!([profile, server, path, sidecar])
            .to_string()
            .as_bytes(),
    )
}
