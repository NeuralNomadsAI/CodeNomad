mod appearance;
pub(super) mod behavior;
mod document;
mod drain;
#[cfg(any(test, feature = "test-support"))]
mod fixtures;
mod notifications;
pub(super) mod server;
mod sync;
mod transport;
mod values;

#[cfg(all(test, not(target_arch = "wasm32")))]
use super::transcript_preset::{self, Row};
use crate::{backend::Backend, platform};
#[cfg(not(test))]
use appearance::env_theme_override;
#[cfg(test)]
pub(super) use appearance::parse_theme_override;
pub(super) use codenomad_client::settings::Owner;
use codenomad_client::settings::PreferencesWatch;
pub(super) use document::env_var_is_masked;
use document::{Choice, Document};
#[cfg(any(mobile, test))]
pub(super) use drain::CloseDrain;
use rune_theme_codenomad::palettes::ColorSchemeColors;
#[cfg(all(test, not(target_arch = "wasm32")))]
use rune_theme_codenomad::palettes::{ResolvedPalette, built_in};
use serde_json::Value;
#[cfg(all(test, not(target_arch = "wasm32")))]
use serde_json::json;

use std::sync::{Arc, atomic::AtomicU64};

#[derive(Default)]
pub(crate) struct DirectUpdates {
    pub(crate) full: bool,
    pub(crate) threads: std::collections::HashSet<String>,
}

impl DirectUpdates {
    pub(crate) fn invalidate_all(&mut self) {
        self.full = true;
        self.threads.clear();
    }

    pub(crate) fn invalidate_thread(&mut self, thread_id: &str) {
        if self.full {
            return;
        }
        if thread_id.is_empty() || (!self.threads.contains(thread_id) && self.threads.len() >= 128)
        {
            self.invalidate_all();
            return;
        }
        self.threads.insert(thread_id.to_owned());
    }

    pub(crate) fn merge(&mut self, full: bool, threads: impl IntoIterator<Item = String>) {
        if full {
            self.invalidate_all();
            return;
        }
        for id in threads {
            self.invalidate_thread(&id);
        }
    }
}

#[derive(Default)]
pub(crate) struct Preferences {
    pub(super) backend: Option<Backend>,
    /// The bound server is the one this window runs.
    pub(crate) own_server: bool,
    pub(super) device_approval: super::remote::approval::Approval,
    pub(super) provider_target: Option<super::providers::Target>,
    pub(super) visibility_invalidated: Option<String>,
    pub(super) closing_visibility: Option<Box<super::providers::Visibility>>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    pub(super) open_section: Option<super::responsive::Section>,
    pub(super) memory: super::memory::Setting,
    pub(super) missions: super::missions::Shared,
    pub(super) speech: super::speech::Shared,
    pub(crate) sidecars: super::sidecars::SharedSideCars,
    pub(super) server_choices: super::tab_server::Choices,
    pub(super) destinations: Vec<super::tab_server::ServerPreferences>,
    pub(super) sidecar_destination: Option<Box<super::sidecars::Destination>>,
    pub(super) parked_sidecar_writes: Vec<super::sidecars::UncertainSideCarWrite>,
    pub(super) sidecar_preview_events: Vec<(Backend, codenomad_client::transport::WorkspaceEvent)>,
    pub(super) direct_updates: Vec<(Backend, DirectUpdates)>,
    pub(super) telegram_dirty: std::cell::Cell<bool>,
    pub(super) discord_dirty: std::cell::Cell<bool>,
    pub(super) slack_dirty: std::cell::Cell<bool>,
    pub(super) startup: super::startup_state::StartupState,
    pub(super) opencode_install: super::opencode::install::Install,
    pub(super) notification_update: Option<String>,
    pub(super) announced_update: Option<String>,
    /// OpenCode actions of Settings that ended: a folder refusal reads the service again.
    pub(crate) opencode_actions: u64,
    /// A Restart asked from a folder refusal and not confirmed by a status yet.
    #[cfg_attr(not(mobile), allow(dead_code))]
    pub(crate) refusal_restart_unconfirmed: bool,
    palette_preview: Option<(bool, Option<&'static str>, ColorSchemeColors)>,
    local_locale: Option<&'static str>,
    binding_epoch: u64,
    voice_capabilities_epoch: u64,
    authority: Arc<AtomicU64>,
    config: Document,
    state: Document,
    server: Document,
    show_server: bool,
    show_environment: bool,
    show_speech: bool,
    show_sidecars: bool,
    pub(super) window_wake: Option<rune::Waker>,
    /// The main window stopped waiting blank for the appearance: see `appearance::limit_blank`.
    pub(super) blank_over: bool,
    pub(super) main_wake: Option<rune::Waker>,
    pub(super) server_open: Option<super::servers::OpenRequest>,
    pub(super) revision: u64,
    stream: Option<PreferencesWatch>,
    stream_backend: Option<Backend>,
    closing_stream: Option<codenomad_client::Receiver<()>>,
    closing_stream_client_id: Option<String>,
    authentication_required: bool,
    home_auth_reopen_available: bool,
    home_auth_reopen_requested: bool,
    transport_lost: bool,
    observed_clients: Vec<(String, bool)>,
    seen_drops: Vec<(String, u64)>,
    seen_drop_generation: u64,
    observed_drop_watch: Option<codenomad_client::http::ClientDropWatch>,
    native_stream_offline: std::collections::HashSet<String>,
    pending_native_outage: bool,
    direct_access_lock: std::sync::Mutex<Option<(String, codenomad_client::Receiver<()>)>>,
    last_system_dark: std::cell::Cell<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    ui_zoom: Option<f32>,
    #[cfg(test)]
    theme_override: Option<Option<bool>>,
}

impl Preferences {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ui_zoom(&self) -> f32 {
        self.ui_zoom.unwrap_or(1.0)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set_ui_zoom(&mut self, zoom: f32) {
        let clamped = rune_theme_codenomad::shell::clamp_zoom(zoom);
        if (self.ui_zoom() - clamped).abs() < 1e-4 && self.ui_zoom.is_some() {
            return;
        }
        self.ui_zoom = Some(clamped);
        if let Some(wake) = &self.window_wake {
            wake();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    fn server_active(&self) -> bool {
        self.show_server
            || self.show_environment
            || self.show_speech
            || self.show_sidecars
            // Composer playback keeps consuming the loaded settings after Voice closes.
            || self.server.snapshot.is_some()
            || self.server.unsettled()
    }

    pub(super) fn take_notification_failure(&mut self) -> bool {
        let elsewhere = self.destinations().fold(false, |any, destination| {
            destination.borrow_mut().take_notification_failure() | any
        });
        elsewhere
            | self.config.take_notification_failure()
            | self.state.take_notification_failure()
            | self.server.take_notification_failure()
            | self.memory.take_hidden_write_failure()
    }

    pub fn bind(&mut self, owner: Option<Backend>) -> bool {
        if self.backend.as_ref().map(|b| &b.client_id) == owner.as_ref().map(|b| &b.client_id) {
            return false;
        }
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if self.backend.is_some()
            || matches!(
                self.open_section,
                Some(super::responsive::Section::Servers | super::responsive::Section::ConfigFiles)
            )
        {
            self.open_section = None;
        }
        // The window's own server listens on another port once restarted: its identity says it is
        // the same one. Elsewhere two addresses may share an identity without being one server.
        let same_server = self
            .backend
            .as_ref()
            .zip(owner.as_ref())
            .is_some_and(|(old, new)| {
                (self.own_server || old.base == new.base) && old.same_server(new)
            });
        // Another host's saved servers: what was recorded or picked named the previous one's.
        let moved = !same_server
            && self
                .backend
                .as_ref()
                .zip(owner.as_ref())
                .is_some_and(|(old, new)| old.base != new.base);
        if moved {
            if self.server_choices.tab_server() != super::opencode::remote::Target::Local {
                self.provider_target = None;
            }
            self.server_choices = Default::default();
        }
        self.unwatch();
        self.revoke_send_authority();
        self.park_sidecar_destination();
        if !same_server {
            if self.backend.is_some() {
                self.local_locale = None;
            }
            self.parked_sidecar_writes.clear();
            for destination in self.destinations() {
                // An entry editor still open on it lets go of its answer.
                destination.borrow_mut().memory.bind(false);
            }
            self.destinations.clear();
            if let Some(previous) = &self.backend {
                self.direct_updates
                    .retain(|(owner, _)| !owner.client.same_connection(&previous.client));
            }
            self.seen_drops.clear();
            self.closing_stream_client_id = None;
            self.binding_epoch = self.binding_epoch.wrapping_add(1);
            self.palette_preview = None;
        }
        self.config.rebind(same_server);
        self.state.rebind(same_server);
        self.server.rebind(same_server);
        self.memory.bind(same_server);
        self.missions.rebind(same_server);
        self.speech.rebind(same_server);
        self.opencode_install.cancel_check();
        self.backend = owner;
        self.seen_drop_generation = self
            .backend
            .as_ref()
            .map_or(0, |b| b.client.drop_generation());
        self.authentication_required = false;
        self.home_auth_reopen_available = false;
        self.home_auth_reopen_requested = false;
        self.transport_lost = same_server;
        self.observed_clients.clear();
        self.native_stream_offline.clear();
        self.pending_native_outage = false;
        self.sync_drop_watch();
        self.refresh();
        self.revision += 1;
        true
    }

    pub fn refresh(&mut self) {
        self.config.invalidate();
        self.state.invalidate();
    }

    /// Whether something written to this server has no answer yet.
    pub(in crate::settings) fn awaits_answer(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.has_unconfirmed_writes();
        // The browser warns about no lost write: only what is still on its way counts.
        #[cfg(target_arch = "wasm32")]
        return self.config.unsettled()
            || self.state.unsettled()
            || self.server.unsettled()
            || self.visibility_draining()
            || self.missions.config_write_in_flight()
            || self.missions.depth_saving()
            || self.speech.saving()
            || self.memory.busy()
            || self.memory.has_pending_entry_write();
    }

    pub(super) fn retry_general(&mut self) {
        self.config.retry(general_config);
        self.state.retry(general_state);
        if self.transport_lost {
            self.config.retry_revalidation(true);
            self.state.retry_revalidation(true);
        }
    }

    pub(super) fn transcript_error(&self) -> Option<&'static str> {
        self.transcript_connection_error().or_else(|| {
            self.config
                .any_failure(is_transcript)
                .then_some("settings.preferenceSaveFailed")
        })
    }

    pub(super) fn transcript_connection_error(&self) -> Option<&'static str> {
        (self.authentication_required || self.config.read_failed() || self.transport_lost).then(
            || {
                if self.backend.as_ref().is_some_and(|backend| {
                    codenomad_client::http::is_loopback_http_url(&backend.base)
                        && !backend.client.relayed()
                }) {
                    "remoteRestore.unreachable"
                } else {
                    "rune.connect_error"
                }
            },
        )
    }

    pub(super) fn revalidate_transcript_on_open(&mut self) {
        if self.transport_lost || self.config.read_failed() {
            self.revalidate_transport();
        }
    }

    pub(super) fn retry_transcript(&mut self) {
        self.config.retry(is_transcript);
        if self.transport_lost {
            self.config.retry_revalidation(true);
            self.state.retry_revalidation(true);
            if self.server_active() {
                self.server.retry_revalidation(true);
            }
        }
    }

    pub(super) fn retry_advanced(&mut self) {
        self.config.retry(is_advanced);
        if self.transport_lost {
            self.config.retry_revalidation(true);
        }
    }

    pub(super) fn advanced_failed(&self) -> bool {
        self.config.any_failure(is_advanced)
    }

    pub(super) fn notifications_error(&self) -> Option<&'static str> {
        if self.authentication_required || self.config.read_failed() || self.transport_lost {
            Some("rune.connect_error")
        } else if self.config.any_failure(is_notification) {
            Some("settings.preferenceSaveFailed")
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(super) fn notifications_failed(&self) -> bool {
        self.notifications_error().is_some()
    }

    pub(super) fn retry_notifications(&mut self) {
        self.config.retry(is_notification);
        if self.transport_lost {
            self.config.retry_revalidation(true);
        }
    }

    pub(super) fn retry_shortcuts(&mut self) {
        self.config.retry(is_shortcut);
        if self.transport_lost {
            self.config.retry_revalidation(true);
        }
    }

    pub(super) fn shortcuts_failed(&self) -> bool {
        self.config.any_failure(is_shortcut)
    }

    pub(super) fn general_error(&self) -> Option<&'static str> {
        if self.authentication_required
            || self.config.read_failed()
            || self.state.read_failed()
            || self.transport_lost
        {
            Some("rune.connect_error")
        } else if self.contrast_failed() {
            Some("settings.appearance.contrast.saveError")
        } else if self.config.any_failure(general_config) || self.state.any_failure(general_state) {
            Some("settings.preferenceSaveFailed")
        } else {
            None
        }
    }

    pub fn can_retry(&self) -> bool {
        self.backend.is_some() && !self.authentication_required
    }

    pub fn transport_lost(&self) -> bool {
        self.transport_lost
    }

    pub(super) fn authority_handle(&self) -> Arc<AtomicU64> {
        self.authority.clone()
    }

    pub(super) fn appearance_arrived(&self) -> bool {
        self.config.snapshot.is_some() && self.state.snapshot.is_some()
    }

    pub(super) fn awaiting_appearance(&self) -> bool {
        self.can_retry()
            && (self.config.awaiting_initial_read() || self.state.awaiting_initial_read())
    }

    pub(super) fn take_sidecar_preview_events(
        &mut self,
    ) -> Vec<(Backend, codenomad_client::transport::WorkspaceEvent)> {
        std::mem::take(&mut self.sidecar_preview_events)
    }

    fn direct_updates_slot(&mut self, source: &Backend) -> &mut DirectUpdates {
        if let Some(idx) = self
            .direct_updates
            .iter()
            .position(|(owner, _)| owner.client.same_connection(&source.client))
        {
            return &mut self.direct_updates[idx].1;
        }
        if self.direct_updates.len() >= 16 {
            self.direct_updates.remove(0);
        }
        self.direct_updates
            .push((source.clone(), DirectUpdates::default()));
        &mut self.direct_updates.last_mut().unwrap().1
    }

    pub(super) fn invalidate_direct_all(&mut self, source: &Backend) {
        self.direct_updates_slot(source).invalidate_all();
    }

    pub(super) fn invalidate_direct_thread(&mut self, source: &Backend, thread_id: &str) {
        self.direct_updates_slot(source)
            .invalidate_thread(thread_id);
    }

    pub(super) fn merge_direct_updates(
        &mut self,
        source: &Backend,
        full: bool,
        threads: impl IntoIterator<Item = String>,
    ) {
        let mut iter = threads.into_iter().peekable();
        if !full && iter.peek().is_none() {
            return;
        }
        self.direct_updates_slot(source).merge(full, iter);
    }

    pub(super) fn take_direct_updates(&mut self, target: Option<&Backend>) -> DirectUpdates {
        let Some(target) = target else {
            return DirectUpdates::default();
        };
        let mut merged = DirectUpdates::default();
        let mut remaining = Vec::new();
        for (source, updates) in std::mem::take(&mut self.direct_updates) {
            if source.client.same_connection(&target.client) {
                merged.merge(updates.full, updates.threads);
            } else {
                remaining.push((source, updates));
            }
        }
        self.direct_updates = remaining;
        merged
    }

    pub(super) fn authentication_required(&self) -> bool {
        self.authentication_required
    }

    pub(super) fn set_home_auth_reopen_available(&mut self, available: bool) -> bool {
        let next = available && self.authentication_required;
        let changed = self.home_auth_reopen_available != next;
        self.home_auth_reopen_available = next;
        if !next {
            self.home_auth_reopen_requested = false;
        }
        changed
    }

    pub(super) fn can_reopen_home_auth(&self) -> bool {
        self.authentication_required && self.home_auth_reopen_available
    }

    pub(super) fn request_home_auth_reopen(&mut self) {
        if self.can_reopen_home_auth() {
            self.home_auth_reopen_requested = true;
            if let Some(wake) = &self.main_wake {
                wake();
            }
        }
    }

    pub(super) fn take_home_auth_reopen_requested(&mut self) -> bool {
        std::mem::take(&mut self.home_auth_reopen_requested)
    }

    pub(super) fn sidecars_backend(&self) -> Option<&Backend> {
        (!self.authentication_required)
            .then_some(self.backend.as_ref())
            .flatten()
            .filter(|b| b.client.supports("sidecars"))
    }

    pub fn require_authentication(&mut self) {
        self.authentication_required = true;
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if matches!(
            self.open_section,
            Some(super::responsive::Section::Servers | super::responsive::Section::ConfigFiles)
        ) {
            self.open_section = None;
        }
        self.revoke_send_authority();
        self.memory.on_authentication_required();
        self.missions.on_transport_lost();
        self.sidecars.reset_for_owner(None);
        self.park_sidecar_destination();
        self.state.settle_palette_mutation_on_auth_expired();
        self.opencode_install.cancel_check();
        if let Some(target) = &mut self.provider_target {
            target.transport(false);
        }
        self.unwatch();
        self.revision += 1;
        if let Some(wake) = &self.window_wake {
            wake();
        }
    }

    #[cfg(test)]
    pub fn observe_authentication(&mut self) -> bool {
        self.observe_authentication_backend().is_some()
    }

    pub(super) fn observe_authentication_backend(&mut self) -> Option<Backend> {
        if self
            .stream
            .as_ref()
            .is_some_and(PreferencesWatch::take_authentication_required)
        {
            let expired = self.stream_backend.clone()?;
            if self
                .backend
                .as_ref()
                .is_some_and(|current| current.client.same_connection(&expired.client))
            {
                self.require_authentication();
                Some(expired)
            } else {
                self.unwatch();
                None
            }
        } else {
            None
        }
    }

    pub(super) fn mission_changes(
        &self,
    ) -> (bool, Vec<codenomad_client::transport::WorkspaceEvent>) {
        self.stream
            .as_ref()
            .map_or_else(Default::default, PreferencesWatch::take_missions)
    }

    #[cfg(test)]
    pub fn invalidate(&mut self, owner: Owner) {
        let server_active = self.server_active();
        if owner != Owner::Server || server_active {
            self.doc_mut(owner).invalidate();
        }
        if owner == Owner::Config && server_active {
            self.server.invalidate();
        }
    }

    pub(in crate::settings) fn voice_capabilities_change_epoch(&self) -> u64 {
        self.voice_capabilities_epoch
    }

    pub(in crate::settings) fn bump_voice_capabilities_change_epoch(&mut self) {
        self.voice_capabilities_epoch = self.voice_capabilities_epoch.wrapping_add(1);
    }

    pub fn invalidate_from_sse(&mut self, owner: Owner) {
        if owner == Owner::Server {
            self.bump_voice_capabilities_change_epoch();
        }
        let server_active = self.server_active();
        if owner != Owner::Server || server_active {
            self.doc_mut(owner).invalidate_from_sse();
        }
        if owner == Owner::Config && server_active {
            self.server.invalidate_from_sse();
        }
        if owner == Owner::Config {
            self.invalidate_visibility();
        }
    }

    pub(super) fn invalidate_visibility(&mut self) {
        if let Some(target) = &self.provider_target {
            if let Some(vis) = self.closing_visibility.as_mut() {
                vis.invalidate();
            } else {
                self.visibility_invalidated = Some(target.backend().client_id.clone());
            }
            if let Some(wake) = &self.window_wake {
                wake();
            }
        }
    }

    pub(super) fn visibility_draining(&self) -> bool {
        self.can_retry()
            && self
                .closing_visibility
                .as_ref()
                .is_some_and(|vis| vis.draining(self.provider_target.as_ref()))
    }

    pub(super) fn poll_closing_visibility(&mut self) -> bool {
        self.can_retry()
            && self.closing_visibility.as_mut().is_some_and(|vis| {
                let target = self.provider_target.as_ref();
                vis.draining(target) && vis.poll(target, self.main_wake.as_ref())
            })
    }

    fn doc_mut(&mut self, owner: Owner) -> &mut Document {
        match owner {
            Owner::Config => &mut self.config,
            Owner::State => &mut self.state,
            Owner::Server => &mut self.server,
        }
    }

    fn doc(&self, owner: Owner) -> &Document {
        match owner {
            Owner::Config => &self.config,
            Owner::State => &self.state,
            Owner::Server => &self.server,
        }
    }

    pub(super) fn notification_config(&self) -> Option<&Value> {
        self.config.confirmed()
    }

    pub(super) fn notification_config_refreshing(&self) -> bool {
        self.config.refreshing()
    }

    pub fn saved(&self, owner: Owner) -> Option<&Value> {
        self.doc(owner).snapshot.as_ref()
    }

    pub(super) fn config_loaded(&self) -> bool {
        self.saved(Owner::Config).is_some()
            && !self.config.read_failed()
            && !self.transport_lost
            && self.can_retry()
    }

    /// The last read failed: the server is unreachable, not merely being rechecked.
    pub(super) fn config_unreadable(&self) -> bool {
        self.config.read_failed()
    }

    pub(super) fn config_read_failed(&self) -> bool {
        self.config.read_failed() || self.transport_lost || self.authentication_required
    }

    pub(super) fn state_loaded(&self) -> bool {
        self.saved(Owner::State).is_some()
    }

    pub(super) fn binding_epoch(&self) -> u64 {
        self.binding_epoch
    }

    /// Distinct for every binding of every server's preferences.
    pub(super) fn binding_identity(&self) -> (usize, u64) {
        (Arc::as_ptr(&self.authority) as usize, self.binding_epoch)
    }

    #[cfg(test)]
    pub fn error(&self) -> Option<&'static str> {
        if self.authentication_required {
            Some("rune.connect_error")
        } else if self.contrast_failed() {
            Some("settings.appearance.contrast.saveError")
        } else if self
            .config
            .write_failed_other_than(Choice::NewConversationPermissions)
            || self.state.write_failed()
        {
            Some("settings.preferenceSaveFailed")
        } else if self.config.read_failed() || self.state.read_failed() {
            Some("rune.connect_error")
        } else {
            None
        }
    }
}

fn general_config(choice: Choice) -> bool {
    matches!(
        choice,
        Choice::Locale
            | Choice::Contrast
            | Choice::UiFontFamily
            | Choice::MonoFontFamily
            | Choice::GeneralBehavior(_)
    )
}

fn is_transcript(choice: Choice) -> bool {
    matches!(
        choice,
        Choice::TranscriptPreset | Choice::TranscriptRow(_) | Choice::Timeline(_)
    )
}

fn general_state(choice: Choice) -> bool {
    matches!(choice, Choice::Mode | Choice::Palette(_))
}

fn is_advanced(choice: Choice) -> bool {
    matches!(choice, Choice::Advanced(toggle) if toggle.supported())
}

fn is_notification(choice: Choice) -> bool {
    matches!(
        choice,
        Choice::NotificationRoute(..) | Choice::NotificationsFocused | Choice::IconSessionStatus
    )
}

fn is_shortcut(choice: Choice) -> bool {
    matches!(choice, Choice::Shortcut(_) | Choice::ShortcutReset)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
