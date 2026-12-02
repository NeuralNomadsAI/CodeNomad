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
    #[cfg(target_os = "android")]
    return s.desktop_updates.offer();
    #[cfg(not(target_os = "android"))]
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
    pub servers_manageable: Option<bool>,
    pub secret_entry_allowed: Option<bool>,
    /// The server saw this client on its own machine (`localRequest`).
    pub local_request: Option<bool>,
}

impl VersionMeta {
    pub(crate) fn allows_server_add(&self) -> bool {
        self.servers_manageable.unwrap_or(true)
    }

    pub(crate) fn allows_secret_entry(&self) -> bool {
        self.secret_entry_allowed.unwrap_or(false)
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
        // The server's alpha offer targets Rune. The native updater verifies its
        // manifest on demand; the server's preview offer targets Tauri.
        let update = (value["update"]["channel"].as_str() == Some("alpha"))
            .then(|| {
                non_empty(&value["update"]["version"])
                    .zip(
                        non_empty(&value["update"]["url"])
                            .and_then(|url| codenomad_client::settings::info::release_link(&url)),
                    )
                    .map(|(version, url)| UpdateOffer { version, url })
            })
            .flatten();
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
