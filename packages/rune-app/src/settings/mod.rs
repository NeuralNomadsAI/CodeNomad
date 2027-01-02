//! Preferences owns its native window; its confirmed host settings also feed the shell.
mod accessors;
mod advanced;
#[cfg(mobile)]
mod android_unconfirmed;
pub(crate) mod appearance;
mod behavior;
mod catalogue_sync;
mod config_files;
mod connection;
mod contrast;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod data_profiles;
mod delivery;
mod external_link;
#[cfg(any(test, feature = "test-support"))]
mod fixtures;
mod fonts;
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
mod poll;
mod poll_actions;
mod preferences;
mod providers;
pub(crate) mod quick_preferences;
mod remote;
mod responsive;
mod server_owner;
mod servers;
pub(crate) mod shortcuts;
mod sidecar_host;
pub(crate) mod sidecars;
mod snapshots;
mod speech;
pub(crate) mod startup_state;
mod stats;
mod tab_server;
pub(crate) mod transcript_filters;
mod transcript_preset;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod view;
#[cfg(any(target_arch = "wasm32", mobile, test))]
mod web;
#[cfg(target_arch = "wasm32")]
mod web_contrast;
#[cfg(test)]
mod web_tests;
mod window;

use crate::State;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use std::cell::Cell;
use std::{cell::RefCell, rc::Rc};

#[cfg(any(all(not(target_arch = "wasm32"), not(mobile)), test))]
pub(crate) use accessors::focus_existing_window_on_second_launch;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use accessors::keep_computer_awake;
#[cfg(target_arch = "wasm32")]
pub(crate) use accessors::locale;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) use accessors::refresh;
#[cfg(test)]
pub(crate) use accessors::sync_window_filter;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) use accessors::toggle_message_timeline;
pub(crate) use accessors::{
    add_recent_model, auto_cleanup_blank_sessions, auto_expand_active_subsessions,
    blocks_shell_shortcuts, confirm_mission_delete, hold_long_assistant_replies,
    icon_session_status, invalidate_device_requests, invalidate_discord_status,
    invalidate_project_visibility, invalidate_slack_status, invalidate_telegram_status,
    is_model_visible, keep_unseen_subagent_idle_status, match_shortcut, message_usage_visibility,
    mission_preferences_snapshot, multi_backend, queues_follow_ups, recent_models,
    remote_servers_snapshot, scroll_controls_in_timeline_corner, session_sort,
    set_composer_voice_mode, set_session_sort, show_prompt_voice_input,
    show_provider_usage_credit_balance, show_timeline, speech_playback_mode, speech_tts_format,
    state_loaded, stop_confirming_mission_delete, take_saved_composer_voice_mode_change,
    timeline_mask, transcript_mode, transcript_visibility_mask, window_filter_header,
};
#[cfg(test)]
pub(crate) use accessors::{composer_voice_mode, set_model_favorites_only, toggle_favorite_model};
#[cfg(mobile)]
use android_unconfirmed::sync_android_unconfirmed;
#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
use appearance::effective_contrast;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use appearance::render_with;
pub(crate) use appearance::{
    app_dark, app_locale, limit_blank, render, render_with_toasts, speech_locale,
};
#[cfg(test)]
pub(crate) use connection::connection_event;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use connection::rebind_home_server;
pub(crate) use connection::{
    HostKind, authentication_required, bound_backend, connected, connection_event_with_peer,
    conversation_authentication, invalidate, notification_source, stop_before_conversation,
    tab_activated,
};
#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
use connection::{provider_changed, provider_stopped};
pub(crate) use delivery::{
    ConfirmedRoute, Delivery, NotificationTarget, direct_notification_route, notification_route,
    system_notification,
};
#[cfg(test)]
pub(crate) use delivery::{
    notification_fixture, notification_fixture_for, notification_test_config,
};
pub(crate) use external_link::ExternalLink;
#[cfg(test)]
pub(crate) use fixtures::FixtureWindow;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use fixtures::fixture_config;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use fixtures::fixture_transcript;
#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
pub(crate) use fixtures::preferences_requested;
#[cfg(test)]
pub(crate) use fixtures::{
    fixture_appearance, fixture_backend, fixture_config_doc, fixture_message_usage,
    fixture_model_preferences, fixture_refreshing, fixture_set_timeline_visibility,
    fixture_settings, fixture_shortcuts, fixture_state, has_window,
};
pub(crate) use opencode::{Restart, Restarted, Service, read_service};
pub(crate) use poll::poll;
#[cfg(any(target_arch = "wasm32", mobile))]
pub(crate) use poll_actions::poll_stats;
pub(crate) use poll_actions::poll_window_actions;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) use poll_actions::register_opener;
pub(crate) use preferences::Preferences;
pub(crate) use responsive::PaletteSection;
pub(crate) use server_owner::ServerOwner;
pub(crate) use shortcuts::{
    matches_shortcut, shortcut_label, with_shortcut_label, with_shortcut_label_excluding,
};
pub(crate) use sidecar_host::{
    apply_sidecar_event, can_pick_sidecar, ensure_sidecars_loaded, finish_sidecar_open,
    listed_sidecar_ids, reread_stale_sidecars, sidecars_snapshot, take_pending_sidecar_open,
};
#[cfg(test)]
pub(crate) use sidecar_host::{seed_host_sidecars_for_test, seed_sidecars_for_test};
pub(crate) use snapshots::{
    apply_recent_folders_snapshot, apply_remote_servers_snapshot_for_owner,
    apply_sidecar_recents_snapshot, decode_recent_folders, invalidate_remote_servers_for_owner,
    invalidate_state_snapshot, last_clone_parent, recent_folders, recent_folders_raw,
    set_last_clone_parent, sidecar_recents, sidecar_recents_raw, update_recent_folders_optimistic,
    update_sidecar_recents_optimistic,
};
#[cfg(test)]
pub(crate) use speech::bump_capabilities_change_epoch as bump_voice_capabilities_change_epoch;
pub(crate) use speech::{
    capabilities_change_epoch as voice_capabilities_change_epoch,
    engine_change_epoch as voice_engine_change_epoch, has_local_live_voice_consent,
    read_local_conversation_engine, remember_local_live_voice_consent,
};
#[cfg(test)]
pub(crate) use transcript_preset::timeline_mask as timeline_mask_of;
pub(crate) use transcript_preset::{
    Row as TranscriptRow, TIMELINE_ALL_VISIBLE_MASK, timeline_mask_visible,
};
#[cfg(all(test, not(any(target_arch = "wasm32", mobile))))]
pub(crate) use view::automation_window_fixture;
#[cfg(all(feature = "test-support", not(any(target_arch = "wasm32", mobile))))]
pub(crate) use window::gallery;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) use window::titlebar_menu_hooks;
pub(crate) use window::{
    can_open_palette_section, close, close_request, direct_entry, entries, is_preferences_open,
    open_info, open_notifications, open_opencode, open_palette_section, open_preferences,
    open_project_remote, open_providers, open_remote, open_sidecars, open_voice,
};
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use window::{settle_close, warn_save_failed};

pub(crate) fn take_direct_updates(
    s: &mut State,
    target: Option<&crate::backend::Backend>,
) -> preferences::DirectUpdates {
    s.settings.shared.borrow_mut().take_direct_updates(target)
}

pub(crate) fn invalidate_direct_all(s: &State, source: &crate::backend::Backend) {
    s.settings.shared.borrow_mut().invalidate_direct_all(source);
}

pub(crate) fn invalidate_direct_thread(
    s: &State,
    source: &crate::backend::Backend,
    thread_id: &str,
) {
    s.settings
        .shared
        .borrow_mut()
        .invalidate_direct_thread(source, thread_id);
}

/// The person may be back from the system's permission dialog or settings.
#[cfg(mobile)]
pub(crate) fn invalidate_mobile_notification_permission(s: &mut State) {
    s.settings.web.invalidate_mobile_notification_permission();
}

/// Whether Web Push already alerts this browser about Direct messages.
/// Returns `None` while the browser's initial Web Push status is still loading.
pub(crate) fn web_push_direct_status(s: &State, backend: &crate::backend::Backend) -> Option<bool> {
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    {
        if s.screen
            .launcher()
            .and_then(|l| l.host())
            .is_some_and(|host| !host.client.same_connection(&backend.client))
        {
            return Some(false);
        }
        s.settings.web.push_direct_status(backend)
    }
    #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
    {
        let _ = (s, backend);
        Some(false)
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn set_web_push_direct_probe_for_test(
    s: &mut State,
    bound: Option<crate::backend::Backend>,
    status: Option<codenomad_client::push::PushStatus>,
    browser_subscribed: bool,
    dirty: bool,
    error: Option<&'static str>,
) {
    s.settings
        .web
        .set_push_direct_probe_for_test(bound, status, browser_subscribed, dirty, error);
}

#[cfg(any(target_arch = "wasm32", mobile, test))]
pub(crate) fn close_web(s: &mut State) {
    if s.settings.web.shown() {
        web::close_for_navigation(s);
    }
}

#[cfg(test)]
pub(crate) fn set_web_shown_for_test(s: &mut State, shown: bool) {
    s.settings.web.shown = shown;
}

#[cfg(test)]
pub(crate) fn web_shown_for_test(s: &State) -> bool {
    s.settings.web.shown()
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn on_pairing_lost(s: &mut State) {
    s.settings.web.on_pairing_lost();
}

pub(crate) struct Hooks {
    pub(crate) apply_sidecar_preview_events: fn(
        &mut State,
        Option<String>,
        Vec<(
            crate::backend::Backend,
            codenomad_client::transport::WorkspaceEvent,
        )>,
        &mut rune::Tx,
    ),
    pub(crate) refresh_chat_for_filter_change: fn(&mut State),
    pub(crate) unbind_pictures_for_connection:
        fn(&mut State, &codenomad_client::http::Http) -> bool,
    pub(crate) forget_saved_transcripts: fn(&mut State, bool),
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) expire_direct_authentication:
        fn(&mut State, codenomad_client::transport::Authentication),
    pub(crate) choose_session_after: fn(&mut State, String, u64, &mut rune::Tx),
    pub(crate) invalidate_saved_server: fn(&mut State, &mut rune::Tx) -> bool,
    pub(crate) restore_saved_server: fn(
        &mut State,
        codenomad_client::settings::servers::RemoteServerProfile,
        String,
        bool,
    ) -> bool,
    pub(crate) select_saved_server: fn(
        &mut State,
        codenomad_client::settings::servers::RemoteServerProfile,
        bool,
        &mut rune::Tx,
    ) -> bool,
}

pub(crate) struct Host {
    hooks: &'static Hooks,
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
    unconfirmed_startup: android_unconfirmed::UnconfirmedStartupCheck,
    #[cfg(target_arch = "wasm32")]
    contrast: Option<web_contrast::Watch>,
    #[cfg(target_arch = "wasm32")]
    last_contrast: bool,
    last_display: Option<([&'static str; 3], String, String, bool, bool, bool)>,
    last_regional: Option<bool>,
    /// See `appearance::limit_blank`.
    blank: appearance::Blank,
    last_fonts: Option<(String, String)>,
    last_revision: u64,
    last_transcript: Option<[&'static str; transcript_preset::ROW_COUNT]>,
    last_timeline_mask: Option<u32>,
    last_window_filter: Option<Option<String>>,
    last_composer_voice_mode: Option<&'static str>,
    transcript_filters: transcript_filters::Filters,
    memory_cleanup: Option<memory::cleanup::Run>,
    workspace_suspended: u8,
    deferred_picture_unbinds: Vec<codenomad_client::http::Http>,
}

impl Host {
    pub(crate) fn new(hooks: &'static Hooks) -> Self {
        Self {
            hooks,
            shared: Default::default(),
            sidecar_host_support: Default::default(),
            sidecar_refresh: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            window: None,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            last_window_open: false,
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            opener: None,
            #[cfg(any(target_arch = "wasm32", mobile, test))]
            web: Default::default(),
            #[cfg(mobile)]
            unconfirmed_startup: Default::default(),
            #[cfg(target_arch = "wasm32")]
            contrast: None,
            #[cfg(target_arch = "wasm32")]
            last_contrast: false,
            last_display: None,
            last_regional: None,
            blank: Default::default(),
            last_fonts: None,
            last_revision: 0,
            last_transcript: None,
            last_timeline_mask: None,
            last_window_filter: None,
            last_composer_voice_mode: None,
            transcript_filters: Default::default(),
            memory_cleanup: None,
            workspace_suspended: 0,
            deferred_picture_unbinds: Vec::new(),
        }
    }
}

pub(crate) fn revoke_pictures_for_connection(
    s: &mut State,
    client: &codenomad_client::http::Http,
) -> bool {
    if s.settings.workspace_suspended > 0
        && !s
            .settings
            .deferred_picture_unbinds
            .iter()
            .any(|pending| pending.same_connection(client))
    {
        s.settings.deferred_picture_unbinds.push(client.clone());
    }
    let unbind = s.settings.hooks.unbind_pictures_for_connection;
    unbind(s, client)
}

pub(crate) fn suspend_workspace_picture_unbinds(s: &mut State) {
    s.settings.workspace_suspended = s.settings.workspace_suspended.saturating_add(1);
}

pub(crate) fn resume_workspace_picture_unbinds(s: &mut State) -> bool {
    s.settings.workspace_suspended = s.settings.workspace_suspended.saturating_sub(1);
    if s.settings.workspace_suspended > 0 || s.settings.deferred_picture_unbinds.is_empty() {
        return false;
    }
    let pending = std::mem::take(&mut s.settings.deferred_picture_unbinds);
    let unbind = s.settings.hooks.unbind_pictures_for_connection;
    let mut changed = false;
    for client in pending {
        changed |= unbind(s, &client);
    }
    changed
}
