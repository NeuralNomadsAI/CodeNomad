//! One serialized opening action at a time; HTTP never runs on the UI thread.
#[cfg(not(target_arch = "wasm32"))]
mod access_request;
pub(crate) mod clone;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod cold_selection_occurrence_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod cold_switch_tests;
mod connection;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod desktop_updates;
pub(crate) mod meta;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod session_switch_ux_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod unanswered_selection_tests;
#[cfg(all(test, target_os = "windows"))]
pub(crate) use desktop_updates::fixture_check as fixture_desktop_check;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop_updates::start_install as start_desktop_update_install_for_version;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) use desktop_updates::trigger_check as trigger_desktop_update_check;
pub(crate) mod device_tabs;
pub(crate) mod disconnected;
pub(crate) mod github_stars;
pub(crate) mod linked;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod managed_renewal_tests;
mod menus;
pub(crate) mod opencode_update;
#[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
mod pairing_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod parity_tests;
pub(crate) mod placement;
mod poll;
mod projects;
pub(crate) mod recent;
mod remote_recents;
pub(crate) mod remote_sidecars;
pub(crate) use remote_sidecars::{open_recent_sidecar, open_remote_sidecar};
#[cfg(target_arch = "wasm32")]
mod reopen;
mod reply;
pub(crate) mod saved_server;
pub(crate) mod search;
mod selection;
pub(crate) mod server_add;
mod sessions;
mod stream;
#[cfg(test)]
pub(crate) use selection::fixture_pending_selection;
pub(crate) use selection::{
    cancel_opening, clear_pending_warm_preview, pending_selection, pending_warm_preview,
};
#[cfg(test)]
pub(crate) use sessions::bind as bind_for_test;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use sessions::bind_restored as bind_restored_for_test;

pub(crate) fn selection_pending(s: &State) -> bool {
    s.screen
        .launcher()
        .is_some_and(|launcher| launcher.pending || launcher.awaits_selection())
}
#[cfg(test)]
mod tests;
mod version;
pub(crate) mod view;

pub(crate) use crate::workspace::Visits;
use crate::{
    State,
    backend::Backend,
    catalog::{Project, Session, Sessions},
    history::Result,
    workspace::visits,
};
use codenomad_client::{Receiver, bounded, runtime::Instant};
pub(crate) use connection::browse_local;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use connection::retry_local_server;
#[cfg(target_arch = "wasm32")]
pub(crate) use connection::start_connection;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) use connection::titlebar_hooks;
#[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
pub(crate) use connection::{
    ANDROID_QR_SCAN_MIME, apply_qr_scan_payload, finish_qr_scan_pick, qr_scan_error_key,
};
pub use connection::{connect, refresh_projects};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use connection::{
    open_url, pairing_error_key, qr_scan_available, show_password_field, start_qr_scan,
};
pub(super) use menus::current_recent_rows;
pub(crate) use menus::{
    dismiss_recent_menu, persist_tab_name, poll_session_menu, recent_menu_open, recent_menu_state,
    remember_kept_recent, remember_recent_with_name, remember_sidecar_recent, remove_recent,
    remove_sidecar_recent, rename_recent,
};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use placement::place;
#[cfg(test)]
use poll::apply_connected;
#[cfg(test)]
pub(crate) use poll::apply_connected_for_test;
use poll::apply_connected_with_meta;
pub use poll::poll;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use projects::reopen_missing;
pub(crate) use projects::restore_opened;
pub use projects::{choose_project, open, open_temporary_folder, restore};
#[cfg(target_arch = "wasm32")]
pub(crate) use reopen::reopen;
use rune::{Tx, edit::TextEdit};
#[cfg(feature = "test-support")]
pub use sessions::back;
pub(crate) use sessions::{
    bind_search, can_close_session, choose_after, choose_child_ticket, choose_destination,
    choose_mission_conversation, clear_conversation_only,
};
pub use sessions::{
    can_change_session, can_open_child_session, can_visit, choose, close_session, create,
    create_blank, list, reload_session, visit,
};
use std::{collections::HashSet, future::Future};
pub(crate) use stream::retry_detached_reconcile;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use version::UpdateOffer;
pub(crate) use version::{VersionMeta, server_update_offer, update_backend, update_offer};

/// Whether the server sees this client from another machine (`localRequest: false`); while
/// the server has not said, whether the connection leaves the loopback interface.
pub(crate) fn remote_client(l: &Launcher) -> bool {
    match l.version_meta.as_ref().and_then(|meta| meta.local_request) {
        Some(local) => !local,
        None => l
            .connection
            .as_ref()
            .is_some_and(|backend| !codenomad_client::http::is_loopback_http_url(&backend.base)),
    }
}

/// Whether the launcher's folders live on another computer: a saved server profile (reached
/// through a local relay address), a paired computer or a remote one.
pub(crate) fn remote_host(l: &Launcher) -> bool {
    l.saved_server.is_some() || l.is_paired_session() || remote_client(l)
}

/// Whether this machine's folder picker can choose the launcher's folders: not when they
/// live on another computer.
pub(crate) fn local_picker(s: &State) -> bool {
    crate::platform::folder_picker_available() && !s.screen.launcher().is_some_and(remote_host)
}

/// Browse: this machine's folder picker where it has one, else (or when its dialog fails) the
/// directory browser targeting the active connection. An open directory browser closes.
pub fn browse(s: &mut State, tx: &mut Tx) {
    if s.screen.launcher().is_none() {
        return;
    }
    if s.shell.directory_browser.is_open(&s.input_scope) {
        let close = s.shell.directory_browser.close_fn();
        close(s, tx);
    } else if local_picker(s) {
        connection::browse_local(s, tx);
    } else {
        let open = s.shell.directory_browser.open_fn();
        open(s, None, tx);
    }
}

/// Whether local SideCars are available on the connected host's Home view.
pub(crate) fn sidecars_supported(l: &Launcher) -> bool {
    l.saved_server.is_none()
        && !l.authentication_required
        && l.connection
            .as_ref()
            .is_some_and(|backend| backend.client.supports("sidecars"))
}

pub struct Launcher {
    pub(crate) saved_server: Option<saved_server::Selection>,
    saved_server_connecting: bool,
    remote_sidecars: remote_sidecars::RemoteSideCars,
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
    /// The local server is gone; Retry attaches again.
    server_unavailable: bool,
    pub(crate) password_required: bool,
    #[cfg(not(target_arch = "wasm32"))]
    access_request: access_request::AccessRequest,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) saved_pairing_origin: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    saved_pairing: Option<crate::platform::paired_device::SavedPairing>,
    #[cfg(not(target_arch = "wasm32"))]
    pin_mismatch_origin: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) qr_scan_pending: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) qr_scan_generation: u64,
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) qr_scan_read: Option<(
        u64,
        Receiver<std::result::Result<Option<String>, &'static str>>,
    )>,
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) pairing_loopback_base: Option<String>,
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) pairing_store_dir: Option<std::path::PathBuf>,
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) qr_scan_enabled_for_test: bool,
    pub(crate) custom_names: Vec<(String, String)>,
    pub(crate) removed_recents: Vec<String>,
    pub(crate) local_sidecar_recents: Vec<(String, u64)>,
    pub(crate) removed_sidecar_recents: HashSet<String>,
    /// Filters the Recent tabs card by name or path.
    pub(crate) recent_query: TextEdit,
    device_tabs: device_tabs::History,
    recent_writes: Vec<menus::RecentWrite>,
    remote_recents: remote_recents::Refresh,
    remote_sidecar_writes: Vec<remote_recents::SidecarWrite>,
    saved_histories: Vec<saved_server::SavedHistory>,
    sidecar_recent_save_job: Option<(
        String,
        bool,
        Receiver<codenomad_client::settings::PatchOutcome>,
    )>,
    pending_sidecar_recent_patch: serde_json::Map<String, serde_json::Value>,
    pending_sidecar_recent_notify: bool,
    pub(crate) recent_menu: rune_theme_codenomad::action_menu::State<State>,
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
    pub(crate) sessions_revision: u64,
    reconciled_tree: Option<(u64, u64, u64)>,
    pub pending: bool,
    listing: bool,
    pub error: Option<&'static str>,
    opencode_update: Option<opencode_update::Refusal>,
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
    /// Folders a restarted server dropped, by workspace ID: true until opened again.
    lost_projects: std::collections::HashMap<String, bool>,
    /// Workspaces a server announced as closed: none is opened again.
    closed_projects: HashSet<String>,
    /// Folders of a saved server whose stream came back: its next list says which it dropped.
    unconfirmed_projects: Vec<String>,
    pub(crate) connection_generation: u64,
    pending_connection_generation: u64,
    next_selection_occurrence: u64,
    pending_selection: Option<selection::PendingSelection>,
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
    pub(crate) session_menu: rune_theme_codenomad::action_menu::State<crate::State>,
    pub(crate) open_session_menu: Option<(String, bool, bool)>,
    pub(crate) focused_session_row: Option<String>,
    pub(crate) hovered_session_row: Option<String>,
    pub(crate) wake: rune::Waker,
}
enum Reply {
    Connected(Backend, Vec<Project>, String, Option<VersionMeta>),
    #[cfg(not(target_arch = "wasm32"))]
    Paired(
        Backend,
        Vec<Project>,
        String,
        crate::platform::paired_device::SavedPairing,
        Option<VersionMeta>,
    ),
    SavedServerConnected(
        Backend,
        Vec<Project>,
        String,
        Option<VersionMeta>,
        Option<remote_recents::Snapshot>,
        bool,
    ),
    SavedServerForgotten,
    ConnectFailed {
        error: &'static str,
        password_required: bool,
        clear_saved_pairing: bool,
    },
    AuthenticationExpired(Backend),
    Opened(crate::workspace::opening::Opening, Sessions, Restored),
    RestoredProject(Project, Sessions, Restored),
    Listed(String, Sessions, Option<String>),
    Created(
        Backend,
        String,
        String,
        String,
        Option<u64>,
        Option<u64>,
        selection::PlacementProof,
    ),
    CreatedUnbound(Session, String),
    CreatePrecheckFailed,
    CreateRejected,
    CreateUncertainLinked(String),
    Selected(u64, Vec<(String, bool)>, Option<Selection>, Option<u64>),
    #[cfg(target_arch = "wasm32")]
    Reopened(crate::workspace::opening::Opening, Backend, String, String),
    Placed(Backend, String, String, bool, bool),
    PlacementUnconfirmed(placement::PlacementServer, crate::git::PlacementHold),
    PlacementReconciled(Backend, String, String, crate::git::PlacementHold),
}
type Selection = (Backend, String, Option<usize>, Instant, String);
enum Restored {
    Empty,
    Bound(Box<(Backend, String, String, selection::PlacementProof)>),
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
        self.pending && !self.listing || self.awaits_selection()
    }
    pub(crate) fn can_select_session(&self) -> bool {
        !self.pending || self.pending_selection.is_some() && !self.awaits_selection()
    }
    fn is_rebinding_failed(&self) -> bool {
        self.pending_selection
            .as_ref()
            .is_some_and(|pending| pending.rebinding_failed)
    }
    fn next_selection_occurrence(&mut self) -> u64 {
        self.next_selection_occurrence = self.next_selection_occurrence.wrapping_add(1);
        if self.next_selection_occurrence == 0 {
            self.next_selection_occurrence = 1;
        }
        self.next_selection_occurrence
    }
    fn cancel_pending_selection(&mut self) -> Option<selection::PendingSelection> {
        let pending = self.pending_selection.take()?;
        // An awaited one holds no job: the job under way belongs to something else.
        if !pending.awaited() {
            self.result = None;
            self.pending = false;
        }
        self.adopt_recovered_for = None;
        Some(pending)
    }
    pub(crate) fn has_pending_selection(&self) -> bool {
        self.pending_selection.is_some()
    }
    /// The conversation the selection under way opens.
    pub(crate) fn opening(&self) -> Option<&str> {
        self.pending_selection.as_ref().map(|p| p.target.as_str())
    }
    fn has_cold_selection(&self) -> bool {
        self.pending_selection
            .as_ref()
            .is_some_and(|pending| pending.cold.is_some())
    }
    #[cfg(test)]
    fn send_selected_for_test(&mut self, backend: Backend, title: &str) {
        let (out, input) = bounded(1);
        let occ = self.replace_selection_result(input);
        let selection = (backend, title.into(), None, Instant::now(), "root".into());
        assert!(
            out.try_send(Ok(Reply::Selected(occ, vec![], Some(selection), None)))
                .is_ok()
        );
    }
    #[cfg(test)]
    fn replace_selection_result(&mut self, rx: Receiver<Result<Reply>>) -> u64 {
        self.result = Some(rx);
        self.pending_selection
            .as_ref()
            .expect("pending selection occurrence")
            .occurrence
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    fn replace_selection_result_with_stamp(
        &mut self,
        rx: Receiver<Result<Reply>>,
        stamp: String,
    ) -> u64 {
        self.result = Some(rx);
        let pending = self
            .pending_selection
            .as_mut()
            .expect("pending selection occurrence");
        if let Some(cold) = pending.cold.as_mut() {
            let (tx, stamp_rx) = bounded(1);
            let _ = tx.try_send((stamp, None));
            cold.stamp = stamp_rx;
        }
        pending.occurrence
    }
    #[cfg(test)]
    fn fixture_selection_occurrence(&mut self, ticket: u64) -> u64 {
        let occurrence = self.next_selection_occurrence();
        self.pending_selection = Some(selection::PendingSelection {
            occurrence,
            ticket,
            connection_generation: self.connection_generation,
            cold: None,
            close_mission_reader: false,
            mission_navigation: None,
            rebinding_failed: false,
            target: String::new(),
            answer: None,
        });
        self.pending_connection_generation = self.connection_generation;
        self.pending = true;
        occurrence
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
        cfg!(any(target_os = "android", target_os = "ios"))
    }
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
    pub(crate) fn has_local_host(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.host.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }
    pub fn local_connection(&self) -> bool {
        self.has_local_host() && self.saved_server.is_none()
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn state_directory(&self) -> Option<std::path::PathBuf> {
        self.host.as_ref().and_then(|h| h.state_directory())
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_owned_server(&self) -> bool {
        self.host.is_some()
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
    pub(crate) fn remember_pairing(&mut self, saved: crate::platform::paired_device::SavedPairing) {
        self.saved_pairing_origin = Some(saved.server_origin.clone());
        self.saved_pairing = Some(saved);
        if self.pin_mismatch_origin == self.saved_pairing_origin {
            self.pin_mismatch_origin = None;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn paired_authentication_error(&mut self, pin_mismatch: bool) -> &'static str {
        let store_dir = self.pairing_store_dir();
        if pin_mismatch {
            self.pin_mismatch_origin = self.saved_pairing_origin.clone();
            if self.saved_pairing.is_none()
                && saved_server::host(self).is_none()
                && let Some(origin) = &self.saved_pairing_origin
            {
                self.saved_pairing =
                    crate::platform::paired_device::load_for_origin(store_dir.as_deref(), origin);
            }
            return "remoteBrowse.tlsPinMismatch";
        }
        if let Some(saved) = self.saved_pairing.take() {
            let _ = crate::platform::paired_device::clear(store_dir.as_deref(), &saved);
        }
        self.saved_pairing_origin = None;
        "remoteBrowse.pairingExpired"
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
        if launcher.boot.is_none() {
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
            remote_sidecars: Default::default(),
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
            server_unavailable: false,
            password_required: false,
            #[cfg(not(target_arch = "wasm32"))]
            access_request: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            saved_pairing_origin: None,
            #[cfg(not(target_arch = "wasm32"))]
            saved_pairing: None,
            #[cfg(not(target_arch = "wasm32"))]
            pin_mismatch_origin: None,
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
            local_sidecar_recents: Vec::new(),
            removed_sidecar_recents: HashSet::new(),
            recent_query: TextEdit::new(""),
            device_tabs: Default::default(),
            recent_writes: Vec::new(),
            remote_recents: Default::default(),
            remote_sidecar_writes: Vec::new(),
            saved_histories: Vec::new(),
            sidecar_recent_save_job: None,
            pending_sidecar_recent_patch: serde_json::Map::new(),
            pending_sidecar_recent_notify: false,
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
            sessions_revision: 0,
            reconciled_tree: None,
            pending: starting,
            listing: false,
            error: None,
            opencode_update: None,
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
            lost_projects: Default::default(),
            closed_projects: HashSet::new(),
            unconfirmed_projects: Vec::new(),
            connection_generation: 0,
            pending_connection_generation: 0,
            next_selection_occurrence: 0,
            pending_selection: None,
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
        self.pending_selection = None;
    }

    pub(crate) fn bump_sessions_revision(&mut self) {
        self.sessions_revision = self.sessions_revision.wrapping_add(1);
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
                Err(err) => Err(opencode_update::job_error(error, err)),
            };
            let _ = out.send(result).await;
            wake();
        });
    }
}
