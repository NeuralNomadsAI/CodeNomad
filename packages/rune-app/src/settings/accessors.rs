use super::{
    Preferences, TranscriptRow, advanced, appearance::awaiting_appearance, preferences, shortcuts,
    transcript_preset,
};
#[cfg(target_arch = "wasm32")]
use crate::strings;
use crate::{State, backend::Backend, model_picker::ModelPreferences};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

pub(crate) fn state_loaded(s: &State) -> bool {
    s.settings.shared.borrow().state_loaded()
}

#[cfg(test)]
pub(crate) fn toggle_favorite_model(s: &mut State, provider_id: &str, model_id: &str) {
    s.settings
        .shared
        .borrow_mut()
        .toggle_favorite_model(provider_id, model_id);
}

impl ModelPreferences for RefCell<Preferences> {
    fn favorites(&self) -> Vec<(String, String)> {
        self.borrow().model_favorites()
    }

    fn toggle_favorite(&self, provider_id: &str, model_id: &str) {
        self.borrow_mut()
            .toggle_favorite_model(provider_id, model_id);
    }

    fn favorites_only(&self) -> bool {
        self.borrow().model_favorites_only()
    }

    fn set_favorites_only(&self, enabled: bool) {
        self.borrow_mut().set_model_favorites_only(enabled);
    }

    fn recents(&self) -> Vec<(String, String)> {
        self.borrow().recent_models()
    }

    fn hidden(&self) -> HashMap<String, HashSet<String>> {
        let preferences = self.borrow();
        let Some(vis) = preferences
            .saved(codenomad_client::settings::Owner::Config)
            .and_then(|doc| doc["settings"]["modelVisibility"].as_object())
        else {
            return HashMap::new();
        };
        let mut hidden = HashMap::new();
        for (provider_id, entry) in vis {
            if let Some(ids) = entry["hiddenModelIds"].as_array() {
                let set: HashSet<String> = ids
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
}

pub(crate) fn is_model_visible(s: &State, provider_id: &str, model_id: &str) -> bool {
    let preferences = s.settings.shared.borrow();
    !preferences
        .saved(codenomad_client::settings::Owner::Config)
        .and_then(|doc| {
            doc["settings"]["modelVisibility"][provider_id]["hiddenModelIds"].as_array()
        })
        .is_some_and(|ids| ids.iter().any(|id| id.as_str() == Some(model_id)))
}

#[cfg(test)]
pub(crate) fn set_model_favorites_only(s: &mut State, enabled: bool) {
    s.settings
        .shared
        .borrow_mut()
        .set_model_favorites_only(enabled);
}

pub(crate) fn recent_models(s: &State) -> Vec<(String, String)> {
    s.settings.shared.borrow().recent_models()
}

pub(crate) fn add_recent_model(s: &mut State, provider_id: &str, model_id: &str) {
    s.settings
        .shared
        .borrow_mut()
        .add_recent_model(provider_id, model_id);
}

pub(crate) fn show_timeline(s: &State) -> bool {
    s.settings.shared.borrow().show_timeline()
}

pub(crate) fn timeline_mask(s: &State) -> u32 {
    s.settings.shared.borrow().timeline_mask()
}

pub(crate) fn scroll_controls_in_timeline_corner(s: &State) -> bool {
    s.settings
        .shared
        .borrow()
        .scroll_controls_in_timeline_corner()
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) fn toggle_message_timeline(s: &State) -> bool {
    use preferences::behavior::GeneralToggle;
    let mut prefs = s.settings.shared.borrow_mut();
    let Some(current) = prefs.general_toggle(GeneralToggle::MessageTimeline) else {
        return false;
    };
    prefs.set_general_toggle(GeneralToggle::MessageTimeline, !current);
    true
}

/// Current `missionDeleteSessions` and `missionProfileDefaults` snapshot from `Owner::Config`.
pub(crate) fn mission_preferences_snapshot(
    s: &State,
) -> Option<codenomad_client::missions::MissionPreferencesSnapshot> {
    let prefs = s.settings.shared.borrow();
    let doc = prefs.saved(codenomad_client::settings::Owner::Config)?;
    Some(codenomad_client::missions::MissionPreferencesSnapshot::from_ui_config(doc))
}

/// Whether deleting a Mission asks first (`confirmMissionDelete`, on until confirmed off).
pub(crate) fn confirm_mission_delete(s: &State) -> bool {
    use preferences::behavior::GeneralToggle;
    s.settings
        .shared
        .borrow()
        .general_toggle(GeneralToggle::ConfirmMissionDelete)
        != Some(false)
}

/// The confirmation's "Don't ask again": Preferences → General turns it back on.
pub(crate) fn stop_confirming_mission_delete(s: &State) {
    use preferences::behavior::GeneralToggle;
    s.settings
        .shared
        .borrow_mut()
        .set_general_toggle(GeneralToggle::ConfirmMissionDelete, false);
}

pub(crate) fn auto_cleanup_blank_sessions(s: &State) -> bool {
    s.settings.shared.borrow().auto_cleanup_blank_sessions()
}

pub(crate) fn keep_unseen_subagent_idle_status(s: &State) -> bool {
    s.settings
        .shared
        .borrow()
        .keep_unseen_subagent_idle_status()
}

pub(crate) fn icon_session_status(s: &State) -> bool {
    s.settings.shared.borrow().icon_session_status()
}

pub(crate) fn show_prompt_voice_input(s: &State) -> bool {
    s.settings.shared.borrow().show_prompt_voice_input()
}

pub(crate) fn speech_tts_format(s: &State) -> codenomad_client::settings::speech::SpeechTtsFormat {
    let prefs = s.settings.shared.borrow();
    codenomad_client::settings::speech::normalize_speech_settings(
        prefs.saved(codenomad_client::settings::Owner::Server),
    )
    .tts_format
}

pub(crate) fn speech_playback_mode(
    s: &State,
) -> codenomad_client::settings::speech::SpeechPlaybackMode {
    let prefs = s.settings.shared.borrow();
    codenomad_client::settings::speech::normalize_speech_settings(
        prefs.saved(codenomad_client::settings::Owner::Server),
    )
    .playback_mode
}

pub(crate) fn multi_backend(s: &State) -> bool {
    s.settings.shared.borrow().multi_backend()
}

pub(crate) fn remote_servers_snapshot(
    s: &State,
) -> Vec<codenomad_client::settings::servers::RemoteServerProfile> {
    s.settings.shared.borrow().remote_servers()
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

pub(crate) fn invalidate_telegram_status(s: &State, backend: &Backend) {
    let prefs = s.settings.shared.borrow();
    if prefs
        .backend
        .as_ref()
        .is_some_and(|bound| bound.client.same_connection(&backend.client))
    {
        prefs.invalidate_telegram();
    }
}

pub(crate) fn invalidate_discord_status(s: &State, backend: &Backend) {
    let prefs = s.settings.shared.borrow();
    if prefs
        .backend
        .as_ref()
        .is_some_and(|bound| bound.client.same_connection(&backend.client))
    {
        prefs.invalidate_discord();
    }
}

pub(crate) fn invalidate_slack_status(s: &State, backend: &Backend) {
    let prefs = s.settings.shared.borrow();
    if prefs
        .backend
        .as_ref()
        .is_some_and(|bound| bound.client.same_connection(&backend.client))
    {
        prefs.invalidate_slack();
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

pub(super) fn window_filter_from_shared(shared: &Preferences) -> Option<String> {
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

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) fn refresh(s: &State) {
    s.settings.shared.borrow_mut().refresh();
}

pub(crate) fn queues_follow_ups(s: &State) -> bool {
    s.settings.shared.borrow().queues_follow_ups()
}

pub(crate) fn session_sort(s: &State) -> &'static str {
    match s.settings.shared.borrow().session_sort() {
        Some("created") => "created",
        Some("name") => "name",
        Some("worktree") => "worktree",
        _ => "activity",
    }
}

pub(crate) fn set_session_sort(s: &mut State, sort: &'static str) {
    s.settings.shared.borrow_mut().set_session_sort(sort);
}

#[cfg(test)]
pub(crate) fn composer_voice_mode(s: &State) -> Option<&'static str> {
    s.settings.shared.borrow().composer_voice_mode()
}

pub(crate) fn take_saved_composer_voice_mode_change(s: &mut State) -> Option<&'static str> {
    let prefs = s.settings.shared.borrow();
    let saved = prefs.saved_composer_voice_mode();
    if saved == s.settings.last_composer_voice_mode {
        return None;
    }
    let pending = prefs.composer_voice_mode_pending();
    drop(prefs);
    s.settings.last_composer_voice_mode = saved;
    (!pending).then_some(saved).flatten()
}

pub(crate) fn set_composer_voice_mode(s: &mut State, mode: &'static str) {
    s.settings.shared.borrow_mut().set_composer_voice_mode(mode);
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
