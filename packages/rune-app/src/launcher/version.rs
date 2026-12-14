use crate::{State, backend::Backend};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateOffer {
    pub version: String,
    pub url: String,
}

pub(crate) fn update_backend(s: &State) -> Option<Backend> {
    match s.screen.launcher() {
        Some(l) => l.connection.clone(),
        None => crate::settings::bound_backend(s),
    }
}

pub(crate) fn update_offer(s: &State) -> Option<UpdateOffer> {
    #[cfg(mobile)]
    return s.desktop_updates.offer();
    #[cfg(not(mobile))]
    {
        let offer = server_update_offer(s);
        #[cfg(not(target_arch = "wasm32"))]
        let offer = offer.or_else(|| s.desktop_updates.offer());
        offer
    }
}

pub(crate) fn server_update_offer(s: &State) -> Option<UpdateOffer> {
    update_meta(s)?.update.clone()
}

pub(super) fn update_meta(s: &State) -> Option<&VersionMeta> {
    match s.screen.launcher() {
        Some(l) if l.project.is_none() => super::saved_server::host_version_meta(l),
        Some(l) => l.version_meta.as_ref(),
        None => s.version_refresh.direct.as_ref(),
    }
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

    pub(super) fn from_json(value: &serde_json::Value) -> Option<Self> {
        let non_empty = |v: &serde_json::Value| {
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
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(local);
        let servers_manageable_bool = servers_usable_bool
            && value
                .get("serversManageable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(local);
        let secret_entry_allowed_bool = servers_usable_bool
            && value
                .get("secretEntryAllowed")
                .and_then(serde_json::Value::as_bool)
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn from_json_surfaces_rune_stable_offer_to_alpha_and_blocks_tauri_offers() {
        let rune_url = "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1";
        let alpha_to_stable = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.1-alpha-20261202-b4e646c6",
            "updateFeed": "alpha",
            "update": {
                "version": "1.2.1",
                "tag": "rune-v1.2.1",
                "channel": "stable",
                "rune": true,
                "url": rune_url
            }
        }))
        .expect("alpha client parses rune-v1.2.1 stable offer");
        assert_eq!(
            alpha_to_stable.update,
            Some(UpdateOffer {
                version: "1.2.1".into(),
                url: rune_url.into(),
            })
        );

        let stable_rune = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "updateFeed": "stable",
            "update": null,
            "runeUpdate": {
                "version": "1.2.1",
                "tag": "rune-v1.2.1",
                "channel": "stable",
                "rune": true,
                "url": rune_url
            }
        }))
        .expect("stable client parses rune-v1.2.1 runeUpdate offer");
        assert_eq!(
            stable_rune.update,
            Some(UpdateOffer {
                version: "1.2.1".into(),
                url: rune_url.into(),
            })
        );

        let tauri_stable = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "updateFeed": "stable",
            "update": {
                "version": "1.2.1",
                "tag": "v1.2.1",
                "channel": "stable",
                "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1"
            }
        }))
        .expect("meta parses without non-Rune offer");
        assert_eq!(tauri_stable.update, None);
    }

    #[test]
    fn from_json_tracks_servers_usable_and_secret_entry_policy() {
        let incomplete = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0"
        }))
        .unwrap();
        assert!(!incomplete.allows_servers());
        assert!(!incomplete.allows_saved_profile_open());
        assert!(!incomplete.allows_server_add());
        assert!(!incomplete.allows_secret_entry());

        let plaintext_local = VersionMeta::from_json(&json!({
            "localRequest": true,
            "capabilities": ["saved-profile-open"]
        }))
        .unwrap();
        assert!(plaintext_local.allows_servers());
        assert!(plaintext_local.allows_saved_profile_open());
        assert!(plaintext_local.allows_server_add());
        assert!(plaintext_local.allows_secret_entry());

        let local_without_open_cap = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": true,
            "capabilities": ["workspaces"]
        }))
        .unwrap();
        assert!(local_without_open_cap.allows_servers());
        assert!(!local_without_open_cap.allows_saved_profile_open());
        assert!(local_without_open_cap.allows_server_add());

        let paired_browser = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false,
            "serversUsable": true,
            "serversManageable": true,
            "secretEntryAllowed": true,
            "capabilities": ["saved-profile-open"]
        }))
        .unwrap();
        assert!(paired_browser.allows_servers());
        assert!(paired_browser.allows_saved_profile_open());
        assert!(paired_browser.allows_server_add());
        assert!(paired_browser.allows_secret_entry());

        let read_only = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false,
            "serversUsable": true,
            "serversManageable": false,
            "secretEntryAllowed": false,
            "capabilities": ["saved-profile-open"]
        }))
        .unwrap();
        assert!(read_only.allows_servers());
        assert!(read_only.allows_saved_profile_open());
        assert!(!read_only.allows_server_add());
        assert!(!read_only.allows_secret_entry());

        let disabled = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false,
            "serversUsable": false,
            "serversManageable": true,
            "secretEntryAllowed": true,
            "capabilities": ["saved-profile-open"]
        }))
        .unwrap();
        assert!(!disabled.allows_servers());
        assert!(!disabled.allows_saved_profile_open());
        assert!(!disabled.allows_server_add());
        assert!(!disabled.allows_secret_entry());

        let remote_legacy = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false,
            "capabilities": ["saved-profile-open"]
        }))
        .unwrap();
        assert!(!remote_legacy.allows_servers());
        assert!(!remote_legacy.allows_saved_profile_open());
        assert!(!remote_legacy.allows_server_add());
        assert!(!remote_legacy.allows_secret_entry());
    }
}
