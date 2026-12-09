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
    match s.screen.launcher() {
        Some(l) => l.version_meta.as_ref(),
        None => s.version_refresh.direct.as_ref(),
    }?
    .update
    .clone()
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
    /// The server saw this client on its own machine (`localRequest`).
    pub local_request: Option<bool>,
}

impl VersionMeta {
    pub(crate) fn allows_servers(&self) -> bool {
        self.servers_usable.unwrap_or(true)
    }

    pub(crate) fn allows_server_add(&self) -> bool {
        self.servers_manageable.unwrap_or(true)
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
        let local = value
            .get("localRequest")
            .and_then(serde_json::Value::as_bool);
        let servers_usable = value
            .get("serversUsable")
            .and_then(serde_json::Value::as_bool)
            .or(local);
        let servers_manageable_flag = value
            .get("serversManageable")
            .and_then(serde_json::Value::as_bool)
            .or(local);
        let servers_manageable = match (servers_usable, servers_manageable_flag) {
            (Some(u), Some(m)) => Some(u && m),
            (Some(u), None) => Some(u),
            (None, Some(m)) => Some(m),
            (None, None) => None,
        };
        let secret_entry_allowed = value
            .get("secretEntryAllowed")
            .and_then(serde_json::Value::as_bool)
            .or(local);
        let meta = Self {
            server_version: non_empty(&value["serverVersion"]),
            ui_version: non_empty(&value["ui"]["version"]),
            ui_source,
            update,
            update_feed,
            update_pending,
            servers_usable,
            servers_manageable,
            secret_entry_allowed,
            local_request: local,
        };
        (meta.server_version.is_some()
            || meta.ui_version.is_some()
            || meta.ui_source.is_some()
            || meta.update.is_some()
            || meta.update_feed.is_some()
            || meta.update_pending)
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
        let read_only = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false,
            "serversUsable": true,
            "serversManageable": false,
            "secretEntryAllowed": false
        }))
        .unwrap();
        assert!(read_only.allows_servers());
        assert!(!read_only.allows_server_add());
        assert!(!read_only.allows_secret_entry());

        let disabled = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false,
            "serversUsable": false,
            "serversManageable": true,
            "secretEntryAllowed": true
        }))
        .unwrap();
        assert!(!disabled.allows_servers());
        assert!(!disabled.allows_server_add());
        assert!(!disabled.allows_secret_entry());

        let remote_legacy = VersionMeta::from_json(&json!({
            "serverVersion": "1.2.0",
            "localRequest": false
        }))
        .unwrap();
        assert!(!remote_legacy.allows_servers());
        assert!(!remote_legacy.allows_server_add());
        assert!(!remote_legacy.allows_secret_entry());
    }
}
