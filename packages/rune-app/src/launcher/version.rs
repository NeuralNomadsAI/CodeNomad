pub(crate) use crate::workspace::saved_server::{UpdateOffer, VersionMeta};
use crate::{State, backend::Backend};

/// The server whose release feed updates this application: on desktop, this computer's own, even
/// while the window shows a saved server.
pub(crate) fn update_backend(s: &State) -> Option<Backend> {
    match s.screen.launcher() {
        Some(l) if cfg!(mobile) => l.connection.clone(),
        Some(l) => l.host().cloned(),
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
        Some(l) => super::saved_server::host_version_meta(l),
        None => s.version_refresh.direct.as_ref(),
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
