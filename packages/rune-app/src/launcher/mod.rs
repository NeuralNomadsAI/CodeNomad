//! One serialized opening action at a time; HTTP never runs on the UI thread.
pub(crate) mod clone;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod cold_switch_tests;
mod connection;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod desktop_updates;
pub(crate) mod meta;
#[cfg(all(test, target_os = "windows"))]
pub(crate) use desktop_updates::fixture_check as fixture_desktop_check;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop_updates::{
    start_install as start_desktop_update_install_for_version,
    trigger_check as trigger_desktop_update_check,
};
pub(crate) mod disconnected;
mod folders;
pub(crate) mod github_stars;
pub(crate) mod linked;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod managed_renewal_tests;
#[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
mod pairing_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod parity_tests;
pub(crate) mod placement;
mod projects;
pub(crate) mod recent;
#[cfg(target_arch = "wasm32")]
mod reopen;
pub(crate) mod saved_server;
pub(crate) mod search;
pub(crate) mod server_add;
mod sessions;
#[cfg(test)]
pub(crate) use sessions::bind as bind_for_test;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use sessions::bind_restored as bind_restored_for_test;
pub(crate) use sessions::{departing_display, pending_selection};

pub(crate) fn selection_pending(s: &State) -> bool {
    s.screen.launcher().is_some_and(|launcher| launcher.pending)
}
#[cfg(test)]
mod tests;
pub(crate) mod view;
mod visits;
use crate::{
    Phase, State,
    backend::Backend,
    catalog::{Project, Session, Sessions},
    history::Result,
};
use codenomad_client::{Receiver, bounded, runtime::Instant};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use connection::{
    ANDROID_QR_SCAN_MIME, apply_qr_scan_payload, finish_qr_scan_pick, qr_scan_error_key,
};
pub use connection::{connect, refresh_projects};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use connection::{open_url, qr_scan_available, show_password_field, start_qr_scan};

/// Browse: this machine's folder picker where it has one, else the connected server's folders.
pub fn browse(s: &mut State, tx: &mut Tx) {
    if s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_some())
    {
        folders::toggle(s);
    } else if crate::platform::folder_picker_available() {
        crate::platform::browse(s, tx);
    } else {
        folders::toggle(s);
    }
}
pub(crate) use placement::place;
pub(crate) use projects::set_project;
pub use projects::{choose_project, open, open_temporary_folder, restore};
#[cfg(target_arch = "wasm32")]
pub(crate) use reopen::reopen;
use rune::{Tx, edit::TextEdit};
#[cfg(target_arch = "wasm32")]
use sessions::attach;
#[cfg(feature = "test-support")]
pub use sessions::back;
use sessions::{
    bind, bind_created, dismiss_origin_panel, retire_session, retry_mission_conversation,
};
pub(crate) use sessions::{
    bind_search, can_close_session, can_rebind_session, choose_child_ticket, choose_destination,
    choose_mission_conversation, protected_session_ids,
};
pub use sessions::{
    can_change_session, can_open_child_session, can_visit, choose, close_session, create,
    create_blank, list, reload_session, visit,
};
use std::{collections::HashSet, future::Future};
pub(crate) use visits::Visits;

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
}

impl VersionMeta {
    pub(crate) fn allows_server_add(&self) -> bool {
        self.servers_manageable.unwrap_or(true)
    }

    pub(crate) fn allows_secret_entry(&self) -> bool {
        self.secret_entry_allowed.unwrap_or(false)
    }

    fn from_json(value: &serde_json::Value) -> Option<Self> {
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

pub struct Launcher {
    pub(crate) saved_server: Option<saved_server::Selection>,
    saved_server_connecting: bool,
    home_server: Option<saved_server::Connection>,
    pub address: TextEdit,
    pub password: TextEdit,
    pub folder: TextEdit,
    pub title: TextEdit,
    pub search: TextEdit,
    pub(crate) search_results: search::Search,
    pub show_title: bool,
    pub show_search: bool,
    pub visits: Visits,
    pub connection: Option<Backend>,
    pub(crate) authentication_required: bool,
    pub(crate) password_required: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) saved_pairing_origin: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) qr_scan_pending: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) qr_scan_generation: u64,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) qr_scan_read: Option<(u64, Receiver<std::result::Result<String, &'static str>>)>,
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) pairing_loopback_base: Option<String>,
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) pairing_store_dir: Option<std::path::PathBuf>,
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) qr_scan_enabled_for_test: bool,
    pub(crate) custom_names: Vec<(String, String)>,
    pub(crate) removed_recents: Vec<String>,
    recent_save_job: Option<(u64, Receiver<codenomad_client::settings::PatchOutcome>)>,
    pending_recent_save: Option<Vec<serde_json::Value>>,
    last_patched_recents: Option<Vec<serde_json::Value>>,
    pub(crate) recent_menu: rune_theme_codenomad::launcher::menu::State<State>,
    pub(crate) open_recent_menu: Option<String>,
    pub(crate) clone: clone::CloneState,
    pub(crate) disconnected: disconnected::DisconnectedState,
    pub(crate) catalogue_watch: Option<codenomad_client::stream::CatalogueWatch>,
    pub(crate) catalogue_generation: u64,
    pub(crate) workspace_stream_generation: u64,
    pub server_id: Option<String>,
    pub projects: Vec<Project>,
    pub project: Option<Project>,
    pub sessions: Vec<Session>,
    pub listed_sessions: HashSet<String>,
    pub next: Option<String>,
    pub(crate) linked: linked::Linked,
    pub(crate) consumed_cursors: HashSet<u64>,
    pub(crate) listing_epoch: u64,
    pub pending: bool,
    listing: bool,
    pub error: Option<&'static str>,
    pub creation_uncertain: bool,
    pub creation_uncertain_linked: Option<String>,
    pub openings: crate::workspace::opening::Openings,
    result: Option<Receiver<Result<Reply>>>,
    pending_stream_generation: u64,
    stopped_during_pending: std::collections::HashMap<String, (bool, bool)>,
    stopped_during_pending_overflow: bool,
    pub(super) pending_temporary_cleanup: Option<(Backend, String, Option<String>)>,
    pub(crate) pending_restore_intent: Option<String>,
    detached_reconcile: Option<(u64, HashSet<String>, Receiver<Option<Vec<Project>>>)>,
    detached_reconcile_trailing: bool,
    failed_detached_workspaces: HashSet<String>,
    pub(crate) rebind_after_send: Option<String>,
    pub(crate) adopt_recovered_for: Option<(String, Option<u64>)>,
    resume_after_job: bool,
    pub(crate) connection_generation: u64,
    pending_connection_generation: u64,
    selection_ticket: Option<u64>,
    cold_selection: Option<sessions::ColdSelection>,
    close_mission_reader_on_bind: bool,
    mission_navigation: Option<sessions::MissionNavigation>,
    rebinding_failed: bool,
    boot: Option<Receiver<Result<(Backend, crate::platform::LocalHost)>>>,
    host: Option<crate::platform::LocalHost>,
    managed_renewal: Option<connection::ManagedRenewal>,
    managed_renewal_failed_for: Option<Backend>,
    managed_renewal_attempts: u8,
    pub(crate) projects_stale: bool,
    projects_refresh: Option<(u64, Receiver<connection::ProjectsRefresh>)>,
    pub(crate) version_meta: Option<VersionMeta>,
    pub(crate) github_stars: github_stars::GithubStars,
    pub(crate) server_add: server_add::ServerAddState,
    folders: folders::Browser,
    pub(crate) session_menu: rune_theme_codenomad::action_menu::State<crate::State>,
    pub(crate) open_session_menu: Option<(String, bool, bool)>,
    pub(crate) focused_session_row: Option<String>,
    pub(crate) hovered_session_row: Option<String>,
    wake: rune::Waker,
}
enum Reply {
    Connected(Backend, Vec<Project>, String),
    SavedServerConnected(
        Backend,
        Vec<Project>,
        String,
        Option<Vec<serde_json::Value>>,
    ),
    SavedServerForgotten,
    ConnectFailed {
        error: &'static str,
        password_required: bool,
        clear_saved_pairing: bool,
    },
    AuthenticationExpired(Backend),
    Opened(crate::workspace::opening::Opening, Sessions, Restored),
    Listed(String, Sessions, Option<String>),
    Created(
        Backend,
        String,
        String,
        String,
        Option<u64>,
        Option<u64>,
        sessions::PlacementProof,
    ),
    CreatedUnbound(Session, String),
    CreatePrecheckFailed,
    CreateRejected,
    CreateUncertainLinked(String),
    Selected(Vec<(String, bool)>, Option<Selection>, Option<u64>),
    #[cfg(target_arch = "wasm32")]
    Reopened(crate::workspace::opening::Opening, Backend, String, String),
    Placed(Backend, String, String, bool, bool),
    PlacementUnconfirmed(crate::git::PlacementHold),
    PlacementReconciled(Backend, String, String, crate::git::PlacementHold),
}
type Selection = (Backend, String, Option<usize>, Instant, String);
enum Restored {
    Empty,
    Bound(Backend, String, String, sessions::PlacementProof),
    Missing(String, bool),
}
impl Launcher {
    pub(crate) fn project_backend(&self) -> Option<Backend> {
        if self.authentication_required {
            return None;
        }
        let mut backend = self.connection.clone()?;
        backend.workspace.clone_from(&self.project.as_ref()?.id);
        backend.session.clear();
        backend.session_directory = None;
        Some(backend)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn fixture() -> Self {
        Self::with_boot(std::sync::Arc::new(|| {}), None)
    }
    pub fn blocks_prompt(&self) -> bool {
        self.pending && !self.listing
    }
    pub(crate) fn can_select_session(&self) -> bool {
        !self.pending || self.cold_selection.is_some()
    }
    pub(crate) fn is_listing(&self) -> bool {
        self.listing
    }
    pub(crate) fn connection_generation(&self) -> u64 {
        self.connection_generation
    }
    pub(crate) fn is_qr_scan_pending(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.qr_scan_pending
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn qr_scan_platform_enabled(&self) -> bool {
        #[cfg(all(test, feature = "test-support"))]
        if self.qr_scan_enabled_for_test {
            return true;
        }
        cfg!(target_os = "android")
    }
}

pub(crate) fn cancel_pending_restore(s: &mut State) -> bool {
    let intent = s
        .workspace
        .as_ref()
        .map(|ui| ui.active_key().to_owned())
        .unwrap_or_else(|| "launcher".into());
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if !l.pending || l.pending_restore_intent.as_deref() != Some(intent.as_str()) {
        return false;
    }
    l.openings.revoke_intent(&intent);
    l.result = None;
    l.pending = false;
    l.listing = false;
    l.pending_restore_intent = None;
    l.selection_ticket = None;
    l.cold_selection = None;
    l.resume_after_job = false;
    l.stopped_during_pending.clear();
    l.stopped_during_pending_overflow = false;
    true
}

impl Launcher {
    #[cfg(test)]
    pub(crate) fn workspace_stream_online(&self) -> bool {
        self.detached_reconcile.is_none()
            && self.failed_detached_workspaces.is_empty()
            && (self.catalogue_watch.is_none()
                || self.workspace_stream_generation == 0
                || self.workspace_stream_generation % 2 == 1)
    }
    pub(crate) fn workspace_stream_online_for(&self, workspace_id: &str) -> bool {
        self.detached_reconcile.is_none()
            && !self.failed_detached_workspaces.contains(workspace_id)
            && (self.catalogue_watch.is_none()
                || self.workspace_stream_generation == 0
                || self.workspace_stream_generation % 2 == 1)
    }
    pub fn local_connection(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.host.is_some() && self.saved_server.is_none()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    pub fn state_directory(&self) -> Option<std::path::PathBuf> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.host.as_ref().and_then(|h| h.state_directory())
        }
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_owned_server(&self) -> bool {
        self.host.as_ref().is_some_and(|h| h.is_owned())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn booting(&self) -> bool {
        self.boot.is_some()
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn set_fixture_host(&mut self, host: crate::platform::LocalHost) {
        self.host = Some(host);
    }
    pub(crate) fn is_paired_session(&self) -> bool {
        self.connection
            .as_ref()
            .is_some_and(|backend| backend.client.is_paired_device())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn renew_managed_host(
        &self,
    ) -> Option<codenomad_client::Receiver<crate::platform::ManagedRenewal>> {
        self.host.as_ref()?.renew_managed_session()
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn pairing_store_dir(&self) -> Option<std::path::PathBuf> {
        #[cfg(all(test, feature = "test-support"))]
        {
            self.pairing_store_dir.clone()
        }
        #[cfg(not(all(test, feature = "test-support")))]
        {
            None
        }
    }
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) fn restore_saved_pairing_for_test(&mut self) {
        connection::restore_saved_pairing(self);
    }
    pub fn new(wake: rune::Waker) -> Self {
        let has_explicit_backend = crate::platform::setting("RUNE_BACKEND").is_some();
        let boot = if !has_explicit_backend {
            crate::platform::start_local(wake.clone())
        } else {
            None
        };
        let mut launcher = Self::with_boot(wake.clone(), boot);
        #[cfg(not(target_arch = "wasm32"))]
        if !has_explicit_backend && launcher.boot.is_none() {
            connection::restore_saved_pairing(&mut launcher);
        }
        launcher.github_stars = github_stars::GithubStars::start(wake);
        launcher
    }
    fn with_boot(
        wake: rune::Waker,
        boot: Option<Receiver<Result<(Backend, crate::platform::LocalHost)>>>,
    ) -> Self {
        let starting = boot.is_some();
        Self {
            saved_server: None,
            saved_server_connecting: false,
            home_server: None,
            address: TextEdit::new(crate::platform::default_backend()),
            password: TextEdit::new(crate::platform::setting("RUNE_PASSWORD").unwrap_or_default()),
            folder: TextEdit::new(""),
            title: TextEdit::new(""),
            search: TextEdit::new(""),
            search_results: Default::default(),
            show_title: false,
            show_search: false,
            visits: Visits::default(),
            connection: None,
            authentication_required: false,
            password_required: false,
            #[cfg(not(target_arch = "wasm32"))]
            saved_pairing_origin: None,
            #[cfg(not(target_arch = "wasm32"))]
            qr_scan_pending: false,
            #[cfg(not(target_arch = "wasm32"))]
            qr_scan_generation: 0,
            #[cfg(not(target_arch = "wasm32"))]
            qr_scan_read: None,
            #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
            pairing_loopback_base: None,
            #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
            pairing_store_dir: None,
            #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
            qr_scan_enabled_for_test: false,
            custom_names: Vec::new(),
            removed_recents: Vec::new(),
            recent_save_job: None,
            pending_recent_save: None,
            last_patched_recents: None,
            recent_menu: Default::default(),
            open_recent_menu: None,
            clone: Default::default(),
            disconnected: Default::default(),
            catalogue_watch: None,
            catalogue_generation: 0,
            workspace_stream_generation: 0,
            server_id: None,
            projects: vec![],
            project: None,
            sessions: vec![],
            listed_sessions: HashSet::new(),
            next: None,
            linked: Default::default(),
            consumed_cursors: HashSet::new(),
            listing_epoch: 0,
            pending: starting,
            listing: false,
            error: None,
            creation_uncertain: false,
            creation_uncertain_linked: None,
            openings: Default::default(),
            result: None,
            pending_stream_generation: 0,
            stopped_during_pending: std::collections::HashMap::new(),
            stopped_during_pending_overflow: false,
            pending_temporary_cleanup: None,
            pending_restore_intent: None,
            detached_reconcile: None,
            detached_reconcile_trailing: false,
            failed_detached_workspaces: HashSet::new(),
            rebind_after_send: None,
            adopt_recovered_for: None,
            resume_after_job: false,
            connection_generation: 0,
            pending_connection_generation: 0,
            selection_ticket: None,
            cold_selection: None,
            close_mission_reader_on_bind: false,
            mission_navigation: None,
            rebinding_failed: false,
            boot,
            host: None,
            managed_renewal: None,
            managed_renewal_failed_for: None,
            managed_renewal_attempts: 0,
            projects_stale: false,
            projects_refresh: None,
            version_meta: None,
            github_stars: github_stars::GithubStars::idle(),
            server_add: server_add::ServerAddState::default(),
            folders: Default::default(),
            session_menu: Default::default(),
            open_session_menu: None,
            focused_session_row: None,
            hovered_session_row: None,
            wake,
        }
    }
    #[cfg(test)]
    pub(crate) fn clear_pending_for_test(&mut self) {
        self.pending = false;
        self.result = None;
        self.cold_selection = None;
    }

    pub(crate) fn renewing_managed_session(&self) -> bool {
        self.managed_renewal.is_some()
    }
    pub(crate) fn start_managed_renewal(&mut self, expired: &Backend) -> bool {
        connection::start_managed_renewal(self, expired)
    }
    fn job(
        &mut self,
        error: &'static str,
        f: impl Future<Output = Result<Reply>> + crate::platform::TaskBound + 'static,
    ) {
        self.launch_job(error, false, f);
    }

    fn launch_job(
        &mut self,
        error: &'static str,
        cancel_on_close: bool,
        f: impl Future<Output = Result<Reply>> + crate::platform::TaskBound + 'static,
    ) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.pending_restore_intent = None;
        self.pending_connection_generation = self.connection_generation;
        self.pending_stream_generation = self.workspace_stream_generation;
        self.stopped_during_pending.clear();
        self.stopped_during_pending_overflow = false;
        self.catalogue_generation = self.catalogue_generation.wrapping_add(1);
        self.error = None;
        let origin = (error != "rune.connect_error")
            .then(|| self.connection.clone())
            .flatten();
        let (out, input) = bounded(1);
        self.result = Some(input);
        let wake = self.wake.clone();
        crate::platform::spawn(async move {
            // Only the operation label reaches the UI; responses and credentials stay private.
            let result = if cancel_on_close {
                let Some(result) = codenomad_client::runtime::until_closed(&out, f).await else {
                    return;
                };
                result
            } else {
                f.await
            };
            let result = match result {
                Ok(reply) => Ok(reply),
                Err(err)
                    if codenomad_client::http::authentication_expired(&err)
                        && let Some(origin) = origin =>
                {
                    if matches!(origin.authentication_status().await, Ok(false)) {
                        Ok(Reply::AuthenticationExpired(origin))
                    } else {
                        Err(error.into())
                    }
                }
                Err(_) => Err(error.into()),
            };
            let _ = out.send(result).await;
            wake();
        });
    }
}

const MAX_RECONCILE_ATTEMPTS: usize = 5;

fn spawn_detached_reconcile(l: &mut Launcher, generation: u64) {
    spawn_detached_reconcile_with(l, generation, HashSet::new());
}

fn spawn_detached_reconcile_with(l: &mut Launcher, generation: u64, opened_after: HashSet<String>) {
    let Some(backend) = l.connection.clone() else {
        return;
    };
    let (out, input) = bounded(1);
    l.detached_reconcile = Some((generation, opened_after, input));
    l.detached_reconcile_trailing = false;
    l.failed_detached_workspaces.clear();
    let wake = l.wake.clone();
    crate::platform::spawn(async move {
        let mut delay_ms = 1_000u64;
        for attempt in 0..MAX_RECONCILE_ATTEMPTS {
            match codenomad_client::runtime::until_closed(&out, backend.projects()).await {
                None => return,
                Some(Ok(projects)) => {
                    let _ = out.send(Some(projects)).await;
                    wake();
                    return;
                }
                Some(Err(_)) => {
                    if attempt + 1 == MAX_RECONCILE_ATTEMPTS {
                        let _ = out.send(None).await;
                        wake();
                        return;
                    }
                    if codenomad_client::runtime::until_closed(
                        &out,
                        crate::platform::sleep(std::time::Duration::from_millis(delay_ms)),
                    )
                    .await
                    .is_none()
                    {
                        return;
                    }
                    delay_ms = (delay_ms * 2).min(8_000);
                }
            }
        }
    });
}

pub(crate) fn can_retry_detached_workspace(s: &State, workspace_id: &str) -> bool {
    crate::workspace::has_detached_panels(s)
        && s.screen.launcher().is_some_and(|l| {
            l.failed_detached_workspaces.contains(workspace_id)
                && l.detached_reconcile.is_none()
                && !l.authentication_required
                && l.workspace_stream_generation % 2 == 1
        })
}

pub(crate) fn retry_detached_reconcile(s: &mut State) {
    if !crate::workspace::has_detached_panels(s) {
        return;
    }
    if let Some(l) = s.screen.launcher_mut()
        && !l.failed_detached_workspaces.is_empty()
        && l.detached_reconcile.is_none()
        && !l.authentication_required
        && l.workspace_stream_generation % 2 == 1
    {
        let generation = l.workspace_stream_generation;
        spawn_detached_reconcile(l, generation);
    }
}

pub(crate) fn session_loaded(s: &State) -> bool {
    s.files.is_some()
        || s.agent.is_some()
        || s.commands.is_some()
        || s.incoming.is_some()
        || s.composer.pending()
        || s.status_permissions.writing()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionRowFocus {
    Main,
    Copy,
    Reload,
    Overflow,
}

pub(crate) fn parse_session_row_focus(focused: &str) -> Option<(&str, SessionRowFocus)> {
    if let Some(id) = focused.strip_prefix("session-copy-") {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Copy));
    }
    if let Some(id) = focused.strip_prefix("session-reload-") {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Reload));
    }
    if let Some(rest) = focused.strip_prefix("session-actions-")
        && let Some(id) = rest.strip_suffix(":trigger")
    {
        return (!id.is_empty()).then_some((id, SessionRowFocus::Overflow));
    }
    if let Some(id) = focused.strip_prefix("session-") {
        if id.is_empty()
            || matches!(
                focused,
                "session-new"
                    | "session-search"
                    | "session-search-toggle"
                    | "session-search-bar"
                    | "session-select-all"
                    | "session-bulk-delete"
                    | "session-selection-clear"
                    | "session-selection-actions"
                    | "session-title"
                    | "session-create"
                    | "session-create-form"
                    | "session-list"
                    | "session-header"
                    | "session-stack"
            )
            || focused.starts_with("session-row-")
            || focused.starts_with("session-status-")
            || focused.starts_with("session-archived-")
            || focused.starts_with("session-select-")
            || focused.starts_with("session-archive-filter")
            || focused.starts_with("session-sort-filter")
            || focused.starts_with("session-worktree-filter")
            || focused.starts_with("session-filter-")
            || focused.starts_with("session-actions-")
        {
            return None;
        }
        return Some((id, SessionRowFocus::Main));
    }
    None
}

fn session_menu_state(
    s: &mut State,
) -> Option<&mut rune_theme_codenomad::action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.session_menu)
}

fn has_known_session(l: &Launcher, id: &str) -> bool {
    l.sessions.iter().any(|r| r.id == id)
        || l.linked.rows.iter().any(|r| r.id == id)
        || l.linked
            .pages
            .as_ref()
            .is_some_and(|pages| pages.rows.iter().any(|r| r.id == id))
        || l.search_results.rows.iter().any(|r| r.id == id)
        || l.connection
            .as_ref()
            .zip(l.project.as_ref())
            .is_some_and(|(backend, project)| backend.session_parent_id(project, id).is_some())
}

fn poll_session_menu(s: &mut State, tx: &mut Tx) -> bool {
    let focused_row = tx
        .focused()
        .and_then(|key| parse_session_row_focus(key).map(|(id, _)| id))
        .filter(|id| {
            s.screen
                .launcher()
                .is_some_and(|l| has_known_session(l, id))
        })
        .map(str::to_owned);
    let mut changed = false;
    if let Some(l) = s.screen.launcher_mut() {
        if l.focused_session_row != focused_row {
            l.focused_session_row = focused_row;
            changed = true;
        }
        if l.hovered_session_row
            .as_deref()
            .is_some_and(|id| !has_known_session(l, id))
        {
            l.hovered_session_row = None;
            changed = true;
        }
    }
    let open = s
        .screen
        .launcher()
        .and_then(|l| l.open_session_menu.clone());
    if let Some((id, opened_on_touch, opened_row_compact)) = open {
        let compact =
            opened_on_touch || opened_row_compact || s.shell.floating_sessions().is_some();
        let keep = s.shell.visible(0)
            && compact
            && s.screen.launcher().is_some_and(|l| {
                l.connection.is_some()
                    && !l.authentication_required
                    && l.project.is_some()
                    && has_known_session(l, &id)
            });
        if !keep {
            rune_theme_codenomad::action_menu::clear(
                s,
                session_menu_state,
                &format!("session-actions-{id}"),
                tx,
            );
            if let Some(l) = s.screen.launcher_mut() {
                l.open_session_menu = None;
            }
            changed = true;
        }
    }
    changed | rune_theme_codenomad::action_menu::poll(s, session_menu_state, tx)
}

pub(crate) fn recent_menu_state(
    s: &mut State,
) -> Option<&mut rune_theme_codenomad::launcher::menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.recent_menu)
}

pub(crate) fn recent_menu_open(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| l.open_recent_menu.is_some())
}

pub(crate) fn dismiss_recent_menu(s: &mut State, tx: &mut Tx) {
    let open = s.screen.launcher().and_then(|l| l.open_recent_menu.clone());
    if let Some(key) = open {
        rune_theme_codenomad::launcher::menu::clear(s, recent_menu_state, &key, tx);
        if let Some(l) = s.screen.launcher_mut() {
            l.open_recent_menu = None;
        }
    }
}

pub(super) fn current_recent_rows(s: &State) -> Option<Vec<serde_json::Value>> {
    let l = s.screen.launcher()?;
    l.last_patched_recents
        .clone()
        .or_else(|| match &l.saved_server {
            Some(server) => server.recent_folders.clone(),
            None => crate::settings::recent_folders_raw(s),
        })
}

fn spawn_recent_folders_patch(s: &mut State, next_rows: Vec<serde_json::Value>) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let Some(backend) = l.connection.clone() else {
        return;
    };
    let generation = l.connection_generation;
    let remote_rows = l
        .saved_server
        .as_ref()
        .and_then(|server| server.recent_folders.clone());
    let wake = l.wake.clone();
    let (tx, rx) = bounded(1);
    l.recent_save_job = Some((generation, rx));
    let patch = serde_json::json!({ "recentFolders": next_rows });
    crate::platform::spawn(async move {
        let owner = codenomad_client::settings::Owner::State;
        let outcome = if let Some(expected) = remote_rows {
            match owner.read(&backend).await {
                Ok(current)
                    if current["recentFolders"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        != expected =>
                {
                    codenomad_client::settings::PatchOutcome::Applied(current)
                }
                Ok(_) => owner.patch(&backend, &patch, false).await,
                Err(_) => codenomad_client::settings::PatchOutcome::Uncertain,
            }
        } else {
            owner.patch(&backend, &patch, false).await
        };
        let _ = tx.send(outcome).await;
        wake();
    });
}

fn queue_recent_folders_patch(s: &mut State, next_rows: Vec<serde_json::Value>) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.connection.is_none() {
        return;
    }
    l.last_patched_recents = Some(next_rows.clone());
    if l.recent_save_job.is_some() {
        l.pending_recent_save = Some(next_rows);
    } else {
        spawn_recent_folders_patch(s, next_rows);
    }
}

pub(crate) fn persist_recent_name(s: &mut State, folder: &str, custom_name: Option<&str>) {
    let trimmed = custom_name.map(str::trim).filter(|n| !n.is_empty());
    if folder.trim().is_empty()
        || s.screen
            .launcher()
            .is_some_and(saved_server::saving_recents)
    {
        return;
    }
    if let Some(l) = s.screen.launcher_mut() {
        l.custom_names
            .retain(|(path, _)| !codenomad_client::same_server_path(path, folder));
        if let Some(name) = trimmed {
            l.custom_names.push((folder.to_owned(), name.to_owned()));
        }
    }
    if let Some(mut rows) = current_recent_rows(s) {
        let mut updated = false;
        for row in &mut rows {
            if row
                .get("path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| codenomad_client::same_server_path(path, folder))
                && let Some(obj) = row.as_object_mut()
            {
                match trimmed {
                    Some(name) => {
                        let next = serde_json::Value::String(name.to_owned());
                        if obj.get("projectName") != Some(&next) {
                            obj.insert("projectName".into(), next);
                            updated = true;
                        }
                    }
                    None => {
                        if obj.remove("projectName").is_some() {
                            updated = true;
                        }
                    }
                }
            }
        }
        if updated {
            queue_recent_folders_patch(s, rows);
        }
    }
}

pub(crate) fn rename_recent(s: &mut State, folder: &str, raw_name: &str) {
    let trimmed = raw_name.trim();
    if folder.trim().is_empty() || trimmed.is_empty() {
        return;
    }
    crate::workspace::rename_folder(s, folder, trimmed);
    persist_recent_name(s, folder, Some(trimmed));
}

pub(crate) fn remove_recent(s: &mut State, folder: &str, tx: &mut Tx) {
    if s.screen
        .launcher()
        .is_some_and(saved_server::saving_recents)
    {
        return;
    }
    dismiss_recent_menu(s, tx);
    if let Some(l) = s.screen.launcher_mut() {
        l.custom_names
            .retain(|(path, _)| !codenomad_client::same_server_path(path, folder));
        if !l
            .removed_recents
            .iter()
            .any(|path| codenomad_client::same_server_path(path, folder))
        {
            l.removed_recents.push(folder.to_owned());
        }
    }
    crate::workspace::remove_closed_recent(s, folder);
    if let Some(mut rows) = current_recent_rows(s) {
        let before = rows.len();
        rows.retain(|row| {
            !row.get("path")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|path| codenomad_client::same_server_path(path, folder))
        });
        if rows.len() != before {
            queue_recent_folders_patch(s, rows);
        }
    }
    tx.instant();
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let meta_changed = meta::poll(s);
    let menu_unavailable = !crate::shell::launcher_replaces_project(s)
        || s.screen
            .launcher()
            .is_none_or(|l| l.connection.is_none() || l.authentication_required);
    if menu_unavailable && recent_menu_open(s) {
        dismiss_recent_menu(s, tx);
    }
    let sidecars_started = if !menu_unavailable
        || s.screen
            .launcher()
            .is_some_and(|l| l.connection.is_none() || l.authentication_required)
    {
        crate::settings::ensure_sidecars_loaded(s)
    } else {
        false
    };
    let menu_changed = meta_changed
        | rune_theme_codenomad::launcher::menu::poll(s, recent_menu_state, tx)
        | clone::poll(s, tx)
        | disconnected::poll(s, tx)
        | sidecars_started;
    let save_outcome = s.screen.launcher_mut().and_then(|l| {
        let (generation, rx) = l.recent_save_job.as_ref()?;
        let outcome = rx.try_recv().ok()?;
        let current = l.connection_generation;
        let same_gen = *generation == current;
        l.recent_save_job = None;
        same_gen.then_some(outcome)
    });
    let save_changed = save_outcome.is_some();
    if let Some(outcome) = save_outcome {
        match outcome {
            codenomad_client::settings::PatchOutcome::Applied(value) => {
                if let Some(server) = s
                    .screen
                    .launcher_mut()
                    .and_then(|l| l.saved_server.as_mut())
                {
                    server.recent_folders = Some(
                        value["recentFolders"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                    );
                }
                let next_queued = s
                    .screen
                    .launcher_mut()
                    .and_then(|l| l.pending_recent_save.take());
                if let Some(next_rows) = next_queued {
                    spawn_recent_folders_patch(s, next_rows);
                } else {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.custom_names.clear();
                        l.removed_recents.clear();
                        l.last_patched_recents = None;
                    }
                    if s.screen
                        .launcher()
                        .is_some_and(|l| l.saved_server.is_none())
                    {
                        crate::settings::apply_recent_folders_snapshot(s, &value);
                    }
                }
            }
            codenomad_client::settings::PatchOutcome::Rejected
            | codenomad_client::settings::PatchOutcome::Uncertain => {
                if let Some(l) = s.screen.launcher_mut() {
                    l.pending_recent_save = None;
                    l.last_patched_recents = None;
                    l.custom_names.clear();
                    l.removed_recents.clear();
                    if let Some(server) = &mut l.saved_server {
                        server.recent_folders = None;
                    }
                }
                if s.screen
                    .launcher()
                    .is_some_and(|l| l.saved_server.is_none())
                {
                    crate::settings::invalidate_state_snapshot(s);
                }
                let loc = crate::settings::app_locale(s);
                crate::strings::with_locale(loc, || {
                    crate::shell::notifications::emit_outcome(
                        s,
                        crate::shell::notifications::Category::Settings,
                        None,
                        crate::strings::t("settings.preferenceSaveFailed"),
                        true,
                    );
                });
            }
        }
    }
    let session_menu_changed = poll_session_menu(s, tx);
    let search_changed = search::poll(s);
    if search_changed {
        crate::shell::session_actions::prune_filtered_selection(s);
    }
    let browser_changed = menu_changed
        | session_menu_changed
        | save_changed
        | search_changed
        | (cfg!(target_arch = "wasm32") && linked::poll(s));
    let selected = crate::workspace::active_session(s).map(str::to_owned);
    let stream_update = s.screen.launcher_mut().and_then(|l| {
        let watch = l.catalogue_watch.as_ref()?;
        let unauthorized = watch.take_authentication_required();
        let disconnected = watch.take_disconnect();
        let (generation, overflow, events) = watch.take_workspace_events();
        let temporary_folders = watch.take_temporary_folders();
        let previous = l.workspace_stream_generation;
        l.workspace_stream_generation = generation;
        let expired = unauthorized.then(|| l.connection.clone()).flatten();
        Some((
            previous,
            generation,
            overflow,
            disconnected,
            events,
            temporary_folders,
            expired,
        ))
    });
    let mut relayed = false;
    if let Some((
        previous,
        generation,
        overflow,
        disconnected,
        events,
        temporary_folders,
        expired,
    )) = stream_update
    {
        let mut stopped = Vec::new();
        let mut stopped_ids = HashSet::new();
        let mut other = Vec::new();
        for event in events {
            if let codenomad_client::transport::WorkspaceEvent::Stopped { workspace_id, .. } =
                &event
            {
                stopped_ids.insert(workspace_id.clone());
                stopped.push(event);
            } else {
                other.push(event);
            }
        }
        if !stopped_ids.is_empty() {
            other.retain(|event| {
                crate::workspace::event_workspace_id(event)
                    .is_none_or(|id| !stopped_ids.contains(id))
            });
        }
        if (s.incoming.is_none() && generation % 2 == 1 && (generation != previous || overflow)
            || other.contains(&codenomad_client::transport::WorkspaceEvent::PanelScriptsChanged))
            && let Some(connection) = s.screen.launcher().and_then(|l| l.connection.as_ref())
        {
            s.panel_scripts.revalidate_from(connection);
        }
        if overflow
            && let Some(l) = s.screen.launcher_mut()
            && l.pending
        {
            l.stopped_during_pending_overflow = true;
        }
        if !stopped.is_empty() {
            if let Some(l) = s.screen.launcher_mut() {
                for event in &stopped {
                    if let codenomad_client::transport::WorkspaceEvent::Stopped {
                        workspace_id,
                        deleted,
                        temporary_retained,
                    } = event
                    {
                        if l.pending {
                            if l.stopped_during_pending.len() < 128
                                || l.stopped_during_pending.contains_key(workspace_id)
                            {
                                l.stopped_during_pending
                                    .insert(workspace_id.clone(), (*deleted, *temporary_retained));
                            } else {
                                l.stopped_during_pending_overflow = true;
                            }
                        }
                        if let Some((_, opened_after, _)) = &mut l.detached_reconcile {
                            opened_after.remove(workspace_id);
                        }
                    }
                }
            }
            for event in &stopped {
                if let codenomad_client::transport::WorkspaceEvent::Stopped {
                    workspace_id,
                    deleted,
                    temporary_retained,
                } = event
                {
                    let active_non_temp = if !crate::shell::launcher_replaces_project(s) {
                        s.screen
                            .launcher()
                            .and_then(|l| l.project.as_ref())
                            .filter(|p| p.id == *workspace_id && !p.temporary)
                            .map(|p| {
                                (
                                    p.path.clone(),
                                    crate::workspace::open_tab_for_folder(s, &p.path),
                                )
                            })
                    } else {
                        None
                    };
                    relayed |= crate::workspace::detach_stopped_temporary(
                        s,
                        workspace_id,
                        *deleted,
                        *temporary_retained,
                        tx,
                    );
                    if let Some((folder, tab_key)) = active_non_temp {
                        disconnected::show(
                            s,
                            workspace_id.clone(),
                            tab_key,
                            Some(folder),
                            None,
                            tx,
                        );
                        relayed = true;
                    }
                }
            }
            relayed |= crate::workspace::deliver_detached_events(s, &stopped);
        }
        let relayed_server = s
            .screen
            .launcher()
            .is_some_and(|l| l.saved_server.is_some());
        if let Some(folders) = temporary_folders
            && !relayed_server
        {
            crate::shell::temporary::bump_reconcile_epoch(s);
            relayed |= crate::workspace::reconcile_temporary_folders(s, &folders);
        }
        #[cfg(target_arch = "wasm32")]
        if disconnected && !relayed_server && !crate::platform::pairing::required(s) {
            crate::platform::pairing::observe(s);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = disconnected;
        let mut start_reconcile = None;
        let mut overflow_reconcile = false;
        let mut reconcile_temporary = false;
        if generation != previous {
            if generation > 0 && generation % 2 == 0 {
                if let Some(l) = s.screen.launcher_mut() {
                    l.detached_reconcile = None;
                    l.detached_reconcile_trailing = false;
                    l.failed_detached_workspaces.clear();
                }
                relayed |= crate::workspace::set_detached_online(s, false);
            } else if generation % 2 == 1 {
                reconcile_temporary = true;
                #[cfg(target_arch = "wasm32")]
                crate::platform::pairing::observe_launcher_authenticated(s, generation);
                relayed |= crate::workspace::set_detached_online(s, false);
                if crate::workspace::has_detached_panels(s) {
                    start_reconcile = Some(generation);
                }
            }
        } else if overflow && generation % 2 == 1 {
            reconcile_temporary = true;
            relayed |= crate::workspace::set_detached_online(s, false);
            if crate::workspace::has_detached_panels(s) {
                start_reconcile = Some(generation);
                overflow_reconcile = true;
            }
        }
        if reconcile_temporary && !relayed_server {
            crate::shell::temporary::trigger_reconnect_reconcile(s);
        }
        if let Some(reconcile_generation) = start_reconcile
            && crate::workspace::has_detached_panels(s)
            && let Some(l) = s.screen.launcher_mut()
            && !l.authentication_required
        {
            if overflow_reconcile
                && l.detached_reconcile
                    .as_ref()
                    .is_some_and(|(active_gen, _, _)| *active_gen == reconcile_generation)
            {
                l.detached_reconcile_trailing = true;
            } else {
                spawn_detached_reconcile(l, reconcile_generation);
            }
        }
        if !other.is_empty() {
            relayed |= crate::workspace::deliver_detached_events(s, &other);
        }
        if let Some(expired) = expired {
            relayed |= crate::settings::authentication_required(s, &expired);
        }
    }
    let cancel_reconcile = s.screen.launcher().and_then(|l| {
        let (_, opened_after, _) = l.detached_reconcile.as_ref()?;
        if l.authentication_required {
            Some(false)
        } else if !l.detached_reconcile_trailing
            && !crate::workspace::has_unopened_detached_panels(s, opened_after)
        {
            Some(!opened_after.is_empty())
        } else {
            None
        }
    });
    if let Some(bring_opened_online) = cancel_reconcile {
        if let Some(l) = s.screen.launcher_mut() {
            l.detached_reconcile = None;
            l.detached_reconcile_trailing = false;
        }
        if bring_opened_online {
            relayed |= crate::workspace::set_detached_online(s, true);
        }
    }
    let reconciled = s.screen.launcher_mut().and_then(|l| {
        let (reconcile_generation, _, rx) = l.detached_reconcile.as_ref()?;
        let result = rx.try_recv().ok()?;
        let current = l.workspace_stream_generation;
        let reconcile_generation = *reconcile_generation;
        let trailing = std::mem::take(&mut l.detached_reconcile_trailing);
        let opened_after = l
            .detached_reconcile
            .take()
            .map(|(_, opened_after, _)| opened_after)?;
        (reconcile_generation == current).then_some((current, trailing, opened_after, result))
    });
    if let Some((current, trailing, opened_after, result)) = reconciled {
        if trailing {
            if let Some(projects) = &result {
                let mut live: HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
                for id in &opened_after {
                    live.insert(id.as_str());
                }
                relayed |= crate::workspace::stop_unlisted_detached(s, &live);
            }
            if crate::workspace::has_detached_panels(s)
                && let Some(l) = s.screen.launcher_mut()
                && !l.authentication_required
            {
                spawn_detached_reconcile(l, current);
            }
        } else {
            match result {
                Some(projects) => {
                    let live: HashSet<&str> = projects.iter().map(|p| p.id.as_str()).collect();
                    relayed |=
                        crate::workspace::reconcile_detached_online(s, &opened_after, Some(&live));
                }
                None => {
                    let failed: HashSet<String> = crate::workspace::detached_workspace_ids(s)
                        .into_iter()
                        .filter(|id| !opened_after.contains(id))
                        .collect();
                    if let Some(l) = s.screen.launcher_mut() {
                        l.failed_detached_workspaces.extend(failed);
                    }
                    if !opened_after.is_empty() {
                        relayed |=
                            crate::workspace::reconcile_detached_online(s, &opened_after, None);
                    }
                }
            }
        }
    }
    if s.screen
        .launcher()
        .is_some_and(|l| !l.failed_detached_workspaces.is_empty())
    {
        let active_detached = crate::workspace::detached_workspace_ids(s);
        if let Some(l) = s.screen.launcher_mut() {
            l.failed_detached_workspaces
                .retain(|id| active_detached.contains(id));
        }
    }
    let loaded = session_loaded(s);
    let deferred_rebind = s.screen.launcher().and_then(|l| {
        let id = l.rebind_after_send.as_ref()?;
        if l.authentication_required
            || (loaded && s.screen.is_launcher())
            || crate::workspace::active_session(s) != Some(id.as_str())
        {
            return Some(None);
        }
        if !s.composer.pending() && !l.pending && !s.status_permissions.writing() {
            return Some(Some(id.clone()));
        }
        None
    });
    let mut started_deferred_rebind = false;
    if let Some(action) = deferred_rebind {
        if let Some(l) = s.screen.launcher_mut() {
            l.rebind_after_send = None;
        }
        if let Some(id) = action {
            s.incoming = None;
            if loaded {
                s.phase = Phase::Failed;
            }
            choose_destination(s, id, None, tx);
            started_deferred_rebind = s.screen.launcher().is_some_and(|l| l.pending);
            relayed = true;
        }
    }
    if connection::poll_managed_renewal(s, selected.clone(), tx) {
        tx.instant();
        return true;
    }
    let stars_changed = s
        .screen
        .launcher_mut()
        .is_some_and(|l| l.github_stars.poll());
    #[cfg(not(target_arch = "wasm32"))]
    if connection::poll_qr_scan(s) {
        relayed = true;
    }
    if connection::poll_projects_refresh(s) | folders::poll(s) | server_add::poll(s) | stars_changed
    {
        relayed = true;
    }
    let blocked = !can_change_session(s)
        || s.screen
            .launcher()
            .is_some_and(|l| l.authentication_required);
    let checked = {
        let Some(l) = s.screen.launcher_mut() else {
            return relayed | browser_changed;
        };
        if !l.pending {
            l.visits.poll_checks()
        } else {
            visits::PollChecks {
                changed: false,
                deleted: Vec::new(),
            }
        }
    };
    for id in &checked.deleted {
        crate::workspace::recover_missing_session_draft(s, id);
    }
    #[cfg(target_arch = "wasm32")]
    let pairing_required = crate::platform::pairing::required(s);
    let Some(l) = s.screen.launcher_mut() else {
        return relayed | browser_changed;
    };
    let mut changed = relayed | browser_changed | checked.changed;
    let boot_changed = connection::poll_boot(l);
    changed |= boot_changed;
    if boot_changed {
        crate::workspace::connected(s);
    }
    let Some(l) = s.screen.launcher_mut() else {
        if changed {
            tx.instant();
        }
        return changed;
    };
    let Some(result) = (!started_deferred_rebind)
        .then(|| l.result.as_ref().and_then(|rx| rx.try_recv().ok()))
        .flatten()
    else {
        if changed {
            tx.instant();
        }
        return changed;
    };
    let protected_ids = if matches!(result, Ok(Reply::Opened(..) | Reply::Listed(..))) {
        protected_session_ids(s)
    } else {
        HashSet::new()
    };
    let mission_stale = s
        .screen
        .launcher()
        .and_then(|l| l.mission_navigation.as_ref())
        .is_some_and(|navigation| {
            !crate::workspace::mission_navigation_still_valid(
                s,
                navigation.epoch,
                &navigation.session_id,
                navigation.question.as_ref(),
            )
        });
    let Some(l) = s.screen.launcher_mut() else {
        return changed;
    };
    l.result = None;
    l.pending = false;
    l.listing = false;
    l.saved_server_connecting = false;
    l.pending_restore_intent = None;
    let temporary_cleanup = l.pending_temporary_cleanup.take();
    let stale_connection = l.pending_connection_generation != l.connection_generation;
    let pending_stream_generation = l.pending_stream_generation;
    let stopped_during_pending = std::mem::take(&mut l.stopped_during_pending);
    let stopped_during_pending_overflow = std::mem::take(&mut l.stopped_during_pending_overflow);
    let close_mission_reader = std::mem::take(&mut l.close_mission_reader_on_bind);
    let mission_navigation = l.mission_navigation.take();
    let rebinding_failed = std::mem::take(&mut l.rebinding_failed);
    let cold_selection = l.cold_selection.take();
    let selection_ticket = l.selection_ticket.take();
    let ticket_stale =
        selection_ticket.is_some_and(|ticket| ticket != s.notifications.navigation_ticket());
    if ticket_stale || mission_stale {
        l.adopt_recovered_for = None;
        if rebinding_failed && s.phase == Phase::Reconnecting {
            s.phase = Phase::Failed;
        }
        if std::mem::take(&mut l.resume_after_job)
            && !l.authentication_required
            && l.project.is_none()
        {
            crate::workspace::resume(s, tx);
        }
        if let Some((backend, path, req_id)) = temporary_cleanup {
            crate::shell::temporary::queue_abandon(s, backend, path, req_id);
        }
        tx.instant();
        return true;
    }
    match result {
        Ok(Reply::Connected(b, projects, server_id)) => {
            if !stale_connection {
                apply_connected(s, b, Some(projects), server_id, selected, tx);
            }
        }
        Ok(Reply::SavedServerConnected(backend, projects, server_id, recents)) => {
            if !stale_connection && let Some(server) = &mut l.saved_server {
                server.recent_folders = recents;
                apply_connected(s, backend, Some(projects), server_id, selected, tx);
            }
        }
        Ok(Reply::SavedServerForgotten) => {
            if !stale_connection && l.saved_server.is_some() && l.project.is_none() {
                l.connection = None;
                l.server_id = None;
                l.catalogue_watch = None;
                l.authentication_required = false;
                saved_server::connect(l);
            }
        }
        Ok(Reply::ConnectFailed {
            error,
            password_required,
            clear_saved_pairing,
        }) => {
            l.adopt_recovered_for = None;
            if rebinding_failed && s.phase == Phase::Reconnecting {
                s.phase = Phase::Failed;
            }
            l.error = Some(error);
            l.password_required = password_required;
            #[cfg(not(target_arch = "wasm32"))]
            if clear_saved_pairing {
                l.saved_pairing_origin = None;
            }
            #[cfg(target_arch = "wasm32")]
            let _ = clear_saved_pairing;
        }
        Ok(Reply::AuthenticationExpired(expired)) => {
            if rebinding_failed && s.phase == Phase::Reconnecting {
                s.phase = Phase::Failed;
            }
            crate::settings::authentication_required(s, &expired);
        }
        Ok(Reply::Opened(opening, rows, restored)) => {
            let project = opening.project.clone();
            l.folders = Default::default();
            if stale_connection && temporary_cleanup.is_some() {
                drop(opening);
                if let Some((backend, path, req_id)) = temporary_cleanup {
                    crate::shell::temporary::queue_abandon(s, backend, path, req_id);
                }
                tx.instant();
                return true;
            }
            if opening.adopt().is_err() {
                l.error = Some("rune.open_error");
                if let Some((backend, path, req_id)) = temporary_cleanup {
                    crate::shell::temporary::queue_abandon(s, backend, path, req_id);
                }
                tx.instant();
                return true;
            }
            l.folder = TextEdit::new(&project.path);
            l.removed_recents
                .retain(|path| !codenomad_client::same_server_path(path, &project.path));
            set_project(l, Some(project.clone()));
            l.linked = Default::default();
            l.creation_uncertain = false;
            l.creation_uncertain_linked = None;
            l.rebind_after_send = None;
            l.failed_detached_workspaces.remove(&project.id);
            let stopped_meta = stopped_during_pending.get(&project.id).copied();
            let stopped_in_flight = stopped_meta.is_some();
            let current_stream_generation = l.workspace_stream_generation;
            let needs_reconcile = !stopped_in_flight
                && (stopped_during_pending_overflow
                    || (current_stream_generation % 2 == 1
                        && pending_stream_generation != current_stream_generation));
            if !stopped_in_flight {
                if !stopped_during_pending_overflow
                    && let Some((reconcile_generation, opened_after, _)) = &mut l.detached_reconcile
                    && pending_stream_generation == *reconcile_generation
                {
                    opened_after.insert(project.id.clone());
                } else if !l.authentication_required
                    && let Some((reconcile_generation, mut opened_after, _)) =
                        l.detached_reconcile.take()
                {
                    opened_after.remove(&project.id);
                    spawn_detached_reconcile_with(l, reconcile_generation, opened_after);
                }
            }
            connection::watch_catalogue(l);
            l.apply_listing(rows, false, None);
            l.search = TextEdit::new("");
            let auth_required = l.authentication_required;
            crate::workspace::opened(s, &project);
            match restored {
                Restored::Bound(backend, title, slug, proof)
                    if !auth_required && !stopped_in_flight =>
                {
                    if stale_connection {
                        choose_destination(s, backend.session, None, tx);
                    } else {
                        sessions::bind_restored(s, backend, title, &slug, proof, tx);
                    }
                }
                Restored::Bound(..) if stopped_in_flight => {
                    crate::git::project_opened(s);
                    crate::workspace::restore_files_mode(s);
                }
                Restored::Bound(..) => {}
                Restored::Missing(id, is_deleted) => {
                    retire_session(s, &id, is_deleted);
                    crate::git::project_opened(s);
                    crate::workspace::restore_files_mode(s);
                }
                Restored::Empty => {
                    crate::git::project_opened(s);
                    crate::workspace::restore_files_mode(s);
                }
            }
            if !auth_required
                && stopped_meta.is_none()
                && let Some((backend, listed)) = s
                    .screen
                    .launcher()
                    .and_then(|l| Some((l.connection.clone()?, l.listed_sessions.clone())))
            {
                let empty = HashSet::new();
                let verified_listed = if stale_connection { &empty } else { &listed };
                crate::workspace::check_restored_draft_sessions(
                    s,
                    &backend,
                    &project,
                    verified_listed,
                );
            }
            disconnected::clear_for_workspace(s, &project.id);
            if let Some((deleted, temporary_retained)) = stopped_meta {
                let _ = crate::workspace::detach_stopped_temporary(
                    s,
                    &project.id,
                    deleted,
                    temporary_retained,
                    tx,
                );
                crate::workspace::deliver_detached_events(
                    s,
                    &[codenomad_client::transport::WorkspaceEvent::Stopped {
                        workspace_id: project.id,
                        deleted,
                        temporary_retained,
                    }],
                );
            } else if needs_reconcile
                && !auth_required
                && current_stream_generation % 2 == 1
                && crate::workspace::has_detached_panels(s)
                && s.screen
                    .launcher()
                    .is_some_and(|l| l.detached_reconcile.is_none())
            {
                let _ = crate::workspace::set_detached_online(s, false);
                if let Some(l) = s.screen.launcher_mut() {
                    spawn_detached_reconcile(l, current_stream_generation);
                }
            }
            #[cfg(target_arch = "wasm32")]
            linked::load(s);
        }
        Ok(Reply::Listed(workspace_id, rows, cursor)) => {
            let matches_current = l.project.as_ref().is_some_and(|p| p.id == workspace_id);
            let stopped_in_flight = stopped_during_pending_overflow
                || stopped_during_pending.contains_key(&workspace_id);
            if matches_current && !stopped_in_flight {
                let listed_ids: HashSet<String> =
                    rows.rows.iter().map(|row| row.id.clone()).collect();
                let record_present = !l.authentication_required && !stale_connection;
                if let Some(cursor) = cursor {
                    l.consume_cursor(&cursor);
                    l.apply_listing(rows, true, selected.as_deref());
                    if l.next.is_none() {
                        l.check_omitted_visits();
                    }
                } else if cfg!(target_os = "windows")
                    || l.creation_uncertain_linked.is_some() && cfg!(not(target_arch = "wasm32"))
                {
                    l.apply_directory_refresh_preserving(rows, selected.as_deref(), &protected_ids);
                    crate::workspace::schedule_catalogue(s);
                } else {
                    l.apply_listing_preserving(rows, false, selected.as_deref(), &protected_ids);
                    if l.next.is_none() {
                        l.check_omitted_visits();
                    }
                    #[cfg(target_arch = "wasm32")]
                    linked::load(s);
                }
                if record_present && !listed_ids.is_empty() {
                    crate::workspace::note_restored_draft_sessions_present(s, &listed_ids);
                }
            }
        }
        Ok(Reply::Created(b, title, slug, submitted, dismiss, ticket, proof)) => {
            if !submitted.is_empty() && l.title.text == submitted {
                l.title = TextEdit::new("");
                l.show_title = false;
            }
            let superseded = ticket.is_some_and(|t| t != s.notifications.navigation_ticket());
            let stopped_in_flight = stopped_during_pending_overflow
                || stopped_during_pending.contains_key(&b.workspace);
            let created_id = b.session.clone();
            let auth_required_now = l.authentication_required;
            if blocked || superseded || auth_required_now || stopped_in_flight {
                if !stopped_in_flight {
                    l.sessions.insert(
                        0,
                        Session {
                            id: b.session,
                            title,
                        },
                    );
                }
            } else if stale_connection {
                let session_id = b.session;
                if !l.sessions.iter().any(|row| row.id == session_id) {
                    l.sessions.insert(
                        0,
                        Session {
                            id: session_id.clone(),
                            title,
                        },
                    );
                }
                l.rebind_after_send = None;
                l.adopt_recovered_for = Some((session_id.clone(), ticket));
                dismiss_origin_panel(s, dismiss, tx);
                choose_destination(s, session_id, ticket, tx);
            } else {
                dismiss_origin_panel(s, dismiss, tx);
                bind_created(s, b, title, &slug, proof, tx);
            }
            if !stopped_in_flight && !auth_required_now && !stale_connection {
                let mut present = HashSet::new();
                present.insert(created_id.clone());
                crate::workspace::note_restored_draft_sessions_present(s, &present);
            }
            if !stopped_in_flight {
                crate::workspace::schedule_blank_cleanup(s, &created_id);
            }
        }
        Ok(Reply::CreatedUnbound(session, submitted)) => {
            if !submitted.is_empty() && l.title.text == submitted {
                l.title = TextEdit::new("");
                l.show_title = false;
            }
            let stopped_in_flight = stopped_during_pending_overflow
                || l.project
                    .as_ref()
                    .is_some_and(|p| stopped_during_pending.contains_key(&p.id));
            let created_id = session.id.clone();
            if !stopped_in_flight && !l.sessions.iter().any(|row| row.id == session.id) {
                l.sessions.insert(0, session);
            }
            l.error = Some("sessionList.reload.error");
            crate::shell::notifications::emit_outcome(
                s,
                crate::shell::notifications::Category::Sessions,
                None,
                crate::strings::t("sessionList.reload.error"),
                true,
            );
            if !stopped_in_flight {
                crate::workspace::schedule_blank_cleanup(s, &created_id);
            }
        }
        Ok(Reply::CreatePrecheckFailed) => {
            l.error = Some("sessionList.reload.error");
            crate::shell::notifications::emit_outcome(
                s,
                crate::shell::notifications::Category::Sessions,
                None,
                crate::strings::t("sessionList.reload.error"),
                true,
            );
        }
        Ok(Reply::CreateRejected) => {
            l.error = Some("rune.create_error");
            crate::shell::notifications::emit_outcome(
                s,
                crate::shell::notifications::Category::Sessions,
                None,
                crate::strings::t("rune.create_error"),
                true,
            );
        }
        Ok(Reply::CreateUncertainLinked(directory)) => {
            l.creation_uncertain = true;
            l.creation_uncertain_linked = Some(directory);
            l.linked.mark_reload();
            l.error = Some("rune.create_error");
            crate::shell::notifications::emit_outcome(
                s,
                crate::shell::notifications::Category::Sessions,
                None,
                crate::strings::t("rune.create_error"),
                true,
            );
        }
        Ok(Reply::Selected(missing, selection, dismiss)) => {
            let selection_blocked = blocked;
            let unavailable_ids: Vec<String> = missing.iter().map(|(id, _)| id.clone()).collect();
            l.sessions.retain(|row| !unavailable_ids.contains(&row.id));
            l.linked
                .rows
                .retain(|row| !unavailable_ids.contains(&row.id));
            if let Some(pages) = &mut l.linked.pages {
                pages.rows.retain(|row| !unavailable_ids.contains(&row.id));
            }
            l.search_results
                .rows
                .retain(|row| !unavailable_ids.contains(&row.id));
            l.listed_sessions.retain(|id| !unavailable_ids.contains(id));
            l.visits.forget(&unavailable_ids);
            if let Some((backend, _, _, verified, _)) = &selection {
                l.visits.verified(&backend.session, *verified);
            }
            if l.adopt_recovered_for
                .as_ref()
                .is_some_and(|(id, _)| unavailable_ids.contains(id))
            {
                l.adopt_recovered_for = None;
            }
            if let Some(id) = selected.as_deref().filter(|id| {
                (s.phase == Phase::Failed || rebinding_failed)
                    && unavailable_ids.iter().any(|m| m == id)
            }) {
                let is_deleted = missing.iter().any(|(m, deleted)| m == id && *deleted);
                retire_session(s, id, is_deleted);
                for (other, deleted) in &missing {
                    if *deleted && other != id {
                        crate::workspace::recover_missing_session_draft(s, other);
                    }
                }
                tx.instant();
                return true;
            }
            let mut recovered_any = false;
            for (id, deleted) in &missing {
                if *deleted {
                    recovered_any |= crate::workspace::recover_missing_session_draft(s, id);
                }
            }
            let auth_required = s
                .screen
                .launcher()
                .is_some_and(|l| l.authentication_required);
            #[cfg(target_arch = "wasm32")]
            let auth_required = auth_required || pairing_required;
            if let Some((b, title, visit, _, slug)) = selection.filter(|(b, _, _, _, _)| {
                !auth_required
                    && !stopped_during_pending_overflow
                    && !stopped_during_pending.contains_key(&b.workspace)
                    && (!selection_blocked
                        || (s.phase == Phase::Failed || rebinding_failed)
                            && selected.as_deref() == Some(b.session.as_str()))
            }) {
                let retry_ticket = if let Some(l) = s.screen.launcher_mut() {
                    l.show_title = false;
                    if l.adopt_recovered_for
                        .as_ref()
                        .is_some_and(|(id, _)| id == b.session.as_str())
                    {
                        l.adopt_recovered_for
                            .as_ref()
                            .and_then(|(_, ticket)| *ticket)
                    } else {
                        l.adopt_recovered_for = None;
                        None
                    }
                } else {
                    None
                };
                if stale_connection {
                    if rebinding_failed && s.phase == Phase::Reconnecting {
                        s.phase = Phase::Failed;
                    }
                    dismiss_origin_panel(s, dismiss, tx);
                    if close_mission_reader {
                        retry_mission_conversation(
                            s,
                            b.session,
                            selection_ticket.or(retry_ticket),
                            mission_navigation,
                        );
                    } else {
                        choose_destination(s, b.session, retry_ticket, tx);
                    }
                } else {
                    if let Some(selection) = cold_selection.as_ref()
                        && !selection.placement_current()
                    {
                        sessions::retry_cold_selection(
                            s,
                            cold_selection.unwrap(),
                            dismiss,
                            selection_ticket,
                            close_mission_reader,
                            mission_navigation,
                        );
                        tx.instant();
                        return true;
                    }
                    let cold = cold_selection.and_then(|pending| pending.confirmed(&b));
                    dismiss_origin_panel(s, dismiss, tx);
                    if close_mission_reader {
                        crate::workspace::close_mission_reader(s);
                    }
                    sessions::bind_selected(s, b, title, visit, &slug, cold, tx);
                    sessions::reveal_mission_question(
                        s,
                        mission_navigation.and_then(|nav| nav.question),
                    );
                }
            } else {
                if let Some(l) = s.screen.launcher_mut() {
                    l.adopt_recovered_for = None;
                }
                if rebinding_failed && s.phase == Phase::Reconnecting {
                    s.phase = Phase::Failed;
                }
                if !selection_blocked {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.error = Some("sessionList.reload.error");
                    }
                    if !recovered_any {
                        crate::shell::notifications::emit_outcome(
                            s,
                            crate::shell::notifications::Category::Sessions,
                            None,
                            crate::strings::t("sessionList.reload.error"),
                            true,
                        );
                    }
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        Ok(Reply::Reopened(opening, backend, title, slug)) => {
            if !l.authentication_required && !pairing_required && !stale_connection {
                let id = opening.project.id.clone();
                l.failed_detached_workspaces.remove(&id);
                let stopped_in_flight = stopped_during_pending.contains_key(&id);
                let current_stream_generation = l.workspace_stream_generation;
                let needs_reconcile = !stopped_in_flight
                    && (stopped_during_pending_overflow
                        || (current_stream_generation % 2 == 1
                            && pending_stream_generation != current_stream_generation));
                if !stopped_in_flight {
                    if !stopped_during_pending_overflow
                        && let Some((reconcile_generation, opened_after, _)) =
                            &mut l.detached_reconcile
                        && pending_stream_generation == *reconcile_generation
                    {
                        opened_after.insert(id.clone());
                    } else if let Some((reconcile_generation, mut opened_after, _)) =
                        l.detached_reconcile.take()
                    {
                        opened_after.remove(&id);
                        spawn_detached_reconcile_with(l, reconcile_generation, opened_after);
                    }
                }
                if !stopped_in_flight {
                    reopen::apply(s, opening, backend, title, &slug);
                } else {
                    s.phase = Phase::RestoreFailed;
                    if let Some(agent) = s.agent.as_mut() {
                        agent.mark_scope_missing();
                    }
                }
                if stopped_in_flight {
                    crate::workspace::deliver_detached_events(
                        s,
                        &[codenomad_client::transport::WorkspaceEvent::Stopped {
                            workspace_id: id,
                            deleted: false,
                            temporary_retained: false,
                        }],
                    );
                } else if needs_reconcile
                    && current_stream_generation % 2 == 1
                    && crate::workspace::has_detached_panels(s)
                    && s.screen
                        .launcher()
                        .is_some_and(|l| l.detached_reconcile.is_none())
                {
                    let _ = crate::workspace::set_detached_online(s, false);
                    if let Some(l) = s.screen.launcher_mut() {
                        spawn_detached_reconcile(l, current_stream_generation);
                    }
                }
            } else if pairing_required && !stale_connection {
                s.phase = Phase::WorkspaceMissing;
            }
        }
        Ok(Reply::Placed(backend, title, slug, confirmed, attempted)) => {
            if selected.as_deref() == Some(backend.session.as_str()) {
                let auth_required = l.authentication_required;
                l.error = (!confirmed).then_some("sessionList.worktreeMove.error");
                crate::workspace::schedule_catalogue(s);
                if !auth_required
                    && !stopped_during_pending_overflow
                    && !stopped_during_pending.contains_key(&backend.workspace)
                    && (attempted
                        || crate::git::placement(s) != Some(slug.as_str())
                        || s.phase == Phase::Failed)
                {
                    if stale_connection {
                        choose_destination(s, backend.session, None, tx);
                    } else {
                        bind(s, backend, title, None, &slug, tx);
                    }
                }
            }
        }
        Ok(Reply::PlacementUnconfirmed(family)) => {
            l.error = Some("sessionList.worktreeMove.error");
            crate::git::hold_placement(s, family);
            crate::workspace::schedule_catalogue(s);
        }
        Ok(Reply::PlacementReconciled(backend, title, slug, family)) => {
            let auth_required = l.authentication_required;
            crate::git::release_placement(s, &backend.base, &family);
            crate::workspace::schedule_catalogue(s);
            if !auth_required
                && !stopped_during_pending_overflow
                && !stopped_during_pending.contains_key(&backend.workspace)
                && (crate::git::placement(s) != Some(slug.as_str()) || s.phase == Phase::Failed)
            {
                if stale_connection {
                    choose_destination(s, backend.session, None, tx);
                } else {
                    bind(s, backend, title, None, &slug, tx);
                }
            }
        }
        Err(error) => {
            l.adopt_recovered_for = None;
            if rebinding_failed && s.phase == Phase::Reconnecting {
                s.phase = Phase::Failed;
            }
            if stale_connection && l.resume_after_job {
                l.error = None;
            } else {
                let key = match error.to_string().as_str() {
                    "rune.connect_error" => "rune.connect_error",
                    "rune.list_error" => "rune.list_error",
                    "rune.create_error" => "rune.create_error",
                    "rune.restore_error" => "rune.restore_error",
                    "sessionList.reload.error" => "sessionList.reload.error",
                    "sessionList.worktreeMove.error" => "sessionList.worktreeMove.error",
                    _ => "rune.open_error",
                };
                if key == "rune.create_error" {
                    l.creation_uncertain = true;
                }
                if key == "rune.list_error" && l.connection.is_some() {
                    l.projects_stale = true;
                }
                l.error = Some(key);
                if matches!(key, "rune.restore_error" | "rune.open_error") {
                    use crate::shell::notifications::{Category, emit_outcome};
                    emit_outcome(s, Category::Projects, None, crate::strings::t(key), true);
                } else if matches!(key, "sessionList.reload.error" | "rune.create_error") {
                    crate::shell::notifications::emit_outcome(
                        s,
                        crate::shell::notifications::Category::Sessions,
                        None,
                        crate::strings::t(key),
                        true,
                    );
                }
                #[cfg(target_arch = "wasm32")]
                {
                    if key == "rune.restore_error" && !s.screen.is_launcher() {
                        s.phase = Phase::RestoreFailed;
                        if let Some(agent) = s.agent.as_mut() {
                            agent.mark_scope_missing();
                        }
                    }
                    if !crate::platform::pairing::required(s) {
                        crate::platform::pairing::observe(s);
                    }
                }
            }
        }
    }
    if s.screen.launcher_mut().is_some_and(|l| {
        !l.pending
            && !l.authentication_required
            && std::mem::take(&mut l.resume_after_job)
            && l.project.is_none()
    }) {
        crate::workspace::resume(s, tx);
    }
    let post_missing = if let Some(l) = s.screen.launcher_mut()
        && !l.pending
    {
        l.visits.poll_checks().deleted
    } else {
        Vec::new()
    };
    for id in &post_missing {
        crate::workspace::recover_missing_session_draft(s, id);
    }
    tx.instant();
    true
}

#[cfg(test)]
pub(crate) fn apply_connected_for_test(s: &mut State, b: Backend, server_id: String, tx: &mut Tx) {
    apply_connected(s, b, None, server_id, None, tx);
}

fn apply_connected(
    s: &mut State,
    b: Backend,
    projects: Option<Vec<Project>>,
    server_id: String,
    selected: Option<String>,
    tx: &mut Tx,
) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let reauthenticated = std::mem::take(&mut l.authentication_required);
    let live_ids: Option<HashSet<String>> = if reauthenticated {
        projects
            .as_ref()
            .map(|list| list.iter().map(|p| p.id.clone()).collect())
    } else {
        None
    };
    l.catalogue_watch = None;
    l.workspace_stream_generation = 0;
    l.detached_reconcile = None;
    l.detached_reconcile_trailing = false;
    l.failed_detached_workspaces.clear();
    l.rebind_after_send = None;
    l.resume_after_job = false;
    l.managed_renewal = None;
    l.managed_renewal_failed_for = None;
    l.managed_renewal_attempts = 0;
    l.projects_refresh = None;
    l.folders = Default::default();
    let connection_changed = !reauthenticated
        && l.connection
            .as_ref()
            .is_some_and(|prev| !prev.client.same_connection(&b.client));
    if connection_changed {
        l.custom_names.clear();
        l.removed_recents.clear();
        l.recent_save_job = None;
        l.pending_recent_save = None;
        l.last_patched_recents = None;
        l.version_meta = None;
        l.server_add.reset();
        l.clone.reset_for_connection_change();
        l.disconnected.clear();
    }
    l.connection_generation = l.connection_generation.wrapping_add(1);
    l.password_required = false;
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.qr_scan_generation = l.qr_scan_generation.wrapping_add(1);
        l.qr_scan_pending = false;
        l.qr_scan_read = None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if b.client.is_paired_device()
        && let Some(origin) =
            crate::platform::paired_device::normalize_https_origin(&l.address.text)
    {
        l.saved_pairing_origin = Some(origin);
    }
    l.connection = Some(b);
    l.server_id = Some(server_id);
    if let Some(projects) = projects {
        l.projects = projects;
        l.projects_stale = false;
    }
    l.password = TextEdit::new("");
    saved_server::selected(l, tx);
    let selected_profile = l.saved_server.is_some();
    if reauthenticated {
        connection::watch_catalogue(l);
    }
    let has_project = l.project.is_some();
    let job_pending = l.pending;
    l.openings.retry_cleanup(l.connection.as_ref());
    meta::sync(s);
    if connection_changed {
        dismiss_recent_menu(s, tx);
    }
    crate::workspace::connected(s);
    if selected_profile && !has_project {
        crate::workspace::resume_saved_server(s);
    }
    if reauthenticated {
        crate::workspace::renew_connection(s);
        if let Some(live_ids) = &live_ids {
            let live: HashSet<&str> = live_ids.iter().map(String::as_str).collect();
            crate::workspace::stop_unlisted_detached(s, &live);
        }
        crate::workspace::resume_restored_draft_checks(s, live_ids.as_ref());
        if has_project && let Some(id) = selected {
            if s.composer.pending() && s.incoming.is_none() {
                crate::composer::settle_pending(
                    s,
                    codenomad_client::transport::PromptOutcome::Unconfirmed,
                );
            }
            if (s.composer.pending() && s.incoming.is_some())
                || s.status_permissions.writing()
                || job_pending
            {
                if let Some(l) = s.screen.launcher_mut() {
                    l.rebind_after_send = Some(id);
                }
                s.phase = Phase::Failed;
                s.show_chat();
            } else if session_loaded(s) {
                s.incoming = None;
                s.phase = Phase::Failed;
                s.show_chat();
                choose_destination(s, id, None, tx);
            } else {
                s.incoming = None;
                choose_destination(s, id, None, tx);
            }
        } else {
            let active_live = s
                .screen
                .launcher()
                .and_then(|l| l.project.as_ref())
                .is_some_and(|p| {
                    live_ids
                        .as_ref()
                        .is_none_or(|ids| ids.contains(p.id.as_str()))
                });
            if active_live {
                crate::git::project_opened(s);
                crate::workspace::restore_files_mode(s);
            }
            if job_pending {
                if let Some(l) = s.screen.launcher_mut() {
                    l.resume_after_job = true;
                }
            } else if !selected_profile {
                crate::workspace::resume(s, tx);
            }
        }
    } else if !selected_profile {
        crate::workspace::resume(s, tx);
    }
}
