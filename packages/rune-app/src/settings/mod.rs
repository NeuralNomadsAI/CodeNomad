//! Preferences owns its native window; its confirmed host settings also feed the shell.
mod advanced;
mod behavior;
mod config_files;
mod contrast;
mod conversation;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod data_profiles;
mod general;
mod host_support;
mod info;
#[allow(dead_code)]
pub(crate) mod integrations;
mod memory;
pub(crate) mod missions;
pub(crate) mod notification_routing;
mod notification_settings;
mod opencode;
mod palettes;
mod preferences;
mod providers;
pub(crate) mod quick_preferences;
mod remote;
mod responsive;
mod servers;
pub(crate) mod sidecars;
mod speech;
pub(crate) mod startup_state;
mod stats;
pub(crate) mod transcript_filters;
mod transcript_preset;
pub(crate) use transcript_preset::Row as TranscriptRow;

pub(crate) fn state_loaded(s: &crate::State) -> bool {
    s.settings.shared.borrow().state_loaded()
}

pub(crate) fn model_favorites(s: &crate::State) -> Vec<(String, String)> {
    s.settings.shared.borrow().model_favorites()
}

pub(crate) fn toggle_favorite_model(s: &mut crate::State, provider_id: &str, model_id: &str) {
    s.settings
        .shared
        .borrow_mut()
        .toggle_favorite_model(provider_id, model_id);
}

pub(crate) fn model_favorites_only(s: &crate::State) -> bool {
    s.settings.shared.borrow().model_favorites_only()
}

pub(crate) fn hidden_models(
    s: &crate::State,
) -> std::collections::HashMap<String, std::collections::HashSet<String>> {
    let preferences = s.settings.shared.borrow();
    let Some(vis) = preferences
        .saved(codenomad_client::settings::Owner::Config)
        .and_then(|doc| doc["settings"]["modelVisibility"].as_object())
    else {
        return std::collections::HashMap::new();
    };
    let mut hidden = std::collections::HashMap::new();
    for (provider_id, entry) in vis {
        if let Some(ids) = entry["hiddenModelIds"].as_array() {
            let set: std::collections::HashSet<String> = ids
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect();
            if !set.is_empty() {
                hidden.insert(provider_id.clone(), set);
            }
        }
    }
    hidden
}

pub(crate) fn is_model_visible(s: &crate::State, provider_id: &str, model_id: &str) -> bool {
    let preferences = s.settings.shared.borrow();
    !preferences
        .saved(codenomad_client::settings::Owner::Config)
        .and_then(|doc| {
            doc["settings"]["modelVisibility"][provider_id]["hiddenModelIds"].as_array()
        })
        .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(model_id)))
}

pub(crate) fn set_model_favorites_only(s: &mut crate::State, enabled: bool) {
    s.settings
        .shared
        .borrow_mut()
        .set_model_favorites_only(enabled);
}

pub(crate) fn recent_models(s: &crate::State) -> Vec<(String, String)> {
    s.settings.shared.borrow().recent_models()
}

pub(crate) fn add_recent_model(s: &mut crate::State, provider_id: &str, model_id: &str) {
    s.settings
        .shared
        .borrow_mut()
        .add_recent_model(provider_id, model_id);
}

pub(crate) fn show_timeline(s: &crate::State) -> bool {
    s.settings.shared.borrow().show_timeline()
}

pub(crate) fn scroll_controls_in_timeline_corner(s: &crate::State) -> bool {
    s.settings
        .shared
        .borrow()
        .scroll_controls_in_timeline_corner()
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) fn toggle_message_timeline(s: &crate::State) -> bool {
    use preferences::behavior::GeneralToggle;
    let mut prefs = s.settings.shared.borrow_mut();
    let Some(current) = prefs.general_toggle(GeneralToggle::MessageTimeline) else {
        return false;
    };
    prefs.set_general_toggle(GeneralToggle::MessageTimeline, !current);
    true
}

/// Whether deleting a Mission asks first (`confirmMissionDelete`, on until confirmed off).
pub(crate) fn confirm_mission_delete(s: &crate::State) -> bool {
    use preferences::behavior::GeneralToggle;
    s.settings
        .shared
        .borrow()
        .general_toggle(GeneralToggle::ConfirmMissionDelete)
        != Some(false)
}

/// The confirmation's "Don't ask again": Preferences → General turns it back on.
pub(crate) fn stop_confirming_mission_delete(s: &crate::State) {
    use preferences::behavior::GeneralToggle;
    s.settings
        .shared
        .borrow_mut()
        .set_general_toggle(GeneralToggle::ConfirmMissionDelete, false);
}

pub(crate) fn auto_cleanup_blank_sessions(s: &crate::State) -> bool {
    s.settings.shared.borrow().auto_cleanup_blank_sessions()
}

pub(crate) fn keep_unseen_subagent_idle_status(s: &crate::State) -> bool {
    s.settings
        .shared
        .borrow()
        .keep_unseen_subagent_idle_status()
}

pub(crate) fn icon_session_status(s: &crate::State) -> bool {
    s.settings.shared.borrow().icon_session_status()
}

pub(crate) fn show_prompt_voice_input(s: &crate::State) -> bool {
    s.settings.shared.borrow().show_prompt_voice_input()
}

pub(crate) fn speech_tts_format(
    s: &crate::State,
) -> codenomad_client::settings::speech::SpeechTtsFormat {
    let prefs = s.settings.shared.borrow();
    codenomad_client::settings::speech::normalize_speech_settings(
        prefs.saved(codenomad_client::settings::Owner::Server),
    )
    .tts_format
}

pub(crate) fn speech_playback_mode(
    s: &crate::State,
) -> codenomad_client::settings::speech::SpeechPlaybackMode {
    let prefs = s.settings.shared.borrow();
    codenomad_client::settings::speech::normalize_speech_settings(
        prefs.saved(codenomad_client::settings::Owner::Server),
    )
    .playback_mode
}

#[cfg(test)]
pub(crate) use speech::bump_capabilities_change_epoch as bump_voice_capabilities_change_epoch;
pub(crate) use speech::{
    capabilities_change_epoch as voice_capabilities_change_epoch,
    engine_change_epoch as voice_engine_change_epoch, has_local_live_voice_consent,
    read_local_conversation_engine, remember_local_live_voice_consent,
};

pub(crate) fn recent_folders(s: &crate::State) -> Vec<(String, Option<u64>, Option<String>)> {
    s.settings.shared.borrow().recent_folders()
}

pub(crate) fn last_clone_parent(s: &crate::State) -> Option<String> {
    s.settings.shared.borrow().last_clone_parent()
}

pub(crate) fn set_last_clone_parent(s: &mut crate::State, folder_path: &str) {
    s.settings
        .shared
        .borrow_mut()
        .set_last_clone_parent(folder_path);
}

pub(crate) fn decode_recent_folders(
    rows: Vec<serde_json::Value>,
) -> Vec<(String, Option<u64>, Option<String>)> {
    rows.iter()
        .filter_map(|row| {
            let path = row["path"].as_str()?;
            if path.trim().is_empty() {
                return None;
            }
            let name = row["projectName"]
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned);
            Some((path.to_owned(), row["lastAccessed"].as_u64(), name))
        })
        .collect()
}

pub(crate) fn recent_folders_raw(s: &crate::State) -> Option<Vec<serde_json::Value>> {
    s.settings.shared.borrow().recent_folders_raw()
}

pub(crate) fn update_recent_folders_optimistic(s: &mut crate::State, value: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .update_recent_folders_optimistic(value);
}

pub(crate) fn apply_recent_folders_snapshot(s: &mut crate::State, value: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .apply_recent_folders_snapshot(value);
}

pub(crate) fn sidecar_recents(s: &crate::State) -> Vec<(String, u64)> {
    s.settings.shared.borrow().sidecar_recents()
}

pub(crate) fn sidecar_recents_raw(
    s: &crate::State,
) -> Option<serde_json::Map<String, serde_json::Value>> {
    s.settings.shared.borrow().sidecar_recents_raw()
}

pub(crate) fn update_sidecar_recents_optimistic(s: &mut crate::State, patch: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .update_sidecar_recents_optimistic(patch);
}

pub(crate) fn apply_sidecar_recents_snapshot(s: &mut crate::State, value: &serde_json::Value) {
    s.settings
        .shared
        .borrow_mut()
        .apply_sidecar_recents_snapshot(value);
}

pub(crate) fn apply_remote_servers_snapshot_for_owner(
    s: &mut crate::State,
    owner: &str,
    value: serde_json::Value,
) {
    s.settings
        .shared
        .borrow_mut()
        .apply_remote_servers_snapshot_for_owner(owner, value);
}

pub(crate) fn invalidate_remote_servers_for_owner(s: &mut crate::State, owner: &str) {
    s.settings
        .shared
        .borrow_mut()
        .invalidate_remote_servers_for_owner(owner);
}

pub(crate) fn invalidate_state_snapshot(s: &mut crate::State) {
    s.settings
        .shared
        .borrow_mut()
        .invalidate_from_sse(codenomad_client::settings::Owner::State);
}

#[cfg(test)]
pub(crate) fn fixture_backend(s: &mut crate::State, backend: crate::backend::Backend) {
    s.settings.shared.borrow_mut().backend = Some(backend);
}

#[cfg(test)]
pub(crate) fn fixture_state(s: &mut crate::State, value: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_state(value);
}
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod view;
#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
pub(crate) use view::automation_window_fixture;
#[cfg(any(target_arch = "wasm32", mobile, test))]
mod web;
#[cfg(target_arch = "wasm32")]
mod web_contrast;
#[cfg(test)]
mod web_tests;

pub(crate) mod appearance;
mod connection;
mod delivery;
pub(crate) mod shortcuts;
mod window;

pub(crate) use appearance::app_dark;
use appearance::awaiting_appearance;
#[cfg(test)]
use appearance::effective_contrast;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use appearance::render_with;
pub(crate) use appearance::{app_locale, render};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use connection::rebind_home_server;
pub(crate) use connection::{
    authentication_required, bound_backend, connected, connection_event,
    conversation_authentication, invalidate, stop_before_conversation, tab_activated,
};
#[cfg(test)]
use connection::{provider_changed, provider_stopped};
pub(crate) use delivery::{ConfirmedRoute, Delivery, notification_route, system_notification};
#[cfg(test)]
pub(crate) use delivery::{
    notification_fixture, notification_fixture_for, notification_test_config,
};
pub(crate) use shortcuts::{
    matches_shortcut, shortcut_label, with_shortcut_label, with_shortcut_label_excluding,
};
#[cfg(all(feature = "test-support", not(any(target_arch = "wasm32", mobile))))]
pub(crate) use window::gallery;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) use window::titlebar_menu_hooks;
#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
pub(crate) fn preferences_requested(s: &State) -> Option<&'static str> {
    s.settings.window.as_ref()?;
    Some(match s.settings.shared.borrow().open_section {
        Some(responsive::Section::Info) => "info",
        Some(responsive::Section::Remote) => "remote",
        Some(responsive::Section::Notifications) => "notifications",
        Some(responsive::Section::Voice) => "voice",
        _ => "other",
    })
}
pub(crate) use window::{
    close, close_request, direct_entry, entries, open_info, open_notifications, open_opencode,
    open_preferences, open_providers, open_remote, open_sidecars, open_voice,
};

pub(crate) fn take_pending_sidecar_open(
    s: &mut State,
) -> Option<(codenomad_client::sidecars::SideCar, Backend)> {
    let mut prefs = s.settings.shared.borrow_mut();
    let preview_allowed = prefs.managed_backend().is_some_and(|b| b.client.relayed())
        || s.settings.sidecar_host_support.sidecars_allowed(&prefs)
        || {
            #[cfg(any(target_arch = "wasm32", mobile, test))]
            {
                s.settings.web.sidecars_allowed(&prefs)
            }
            #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
            {
                false
            }
        };
    if !preview_allowed && s.settings.sidecar_host_support.pending(&prefs) {
        return None;
    }
    let pending = prefs.managed_sidecars_mut().take_pending_open()?;
    if !preview_allowed
        || prefs.authentication_required()
        || !prefs.can_retry()
        || prefs.transport_lost()
        || pending.binding_epoch != prefs.binding_epoch()
        || !pending.owner.verified_for_write(&pending.backend)
        || pending.backend.client.drop_generation() != pending.drop_generation
        || pending.backend.client.stream_drop_epoch() != pending.stream_drop_epoch
        || prefs.managed_sidecars().owner() != Some(pending.backend.client_id.as_str())
        || prefs.managed_backend().is_none_or(|backend| {
            backend.client_id != pending.backend.client_id
                || !pending.owner.verified_for_write(backend)
        })
    {
        return None;
    }
    let live = prefs
        .managed_sidecars()
        .items()
        .iter()
        .find(|item| item.id == pending.sidecar.id && item.status.is_running())?
        .clone();
    Some((live, pending.backend))
}

pub(crate) fn finish_sidecar_open(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some(opener) = &s.settings.opener {
        opener.focus();
    }
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::finish_server_open(s);
}

pub(crate) fn ensure_sidecars_loaded(s: &State) -> bool {
    let mut prefs = s.settings.shared.borrow_mut();
    let backend = (!prefs.authentication_required())
        .then(|| sidecar_host(s))
        .flatten()
        .filter(|b| b.client.supports("sidecars"));
    prefs.sidecars.ensure_loaded(backend, Some(&s.wake), false)
}

fn sidecar_host(s: &State) -> Option<&Backend> {
    let launcher = s.screen.launcher()?;
    if launcher.saved_server.is_none() && launcher.authentication_required {
        return None;
    }
    crate::launcher::saved_server::host(launcher)
}

pub(crate) fn can_pick_sidecar(s: &State) -> bool {
    let prefs = s.settings.shared.borrow();
    sidecar_host(s)
        .zip(prefs.sidecars_backend())
        .is_some_and(|(host, owner)| {
            host.client_id == owner.client_id
                && s.settings.sidecar_host_support.sidecars_allowed(&prefs)
        })
}

/// The SideCars the authenticated host listed in its last successful read, kept current by its
/// events; `None` while a read is pending or after a failed one.
pub(crate) fn listed_sidecar_ids(s: &State) -> Option<Vec<String>> {
    let host = sidecar_host(s)?;
    let prefs = s.settings.shared.borrow();
    if prefs.authentication_required() {
        return None;
    }
    let listed = prefs.sidecars.listed(host)?;
    Some(listed.iter().map(|i| i.id.clone()).collect())
}

/// Rereads the host's SideCars once when the last successful read belongs to an earlier
/// connection, so `listed_sidecar_ids` answers again.
pub(crate) fn reread_stale_sidecars(s: &State) {
    // An unverified host fails the read at once, and a failed read that is not parked would retry
    // every poll: wait for verification.
    let Some(host) = sidecar_host(s)
        .filter(|b| b.client.supports("sidecars") && ServerOwner::backend_verified(b))
    else {
        return;
    };
    let mut prefs = s.settings.shared.borrow_mut();
    if !prefs.authentication_required() && prefs.sidecars.stale_for(host) {
        prefs.sidecars.request_fresh_load(Some(host), Some(&s.wake));
    }
}

pub(crate) fn multi_backend(s: &State) -> bool {
    s.settings.shared.borrow().multi_backend()
}

pub(crate) fn remote_servers_snapshot(
    s: &State,
) -> Vec<codenomad_client::settings::servers::RemoteServerProfile> {
    s.settings.shared.borrow().remote_servers()
}

pub(crate) fn sidecars_snapshot(s: &State) -> Vec<codenomad_client::sidecars::SideCar> {
    let mut items = s.settings.shared.borrow().sidecars.items().to_vec();
    items.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    items
}

#[cfg(test)]
pub(crate) fn seed_sidecars_for_test(
    s: &mut State,
    items: Vec<codenomad_client::sidecars::SideCar>,
) {
    if let Some(host) = sidecar_host(s).cloned() {
        s.settings
            .shared
            .borrow_mut()
            .sidecars
            .seed_read_for_test(&host, items);
    } else {
        s.settings.shared.borrow_mut().sidecars.seed_for_test(items);
    }
}

#[cfg(test)]
pub(crate) fn seed_host_sidecars_for_test(
    s: &mut State,
    items: Vec<codenomad_client::sidecars::SideCar>,
) {
    let host = sidecar_host(s).expect("a SideCar host").clone();
    s.settings
        .shared
        .borrow_mut()
        .sidecars
        .seed_read_for_test(&host, items);
}

pub(crate) fn apply_sidecar_event(
    s: &mut State,
    source_owner: Option<&str>,
    event: codenomad_client::transport::WorkspaceEvent,
) -> bool {
    let mut prefs = s.settings.shared.borrow_mut();
    let session = s.transcript_display.messages.backend();
    if let Some(source) = source_owner
        && !prefs.backend.as_ref().is_some_and(|host| match session {
            Some(session) => {
                session.client_id == source && session.client.same_connection(&host.client)
            }
            None => host.client_id == source,
        })
    {
        return false;
    }
    let changed = prefs.sidecars.apply_event(event);
    if changed {
        prefs.revision += 1;
        if let Some(wake) = &prefs.window_wake {
            wake();
        }
    }
    changed
}
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use window::{launch_preferences, settle_close, warn_save_failed};

use crate::{State, backend::Backend, strings};
pub(crate) use preferences::Preferences;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use std::cell::Cell;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ServerOwner {
    client_id: String,
    base: String,
    server: Option<String>,
}

impl ServerOwner {
    pub fn from_backend(backend: &Backend) -> Self {
        Self {
            client_id: backend.client_id.clone(),
            base: backend.base.clone(),
            server: (!backend.client.attestation_revoked())
                .then(|| backend.client.server_identity().map(str::to_owned))
                .flatten(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fixture() -> Self {
        Self {
            client_id: "fixture".into(),
            base: "http://127.0.0.1/".into(),
            server: Some("fixture".into()),
        }
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn server(&self) -> Option<&str> {
        self.server.as_deref()
    }

    pub fn seen_key(&self) -> &str {
        self.server.as_deref().unwrap_or(&self.base)
    }

    pub fn backend_verified(backend: &Backend) -> bool {
        !backend.client.attestation_revoked()
            && !backend.client.needs_capability_recheck()
            && !(backend.client.tracks_server_attestation()
                && backend.client.has_unattested_stream_drop())
    }

    pub fn same_server(&self, other: &Self) -> bool {
        (self.client_id == other.client_id
            && (self.server.is_none() || other.server.is_none() || self.server == other.server))
            || (self.base == other.base && self.server.is_some() && self.server == other.server)
    }

    pub fn same_backend_server(&self, backend: &Backend) -> bool {
        let backend_id = backend.client.server_identity();
        if self.client_id == backend.client_id {
            self.server.is_none() || backend_id.is_none() || self.server.as_deref() == backend_id
        } else {
            self.base == backend.base
                && self.server.is_some()
                && !backend.client.attestation_revoked()
                && self.server.as_deref() == backend_id
        }
    }

    pub fn verified_for_write(&self, backend: &Backend) -> bool {
        self.same_backend_server(backend) && Self::backend_verified(backend)
    }

    pub fn adopt_same_server(&mut self, backend: &Backend) -> bool {
        if self.server.is_none() && !backend.client.attestation_revoked() {
            self.server = backend.client.server_identity().map(str::to_owned);
        }
        if self.client_id != backend.client_id {
            self.client_id = backend.client_id.clone();
            true
        } else {
            false
        }
    }
}

#[cfg(mobile)]
enum UnconfirmedStartupCheck {
    Idle {
        generation: u64,
    },
    Pending {
        generation: u64,
        rx: codenomad_client::Receiver<bool>,
    },
    WaitingForNotificationSource {
        generation: u64,
    },
    Done,
}

#[cfg(mobile)]
impl Default for UnconfirmedStartupCheck {
    fn default() -> Self {
        Self::Idle {
            generation: crate::platform::storage::begin_android_startup_check(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) shared: Rc<RefCell<Preferences>>,
    sidecar_host_support: host_support::HostSupport,
    sidecar_refresh: Option<codenomad_client::runtime::Instant>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    window: Option<(rune::WindowHandle, Rc<Cell<bool>>, Rc<view::CloseRequest>)>,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    last_window_open: bool,
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    opener: Option<rune::WindowHandle>,
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    web: web::Panel,
    #[cfg(mobile)]
    unconfirmed_startup: UnconfirmedStartupCheck,
    #[cfg(target_arch = "wasm32")]
    contrast: Option<web_contrast::Watch>,
    #[cfg(target_arch = "wasm32")]
    last_contrast: bool,
    last_display: Option<([&'static str; 3], String, String, bool, bool, bool)>,
    last_revision: u64,
    last_transcript: Option<[&'static str; transcript_preset::ROW_COUNT]>,
    last_window_filter: Option<Option<String>>,
    transcript_filters: transcript_filters::Filters,
    memory_cleanup: Option<memory::cleanup::Run>,
}

pub(crate) fn message_usage_visibility(s: &State) -> &'static str {
    s.settings.shared.borrow().usage_visibility(false)
}

pub(crate) fn invalidate_device_requests(s: &State, backend: &Backend) {
    let mut prefs = s.settings.shared.borrow_mut();
    if prefs.device_approval.watches(backend) {
        prefs.device_approval.invalidate();
    }
}

pub(crate) fn invalidate_project_visibility(s: &State, source: &Backend) -> bool {
    let mut prefs = s.settings.shared.borrow_mut();
    if prefs
        .provider_target
        .as_ref()
        .is_some_and(|target| target.backend().client.same_connection(&source.client))
    {
        prefs.invalidate_visibility();
        return true;
    }
    false
}

pub(crate) fn match_shortcut<T>(
    s: &State,
    event: &rune::KeyEvent,
    tx: &rune::Tx,
    find: impl FnOnce(&dyn Fn(&str) -> bool) -> Option<T>,
) -> Option<T> {
    let preferences = s.settings.shared.borrow();
    let matches = |id: &str| shortcuts::matches_shortcut_in(&preferences, id, event, tx);
    find(&matches)
}

pub(crate) fn blocks_shell_shortcuts(s: &State) -> bool {
    let awaiting = awaiting_appearance(s, &s.settings.shared.borrow());
    let preset = s.settings.transcript_filters.preset_is_open(&s.input_scope);
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    return awaiting || preset || s.settings.web.shown();
    #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
    {
        awaiting || preset
    }
}

pub(crate) fn transcript_mode(s: &State, row: TranscriptRow) -> &'static str {
    s.settings.shared.borrow().transcript_mode(row, false)
}

pub(crate) fn transcript_visibility_mask(s: &State) -> u32 {
    let shared = s.settings.shared.borrow();
    let mut mask = 0u32;
    for (bit, row) in TranscriptRow::all().enumerate() {
        if shared.transcript_mode(row, false) != "hidden" {
            mask |= 1u32 << bit;
        }
    }
    mask
}

fn window_filter_from_shared(shared: &Preferences) -> Option<String> {
    let mut hidden_tools = Vec::new();
    for &tool in transcript_preset::TOOLS {
        if shared.transcript_mode(TranscriptRow::Tool(tool), false) == "hidden" {
            hidden_tools.push(tool);
        }
    }
    let mut parts = Vec::with_capacity(3);
    if hidden_tools.len() == transcript_preset::TOOLS.len() {
        parts.push("tools=all".to_owned());
    } else if !hidden_tools.is_empty() {
        parts.push(format!("tools={}", hidden_tools.join(",")));
    }
    if shared.transcript_mode(TranscriptRow::Thinking, false) == "hidden" {
        parts.push("reasoning=1".to_owned());
    }
    if shared.transcript_mode(TranscriptRow::System, false) == "hidden" {
        parts.push("system=1".to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(";"))
}

pub(crate) fn window_filter_header(s: &State) -> Option<String> {
    let shared = s.settings.shared.borrow();
    window_filter_from_shared(&shared)
}

pub(crate) fn sync_window_filter(s: &mut State) {
    let filter = window_filter_header(s);
    if let Some(reader) = &mut s.reader {
        reader.set_requested_filter(filter.clone());
    }
    if let Some(backend) = s.transcript_display.messages.backend() {
        backend.set_window_filter(filter.clone());
    }
    if let Some(backend) = s.screen.launcher().and_then(|l| l.connection.as_ref()) {
        backend.set_window_filter(filter);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn fixture_transcript(s: &mut State, settings: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_transcript(settings);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn fixture_appearance(
    s: &mut State,
    light_scheme: &str,
    dark_scheme: &str,
    high_contrast: &str,
) {
    s.settings
        .shared
        .borrow_mut()
        .fixture_appearance(light_scheme, dark_scheme, high_contrast);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn fixture_message_usage(s: &mut State, mode: &str) {
    s.settings.shared.borrow_mut().fixture_usage(mode);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn fixture_config_doc(s: &mut State, doc: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_config_doc(doc);
    s.revision += 1;
}

#[cfg(test)]
pub(crate) fn has_window(s: &State) -> bool {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        s.settings.window.is_some()
    }
    #[cfg(any(target_arch = "wasm32", mobile))]
    {
        s.settings.web.shown()
    }
}

pub(crate) fn poll_window_actions(s: &mut State, tx: &mut rune::Tx) -> bool {
    let policy_changed = s
        .screen
        .launcher()
        .and_then(|l| l.saved_server.as_ref())
        .is_some_and(|selected| {
            let prefs = s.settings.shared.borrow();
            prefs
                .saved(codenomad_client::settings::Owner::State)
                .is_some()
                && (!prefs.multi_backend()
                    || !prefs.remote_servers().iter().any(|profile| {
                        codenomad_client::settings::servers::same_destination(
                            profile,
                            &selected.profile,
                        )
                    }))
        });
    let changed = (policy_changed && crate::launcher::saved_server::invalidate_selection(s, tx))
        | memory::cleanup::poll(s, tx)
        | poll_server_open(s, tx)
        | restore_saved_server(s);
    #[cfg(any(target_arch = "wasm32", mobile))]
    return changed
        | s.settings.web.poll_window_actions(
            &s.settings.shared.borrow(),
            s.settings.transcript_filters.is_open(&s.input_scope),
            !web::pairing_required(s),
            tx,
        );
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    changed
}

fn restore_saved_server(s: &mut State) -> bool {
    let Some((id, server)) = crate::workspace::waiting_saved_server(s) else {
        return false;
    };
    let server = server.to_owned();
    let (profile, allow_secrets) = {
        let prefs = s.settings.shared.borrow();
        if !prefs.multi_backend() || !prefs.can_retry() || prefs.transport_lost() {
            return false;
        }
        let profile = prefs
            .remote_servers()
            .into_iter()
            .find(|profile| profile.id == id);
        let allow_secrets = prefs.backend.as_ref().is_some_and(|host| {
            codenomad_client::http::is_loopback_http_url(&host.base)
                || host.base.starts_with("https://")
        });
        (profile, allow_secrets)
    };
    profile.is_some_and(|profile| {
        crate::launcher::saved_server::restore(s, profile, server, allow_secrets)
    })
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) fn register_opener(s: &mut State, handle: rune::WindowHandle) {
    s.settings.opener = Some(handle);
}

fn poll_server_open(s: &mut State, tx: &mut rune::Tx) -> bool {
    let (intent, eligible, wake) = {
        let mut prefs = s.settings.shared.borrow_mut();
        let Some(intent) = prefs.server_open.take() else {
            return false;
        };
        let eligible = prefs.binding_epoch() == intent.binding
            && prefs.multi_backend()
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.remote_servers().iter().any(|profile| {
                codenomad_client::settings::servers::same_destination(profile, &intent.profile)
            });
        (intent, eligible, prefs.window_wake.clone())
    };
    let Some(receipt) = intent.receipt.upgrade() else {
        return false;
    };
    let accepted = eligible
        && crate::launcher::saved_server::select(s, intent.profile, intent.allow_secrets, tx);
    receipt.set(Some(accepted));
    if let Some(wake) = wake {
        wake();
    }
    if accepted {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if let Some(opener) = &s.settings.opener {
            opener.focus();
        }
        #[cfg(any(target_arch = "wasm32", mobile))]
        web::finish_server_open(s);
    }
    true
}

#[cfg(any(target_arch = "wasm32", mobile))]
pub(crate) fn poll_stats(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let paired = !web::pairing_required(s);
    let mut shared = s.settings.shared.borrow_mut();
    let language = shared.locale().unwrap_or_else(strings::locale);
    strings::with_locale(language, || {
        s.settings
            .web
            .poll_stats(&mut shared, &s.wake, paired, now, tx)
    })
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) fn refresh(s: &State) {
    s.settings.shared.borrow_mut().refresh();
}

pub(crate) fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some(exit) = s
        .settings
        .window
        .as_ref()
        .and_then(|(_, _, request)| request.close_main_now.take())
    {
        window::finish_main_exit(s, exit, tx);
        return true;
    }
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some((request, editor)) = s.settings.window.as_ref().and_then(|(_, _, request)| {
        request
            .has_reopen()
            .then(|| (request.clone(), request.reopen.borrow_mut().take()))
    }) {
        launch_preferences(s, request, editor);
    }
    let mut shared = s.settings.shared.borrow_mut();
    #[cfg(not(target_arch = "wasm32"))]
    shared.set_ui_zoom(s.ui_zoom);
    if shared.main_wake.is_none() {
        shared.main_wake = Some(s.wake.clone());
        #[cfg(target_arch = "wasm32")]
        {
            s.settings.contrast = web_contrast::Watch::new(s.wake.clone());
        }
    }
    let bound = s.screen.launcher().is_some_and(|launcher| {
        shared.bind(crate::launcher::saved_server::host(launcher).cloned())
    });
    let expired_backend = shared.observe_authentication_backend();
    let expired_sidecar_owner = expired_backend.as_ref().map(|b| b.client_id.clone());
    let mut expired = false;
    let mut renewing = false;
    #[cfg(not(target_arch = "wasm32"))]
    let mut direct_auth_expired: Option<Backend> = None;
    #[cfg(not(target_arch = "wasm32"))]
    let mut home_auth_expired: Option<Backend> = None;
    if let Some(expired_backend) = expired_backend {
        let pin_mismatch = expired_backend.client.tls_pin_mismatch();
        if let Some(launcher) = s.screen.launcher_mut() {
            if launcher
                .connection
                .as_ref()
                .is_some_and(|c| c.client.same_connection(&expired_backend.client))
            {
                expired = true;
                launcher.authentication_required = true;
                #[cfg(not(target_arch = "wasm32"))]
                if expired_backend.client.is_paired_device() {
                    launcher.error = Some(launcher.paired_authentication_error(pin_mismatch));
                }
                renewing = !pin_mismatch && launcher.start_managed_renewal(&expired_backend);
            } else if launcher.saved_server.is_some()
                && crate::launcher::saved_server::host(launcher)
                    .is_some_and(|h| h.client.same_connection(&expired_backend.client))
            {
                // Recover home server A in place without touching saved server B's connection
                // or active project.
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if expired_backend.client.is_paired_device() {
                        launcher.paired_authentication_error(pin_mismatch);
                    }
                    home_auth_expired = Some(expired_backend);
                }
            }
        } else {
            expired = true;
            #[cfg(not(target_arch = "wasm32"))]
            {
                direct_auth_expired = Some(expired_backend);
            }
        }
        if expired {
            s.phase = if renewing {
                crate::Phase::Reconnecting
            } else {
                crate::Phase::Failed
            };
            s.workspace_open.cancel();
            s.command_palette.dismiss();
            s.tab_rename.dismiss();
            s.temporary.cancel_for_auth();
            s.blank_cleanup.cancel();
        }
    }
    {
        let watch = s.screen.launcher().and_then(|l| l.catalogue_watch.as_ref());
        let observation = watch.map(|watch| watch.take_provider_changes());
        let location_changes = watch
            .map(|watch| watch.take_provider_location_changes())
            .unwrap_or_default();
        let moves = watch
            .map(|watch| watch.take_provider_moves())
            .unwrap_or_default();
        let stats_changes = watch.map(|watch| {
            watch.take_stats_changes(
                shared
                    .provider_target
                    .as_ref()
                    .map(|target| target.location().0),
            )
        });
        let integration_changes = watch.map(|watch| watch.take_integration_changes());
        let mission_catalog_changes = watch.map(|watch| watch.take_mission_catalog_changes());
        let (changes, stopped, generation) = observation.map_or_else(
            || (Default::default(), Default::default(), None),
            |(changes, stopped, generation)| (changes, stopped, Some(generation)),
        );
        if shared.provider_target.is_some() {
            // The catalogue follows the project connection, including saved-server relays.
            let backend = match s.screen.launcher() {
                Some(launcher) => launcher.connection.clone(),
                None => shared.backend.clone(),
            };
            let old = shared
                .provider_target
                .as_ref()
                .map(|target| target.revision());
            let old_authority = shared
                .provider_target
                .as_ref()
                .map(|target| (target.location().0.to_owned(), target.authority()));
            let mut native_changed = false;
            if let Some(target) = &mut shared.provider_target {
                if !target.validate(s, backend.as_ref(), &changes, &moves, &stopped, generation) {
                    shared.provider_target = None;
                    shared.missions.revoke_location();
                } else {
                    if let Some((_, status)) = stats_changes.as_ref() {
                        native_changed = target.observe_native_status(*status);
                    }
                    if target.matches(&location_changes) {
                        target.invalidate_location();
                    }
                }
            }
            if old_authority.as_ref().is_some_and(|(w, a)| {
                shared
                    .provider_target
                    .as_ref()
                    .is_some_and(|t| t.location().0 != w || t.authority() != *a)
            }) {
                shared.missions.revoke_location();
            }
            let stats_changed = shared
                .provider_target
                .as_mut()
                .zip(stats_changes.as_ref())
                .is_some_and(|(target, (changes, status))| {
                    target.stats_catalogue(changes, *status)
                });
            let integrations_changed = shared
                .provider_target
                .as_mut()
                .zip(integration_changes.as_ref())
                .is_some_and(|(target, (changes, session_changes))| {
                    target.integrations_catalogue(changes, session_changes)
                });
            let mission_catalog_changed = shared
                .provider_target
                .as_mut()
                .zip(mission_catalog_changes.as_ref())
                .is_some_and(|(target, changes)| target.mission_catalog_catalogue(changes));
            let location_state_changed = shared
                .provider_target
                .as_mut()
                .is_some_and(providers::Target::sync_location_state);
            if (old
                != shared
                    .provider_target
                    .as_ref()
                    .map(|target| target.revision())
                || !matches!(changes, codenomad_client::stream::CatalogueChanges::None)
                || native_changed
                || bound
                || stats_changed
                || integrations_changed
                || mission_catalog_changed
                || location_state_changed)
                && let Some(wake) = &shared.window_wake
            {
                wake();
            }
        }
    }
    let stream_clients = shared
        .backend
        .as_ref()
        .map(|b| crate::workspace::conversation_stream_clients_for(s, b))
        .unwrap_or_default();
    shared.observe_conversation_clients(&stream_clients);
    let same_conn_stream = shared
        .backend
        .as_ref()
        .is_some_and(|b| crate::workspace::has_conversation_stream_for(s, b));
    let launcher_auth_blocks_settings = s.screen.launcher().is_some_and(|launcher| {
        launcher.authentication_required
            && shared.backend.as_ref().is_none_or(|bound| {
                launcher
                    .connection
                    .as_ref()
                    .is_some_and(|conn| conn.client.same_connection(&bound.client))
            })
    });
    let mission_project = crate::workspace::mission_observation_project(s).filter(|_| {
        s.screen
            .launcher()
            .and_then(|l| l.connection.as_ref())
            .zip(shared.backend.as_ref())
            .is_some_and(|(conn, bound)| conn.client.same_connection(&bound.client))
    });
    let keep_sidecar_watch = crate::preview::sidecar_preview_owner(s).is_some_and(|owner| {
        shared
            .backend
            .as_ref()
            .is_some_and(|b| b.client_id == owner)
            && !stream_clients.iter().any(|(id, _)| id == owner)
    });
    if launcher_auth_blocks_settings {
        shared.unwatch();
    } else if let Some(project) = mission_project {
        shared.watch_project(Some(project), &s.wake);
    } else if same_conn_stream && !keep_sidecar_watch {
        shared.unwatch();
    } else {
        shared.watch(&s.wake);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let home_reopen_available = crate::chat::authentication::can_reopen_home_server(s);
    #[cfg(target_arch = "wasm32")]
    let home_reopen_available = false;
    let home_reopen_changed = shared.set_home_auth_reopen_available(home_reopen_available);
    let reopen_home_auth = shared.take_home_auth_reopen_requested();
    #[cfg(mobile)]
    let drain_active = s.settings.web.is_closing();
    #[cfg(not(mobile))]
    let drain_active = false;
    let preferences_changed = if drain_active {
        bound | home_reopen_changed
    } else {
        bound | home_reopen_changed | shared.poll()
    };
    let saved_approval = s.screen.launcher().and_then(|launcher| {
        launcher.saved_server.as_ref().map(|selected| {
            (
                selected.profile.name.as_str(),
                launcher.connection.as_ref(),
                !launcher.authentication_required,
            )
        })
    });
    let home = shared.backend.clone();
    let (approval_name, approval_backend, target_online) =
        saved_approval.map_or((None, home.as_ref(), true), |(name, backend, online)| {
            (
                Some(name),
                backend,
                online && backend.is_some_and(ServerOwner::backend_verified),
            )
        });
    let approval_online = target_online && shared.can_retry() && !shared.transport_lost();
    let (approval_changed, notice) =
        shared
            .device_approval
            .poll(approval_backend, approval_name, approval_online, &s.wake);
    let approval_name = notice.then(|| approval_name.map(str::to_owned)).flatten();
    let preferences_changed = preferences_changed | approval_changed;
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let settings_open = s.settings.window.is_some();
    #[cfg(any(target_arch = "wasm32", mobile))]
    let settings_open = s.settings.web.shown();
    let browsing = crate::shell::new_instance_launcher::is_open(s)
        || (crate::shell::launcher_replaces_project(s)
            && !crate::preview::is_active_sidecar(s)
            && s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_none()));
    let sidecar_demand = shared.sidecars_backend().is_some()
        && (settings_open || browsing || crate::workspace::sidecar_tab_active(s));
    // A service can start or stop without any edit to its registration.
    let managed = settings_open && shared.showing_sidecars() && shared.managed_backend().is_some();
    if (browsing && sidecar_demand || managed) && !shared.transport_lost() {
        let now = codenomad_client::runtime::Instant::now();
        let next = s.settings.sidecar_refresh.get_or_insert(now);
        if now >= *next {
            if browsing
                && sidecar_demand
                && !shared.sidecars.loading()
                && !shared.sidecars.mutation_blocked()
            {
                let backend = shared.sidecars_backend().cloned();
                shared
                    .sidecars
                    .ensure_loaded(backend.as_ref(), Some(&s.wake), true);
            }
            if managed
                && !shared.managed_sidecars().loading()
                && !shared.managed_sidecars().mutation_blocked()
            {
                let backend = shared.managed_backend().cloned();
                let wake = shared.window_wake.clone().unwrap_or_else(|| s.wake.clone());
                shared
                    .managed_sidecars_mut()
                    .ensure_loaded(backend.as_ref(), Some(&wake), true);
            }
            *next = now + std::time::Duration::from_secs(5);
        }
        tx.wake_after(next.saturating_duration_since(now));
    } else {
        s.settings.sidecar_refresh = None;
    }
    let sidecar_support_changed =
        s.settings
            .sidecar_host_support
            .poll(&shared, &s.wake, sidecar_demand);
    if preferences_changed && let Some(wake) = &shared.window_wake {
        wake();
    }
    let locale = shared.locale().unwrap_or_else(strings::locale);
    #[cfg(target_arch = "wasm32")]
    if s.settings
        .last_display
        .as_ref()
        .is_none_or(|(last, ..)| last[0] != locale)
        && let Some(root) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.document_element())
    {
        let _ = root.set_attribute("lang", locale);
    }
    let display = Some((
        [locale, shared.mode(), shared.contrast()],
        shared.palette_display_signature(false),
        shared.palette_display_signature(true),
        awaiting_appearance(s, &shared),
        shared.show_timeline(),
        shared.transcript_ready(),
    ));
    let mut rows = TranscriptRow::all();
    let transcript = Some(std::array::from_fn(|_| {
        shared.transcript_mode(rows.next().unwrap(), false)
    }));
    let transcript_changed = s.settings.last_transcript != transcript;
    let keep_passage = transcript_changed && s.settings.last_transcript.is_some();
    if transcript_changed {
        s.settings.last_transcript = transcript;
        s.revision += 1;
    }
    let window_filter = window_filter_from_shared(&shared);
    let window_filter_changed = s
        .settings
        .last_window_filter
        .as_ref()
        .is_some_and(|prev| prev != &window_filter);
    s.settings.last_window_filter = Some(window_filter);
    #[cfg(target_arch = "wasm32")]
    let contrast_changed = {
        let more = s
            .settings
            .contrast
            .as_ref()
            .is_some_and(web_contrast::Watch::more);
        std::mem::replace(&mut s.settings.last_contrast, more) != more
    };
    #[cfg(not(target_arch = "wasm32"))]
    let contrast_changed = false;
    #[cfg(any(target_arch = "wasm32", mobile))]
    let changed = {
        let paired = !web::pairing_required(s);
        contrast_changed
            | s.settings.web.poll(&mut shared, &s.wake, paired)
            | (s.settings.web.shown() && preferences_changed)
    };
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let changed = contrast_changed | {
        let open = window::is_open(s);
        std::mem::replace(&mut s.settings.last_window_open, open) != open
    };
    let revision_changed =
        shared.revision != std::mem::replace(&mut s.settings.last_revision, shared.revision);
    let (reconnected, missions) = shared.mission_changes();
    let locale = shared.locale().unwrap_or_else(strings::locale);
    let notify_failure = shared.take_notification_failure();
    let split_diff = shared.general_toggle(preferences::behavior::GeneralToggle::DiffViewMode);
    let update = shared.notification_update.take();
    let startup_notice = shared.startup.take_notice();
    let sidecar_preview_events = shared.take_sidecar_preview_events();
    let sidecars_changed = !sidecar_preview_events.is_empty();
    drop(shared);
    sync_window_filter(s);
    if let Some(owner) = expired_sidecar_owner {
        crate::preview::close_sidecar_for_owner(s, &owner);
    }
    #[cfg(mobile)]
    let previous_exit_unconfirmed = poll_android_unconfirmed_startup(s, locale);
    #[cfg(not(mobile))]
    let previous_exit_unconfirmed = false;
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    let hidden_sidecar_failure = s.settings.web.take_sidecar_hidden_failure();
    #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
    let hidden_sidecar_failure: Option<String> = None;
    for (owner, event) in sidecar_preview_events {
        match event {
            codenomad_client::transport::WorkspaceEvent::SidecarUpdated(sidecar) => {
                if owner.client.relayed() {
                    crate::launcher::remote_sidecars::apply_change(
                        s,
                        &owner,
                        &sidecar.id,
                        Some(&sidecar),
                        tx,
                    );
                } else {
                    crate::preview::on_sidecar_updated(s, Some(&owner.client_id), &sidecar);
                }
            }
            codenomad_client::transport::WorkspaceEvent::SidecarRemoved { id } => {
                if owner.client.relayed() {
                    crate::launcher::remote_sidecars::apply_change(s, &owner, &id, None, tx);
                } else {
                    crate::preview::on_sidecar_removed(s, Some(&owner.client_id), &id);
                }
            }
            _ => {}
        }
    }
    let diff_changed = crate::chat::ToolDiffPreferences::sync_default(s, split_diff);
    let startup_changed = startup_state::StartupState::poll_main(s);
    let startup_notice =
        startup_notice.or_else(|| s.settings.shared.borrow_mut().startup.take_notice());
    strings::with_locale(locale, || {
        use crate::shell::notifications::{Category, emit, emit_outcome};
        if notice && let Some(backend) = home {
            let label = strings::t("remoteControl.approval.title");
            crate::shell::notifications::emit_from(
                s,
                backend,
                Category::Settings,
                approval_name
                    .as_ref()
                    .map_or_else(|| label.to_owned(), |name| format!("{label} · {name}")),
                false,
            );
        }
        if notify_failure {
            emit_outcome(
                s,
                Category::Settings,
                None,
                strings::t("settings.preferenceSaveFailed"),
                true,
            );
        }
        if let Some(message) = hidden_sidecar_failure {
            emit_outcome(s, Category::Settings, None, message, true);
        }
        if let Some((key, failed)) = startup_notice {
            emit_outcome(s, Category::Settings, None, strings::t(key), failed);
        }
        if let Some(version) = update {
            emit(
                s,
                Category::Updates,
                Some(strings::t("releases.devUpdateAvailable.title").into()),
                strings::t("settings.opencode.update.available").replace("{version}", &version),
            );
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    if reopen_home_auth {
        crate::chat::authentication::reopen_home_server(s);
        #[cfg(not(mobile))]
        if let Some(opener) = &s.settings.opener {
            opener.focus();
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = reopen_home_auth;
    if expired {
        if !renewing {
            s.show_launcher();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(expired_backend) = direct_auth_expired
            && !crate::chat::authentication::active(s)
        {
            crate::chat::authentication::expired(
                s,
                codenomad_client::transport::Authentication {
                    backend: expired_backend,
                    confirmed: true,
                },
            );
        }
        crate::workspace::suspend_missions(s);
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(expired_backend) = home_auth_expired {
            crate::chat::authentication::expired_home_server(s, expired_backend);
        }
        if window_filter_changed {
            crate::chat::reader::refresh_for_filter_change(s);
        }
        if keep_passage || diff_changed {
            crate::chat::reading::keep_passage(s, tx);
        }
        if reconnected {
            crate::workspace::mission_event(s, None);
        }
        for event in &missions {
            crate::workspace::mission_event(s, Some(event));
        }
    }
    let filters_changed =
        preferences_changed && s.settings.transcript_filters.is_open(&s.input_scope);
    let display_changed = s.settings.last_display != display;
    s.settings.last_display = display;
    preferences_changed
        | revision_changed
        | sidecars_changed
        | sidecar_support_changed
        | changed
        | startup_changed
        | expired
        | filters_changed
        | transcript_changed
        | diff_changed
        | display_changed
        | previous_exit_unconfirmed
}

#[cfg(mobile)]
fn deliver_android_startup_unconfirmed_warning(s: &mut State, locale: &'static str) -> bool {
    let Some(source) = s.settings.shared.borrow().backend.clone() else {
        return false;
    };
    strings::with_locale(locale, || {
        crate::shell::notifications::deliver_error_now(
            s,
            &source,
            crate::shell::notifications::Category::Settings,
            strings::t("settings.preferenceSaveFailed"),
        )
    })
}

#[cfg(mobile)]
pub(super) fn sync_android_unconfirmed(s: &State) {
    let prefs = s.settings.shared.borrow();
    let unresolved = prefs.has_unconfirmed_writes()
        || prefs.memory.has_pending_entry_write()
        || s.settings.web.has_unresolved_writes(&prefs);
    drop(prefs);
    if !unresolved {
        crate::platform::storage::clear_unconfirmed_preference_writes();
    }
}

#[cfg(mobile)]
fn poll_android_unconfirmed_startup(s: &mut State, locale: &'static str) -> bool {
    if !s.settings.shared.borrow().memory.has_seen_store()
        && let Some(store) = crate::workspace::native_window_store(s)
    {
        s.settings.shared.borrow_mut().memory.bind_seen(Some(store));
    }
    match &s.settings.unconfirmed_startup {
        UnconfirmedStartupCheck::Done => {
            sync_android_unconfirmed(s);
            false
        }
        UnconfirmedStartupCheck::WaitingForNotificationSource { generation } => {
            let generation = *generation;
            if deliver_android_startup_unconfirmed_warning(s, locale) {
                s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Done;
                crate::platform::storage::acknowledge_startup_unconfirmed_warning(generation);
                sync_android_unconfirmed(s);
                true
            } else {
                false
            }
        }
        UnconfirmedStartupCheck::Idle { generation } => {
            let generation = *generation;
            let (out, rx) = codenomad_client::bounded(1);
            let wake = s.wake.clone();
            s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Pending { generation, rx };
            crate::platform::spawn(async move {
                let unconfirmed =
                    crate::platform::storage::peek_unconfirmed_preference_writes_async(generation)
                        .await;
                let _ = out.send(unconfirmed).await;
                wake();
            });
            false
        }
        UnconfirmedStartupCheck::Pending { generation, rx } => {
            let generation = *generation;
            match rx.try_recv() {
                Ok(true) => {
                    if deliver_android_startup_unconfirmed_warning(s, locale) {
                        s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Done;
                        crate::platform::storage::acknowledge_startup_unconfirmed_warning(
                            generation,
                        );
                        sync_android_unconfirmed(s);
                        true
                    } else {
                        s.settings.unconfirmed_startup =
                            UnconfirmedStartupCheck::WaitingForNotificationSource { generation };
                        false
                    }
                }
                Ok(false) | Err(codenomad_client::TryRecvError::Closed) => {
                    s.settings.unconfirmed_startup = UnconfirmedStartupCheck::Done;
                    crate::platform::storage::acknowledge_startup_unconfirmed_warning(generation);
                    sync_android_unconfirmed(s);
                    false
                }
                Err(codenomad_client::TryRecvError::Empty) => false,
            }
        }
    }
}

pub(crate) fn queues_follow_ups(s: &State) -> bool {
    s.settings.shared.borrow().queues_follow_ups()
}

pub(crate) fn auto_expand_active_subsessions(s: &State) -> bool {
    s.settings
        .shared
        .borrow()
        .general_toggle(preferences::behavior::GeneralToggle::AutoExpandActiveSubsessions)
        == Some(true)
}

pub(crate) fn show_provider_usage_credit_balance(s: &State) -> bool {
    s.settings
        .shared
        .borrow()
        .advanced_toggle(advanced::Toggle::ProviderBalance)
        == Some(true)
}

pub(crate) fn hold_long_assistant_replies(s: &State) -> bool {
    let toggle = advanced::Toggle::LongReplies;
    s.settings
        .shared
        .borrow()
        .advanced_toggle(toggle)
        .unwrap_or_else(|| toggle.default_value())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn keep_computer_awake(s: &State) -> bool {
    s.settings
        .shared
        .borrow()
        .general_toggle(preferences::behavior::GeneralToggle::KeepComputerAwake)
        == Some(true)
}

#[cfg(any(all(not(target_arch = "wasm32"), not(mobile)), test))]
pub(crate) fn focus_existing_window_on_second_launch(s: &State) -> bool {
    s.settings
        .shared
        .borrow()
        .advanced_toggle(advanced::Toggle::SecondLaunch)
        == Some(true)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn locale(s: &State) -> &'static str {
    s.settings
        .shared
        .borrow()
        .locale()
        .unwrap_or_else(strings::locale)
}

#[cfg(test)]
pub(crate) fn fixture_shortcuts(s: &State, overrides: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_shortcuts(overrides);
}

#[cfg(test)]
pub(crate) fn fixture_settings(s: &State, settings: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_settings(settings);
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn fixture_config(s: &mut State, url: &str, settings: serde_json::Value) {
    s.settings.shared.borrow_mut().fixture_config(url, settings);
}

#[derive(Default)]
pub(crate) struct ExternalLink {
    failed: bool,
    seq: u64,
}

impl ExternalLink {
    pub(crate) fn failed(&self) -> bool {
        self.failed
    }

    pub(crate) fn clear(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.failed = false;
    }

    pub(crate) fn open<S: 'static>(
        &mut self,
        url: &str,
        tx: &mut rune::Tx,
        access: impl Fn(&mut S) -> Option<&mut Self> + 'static,
    ) {
        self.clear();
        let seq = self.seq;
        let launch = tx.open_url_then(url, move |s: &mut S, result, _| {
            if let Some(link) = access(s)
                && link.seq == seq
            {
                link.failed = result.is_err();
            }
        });
        if launch.is_err() {
            self.failed = true;
        }
    }
}

#[cfg(test)]
#[test]
fn external_link_reports_sync_validation_and_fences_stale_launches() {
    use rune::{Env, Runtime};
    let mut rt = Runtime::new(
        ExternalLink::default(),
        |_, _| rune::el(),
        (100.0, 100.0),
        Env::default(),
    );
    rt.frame(0.0);
    rt.update(|link, tx| link.open("javascript:alert(1)", tx, |l| Some(l)));
    assert!(rt.state.failed());
    assert!(rt.take_url_requests().is_empty());

    rt.update(|link, tx| {
        link.open(
            "https://codenomad.neuralnomadsai.org/en/settings.html",
            tx,
            |l| Some(l),
        )
    });
    assert!(!rt.state.failed());
    assert_eq!(
        rt.take_url_requests(),
        ["https://codenomad.neuralnomadsai.org/en/settings.html"]
    );
    rt.frame(0.02);
    assert!(!rt.state.failed());

    rt.update(|link, tx| {
        link.open(
            "https://codenomad.neuralnomadsai.org/en/sponsor.html",
            tx,
            |l| Some(l),
        );
        link.clear();
        link.failed = true;
    });
    rt.frame(0.02);
    assert!(
        rt.state.failed(),
        "stale launch completion after clear must not overwrite newer state"
    );
}
